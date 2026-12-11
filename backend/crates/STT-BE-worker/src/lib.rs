// Author: ahura
pub mod pipelines;

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration as StdDuration;

use async_trait::async_trait;
use chrono::{Duration, Utc};
use stt_be_infra::error::InfraError;
use stt_be_infra::queue::{JobQueue, JobRecord, QueueName};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct WorkerJobError {
    pub code: String,
    pub retryable: bool,
    pub reason: String,
}

impl WorkerJobError {
    #[must_use]
    pub fn permanent(code: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            retryable: false,
            reason: reason.into(),
        }
    }

    #[must_use]
    pub fn retryable(code: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            retryable: true,
            reason: reason.into(),
        }
    }
}

impl From<InfraError> for WorkerJobError {
    fn from(err: InfraError) -> Self {
        match err {
            InfraError::MediaQuarantined { code, reason } => Self::permanent(code, reason),
            InfraError::MediaProcessingFailed {
                code,
                reason,
                retryable,
            } => Self {
                code,
                retryable,
                reason,
            },
            InfraError::Domain(d) => Self::permanent("DOMAIN_ERROR", d.to_string()),
            other => Self::retryable("INFRA_ERROR", other.to_string()),
        }
    }
}

#[derive(Clone, Default)]
pub struct ProgressReporter {
    pct: Arc<AtomicU8>,
}

impl ProgressReporter {
    pub fn set(&self, pct: u8) {
        self.pct.store(pct.min(100), Ordering::Relaxed);
    }

    #[must_use]
    pub fn current(&self) -> u8 {
        self.pct.load(Ordering::Relaxed)
    }
}

#[async_trait]
pub trait JobHandler: Send + Sync {
    async fn handle(
        &self,
        job: &JobRecord,
        progress: ProgressReporter,
    ) -> Result<(), WorkerJobError>;
}

#[derive(Debug, Clone)]
pub struct WorkerConfig {
    pub worker_id: String,
    pub queue: QueueName,
    pub lease_duration: Duration,
    pub poll_interval: StdDuration,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            worker_id: format!("worker-{}", stt_be_domain::ids::new_id()),
            queue: QueueName::MediaTranscode,
            lease_duration: Duration::seconds(60),
            poll_interval: StdDuration::from_secs(2),
        }
    }
}

pub struct WorkerRunner {
    queue: Arc<dyn JobQueue>,
    config: WorkerConfig,
}

impl WorkerRunner {
    #[must_use]
    pub fn new(queue: Arc<dyn JobQueue>, config: WorkerConfig) -> Self {
        Self { queue, config }
    }

    pub async fn run_once(&self, handler: &dyn JobHandler) -> Result<bool, InfraError> {
        let now = Utc::now();
        let _ = self.queue.reclaim_expired_leases(now).await?;

        let Some(job) = self
            .queue
            .lease_next(
                self.config.queue,
                &self.config.worker_id,
                self.config.lease_duration,
                now,
            )
            .await?
        else {
            return Ok(false);
        };

        let progress = ProgressReporter::default();
        let heartbeat_period = heartbeat_interval(self.config.lease_duration);
        let heartbeat_stop = CancellationToken::new();

        let hb_queue = Arc::clone(&self.queue);
        let hb_worker_id = self.config.worker_id.clone();
        let hb_lease = self.config.lease_duration;
        let hb_progress = progress.clone();
        let hb_token = heartbeat_stop.clone();
        let job_id = job.id;

        let hb_task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = hb_token.cancelled() => break,
                    () = tokio::time::sleep(heartbeat_period) => {
                        let _ = hb_queue
                            .renew_lease(job_id, &hb_worker_id, hb_lease, hb_progress.current(), Utc::now())
                            .await;
                    }
                }
            }
        });

        let outcome = handler.handle(&job, progress).await;
        heartbeat_stop.cancel();
        let _ = hb_task.await;

        let finish_time = Utc::now();
        match outcome {
            Ok(()) => {
                self.queue
                    .complete(job.id, &self.config.worker_id, finish_time)
                    .await?;
            }
            Err(err) => {
                let status = self
                    .queue
                    .fail_or_retry(
                        job.id,
                        &self.config.worker_id,
                        &err.code,
                        err.retryable,
                        finish_time,
                    )
                    .await?;
                tracing::warn!(
                    job_id = %job.id,
                    error_code = %err.code,
                    retryable = err.retryable,
                    next_status = ?status,
                    "worker job failed"
                );
            }
        }

        Ok(true)
    }

    pub async fn run_until_cancelled(
        &self,
        handler: Arc<dyn JobHandler>,
        shutdown: CancellationToken,
    ) {
        loop {
            if shutdown.is_cancelled() {
                break;
            }
            match self.run_once(handler.as_ref()).await {
                Ok(true) => continue,
                Ok(false) => {
                    tokio::select! {
                        () = shutdown.cancelled() => break,
                        () = self.queue.wait_for_notification(self.config.poll_interval) => {}
                    }
                }
                Err(err) => {
                    tracing::error!(error = %err, "worker poll failed");
                    tokio::select! {
                        () = shutdown.cancelled() => break,
                        () = tokio::time::sleep(self.config.poll_interval) => {}
                    }
                }
            }
        }
    }
}

fn heartbeat_interval(lease: Duration) -> StdDuration {
    let third_ms = (lease.num_milliseconds() / 3).max(20);
    StdDuration::from_millis(u64::try_from(third_ms).unwrap_or(5_000))
}
