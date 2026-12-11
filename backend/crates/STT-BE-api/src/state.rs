// Author: ahura
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use sqlx::PgPool;
use stt_be_infra::crypto::{CdnCookieSigner, PasswordHasherService};
use stt_be_infra::live_adapter::LiveRoomProvider;
use stt_be_infra::queue::JobQueue;
use stt_be_infra::repos::education_chat::EducationChatRepository;
use stt_be_infra::repos::identity::IdentityTenantRepository;
use stt_be_infra::repos::media::MediaAssetRepository;
use stt_be_infra::storage::ObjectStorage;

use crate::config::SecurityConfig;
use crate::middleware::fortress::FortressRuntime;
use crate::middleware::rate_limit::LoginRateLimiter;
use crate::telemetry::TelemetryMetrics;
use crate::ws::WsHub;

#[async_trait]
pub trait ReadinessCheck: Send + Sync {
    async fn is_ready(&self) -> bool;
}

pub struct AlwaysReadyCheck;

#[async_trait]
impl ReadinessCheck for AlwaysReadyCheck {
    async fn is_ready(&self) -> bool {
        true
    }
}

pub struct PgReadinessCheck {
    pool: PgPool,
}

impl PgReadinessCheck {
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl ReadinessCheck for PgReadinessCheck {
    async fn is_ready(&self) -> bool {
        sqlx::query("SELECT 1").execute(&self.pool).await.is_ok()
    }
}

#[derive(Clone)]
pub struct AppState {
    pub repo: Arc<dyn IdentityTenantRepository>,
    pub edu_chat_repo: Arc<dyn EducationChatRepository>,
    pub media_repo: Arc<dyn MediaAssetRepository>,
    pub queue: Arc<dyn JobQueue>,
    pub storage: ObjectStorage,
    pub ws_hub: Arc<WsHub>,
    pub hasher: PasswordHasherService,
    pub cdn_signer: CdnCookieSigner,
    pub login_limiter: Arc<LoginRateLimiter>,
    pub security: SecurityConfig,
    pub readiness: Arc<dyn ReadinessCheck>,
    pub staging_root: PathBuf,
    pub metrics: Arc<TelemetryMetrics>,
    pub live_provider: Arc<dyn LiveRoomProvider>,
    pub fortress: Arc<FortressRuntime>,
}
