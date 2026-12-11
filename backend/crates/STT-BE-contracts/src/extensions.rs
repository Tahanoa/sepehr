// Author: ahura
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct P2pRendezvousRequest {
    pub asset_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct P2pRendezvousResponse {
    pub asset_id: Uuid,
    pub version: i32,
    pub swarm_id: String,
    pub rendezvous_token: String,
    pub tracker_url: String,
    pub ice_servers: Vec<String>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct JoinLiveSessionResponse {
    pub session_id: Uuid,
    pub provider: String,
    pub room_name: String,
    pub endpoint_url: String,
    pub participant_token: String,
    pub expires_at: DateTime<Utc>,
}
