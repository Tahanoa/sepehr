// Author: ahura
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::DomainError;
use crate::ids::new_id;

pub const DEFAULT_STORAGE_QUOTA_BYTES: i64 = 50 * 1024 * 1024 * 1024;
pub const DEFAULT_MAX_VIDEO_HEIGHT: u32 = 1080;
pub const DEFAULT_AUDIT_RETENTION_DAYS: u32 = 365;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Role {
    OrgAdmin,
    Instructor,
    Learner,
    Guardian,
    PlatformOperator,
}

impl Role {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OrgAdmin => "org_admin",
            Self::Instructor => "instructor",
            Self::Learner => "learner",
            Self::Guardian => "guardian",
            Self::PlatformOperator => "platform_operator",
        }
    }

    pub fn parse(value: &str) -> Result<Self, DomainError> {
        match value {
            "org_admin" => Ok(Self::OrgAdmin),
            "instructor" => Ok(Self::Instructor),
            "learner" => Ok(Self::Learner),
            "guardian" => Ok(Self::Guardian),
            "platform_operator" => Ok(Self::PlatformOperator),
            _ => Err(DomainError::InvalidInput("unknown role".into())),
        }
    }

    #[must_use]
    pub const fn privilege_rank(self) -> u8 {
        match self {
            Self::PlatformOperator => 5,
            Self::OrgAdmin => 4,
            Self::Instructor => 3,
            Self::Guardian => 2,
            Self::Learner => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UserStatus {
    Active,
    Suspended,
    Deleted,
}

impl UserStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Suspended => "suspended",
            Self::Deleted => "deleted",
        }
    }

    pub fn parse(value: &str) -> Result<Self, DomainError> {
        match value {
            "active" => Ok(Self::Active),
            "suspended" => Ok(Self::Suspended),
            "deleted" => Ok(Self::Deleted),
            _ => Err(DomainError::InvalidInput("unknown user status".into())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MembershipStatus {
    Active,
    Suspended,
    Revoked,
}

impl MembershipStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Suspended => "suspended",
            Self::Revoked => "revoked",
        }
    }

    pub fn parse(value: &str) -> Result<Self, DomainError> {
        match value {
            "active" => Ok(Self::Active),
            "suspended" => Ok(Self::Suspended),
            "revoked" => Ok(Self::Revoked),
            _ => Err(DomainError::InvalidInput(
                "unknown membership status".into(),
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GuardianLinkStatus {
    Pending,
    Active,
    Revoked,
}

impl GuardianLinkStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::Revoked => "revoked",
        }
    }

    pub fn parse(value: &str) -> Result<Self, DomainError> {
        match value {
            "pending" => Ok(Self::Pending),
            "active" => Ok(Self::Active),
            "revoked" => Ok(Self::Revoked),
            _ => Err(DomainError::InvalidInput(
                "unknown guardian link status".into(),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: Uuid,
    pub display_name: String,
    pub status: UserStatus,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Organization {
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

impl Organization {
    pub fn new_with_defaults(
        name: String,
        storage_quota_bytes: Option<i64>,
        max_video_height: Option<u32>,
        audit_retention_days: Option<u32>,
    ) -> Result<Self, DomainError> {
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.len() > 160 {
            return Err(DomainError::InvalidInput(
                "organization name must be between 1 and 160 characters".into(),
            ));
        }

        let quota = storage_quota_bytes.unwrap_or(DEFAULT_STORAGE_QUOTA_BYTES);
        if quota <= 0 {
            return Err(DomainError::InvalidInput(
                "storage quota must be positive".into(),
            ));
        }

        let max_height = max_video_height.unwrap_or(DEFAULT_MAX_VIDEO_HEIGHT);
        if !(480..=2160).contains(&max_height) {
            return Err(DomainError::InvalidInput(
                "max_video_height must be between 480 and 2160".into(),
            ));
        }

        let retention = audit_retention_days.unwrap_or(DEFAULT_AUDIT_RETENTION_DAYS);
        if retention < 30 {
            return Err(DomainError::InvalidInput(
                "audit_retention_days must be at least 30 days".into(),
            ));
        }

        Ok(Self {
            id: new_id(),
            name: trimmed.to_owned(),
            status: "active".to_owned(),
            storage_quota_bytes: quota,
            used_quota_bytes: 0,
            max_video_height: max_height,
            audit_retention_days: retention,
            p2p_enabled: false,
            created_at: Utc::now(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Membership {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub user_id: Uuid,
    pub role: Role,
    pub status: MembershipStatus,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardianLink {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub guardian_user_id: Uuid,
    pub learner_user_id: Uuid,
    pub status: GuardianLinkStatus,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRecord {
    pub token_hash: Vec<u8>,
    pub user_id: Uuid,
    pub csrf_secret: [u8; 32],
    pub user_agent: Option<String>,
    pub ip_prefix: Option<String>,
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditLogEntry {
    pub id: Uuid,
    pub organization_id: Option<Uuid>,
    pub actor_user_id: Option<Uuid>,
    pub action: String,
    pub target_type: String,
    pub target_id: Option<Uuid>,
    pub metadata_json: String,
    pub created_at: DateTime<Utc>,
}
