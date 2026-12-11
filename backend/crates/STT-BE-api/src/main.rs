// Author: ahura
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use sqlx::postgres::PgPoolOptions;
use stt_be_api::app::build_router;
use stt_be_api::config::SecurityConfig;
use stt_be_api::middleware::fortress::FortressRuntime;
use stt_be_api::middleware::rate_limit::LoginRateLimiter;
use stt_be_api::state::{AlwaysReadyCheck, AppState, PgReadinessCheck, ReadinessCheck};
use stt_be_api::telemetry::TelemetryMetrics;
use stt_be_api::ws::{OutboxDispatcher, WsHub};
use stt_be_infra::crypto::{CdnCookieSigner, PasswordHasherService};
use stt_be_infra::live_adapter::DisabledMvpLiveProvider;
use stt_be_infra::queue::{InMemoryJobQueue, JobQueue, PgJobQueue};
use stt_be_infra::repos::education_chat::{
    EducationChatRepository, InMemoryEducationChatRepository, PgEducationChatRepository,
};
use stt_be_infra::repos::identity::{
    IdentityTenantRepository, InMemoryIdentityTenantRepository, PgIdentityTenantRepository,
};
use stt_be_infra::repos::media::{
    InMemoryMediaAssetRepository, MediaAssetRepository, PgMediaAssetRepository,
};
use stt_be_infra::storage::{ObjectStorage, S3StorageConfig};
use tokio::net::TcpListener;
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

    let bind_addr = std::env::var("STT_BE_BIND").unwrap_or_else(|_| "127.0.0.1:3000".to_owned());
    let session_secret = std::env::var("SESSION_SECRET")
        .unwrap_or_else(|_| "dev-only-change-in-production-32bytes".to_owned());
    let cookie_secure = std::env::var("STT_BE_COOKIE_SECURE")
        .map(|v| v != "false")
        .unwrap_or(true);
    let allowed_origins = std::env::var("STT_BE_ALLOWED_ORIGINS")
        .map(|s| {
            s.split(',')
                .map(|part| part.trim().to_owned())
                .filter(|part| !part.is_empty())
                .collect()
        })
        .unwrap_or_else(|_| vec!["http://localhost:3000".to_owned()]);
    let staging_root = PathBuf::from(
        std::env::var("STT_BE_STAGING_DIR").unwrap_or_else(|_| "./.stt-be-staging".to_owned()),
    );

    let (repo, edu_chat_repo, media_repo, queue, readiness): (
        Arc<dyn IdentityTenantRepository>,
        Arc<dyn EducationChatRepository>,
        Arc<dyn MediaAssetRepository>,
        Arc<dyn JobQueue>,
        Arc<dyn ReadinessCheck>,
    ) = match std::env::var("DATABASE_URL") {
        Ok(database_url) if !database_url.trim().is_empty() => {
            let pool = PgPoolOptions::new()
                .max_connections(20)
                .connect(&database_url)
                .await?;
            sqlx::migrate!("../../migrations").run(&pool).await?;
            (
                Arc::new(PgIdentityTenantRepository::new(pool.clone())),
                Arc::new(PgEducationChatRepository::new(pool.clone())),
                Arc::new(PgMediaAssetRepository::new(pool.clone())),
                Arc::new(PgJobQueue::new(pool.clone())),
                Arc::new(PgReadinessCheck::new(pool)),
            )
        }
        _ => {
            tracing::warn!(
                "DATABASE_URL not set; running stt-be-api with in-memory repositories for local development"
            );
            (
                Arc::new(InMemoryIdentityTenantRepository::new()),
                Arc::new(InMemoryEducationChatRepository::new()),
                Arc::new(InMemoryMediaAssetRepository::new()),
                Arc::new(InMemoryJobQueue::new()),
                Arc::new(AlwaysReadyCheck),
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

    let ws_hub = Arc::new(WsHub::new());
    let shutdown = CancellationToken::new();
    let dispatcher_stop = shutdown.clone();
    let dispatcher_repo = Arc::clone(&edu_chat_repo);
    let dispatcher_hub = Arc::clone(&ws_hub);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = dispatcher_stop.cancelled() => break,
                () = tokio::time::sleep(Duration::from_millis(50)) => {
                    if let Err(err) = OutboxDispatcher::dispatch_batch(dispatcher_repo.as_ref(), &dispatcher_hub, 100).await {
                        tracing::error!(error = %err, "outbox dispatcher batch failed");
                    }
                }
            }
        }
    });

    let state = AppState {
        repo,
        edu_chat_repo,
        media_repo,
        queue,
        storage,
        ws_hub,
        hasher: PasswordHasherService::new(4)?,
        cdn_signer: CdnCookieSigner::new(session_secret.as_bytes()),
        login_limiter: Arc::new(LoginRateLimiter::new(10, 60)),
        security: SecurityConfig {
            cookie_secure,
            allowed_origins,
            ..SecurityConfig::default()
        },
        readiness,
        staging_root,
        metrics: Arc::new(TelemetryMetrics::new()),
        live_provider: Arc::new(DisabledMvpLiveProvider),
        fortress: Arc::new(FortressRuntime::new(session_secret.as_bytes())),
    };

    let listener = TcpListener::bind(&bind_addr).await?;
    tracing::info!(bind_addr = %bind_addr, "stt-be-api listening");

    let stop_for_serve = shutdown.clone();
    axum::serve(listener, build_router(state))
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            stop_for_serve.cancel();
        })
        .await?;

    Ok(())
}

async fn shutdown_signal() {
    let _ = signal::ctrl_c().await;
    tracing::info!("shutdown signal received; draining connections");
}
