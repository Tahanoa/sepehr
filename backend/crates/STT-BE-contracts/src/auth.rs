// Author: ahura
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum RoleDto {
    OrgAdmin,
    Instructor,
    Learner,
    Guardian,
    PlatformOperator,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UserStatusDto {
    Active,
    Suspended,
    Deleted,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MembershipStatusDto {
    Active,
    Suspended,
    Revoked,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GuardianLinkStatusDto {
    Pending,
    Active,
    Revoked,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LoginRequest {
    pub username_or_email: String,
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UserDto {
    pub id: Uuid,
    pub display_name: String,
    pub status: UserStatusDto,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MembershipDto {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub user_id: Uuid,
    pub role: RoleDto,
    pub status: MembershipStatusDto,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LoginResponse {
    pub user: UserDto,
    pub memberships: Vec<MembershipDto>,
    pub csrf_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MeResponse {
    pub user: UserDto,
    pub memberships: Vec<MembershipDto>,
    pub csrf_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateOrgRequest {
    pub name: String,
    pub storage_quota_bytes: Option<i64>,
    pub max_video_height: Option<u32>,
    pub audit_retention_days: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UpdateOrgSettingsRequest {
    pub p2p_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct OrgDto {
    pub id: Uuid,
    pub name: String,
    pub status: String,
    pub storage_quota_bytes: i64,
    pub used_quota_bytes: i64,
    pub max_video_height: u32,
    pub audit_retention_days: u32,
    pub p2p_enabled: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateMembershipRequest {
    pub user_id: Uuid,
    pub role: RoleDto,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UpdateMembershipRoleRequest {
    pub role: RoleDto,
    pub status: MembershipStatusDto,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateGuardianLinkRequest {
    pub guardian_user_id: Uuid,
    pub learner_user_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UpdateGuardianLinkStatusRequest {
    pub status: GuardianLinkStatusDto,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GuardianLinkDto {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub guardian_user_id: Uuid,
    pub learner_user_id: Uuid,
    pub status: GuardianLinkStatusDto,
    pub updated_at: DateTime<Utc>,
}

/// Redacted learner progress summary exposed to verified guardians under minor-protection rules.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LearnerGuardianSummaryDto {
    pub organization_id: Uuid,
    pub learner_id: Uuid,
    pub display_name: String,
    pub active_course_count: u32,
    pub active_class_titles: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TokenExchangeRequest {
    pub dpop_public_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RefreshTokenRequest {
    pub refresh_token: String,
    pub dpop_public_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TokenPairResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in_secs: i64,
    pub token_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PowChallengeResponse {
    pub challenge: String,
    pub difficulty_bits: u8,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LockdownRequest {
    pub active: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LockdownStatusResponse {
    pub active: bool,
    pub reason: String,
    pub updated_at: DateTime<Utc>,
}
