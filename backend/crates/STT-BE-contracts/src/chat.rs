// Author: ahura
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChannelVisibilityDto {
    Private,
    ClassScoped,
    OrgPublic,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateChannelRequest {
    pub class_id: Option<Uuid>,
    pub name: String,
    pub visibility: ChannelVisibilityDto,
    #[serde(default)]
    pub member_user_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ChannelDto {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub class_id: Option<Uuid>,
    pub name: String,
    pub visibility: ChannelVisibilityDto,
    pub last_seq: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendMessageRequest {
    pub body: String,
    pub attachment_asset_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct EditMessageRequest {
    pub body: String,
    pub expected_version: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MessageDto {
    pub id: Uuid,
    pub channel_id: Uuid,
    pub seq: i64,
    pub sender_id: Uuid,
    pub body: String,
    pub attachment_asset_id: Option<Uuid>,
    pub version: i32,
    pub deleted: bool,
    pub created_at: DateTime<Utc>,
    pub edited_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Deserialize, IntoParams)]
pub struct MessageHistoryQuery {
    pub before_seq: Option<i64>,
    pub after_seq: Option<i64>,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UpdateReadReceiptRequest {
    pub last_read_seq: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReadReceiptDto {
    pub channel_id: Uuid,
    pub user_id: Uuid,
    pub last_read_seq: i64,
    pub updated_at: DateTime<Utc>,
}

/// Versioned WebSocket event envelope matching Blueprint Section 11.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WsEventEnvelope {
    pub version: u16,
    pub event_id: Uuid,
    #[serde(rename = "type")]
    pub event_type: String,
    pub channel_id: Uuid,
    pub seq: i64,
    pub occurred_at: DateTime<Utc>,
    #[schema(value_type = Object)]
    pub payload: serde_json::Value,
}
