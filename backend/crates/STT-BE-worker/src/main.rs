// Author: ahura
use std::path::PathBuf;
use std::sync::Arc;

use sqlx::postgres::PgPoolOptions;
use stt_be_infra::queue::{InMemoryJobQueue, JobQueue, PgJobQueue, QueueName};
use stt_be_infra::repos::identity::{
    IdentityTenantRepository, InMemoryIdentityTenantRepository, PgIdentityTenantRepository,
};
use stt_be_infra::repos::media::{
    InMemoryMediaAssetRepository, MediaAssetRepository, PgMediaAssetRepository,
};
use stt_be_infra::storage::{ObjectStorage, S3StorageConfig};
use stt_be_worker::pipelines::{
    MaintenanceJobHandler, MediaInspectJobHandler, MediaTranscodeJobHandler,
};
use stt_be_worker::{WorkerConfig, WorkerRunner};
use tokio::signal;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let staging_root = PathBuf::from(
        std::env::var("STT_BE_STAGING_DIR").unwrap_or_else(|_| "./.stt-be-staging".to_owned()),
    );

    let (identity_repo, media_repo, queue): (
        Arc<dyn IdentityTenantRepository>,
        Arc<dyn MediaAssetRepository>,
        Arc<dyn JobQueue>,
    ) = match std::env::var("DATABASE_URL") {
        Ok(database_url) if !database_url.trim().is_empty() => {
            let pool = PgPoolOptions::new()
                .max_connections(10)
                .connect(&database_url)
                .await?;
            (
                Arc::new(PgIdentityTenantRepository::new(pool.clone())),
                Arc::new(PgMediaAssetRepository::new(pool.clone())),
                Arc::new(PgJobQueue::new(pool)),
            )
        }
        _ => {
            tracing::warn!("DATABASE_URL not set; running stt-be-worker with in-memory adapters");
            (
                Arc::new(InMemoryIdentityTenantRepository::new()),
                Arc::new(InMemoryMediaAssetRepository::new()),
                Arc::new(InMemoryJobQueue::new()),
            )
        }
    };

    let storage = match (
        std::env::var("S3_BUCKET"),
        std::env::var("S3_ENDPOINT"),
        std::env::var("S3_ACCESS_KEY_ID"),
        std::env::var("S3_SECRET_ACCESS_KEY"),
    ) {
        (Ok(bucket), Ok(endpoint), Ok(access_key_id), Ok(secret_access_key))
            if !bucket.is_empty() =>
        {
            ObjectStorage::s3(&S3StorageConfig {
                bucket,
                endpoint,
                region: std::env::var("S3_REGION").unwrap_or_else(|_| "us-east-1".to_owned()),
                access_key_id,
                secret_access_key,
            })?
        }
        _ => ObjectStorage::local_fs(&staging_root.join("storage"))?,
    };

    let shutdown = CancellationToken::new();
    let shutdown_sig = shutdown.clone();
    tokio::spawn(async move {
        let _ = signal::ctrl_c().await;
        tracing::info!("worker shutdown signal received; draining active jobs");
        shutdown_sig.cancel();
    });

    let inspect_runner = WorkerRunner::new(
        Arc::clone(&queue),
        WorkerConfig {
            worker_id: format!("inspect-{}", stt_be_domain::ids::new_id()),
            queue: QueueName::MediaInspect,
            ..WorkerConfig::default()
        },
    );
    let transcode_runner = WorkerRunner::new(
        Arc::clone(&queue),
        WorkerConfig {
            worker_id: format!("transcode-{}", stt_be_domain::ids::new_id()),
            queue: QueueName::MediaTranscode,
            ..WorkerConfig::default()
        },
    );
    let maintenance_runner = WorkerRunner::new(
        Arc::clone(&queue),
        WorkerConfig {
            worker_id: format!("maint-{}", stt_be_domain::ids::new_id()),
            queue: QueueName::Maintenance,
            ..WorkerConfig::default()
        },
    );

    let inspect_handler = Arc::new(MediaInspectJobHandler {
        identity_repo: Arc::clone(&identity_repo),
        media_repo: Arc::clone(&media_repo),
        queue: Arc::clone(&queue),
        storage: storage.clone(),
        staging_root: staging_root.clone(),
        max_bytes: 2 * 1024 * 1024 * 1024,
        max_duration_secs: 4.0 * 3600.0,
    });
    let transcode_handler = Arc::new(MediaTranscodeJobHandler {
        identity_repo: Arc::clone(&identity_repo),
        media_repo: Arc::clone(&media_repo),
        storage: storage.clone(),
        staging_root,
    });
    let maintenance_handler = Arc::new(MaintenanceJobHandler {
        identity_repo,
        media_repo,
        storage,
    });

    tokio::join!(
        inspect_runner.run_until_cancelled(inspect_handler, shutdown.clone()),
        transcode_runner.run_until_cancelled(transcode_handler, shutdown.clone()),
        maintenance_runner.run_until_cancelled(maintenance_handler, shutdown),
    );

    Ok(())
}
