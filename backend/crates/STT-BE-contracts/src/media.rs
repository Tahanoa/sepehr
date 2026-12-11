// Author: ahura
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AssetStatusDto {
    Created,
    Uploading,
    Inspecting,
    Queued,
    Processing,
    Ready,
    Failed,
    Rejected,
    Deleted,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobStatusStateDto {
    Queued,
    Leased,
    Succeeded,
    DeadLetter,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InitiateUploadRequest {
    pub organization_id: Uuid,
    pub class_id: Option<Uuid>,
    pub filename: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub sha256_hex: String,
    pub part_count: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UploadPartUrlDto {
    pub part_number: u32,
    pub upload_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InitiateUploadResponse {
    pub asset_id: Uuid,
    pub upload_id: String,
    pub parts: Vec<UploadPartUrlDto>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CompleteUploadRequest {
    pub upload_id: String,
    pub sha256_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CompleteUploadResponse {
    pub asset_id: Uuid,
    pub status: AssetStatusDto,
    pub inspect_job_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LowBandwidthHintsDto {
    pub audio_fallback_url: Option<String>,
    pub lowest_video_rendition: String,
    pub recommended_start_bandwidth_bps: u32,
    pub supports_byte_range: bool,
    pub frag_timeout_ms: u32,
    pub target_segment_duration_secs: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PlaybackAuthorizationResponse {
    pub asset_id: Uuid,
    pub master_playlist_url: String,
    pub p2p_hashes_url: String,
    pub p2p_enabled: bool,
    pub low_bandwidth_hints: LowBandwidthHintsDto,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AssetDto {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub class_id: Option<Uuid>,
    pub owner_user_id: Uuid,
    pub filename: String,
    pub declared_size_bytes: i64,
    pub status: AssetStatusDto,
    pub pipeline_version: i32,
    pub rejection_code: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Sanitized background job view - never leaks internal stderr or storage paths.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct JobStatusDto {
    pub id: Uuid,
    pub queue: String,
    pub status: JobStatusStateDto,
    pub attempt: u32,
    pub progress_pct: u8,
    pub error_code: Option<String>,
    pub updated_at: DateTime<Utc>,
}
