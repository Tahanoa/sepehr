// Author: ahura
use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use blake3::Hasher;
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

use crate::error::InfraError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveRoomGrant {
    pub provider: String,
    pub room_name: String,
    pub endpoint_url: String,
    pub participant_token: String,
    pub expires_at: DateTime<Utc>,
}

/// Abstract port for Phase 6 live SFU room token minting without leaking vendor SDK types.
#[async_trait]
pub trait LiveRoomProvider: Send + Sync {
    async fn mint_participant_grant(
        &self,
        org_id: Uuid,
        session_id: Uuid,
        user_id: Uuid,
        role: &str,
    ) -> Result<LiveRoomGrant, InfraError>;
}

/// Default MVP adapter keeping live classrooms disabled until Phase 6 cutover.
#[derive(Debug, Default, Clone)]
pub struct DisabledMvpLiveProvider;

#[async_trait]
impl LiveRoomProvider for DisabledMvpLiveProvider {
    async fn mint_participant_grant(
        &self,
        _org_id: Uuid,
        _session_id: Uuid,
        _user_id: Uuid,
        _role: &str,
    ) -> Result<LiveRoomGrant, InfraError> {
        Err(InfraError::FeatureDisabled(
            "interactive live sessions are disabled in the MVP profile".into(),
        ))
    }
}

/// Deterministic LiveKit-shaped adapter used to verify the Phase 6 extension seam in tests.
#[derive(Debug, Clone)]
pub struct MockLiveKitProvider {
    pub endpoint_url: String,
    signing_secret: [u8; 32],
}

impl MockLiveKitProvider {
    #[must_use]
    pub fn new(endpoint_url: impl Into<String>, secret: &[u8]) -> Self {
        let derived = blake3::derive_key("stt-be-livekit-mock-v1", secret);
        Self {
            endpoint_url: endpoint_url.into(),
            signing_secret: derived,
        }
    }
}

#[async_trait]
impl LiveRoomProvider for MockLiveKitProvider {
    async fn mint_participant_grant(
        &self,
        org_id: Uuid,
        session_id: Uuid,
        user_id: Uuid,
        role: &str,
    ) -> Result<LiveRoomGrant, InfraError> {
        let expires_at = Utc::now() + Duration::minutes(15);
        let exp = expires_at.timestamp();
        let room_name = format!("org-{org_id}-live-{session_id}");
        let mut hasher = Hasher::new_keyed(&self.signing_secret);
        hasher.update(room_name.as_bytes());
        hasher.update(b":");
        hasher.update(user_id.as_bytes());
        hasher.update(b":");
        hasher.update(role.as_bytes());
        hasher.update(b":");
        hasher.update(&exp.to_be_bytes());
        let mac = URL_SAFE_NO_PAD.encode(hasher.finalize().as_bytes());

        Ok(LiveRoomGrant {
            provider: "livekit".into(),
            room_name,
            endpoint_url: self.endpoint_url.clone(),
            participant_token: format!("lk_{exp}_{mac}"),
            expires_at,
        })
    }
}
