// Author: ahura
use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use sqlx::{FromRow, PgPool};
use tokio::sync::{Notify, RwLock};
use uuid::Uuid;

use stt_be_domain::ids::new_id;

use crate::error::InfraError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QueueName {
    Interactive,
    MediaInspect,
    MediaTranscode,
    Maintenance,
    Delivery,
}

impl QueueName {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Interactive => "interactive",
            Self::MediaInspect => "media-inspect",
            Self::MediaTranscode => "media-transcode",
            Self::Maintenance => "maintenance",
            Self::Delivery => "delivery",
        }
    }

    pub fn parse(value: &str) -> Result<Self, InfraError> {
        match value {
            "interactive" => Ok(Self::Interactive),
            "media-inspect" => Ok(Self::MediaInspect),
            "media-transcode" => Ok(Self::MediaTranscode),
            "maintenance" => Ok(Self::Maintenance),
            "delivery" => Ok(Self::Delivery),
            _ => Err(InfraError::Serde(serde::de::Error::custom("unknown queue"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStatus {
    Queued,
    Leased,
    Succeeded,
    DeadLetter,
}

impl JobStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Leased => "leased",
            Self::Succeeded => "succeeded",
            Self::DeadLetter => "dead_letter",
        }
    }

    pub fn parse(value: &str) -> Result<Self, InfraError> {
        match value {
            "queued" => Ok(Self::Queued),
            "leased" => Ok(Self::Leased),
            "succeeded" => Ok(Self::Succeeded),
            "dead_letter" => Ok(Self::DeadLetter),
            _ => Err(InfraError::Serde(serde::de::Error::custom(
                "unknown job status",
            ))),
        }
    }
}

#[derive(Debug, Clone)]
pub struct NewJob {
    pub queue: QueueName,
    pub idempotency_key: String,
    pub payload: Value,
    pub max_attempts: u32,
}

#[derive(Debug, Clone)]
pub struct JobRecord {
    pub id: Uuid,
    pub queue: QueueName,
    pub idempotency_key: String,
    pub payload: Value,
    pub status: JobStatus,
    pub attempt: u32,
    pub max_attempts: u32,
    pub available_at: DateTime<Utc>,
    pub lease_owner: Option<String>,
    pub lease_expires_at: Option<DateTime<Utc>>,
    pub last_error_code: Option<String>,
    pub progress_pct: u8,
    pub updated_at: DateTime<Utc>,
}

#[must_use]
pub fn compute_retry_backoff(attempt: u32, job_id: Uuid) -> Duration {
    let shift = attempt.saturating_sub(1).min(6);
    let base_secs = 2_i64.saturating_pow(shift);
    let jitter_ms = i64::from(job_id.as_bytes()[15]) * 3;
    Duration::seconds(base_secs) + Duration::milliseconds(jitter_ms)
}

#[async_trait]
pub trait JobQueue: Send + Sync {
    async fn enqueue(&self, job: NewJob) -> Result<JobRecord, InfraError>;

    async fn lease_next(
        &self,
        queue: QueueName,
        worker_id: &str,
        lease_duration: Duration,
        now: DateTime<Utc>,
    ) -> Result<Option<JobRecord>, InfraError>;

    async fn renew_lease(
        &self,
        job_id: Uuid,
        worker_id: &str,
        lease_duration: Duration,
        progress_pct: u8,
        now: DateTime<Utc>,
    ) -> Result<bool, InfraError>;

    async fn complete(
        &self,
        job_id: Uuid,
        worker_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), InfraError>;

    async fn fail_or_retry(
        &self,
        job_id: Uuid,
        worker_id: &str,
        error_code: &str,
        retryable: bool,
        now: DateTime<Utc>,
    ) -> Result<JobStatus, InfraError>;

    async fn reclaim_expired_leases(&self, now: DateTime<Utc>) -> Result<u64, InfraError>;

    async fn get_job(&self, job_id: Uuid) -> Result<Option<JobRecord>, InfraError>;

    async fn wait_for_notification(&self, timeout: std::time::Duration);
}

// PostgreSQL Durable Queue (FOR UPDATE SKIP LOCKED + pg_notify)

#[derive(Clone)]
pub struct PgJobQueue {
    pool: PgPool,
}

impl PgJobQueue {
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[derive(FromRow)]
struct JobRow {
    id: Uuid,
    queue: String,
    idempotency_key: String,
    payload: Value,
    status: String,
    attempt: i32,
    max_attempts: i32,
    available_at: DateTime<Utc>,
    lease_owner: Option<String>,
    lease_expires_at: Option<DateTime<Utc>>,
    last_error_code: Option<String>,
    progress_pct: i16,
    updated_at: DateTime<Utc>,
}

impl TryFrom<JobRow> for JobRecord {
    type Error = InfraError;

    fn try_from(row: JobRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            queue: QueueName::parse(&row.queue)?,
            idempotency_key: row.idempotency_key,
            payload: row.payload,
            status: JobStatus::parse(&row.status)?,
            attempt: u32::try_from(row.attempt).unwrap_or(0),
            max_attempts: u32::try_from(row.max_attempts).unwrap_or(5),
            available_at: row.available_at,
            lease_owner: row.lease_owner,
            lease_expires_at: row.lease_expires_at,
            last_error_code: row.last_error_code,
            progress_pct: u8::try_from(row.progress_pct).unwrap_or(0),
            updated_at: row.updated_at,
        })
    }
}

#[async_trait]
impl JobQueue for PgJobQueue {
    async fn enqueue(&self, job: NewJob) -> Result<JobRecord, InfraError> {
        let id = new_id();
        let now = Utc::now();
        let max_attempts = i32::try_from(job.max_attempts.max(1)).unwrap_or(5);

        let inserted: Option<JobRow> = sqlx::query_as(
            "INSERT INTO jobs (id, queue, idempotency_key, payload, status, attempt, max_attempts, available_at, updated_at)
             VALUES ($1, $2, $3, $4, 'queued', 0, $5, $6, $6)
             ON CONFLICT (idempotency_key) DO NOTHING
             RETURNING id, queue, idempotency_key, payload, status, attempt, max_attempts, available_at, lease_owner, lease_expires_at, last_error_code, progress_pct, updated_at",
        )
        .bind(id)
        .bind(job.queue.as_str())
        .bind(&job.idempotency_key)
        .bind(&job.payload)
        .bind(max_attempts)
        .bind(now)
        .fetch_optional(&self.pool)
        .await?;

        if let Some(row) = inserted {
            let _ = sqlx::query("SELECT pg_notify('stt_be_jobs', $1)")
                .bind(job.queue.as_str())
                .execute(&self.pool)
                .await;
            return row.try_into();
        }

        let existing: JobRow = sqlx::query_as(
            "SELECT id, queue, idempotency_key, payload, status, attempt, max_attempts, available_at, lease_owner, lease_expires_at, last_error_code, progress_pct, updated_at
             FROM jobs WHERE idempotency_key = $1",
        )
        .bind(&job.idempotency_key)
        .fetch_one(&self.pool)
        .await?;

        existing.try_into()
    }

    async fn lease_next(
        &self,
        queue: QueueName,
        worker_id: &str,
        lease_duration: Duration,
        now: DateTime<Utc>,
    ) -> Result<Option<JobRecord>, InfraError> {
        let expires_at = now + lease_duration;
        let row: Option<JobRow> = sqlx::query_as(
            "WITH next_job AS (
                SELECT id
                FROM jobs
                WHERE queue = $1
                  AND status = 'queued'
                  AND available_at <= $2
                ORDER BY available_at ASC, id ASC
                FOR UPDATE SKIP LOCKED
                LIMIT 1
             )
             UPDATE jobs
             SET status = 'leased',
                 attempt = jobs.attempt + 1,
                 lease_owner = $3,
                 lease_expires_at = $4,
                 updated_at = $2
             FROM next_job
             WHERE jobs.id = next_job.id
             RETURNING jobs.id, jobs.queue, jobs.idempotency_key, jobs.payload, jobs.status,
                       jobs.attempt, jobs.max_attempts, jobs.available_at, jobs.lease_owner,
                       jobs.lease_expires_at, jobs.last_error_code, jobs.progress_pct, jobs.updated_at",
        )
        .bind(queue.as_str())
        .bind(now)
        .bind(worker_id)
        .bind(expires_at)
        .fetch_optional(&self.pool)
        .await?;

        row.map(TryInto::try_into).transpose()
    }

    async fn renew_lease(
        &self,
        job_id: Uuid,
        worker_id: &str,
        lease_duration: Duration,
        progress_pct: u8,
        now: DateTime<Utc>,
    ) -> Result<bool, InfraError> {
        let new_expiry = now + lease_duration;
        let pct = i16::from(progress_pct.min(100));
        let res = sqlx::query(
            "UPDATE jobs
             SET lease_expires_at = $3, progress_pct = $4, updated_at = $5
             WHERE id = $1 AND status = 'leased' AND lease_owner = $2",
        )
        .bind(job_id)
        .bind(worker_id)
        .bind(new_expiry)
        .bind(pct)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() == 1)
    }

    async fn complete(
        &self,
        job_id: Uuid,
        worker_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), InfraError> {
        sqlx::query(
            "UPDATE jobs
             SET status = 'succeeded', lease_owner = NULL, lease_expires_at = NULL,
                 progress_pct = 100, updated_at = $3
             WHERE id = $1 AND status = 'leased' AND lease_owner = $2",
        )
        .bind(job_id)
        .bind(worker_id)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn fail_or_retry(
        &self,
        job_id: Uuid,
        worker_id: &str,
        error_code: &str,
        retryable: bool,
        now: DateTime<Utc>,
    ) -> Result<JobStatus, InfraError> {
        let row: Option<(i32, i32)> = sqlx::query_as(
            "SELECT attempt, max_attempts FROM jobs WHERE id = $1 AND status = 'leased' AND lease_owner = $2",
        )
        .bind(job_id)
        .bind(worker_id)
        .fetch_optional(&self.pool)
        .await?;

        let Some((attempt, max_attempts)) = row else {
            return Ok(JobStatus::DeadLetter);
        };

        let attempt_u32 = u32::try_from(attempt).unwrap_or(1);
        let should_retry = retryable && attempt < max_attempts;
        let next_status = if should_retry {
            JobStatus::Queued
        } else {
            JobStatus::DeadLetter
        };
        let next_available = if should_retry {
            now + compute_retry_backoff(attempt_u32, job_id)
        } else {
            now
        };

        sqlx::query(
            "UPDATE jobs
             SET status = $3,
                 lease_owner = NULL,
                 lease_expires_at = NULL,
                 available_at = $4,
                 last_error_code = $5,
                 updated_at = $6
             WHERE id = $1 AND lease_owner = $2",
        )
        .bind(job_id)
        .bind(worker_id)
        .bind(next_status.as_str())
        .bind(next_available)
        .bind(error_code)
        .bind(now)
        .execute(&self.pool)
        .await?;

        Ok(next_status)
    }

    async fn reclaim_expired_leases(&self, now: DateTime<Utc>) -> Result<u64, InfraError> {
        let res = sqlx::query(
            "UPDATE jobs
             SET status = CASE WHEN attempt >= max_attempts THEN 'dead_letter' ELSE 'queued' END,
                 lease_owner = NULL,
                 lease_expires_at = NULL,
                 available_at = $1,
                 last_error_code = COALESCE(last_error_code, 'LEASE_EXPIRED'),
                 updated_at = $1
             WHERE status = 'leased'
               AND lease_expires_at IS NOT NULL
               AND lease_expires_at <= $1",
        )
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected())
    }

    async fn get_job(&self, job_id: Uuid) -> Result<Option<JobRecord>, InfraError> {
        let row: Option<JobRow> = sqlx::query_as(
            "SELECT id, queue, idempotency_key, payload, status, attempt, max_attempts, available_at, lease_owner, lease_expires_at, last_error_code, progress_pct, updated_at
             FROM jobs WHERE id = $1",
        )
        .bind(job_id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(TryInto::try_into).transpose()
    }

    async fn wait_for_notification(&self, timeout: std::time::Duration) {
        tokio::time::sleep(timeout).await;
    }
}

// In-Memory Durable-Semantics Job Queue (Hermetic Tests & Local Standalone)

#[derive(Default)]
struct MemoryQueueState {
    jobs: HashMap<Uuid, JobRecord>,
    by_idempotency: HashMap<String, Uuid>,
}

#[derive(Clone, Default)]
pub struct InMemoryJobQueue {
    state: Arc<RwLock<MemoryQueueState>>,
    notify: Arc<Notify>,
}

impl InMemoryJobQueue {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl JobQueue for InMemoryJobQueue {
    async fn enqueue(&self, job: NewJob) -> Result<JobRecord, InfraError> {
        let mut guard = self.state.write().await;
        if let Some(existing_id) = guard.by_idempotency.get(&job.idempotency_key).copied()
            && let Some(existing) = guard.jobs.get(&existing_id)
        {
            return Ok(existing.clone());
        }

        let now = Utc::now();
        let record = JobRecord {
            id: new_id(),
            queue: job.queue,
            idempotency_key: job.idempotency_key.clone(),
            payload: job.payload,
            status: JobStatus::Queued,
            attempt: 0,
            max_attempts: job.max_attempts.max(1),
            available_at: now,
            lease_owner: None,
            lease_expires_at: None,
            last_error_code: None,
            progress_pct: 0,
            updated_at: now,
        };
        guard.by_idempotency.insert(job.idempotency_key, record.id);
        guard.jobs.insert(record.id, record.clone());
        drop(guard);
        self.notify.notify_waiters();
        Ok(record)
    }

    async fn lease_next(
        &self,
        queue: QueueName,
        worker_id: &str,
        lease_duration: Duration,
        now: DateTime<Utc>,
    ) -> Result<Option<JobRecord>, InfraError> {
        let mut guard = self.state.write().await;
        let next_id = guard
            .jobs
            .values()
            .filter(|j| j.queue == queue && j.status == JobStatus::Queued && j.available_at <= now)
            .min_by_key(|j| (j.available_at, j.id))
            .map(|j| j.id);

        let Some(id) = next_id else {
            return Ok(None);
        };

        let Some(job) = guard.jobs.get_mut(&id) else {
            return Ok(None);
        };
        job.status = JobStatus::Leased;
        job.attempt += 1;
        job.lease_owner = Some(worker_id.to_owned());
        job.lease_expires_at = Some(now + lease_duration);
        job.updated_at = now;
        Ok(Some(job.clone()))
    }

    async fn renew_lease(
        &self,
        job_id: Uuid,
        worker_id: &str,
        lease_duration: Duration,
        progress_pct: u8,
        now: DateTime<Utc>,
    ) -> Result<bool, InfraError> {
        let mut guard = self.state.write().await;
        let Some(job) = guard.jobs.get_mut(&job_id) else {
            return Ok(false);
        };
        if job.status != JobStatus::Leased || job.lease_owner.as_deref() != Some(worker_id) {
            return Ok(false);
        }
        job.lease_expires_at = Some(now + lease_duration);
        job.progress_pct = progress_pct.min(100);
        job.updated_at = now;
        Ok(true)
    }

    async fn complete(
        &self,
        job_id: Uuid,
        worker_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), InfraError> {
        let mut guard = self.state.write().await;
        if let Some(job) = guard.jobs.get_mut(&job_id)
            && job.status == JobStatus::Leased
            && job.lease_owner.as_deref() == Some(worker_id)
        {
            job.status = JobStatus::Succeeded;
            job.lease_owner = None;
            job.lease_expires_at = None;
            job.progress_pct = 100;
            job.updated_at = now;
        }
        Ok(())
    }

    async fn fail_or_retry(
        &self,
        job_id: Uuid,
        worker_id: &str,
        error_code: &str,
        retryable: bool,
        now: DateTime<Utc>,
    ) -> Result<JobStatus, InfraError> {
        let mut guard = self.state.write().await;
        let Some(job) = guard.jobs.get_mut(&job_id) else {
            return Ok(JobStatus::DeadLetter);
        };
        if job.status != JobStatus::Leased || job.lease_owner.as_deref() != Some(worker_id) {
            return Ok(JobStatus::DeadLetter);
        }

        let should_retry = retryable && job.attempt < job.max_attempts;
        job.status = if should_retry {
            JobStatus::Queued
        } else {
            JobStatus::DeadLetter
        };
        job.lease_owner = None;
        job.lease_expires_at = None;
        job.available_at = if should_retry {
            now + compute_retry_backoff(job.attempt, job.id)
        } else {
            now
        };
        job.last_error_code = Some(error_code.to_owned());
        job.updated_at = now;
        let status = job.status;
        drop(guard);
        if should_retry {
            self.notify.notify_waiters();
        }
        Ok(status)
    }

    async fn reclaim_expired_leases(&self, now: DateTime<Utc>) -> Result<u64, InfraError> {
        let mut guard = self.state.write().await;
        let mut reclaimed = 0u64;
        for job in guard.jobs.values_mut() {
            if job.status == JobStatus::Leased && job.lease_expires_at.is_some_and(|exp| exp <= now)
            {
                job.status = if job.attempt >= job.max_attempts {
                    JobStatus::DeadLetter
                } else {
                    JobStatus::Queued
                };
                job.lease_owner = None;
                job.lease_expires_at = None;
                job.available_at = now;
                if job.last_error_code.is_none() {
                    job.last_error_code = Some("LEASE_EXPIRED".to_owned());
                }
                job.updated_at = now;
                reclaimed += 1;
            }
        }
        drop(guard);
        if reclaimed > 0 {
            self.notify.notify_waiters();
        }
        Ok(reclaimed)
    }

    async fn get_job(&self, job_id: Uuid) -> Result<Option<JobRecord>, InfraError> {
        let guard = self.state.read().await;
        Ok(guard.jobs.get(&job_id).cloned())
    }

    async fn wait_for_notification(&self, timeout: std::time::Duration) {
        let _ = tokio::time::timeout(timeout, self.notify.notified()).await;
    }
}
