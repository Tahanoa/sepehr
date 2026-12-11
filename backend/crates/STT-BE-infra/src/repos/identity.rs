// Author: ahura
use std::collections::HashMap;
use std::sync::Arc;

use argon2::password_hash::rand_core::{OsRng, RngCore};
use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{FromRow, PgPool};
use subtle::ConstantTimeEq;
use tokio::sync::RwLock;
use uuid::Uuid;
use zeroize::Zeroizing;

use stt_be_domain::entities::{
    AuditLogEntry, GuardianLink, GuardianLinkStatus, Membership, MembershipStatus, Organization,
    Role, SessionRecord, User, UserStatus,
};
use stt_be_domain::error::DomainError;
use stt_be_domain::ids::new_id;
use stt_be_domain::media_fsm::{release_quota, reserve_quota};

use crate::error::InfraError;

#[derive(Debug, Clone)]
pub struct LoginIdentityRecord {
    pub user: User,
    pub password_phc: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LearnerGuardianSummary {
    pub organization_id: Uuid,
    pub learner_id: Uuid,
    pub display_name: String,
    pub active_course_count: u32,
    pub active_class_titles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotencyLookup {
    Fresh,
    Replay {
        status_code: u16,
        response_json: Value,
    },
    BodyMismatchConflict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshRotationOutcome {
    Rotated {
        user_id: Uuid,
        family_id: Uuid,
        dpop_jkt: Option<String>,
        refresh_token: String,
    },
    ReuseDetected {
        user_id: Uuid,
        family_id: Uuid,
    },
    InvalidOrExpired,
}

#[derive(Debug, Clone)]
pub struct CatalogSeoEntry {
    pub id: Uuid,
    pub organization_id: Option<Uuid>,
    pub name_or_title: String,
    pub slug: String,
    pub summary: String,
    pub is_public_catalog: bool,
    pub updated_at: DateTime<Utc>,
}

fn generate_refresh_secret() -> (String, [u8; 32]) {
    let mut raw = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *raw);
    let encoded = URL_SAFE_NO_PAD.encode(*raw);
    let hash = *blake3::hash(encoded.as_bytes()).as_bytes();
    (encoded, hash)
}

#[must_use]
pub fn compute_audit_chain_hash(prev_hash: &[u8; 32], seq: i64, entry: &AuditLogEntry) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"STT-BE-audit-chain-v1:");
    hasher.update(prev_hash);
    hasher.update(&seq.to_be_bytes());
    hasher.update(entry.id.as_bytes());
    if let Some(oid) = entry.organization_id {
        hasher.update(&[1]);
        hasher.update(oid.as_bytes());
    } else {
        hasher.update(&[0]);
    }
    if let Some(aid) = entry.actor_user_id {
        hasher.update(&[1]);
        hasher.update(aid.as_bytes());
    } else {
        hasher.update(&[0]);
    }
    hasher.update(entry.action.as_bytes());
    hasher.update(b"|");
    hasher.update(entry.target_type.as_bytes());
    hasher.update(b"|");
    if let Some(tid) = entry.target_id {
        hasher.update(&[1]);
        hasher.update(tid.as_bytes());
    } else {
        hasher.update(&[0]);
    }
    hasher.update(entry.metadata_json.as_bytes());
    hasher.update(&entry.created_at.timestamp_micros().to_be_bytes());
    *hasher.finalize().as_bytes()
}

#[async_trait]
pub trait IdentityTenantRepository: Send + Sync {
    async fn create_user(
        &self,
        display_name: &str,
        provider: &str,
        subject: &str,
        password_phc: Option<&str>,
    ) -> Result<User, InfraError>;

    async fn find_login_identity(
        &self,
        provider: &str,
        subject: &str,
    ) -> Result<Option<LoginIdentityRecord>, InfraError>;

    async fn get_user(&self, user_id: Uuid) -> Result<Option<User>, InfraError>;

    async fn create_session(&self, session: SessionRecord) -> Result<(), InfraError>;

    async fn get_active_session(
        &self,
        token_hash: &[u8],
        now: DateTime<Utc>,
    ) -> Result<Option<SessionRecord>, InfraError>;

    async fn revoke_session(&self, token_hash: &[u8], now: DateTime<Utc>)
    -> Result<(), InfraError>;

    async fn revoke_all_user_sessions(
        &self,
        user_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<u64, InfraError>;

    async fn create_organization(&self, org: Organization) -> Result<Organization, InfraError>;

    async fn get_organization(&self, org_id: Uuid) -> Result<Option<Organization>, InfraError>;

    async fn set_org_p2p_enabled(
        &self,
        org_id: Uuid,
        enabled: bool,
    ) -> Result<Organization, InfraError>;

    async fn reserve_org_quota(&self, org_id: Uuid, bytes: i64) -> Result<i64, InfraError>;

    async fn release_org_quota(&self, org_id: Uuid, bytes: i64) -> Result<i64, InfraError>;

    async fn list_user_memberships(&self, user_id: Uuid) -> Result<Vec<Membership>, InfraError>;

    async fn get_membership(
        &self,
        org_id: Uuid,
        membership_id: Uuid,
    ) -> Result<Option<Membership>, InfraError>;

    async fn find_user_membership_in_org(
        &self,
        org_id: Uuid,
        user_id: Uuid,
        role: Option<Role>,
    ) -> Result<Option<Membership>, InfraError>;

    async fn create_membership(&self, membership: Membership) -> Result<Membership, InfraError>;

    async fn update_membership_role_and_status(
        &self,
        org_id: Uuid,
        membership_id: Uuid,
        new_role: Role,
        new_status: MembershipStatus,
        revoke_sessions: bool,
        now: DateTime<Utc>,
    ) -> Result<Membership, InfraError>;

    async fn create_guardian_link(
        &self,
        link: GuardianLink,
        guardian_membership_id: Uuid,
        learner_membership_id: Uuid,
    ) -> Result<GuardianLink, InfraError>;

    async fn get_guardian_link(
        &self,
        org_id: Uuid,
        link_id: Uuid,
    ) -> Result<Option<GuardianLink>, InfraError>;

    async fn find_guardian_link_for_pair(
        &self,
        org_id: Uuid,
        guardian_user_id: Uuid,
        learner_user_id: Uuid,
    ) -> Result<Option<GuardianLink>, InfraError>;

    async fn update_guardian_link_status(
        &self,
        org_id: Uuid,
        link_id: Uuid,
        status: GuardianLinkStatus,
        now: DateTime<Utc>,
    ) -> Result<GuardianLink, InfraError>;

    async fn get_learner_guardian_summary(
        &self,
        org_id: Uuid,
        learner_user_id: Uuid,
    ) -> Result<Option<LearnerGuardianSummary>, InfraError>;

    async fn check_idempotency(
        &self,
        actor_id: Uuid,
        route: &str,
        key: &str,
        body_hash: &[u8],
        now: DateTime<Utc>,
    ) -> Result<IdempotencyLookup, InfraError>;

    async fn save_idempotency(
        &self,
        actor_id: Uuid,
        route: &str,
        key: &str,
        body_hash: &[u8],
        status_code: u16,
        response_json: Value,
        expires_at: DateTime<Utc>,
    ) -> Result<(), InfraError>;

    async fn append_audit_log(&self, entry: AuditLogEntry) -> Result<(), InfraError>;

    async fn list_audit_logs(&self, org_id: Option<Uuid>)
    -> Result<Vec<AuditLogEntry>, InfraError>;

    async fn verify_audit_log_chain(&self) -> Result<(usize, bool), InfraError>;

    async fn issue_refresh_family(
        &self,
        user_id: Uuid,
        dpop_jkt: Option<String>,
        expires_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<(Uuid, String), InfraError>;

    async fn rotate_refresh_token(
        &self,
        raw_refresh_token: &str,
        presented_dpop_jkt: Option<&str>,
        next_expires_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<RefreshRotationOutcome, InfraError>;

    async fn upsert_org_catalog_seo(
        &self,
        org_id: Uuid,
        slug: &str,
        summary: &str,
        is_public: bool,
        now: DateTime<Utc>,
    ) -> Result<CatalogSeoEntry, InfraError>;

    async fn get_public_org_seo(&self, org_id: Uuid)
    -> Result<Option<CatalogSeoEntry>, InfraError>;

    async fn list_public_orgs_seo(&self) -> Result<Vec<CatalogSeoEntry>, InfraError>;

    async fn upsert_course_catalog_seo(
        &self,
        org_id: Uuid,
        course_id: Uuid,
        course_title: &str,
        slug: &str,
        summary: &str,
        is_public: bool,
        now: DateTime<Utc>,
    ) -> Result<CatalogSeoEntry, InfraError>;

    async fn get_public_course_seo(
        &self,
        org_id: Uuid,
        course_id: Uuid,
    ) -> Result<Option<CatalogSeoEntry>, InfraError>;

    async fn list_public_courses_seo(&self) -> Result<Vec<CatalogSeoEntry>, InfraError>;
}

// PostgreSQL Implementation (sqlx 0.9)

#[derive(Clone)]
pub struct PgIdentityTenantRepository {
    pool: PgPool,
}

impl PgIdentityTenantRepository {
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[derive(FromRow)]
struct UserRow {
    id: Uuid,
    display_name: String,
    status: String,
    created_at: DateTime<Utc>,
}

impl TryFrom<UserRow> for User {
    type Error = InfraError;

    fn try_from(row: UserRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            display_name: row.display_name,
            status: UserStatus::parse(&row.status)?,
            created_at: row.created_at,
        })
    }
}

#[derive(FromRow)]
struct LoginRow {
    id: Uuid,
    display_name: String,
    status: String,
    created_at: DateTime<Utc>,
    password_phc: Option<String>,
}

#[derive(FromRow)]
struct SessionRow {
    token_hash: Vec<u8>,
    user_id: Uuid,
    csrf_secret: Vec<u8>,
    user_agent: Option<String>,
    ip_prefix: Option<String>,
    expires_at: DateTime<Utc>,
    revoked_at: Option<DateTime<Utc>>,
}

impl TryFrom<SessionRow> for SessionRecord {
    type Error = InfraError;

    fn try_from(row: SessionRow) -> Result<Self, Self::Error> {
        let csrf_secret: [u8; 32] = row
            .csrf_secret
            .try_into()
            .map_err(|_| InfraError::Crypto("invalid csrf_secret length in db".into()))?;
        Ok(Self {
            token_hash: row.token_hash,
            user_id: row.user_id,
            csrf_secret,
            user_agent: row.user_agent,
            ip_prefix: row.ip_prefix,
            expires_at: row.expires_at,
            revoked_at: row.revoked_at,
        })
    }
}

#[derive(FromRow)]
struct OrgRow {
    id: Uuid,
    name: String,
    status: String,
    storage_quota_bytes: i64,
    used_quota_bytes: i64,
    max_video_height: i32,
    audit_retention_days: i32,
    p2p_enabled: bool,
    created_at: DateTime<Utc>,
}

impl From<OrgRow> for Organization {
    fn from(row: OrgRow) -> Self {
        Self {
            id: row.id,
            name: row.name,
            status: row.status,
            storage_quota_bytes: row.storage_quota_bytes,
            used_quota_bytes: row.used_quota_bytes,
            max_video_height: u32::try_from(row.max_video_height).unwrap_or(1080),
            audit_retention_days: u32::try_from(row.audit_retention_days).unwrap_or(365),
            p2p_enabled: row.p2p_enabled,
            created_at: row.created_at,
        }
    }
}

#[derive(FromRow)]
struct MembershipRow {
    id: Uuid,
    organization_id: Uuid,
    user_id: Uuid,
    role: String,
    status: String,
    created_at: DateTime<Utc>,
}

impl TryFrom<MembershipRow> for Membership {
    type Error = InfraError;

    fn try_from(row: MembershipRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            organization_id: row.organization_id,
            user_id: row.user_id,
            role: Role::parse(&row.role)?,
            status: MembershipStatus::parse(&row.status)?,
            created_at: row.created_at,
        })
    }
}

#[derive(FromRow)]
struct GuardianLinkRow {
    id: Uuid,
    organization_id: Uuid,
    guardian_user_id: Uuid,
    learner_user_id: Uuid,
    status: String,
    updated_at: DateTime<Utc>,
}

impl TryFrom<GuardianLinkRow> for GuardianLink {
    type Error = InfraError;

    fn try_from(row: GuardianLinkRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            organization_id: row.organization_id,
            guardian_user_id: row.guardian_user_id,
            learner_user_id: row.learner_user_id,
            status: GuardianLinkStatus::parse(&row.status)?,
            updated_at: row.updated_at,
        })
    }
}

#[derive(FromRow)]
struct IdempotencyRow {
    body_hash: Vec<u8>,
    status_code: i16,
    response_body: Value,
}

#[derive(FromRow)]
struct AuditLogRow {
    id: Uuid,
    organization_id: Option<Uuid>,
    actor_user_id: Option<Uuid>,
    action: String,
    target_type: String,
    target_id: Option<Uuid>,
    metadata: Value,
    created_at: DateTime<Utc>,
}

#[async_trait]
impl IdentityTenantRepository for PgIdentityTenantRepository {
    async fn create_user(
        &self,
        display_name: &str,
        provider: &str,
        subject: &str,
        password_phc: Option<&str>,
    ) -> Result<User, InfraError> {
        let user_id = new_id();
        let identity_id = new_id();
        let now = Utc::now();
        let mut tx = self.pool.begin().await?;

        let row: UserRow = sqlx::query_as(
            "INSERT INTO users (id, display_name, status, created_at)
             VALUES ($1, $2, 'active', $3)
             RETURNING id, display_name, status, created_at",
        )
        .bind(user_id)
        .bind(display_name)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO user_identities (id, user_id, provider, subject, password_phc, created_at)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(identity_id)
        .bind(user_id)
        .bind(provider)
        .bind(subject)
        .bind(password_phc)
        .bind(now)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        row.try_into()
    }

    async fn find_login_identity(
        &self,
        provider: &str,
        subject: &str,
    ) -> Result<Option<LoginIdentityRecord>, InfraError> {
        let row: Option<LoginRow> = sqlx::query_as(
            "SELECT u.id, u.display_name, u.status, u.created_at, ui.password_phc
             FROM user_identities ui
             JOIN users u ON u.id = ui.user_id
             WHERE ui.provider = $1 AND ui.subject = $2",
        )
        .bind(provider)
        .bind(subject)
        .fetch_optional(&self.pool)
        .await?;

        row.map(|r| {
            Ok(LoginIdentityRecord {
                user: User {
                    id: r.id,
                    display_name: r.display_name,
                    status: UserStatus::parse(&r.status)?,
                    created_at: r.created_at,
                },
                password_phc: r.password_phc,
            })
        })
        .transpose()
    }

    async fn get_user(&self, user_id: Uuid) -> Result<Option<User>, InfraError> {
        let row: Option<UserRow> =
            sqlx::query_as("SELECT id, display_name, status, created_at FROM users WHERE id = $1")
                .bind(user_id)
                .fetch_optional(&self.pool)
                .await?;

        row.map(TryInto::try_into).transpose()
    }

    async fn create_session(&self, session: SessionRecord) -> Result<(), InfraError> {
        sqlx::query(
            "INSERT INTO sessions (token_hash, user_id, csrf_secret, user_agent, ip_prefix, expires_at, revoked_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(session.token_hash)
        .bind(session.user_id)
        .bind(session.csrf_secret.to_vec())
        .bind(session.user_agent)
        .bind(session.ip_prefix)
        .bind(session.expires_at)
        .bind(session.revoked_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn get_active_session(
        &self,
        token_hash: &[u8],
        now: DateTime<Utc>,
    ) -> Result<Option<SessionRecord>, InfraError> {
        let row: Option<SessionRow> = sqlx::query_as(
            "SELECT token_hash, user_id, csrf_secret, user_agent, ip_prefix, expires_at, revoked_at
             FROM sessions
             WHERE token_hash = $1 AND revoked_at IS NULL AND expires_at > $2",
        )
        .bind(token_hash)
        .bind(now)
        .fetch_optional(&self.pool)
        .await?;

        row.map(TryInto::try_into).transpose()
    }

    async fn revoke_session(
        &self,
        token_hash: &[u8],
        now: DateTime<Utc>,
    ) -> Result<(), InfraError> {
        sqlx::query(
            "UPDATE sessions SET revoked_at = $2 WHERE token_hash = $1 AND revoked_at IS NULL",
        )
        .bind(token_hash)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn revoke_all_user_sessions(
        &self,
        user_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<u64, InfraError> {
        let res = sqlx::query(
            "UPDATE sessions SET revoked_at = $2 WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(user_id)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected())
    }

    async fn create_organization(&self, org: Organization) -> Result<Organization, InfraError> {
        let max_height = i32::try_from(org.max_video_height).unwrap_or(1080);
        let retention = i32::try_from(org.audit_retention_days).unwrap_or(365);

        let row: OrgRow = sqlx::query_as(
            "INSERT INTO organizations
             (id, name, status, storage_quota_bytes, used_quota_bytes, max_video_height, audit_retention_days, p2p_enabled, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
             RETURNING id, name, status, storage_quota_bytes, used_quota_bytes, max_video_height, audit_retention_days, p2p_enabled, created_at",
        )
        .bind(org.id)
        .bind(org.name)
        .bind(org.status)
        .bind(org.storage_quota_bytes)
        .bind(org.used_quota_bytes)
        .bind(max_height)
        .bind(retention)
        .bind(org.p2p_enabled)
        .bind(org.created_at)
        .fetch_one(&self.pool)
        .await?;

        Ok(row.into())
    }

    async fn get_organization(&self, org_id: Uuid) -> Result<Option<Organization>, InfraError> {
        let row: Option<OrgRow> = sqlx::query_as(
            "SELECT id, name, status, storage_quota_bytes, used_quota_bytes, max_video_height, audit_retention_days, p2p_enabled, created_at
             FROM organizations WHERE id = $1",
        )
        .bind(org_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(Into::into))
    }

    async fn set_org_p2p_enabled(
        &self,
        org_id: Uuid,
        enabled: bool,
    ) -> Result<Organization, InfraError> {
        let row: Option<OrgRow> = sqlx::query_as(
            "UPDATE organizations
             SET p2p_enabled = $2
             WHERE id = $1
             RETURNING id, name, status, storage_quota_bytes, used_quota_bytes, max_video_height, audit_retention_days, p2p_enabled, created_at",
        )
        .bind(org_id)
        .bind(enabled)
        .fetch_optional(&self.pool)
        .await?;

        let org = row.ok_or(DomainError::NotFound("organization"))?;
        Ok(org.into())
    }

    async fn reserve_org_quota(&self, org_id: Uuid, bytes: i64) -> Result<i64, InfraError> {
        if bytes < 0 {
            return Err(DomainError::InvalidInput("quota bytes cannot be negative".into()).into());
        }
        let updated: Option<(i64,)> = sqlx::query_as(
            "UPDATE organizations
             SET used_quota_bytes = used_quota_bytes + $2
             WHERE id = $1 AND used_quota_bytes + $2 <= storage_quota_bytes
             RETURNING used_quota_bytes",
        )
        .bind(org_id)
        .bind(bytes)
        .fetch_optional(&self.pool)
        .await?;

        if let Some((used,)) = updated {
            return Ok(used);
        }

        if self.get_organization(org_id).await?.is_none() {
            return Err(DomainError::NotFound("organization").into());
        }
        Err(DomainError::QuotaExceeded.into())
    }

    async fn release_org_quota(&self, org_id: Uuid, bytes: i64) -> Result<i64, InfraError> {
        if bytes <= 0 {
            return Ok(self
                .get_organization(org_id)
                .await?
                .map_or(0, |o| o.used_quota_bytes));
        }
        let row: Option<(i64,)> = sqlx::query_as(
            "UPDATE organizations
             SET used_quota_bytes = GREATEST(0, used_quota_bytes - $2)
             WHERE id = $1
             RETURNING used_quota_bytes",
        )
        .bind(org_id)
        .bind(bytes)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map_or(0, |(u,)| u))
    }

    async fn list_user_memberships(&self, user_id: Uuid) -> Result<Vec<Membership>, InfraError> {
        let rows: Vec<MembershipRow> = sqlx::query_as(
            "SELECT id, organization_id, user_id, role, status, created_at
             FROM memberships WHERE user_id = $1 ORDER BY created_at ASC",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;

        rows.into_iter().map(TryInto::try_into).collect()
    }

    async fn get_membership(
        &self,
        org_id: Uuid,
        membership_id: Uuid,
    ) -> Result<Option<Membership>, InfraError> {
        let row: Option<MembershipRow> = sqlx::query_as(
            "SELECT id, organization_id, user_id, role, status, created_at
             FROM memberships WHERE organization_id = $1 AND id = $2",
        )
        .bind(org_id)
        .bind(membership_id)
        .fetch_optional(&self.pool)
        .await?;

        row.map(TryInto::try_into).transpose()
    }

    async fn find_user_membership_in_org(
        &self,
        org_id: Uuid,
        user_id: Uuid,
        role: Option<Role>,
    ) -> Result<Option<Membership>, InfraError> {
        let row: Option<MembershipRow> = match role {
            Some(r) => {
                sqlx::query_as(
                    "SELECT id, organization_id, user_id, role, status, created_at
                     FROM memberships
                     WHERE organization_id = $1 AND user_id = $2 AND role = $3
                     LIMIT 1",
                )
                .bind(org_id)
                .bind(user_id)
                .bind(r.as_str())
                .fetch_optional(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(
                    "SELECT id, organization_id, user_id, role, status, created_at
                     FROM memberships
                     WHERE organization_id = $1 AND user_id = $2
                     LIMIT 1",
                )
                .bind(org_id)
                .bind(user_id)
                .fetch_optional(&self.pool)
                .await?
            }
        };

        row.map(TryInto::try_into).transpose()
    }

    async fn create_membership(&self, membership: Membership) -> Result<Membership, InfraError> {
        let row: MembershipRow = sqlx::query_as(
            "INSERT INTO memberships (id, organization_id, user_id, role, status, created_at)
             VALUES ($1, $2, $3, $4, $5, $6)
             RETURNING id, organization_id, user_id, role, status, created_at",
        )
        .bind(membership.id)
        .bind(membership.organization_id)
        .bind(membership.user_id)
        .bind(membership.role.as_str())
        .bind(membership.status.as_str())
        .bind(membership.created_at)
        .fetch_one(&self.pool)
        .await?;

        row.try_into()
    }

    async fn update_membership_role_and_status(
        &self,
        org_id: Uuid,
        membership_id: Uuid,
        new_role: Role,
        new_status: MembershipStatus,
        revoke_sessions: bool,
        now: DateTime<Utc>,
    ) -> Result<Membership, InfraError> {
        let mut tx = self.pool.begin().await?;
        let row: Option<MembershipRow> = sqlx::query_as(
            "UPDATE memberships
             SET role = $3, status = $4
             WHERE organization_id = $1 AND id = $2
             RETURNING id, organization_id, user_id, role, status, created_at",
        )
        .bind(org_id)
        .bind(membership_id)
        .bind(new_role.as_str())
        .bind(new_status.as_str())
        .fetch_optional(&mut *tx)
        .await?;

        let Some(updated_row) = row else {
            return Err(DomainError::NotFound("membership").into());
        };

        if revoke_sessions {
            sqlx::query(
                "UPDATE sessions SET revoked_at = $2 WHERE user_id = $1 AND revoked_at IS NULL",
            )
            .bind(updated_row.user_id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        updated_row.try_into()
    }

    async fn create_guardian_link(
        &self,
        link: GuardianLink,
        guardian_membership_id: Uuid,
        learner_membership_id: Uuid,
    ) -> Result<GuardianLink, InfraError> {
        let row: GuardianLinkRow = sqlx::query_as(
            "INSERT INTO guardian_links
             (id, organization_id, guardian_membership_id, learner_membership_id, guardian_user_id, learner_user_id, status, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             RETURNING id, organization_id, guardian_user_id, learner_user_id, status, updated_at",
        )
        .bind(link.id)
        .bind(link.organization_id)
        .bind(guardian_membership_id)
        .bind(learner_membership_id)
        .bind(link.guardian_user_id)
        .bind(link.learner_user_id)
        .bind(link.status.as_str())
        .bind(link.updated_at)
        .fetch_one(&self.pool)
        .await?;

        row.try_into()
    }

    async fn get_guardian_link(
        &self,
        org_id: Uuid,
        link_id: Uuid,
    ) -> Result<Option<GuardianLink>, InfraError> {
        let row: Option<GuardianLinkRow> = sqlx::query_as(
            "SELECT id, organization_id, guardian_user_id, learner_user_id, status, updated_at
             FROM guardian_links WHERE organization_id = $1 AND id = $2",
        )
        .bind(org_id)
        .bind(link_id)
        .fetch_optional(&self.pool)
        .await?;

        row.map(TryInto::try_into).transpose()
    }

    async fn find_guardian_link_for_pair(
        &self,
        org_id: Uuid,
        guardian_user_id: Uuid,
        learner_user_id: Uuid,
    ) -> Result<Option<GuardianLink>, InfraError> {
        let row: Option<GuardianLinkRow> = sqlx::query_as(
            "SELECT id, organization_id, guardian_user_id, learner_user_id, status, updated_at
             FROM guardian_links
             WHERE organization_id = $1 AND guardian_user_id = $2 AND learner_user_id = $3",
        )
        .bind(org_id)
        .bind(guardian_user_id)
        .bind(learner_user_id)
        .fetch_optional(&self.pool)
        .await?;

        row.map(TryInto::try_into).transpose()
    }

    async fn update_guardian_link_status(
        &self,
        org_id: Uuid,
        link_id: Uuid,
        status: GuardianLinkStatus,
        now: DateTime<Utc>,
    ) -> Result<GuardianLink, InfraError> {
        let row: Option<GuardianLinkRow> = sqlx::query_as(
            "UPDATE guardian_links
             SET status = $3, updated_at = $4
             WHERE organization_id = $1 AND id = $2
             RETURNING id, organization_id, guardian_user_id, learner_user_id, status, updated_at",
        )
        .bind(org_id)
        .bind(link_id)
        .bind(status.as_str())
        .bind(now)
        .fetch_optional(&self.pool)
        .await?;

        row.ok_or_else(|| InfraError::Domain(DomainError::NotFound("guardian link")))?
            .try_into()
    }

    async fn get_learner_guardian_summary(
        &self,
        org_id: Uuid,
        learner_user_id: Uuid,
    ) -> Result<Option<LearnerGuardianSummary>, InfraError> {
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT u.display_name
             FROM memberships m
             JOIN users u ON u.id = m.user_id
             WHERE m.organization_id = $1 AND m.user_id = $2 AND m.role = 'learner' AND m.status = 'active'
             LIMIT 1",
        )
        .bind(org_id)
        .bind(learner_user_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|(display_name,)| LearnerGuardianSummary {
            organization_id: org_id,
            learner_id: learner_user_id,
            display_name,
            active_course_count: 0,
            active_class_titles: Vec::new(),
        }))
    }

    async fn check_idempotency(
        &self,
        actor_id: Uuid,
        route: &str,
        key: &str,
        body_hash: &[u8],
        now: DateTime<Utc>,
    ) -> Result<IdempotencyLookup, InfraError> {
        let row: Option<IdempotencyRow> = sqlx::query_as(
            "SELECT body_hash, status_code, response_body
             FROM idempotency_keys
             WHERE actor_id = $1 AND route = $2 AND idempotency_key = $3 AND expires_at > $4",
        )
        .bind(actor_id)
        .bind(route)
        .bind(key)
        .bind(now)
        .fetch_optional(&self.pool)
        .await?;

        let Some(existing) = row else {
            return Ok(IdempotencyLookup::Fresh);
        };

        if existing.body_hash.as_slice() != body_hash {
            return Ok(IdempotencyLookup::BodyMismatchConflict);
        }

        let status = u16::try_from(existing.status_code).unwrap_or(200);
        Ok(IdempotencyLookup::Replay {
            status_code: status,
            response_json: existing.response_body,
        })
    }

    async fn save_idempotency(
        &self,
        actor_id: Uuid,
        route: &str,
        key: &str,
        body_hash: &[u8],
        status_code: u16,
        response_json: Value,
        expires_at: DateTime<Utc>,
    ) -> Result<(), InfraError> {
        let status_i16 = i16::try_from(status_code).unwrap_or(200);
        sqlx::query(
            "INSERT INTO idempotency_keys
             (actor_id, route, idempotency_key, body_hash, status_code, response_body, expires_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (actor_id, route, idempotency_key) DO NOTHING",
        )
        .bind(actor_id)
        .bind(route)
        .bind(key)
        .bind(body_hash)
        .bind(status_i16)
        .bind(response_json)
        .bind(expires_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn append_audit_log(&self, entry: AuditLogEntry) -> Result<(), InfraError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(22321900)")
            .execute(&mut *tx)
            .await?;

        let prev: Option<(i64, Vec<u8>)> = sqlx::query_as(
            "SELECT chain_seq, entry_hash FROM audit_logs
             WHERE chain_seq IS NOT NULL AND entry_hash IS NOT NULL
             ORDER BY chain_seq DESC LIMIT 1",
        )
        .fetch_optional(&mut *tx)
        .await?;

        let (next_seq, prev_hash) = match prev {
            Some((last_seq, last_hash)) => {
                let arr: [u8; 32] = last_hash.as_slice().try_into().unwrap_or([0u8; 32]);
                (last_seq.saturating_add(1), arr)
            }
            None => (1_i64, [0u8; 32]),
        };

        let normalized_meta: Value = serde_json::from_str(&entry.metadata_json)
            .unwrap_or_else(|_| Value::Object(Default::default()));
        let canonical_entry = AuditLogEntry {
            metadata_json: normalized_meta.to_string(),
            ..entry
        };
        let entry_hash = compute_audit_chain_hash(&prev_hash, next_seq, &canonical_entry);

        sqlx::query(
            "INSERT INTO audit_logs
             (id, organization_id, actor_user_id, action, target_type, target_id, metadata, created_at, chain_seq, prev_hash, entry_hash)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(canonical_entry.id)
        .bind(canonical_entry.organization_id)
        .bind(canonical_entry.actor_user_id)
        .bind(canonical_entry.action)
        .bind(canonical_entry.target_type)
        .bind(canonical_entry.target_id)
        .bind(normalized_meta)
        .bind(canonical_entry.created_at)
        .bind(next_seq)
        .bind(prev_hash.as_slice())
        .bind(entry_hash.as_slice())
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(())
    }

    async fn list_audit_logs(
        &self,
        org_id: Option<Uuid>,
    ) -> Result<Vec<AuditLogEntry>, InfraError> {
        let rows: Vec<AuditLogRow> = match org_id {
            Some(oid) => {
                sqlx::query_as(
                    "SELECT id, organization_id, actor_user_id, action, target_type, target_id, metadata, created_at
                     FROM audit_logs WHERE organization_id = $1 ORDER BY created_at DESC, id DESC LIMIT 200",
                )
                .bind(oid)
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(
                    "SELECT id, organization_id, actor_user_id, action, target_type, target_id, metadata, created_at
                     FROM audit_logs ORDER BY created_at DESC, id DESC LIMIT 200",
                )
                .fetch_all(&self.pool)
                .await?
            }
        };

        Ok(rows
            .into_iter()
            .map(|r| AuditLogEntry {
                id: r.id,
                organization_id: r.organization_id,
                actor_user_id: r.actor_user_id,
                action: r.action,
                target_type: r.target_type,
                target_id: r.target_id,
                metadata_json: r.metadata.to_string(),
                created_at: r.created_at,
            })
            .collect())
    }

    async fn verify_audit_log_chain(&self) -> Result<(usize, bool), InfraError> {
        #[derive(FromRow)]
        struct ChainRow {
            id: Uuid,
            organization_id: Option<Uuid>,
            actor_user_id: Option<Uuid>,
            action: String,
            target_type: String,
            target_id: Option<Uuid>,
            metadata: Value,
            created_at: DateTime<Utc>,
            chain_seq: i64,
            prev_hash: Vec<u8>,
            entry_hash: Vec<u8>,
        }

        let rows: Vec<ChainRow> = sqlx::query_as(
            "SELECT id, organization_id, actor_user_id, action, target_type, target_id, metadata, created_at, chain_seq, prev_hash, entry_hash
             FROM audit_logs WHERE chain_seq IS NOT NULL ORDER BY chain_seq ASC",
        )
        .fetch_all(&self.pool)
        .await?;

        let mut expected_prev = [0u8; 32];
        let mut expected_seq = 1_i64;
        for row in &rows {
            if row.chain_seq != expected_seq || row.prev_hash.as_slice() != expected_prev.as_slice()
            {
                return Ok((rows.len(), false));
            }
            let entry = AuditLogEntry {
                id: row.id,
                organization_id: row.organization_id,
                actor_user_id: row.actor_user_id,
                action: row.action.clone(),
                target_type: row.target_type.clone(),
                target_id: row.target_id,
                metadata_json: row.metadata.to_string(),
                created_at: row.created_at,
            };
            let computed = compute_audit_chain_hash(&expected_prev, row.chain_seq, &entry);
            let ok = row.entry_hash.len() == 32
                && bool::from(row.entry_hash.as_slice().ct_eq(computed.as_slice()));
            if !ok {
                return Ok((rows.len(), false));
            }
            expected_prev = computed;
            expected_seq = expected_seq.saturating_add(1);
        }
        Ok((rows.len(), true))
    }

    async fn issue_refresh_family(
        &self,
        user_id: Uuid,
        dpop_jkt: Option<String>,
        expires_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<(Uuid, String), InfraError> {
        let family_id = new_id();
        let (raw_token, token_hash) = generate_refresh_secret();
        let mut tx = self.pool.begin().await?;

        sqlx::query(
            "INSERT INTO refresh_token_families (id, user_id, dpop_jkt, created_at)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(family_id)
        .bind(user_id)
        .bind(&dpop_jkt)
        .bind(now)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO refresh_tokens (token_hash, family_id, user_id, expires_at, created_at)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(token_hash.as_slice())
        .bind(family_id)
        .bind(user_id)
        .bind(expires_at)
        .bind(now)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok((family_id, raw_token))
    }

    async fn rotate_refresh_token(
        &self,
        raw_refresh_token: &str,
        presented_dpop_jkt: Option<&str>,
        next_expires_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<RefreshRotationOutcome, InfraError> {
        #[derive(FromRow)]
        struct RefreshLookupRow {
            family_id: Uuid,
            user_id: Uuid,
            expires_at: DateTime<Utc>,
            consumed_at: Option<DateTime<Utc>>,
            family_revoked_at: Option<DateTime<Utc>>,
            dpop_jkt: Option<String>,
        }

        let token_hash = *blake3::hash(raw_refresh_token.as_bytes()).as_bytes();
        let mut tx = self.pool.begin().await?;

        let row: Option<RefreshLookupRow> = sqlx::query_as(
            "SELECT rt.family_id, rt.user_id, rt.expires_at, rt.consumed_at,
                    f.revoked_at AS family_revoked_at, f.dpop_jkt
             FROM refresh_tokens rt
             JOIN refresh_token_families f ON f.id = rt.family_id
             WHERE rt.token_hash = $1
             FOR UPDATE",
        )
        .bind(token_hash.as_slice())
        .fetch_optional(&mut *tx)
        .await?;

        let Some(rec) = row else {
            return Ok(RefreshRotationOutcome::InvalidOrExpired);
        };

        if rec.family_revoked_at.is_some() {
            return Ok(RefreshRotationOutcome::InvalidOrExpired);
        }

        if rec.consumed_at.is_some() {
            sqlx::query(
                "UPDATE refresh_token_families
                 SET revoked_at = $2, revoke_reason = 'refresh_token_reuse_detected'
                 WHERE id = $1",
            )
            .bind(rec.family_id)
            .bind(now)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "UPDATE sessions SET revoked_at = $2 WHERE user_id = $1 AND revoked_at IS NULL",
            )
            .bind(rec.user_id)
            .bind(now)
            .execute(&mut *tx)
            .await?;

            tx.commit().await?;
            return Ok(RefreshRotationOutcome::ReuseDetected {
                user_id: rec.user_id,
                family_id: rec.family_id,
            });
        }

        if rec.expires_at <= now {
            return Ok(RefreshRotationOutcome::InvalidOrExpired);
        }

        if let Some(ref bound) = rec.dpop_jkt {
            let Some(presented) = presented_dpop_jkt else {
                return Ok(RefreshRotationOutcome::InvalidOrExpired);
            };
            let ok = bound.len() == presented.len()
                && bool::from(bound.as_bytes().ct_eq(presented.as_bytes()));
            if !ok {
                return Ok(RefreshRotationOutcome::InvalidOrExpired);
            }
        }

        let (next_raw, next_hash) = generate_refresh_secret();
        sqlx::query(
            "UPDATE refresh_tokens
             SET consumed_at = $2, replaced_by_hash = $3
             WHERE token_hash = $1",
        )
        .bind(token_hash.as_slice())
        .bind(now)
        .bind(next_hash.as_slice())
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO refresh_tokens (token_hash, family_id, user_id, expires_at, created_at)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(next_hash.as_slice())
        .bind(rec.family_id)
        .bind(rec.user_id)
        .bind(next_expires_at)
        .bind(now)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(RefreshRotationOutcome::Rotated {
            user_id: rec.user_id,
            family_id: rec.family_id,
            dpop_jkt: rec.dpop_jkt,
            refresh_token: next_raw,
        })
    }

    async fn upsert_org_catalog_seo(
        &self,
        org_id: Uuid,
        slug: &str,
        summary: &str,
        is_public: bool,
        now: DateTime<Utc>,
    ) -> Result<CatalogSeoEntry, InfraError> {
        let row: Option<(String,)> = sqlx::query_as(
            "UPDATE organizations
             SET slug = $2, public_summary = $3, is_public_catalog = $4
             WHERE id = $1
             RETURNING name",
        )
        .bind(org_id)
        .bind(slug)
        .bind(summary)
        .bind(is_public)
        .fetch_optional(&self.pool)
        .await?;

        let (name,) = row.ok_or(DomainError::NotFound("organization"))?;
        Ok(CatalogSeoEntry {
            id: org_id,
            organization_id: None,
            name_or_title: name,
            slug: slug.to_owned(),
            summary: summary.to_owned(),
            is_public_catalog: is_public,
            updated_at: now,
        })
    }

    async fn get_public_org_seo(
        &self,
        org_id: Uuid,
    ) -> Result<Option<CatalogSeoEntry>, InfraError> {
        let row: Option<(Uuid, String, Option<String>, Option<String>, DateTime<Utc>)> =
            sqlx::query_as(
                "SELECT id, name, slug, public_summary, created_at
                 FROM organizations
                 WHERE id = $1 AND is_public_catalog = true AND status = 'active'",
            )
            .bind(org_id)
            .fetch_optional(&self.pool)
            .await?;

        Ok(
            row.map(|(id, name, slug, summary, created_at)| CatalogSeoEntry {
                id,
                organization_id: None,
                name_or_title: name,
                slug: slug.unwrap_or_else(|| id.to_string()),
                summary: summary.unwrap_or_default(),
                is_public_catalog: true,
                updated_at: created_at,
            }),
        )
    }

    async fn list_public_orgs_seo(&self) -> Result<Vec<CatalogSeoEntry>, InfraError> {
        let rows: Vec<(Uuid, String, Option<String>, Option<String>, DateTime<Utc>)> =
            sqlx::query_as(
                "SELECT id, name, slug, public_summary, created_at
                 FROM organizations
                 WHERE is_public_catalog = true AND status = 'active'
                 ORDER BY created_at DESC LIMIT 500",
            )
            .fetch_all(&self.pool)
            .await?;

        Ok(rows
            .into_iter()
            .map(|(id, name, slug, summary, created_at)| CatalogSeoEntry {
                id,
                organization_id: None,
                name_or_title: name,
                slug: slug.unwrap_or_else(|| id.to_string()),
                summary: summary.unwrap_or_default(),
                is_public_catalog: true,
                updated_at: created_at,
            })
            .collect())
    }

    async fn upsert_course_catalog_seo(
        &self,
        org_id: Uuid,
        course_id: Uuid,
        _course_title: &str,
        slug: &str,
        summary: &str,
        is_public: bool,
        now: DateTime<Utc>,
    ) -> Result<CatalogSeoEntry, InfraError> {
        let row: Option<(String,)> = sqlx::query_as(
            "UPDATE courses
             SET slug = $3, summary = $4, is_public_catalog = $5
             WHERE organization_id = $1 AND id = $2
             RETURNING title",
        )
        .bind(org_id)
        .bind(course_id)
        .bind(slug)
        .bind(summary)
        .bind(is_public)
        .fetch_optional(&self.pool)
        .await?;

        let (title,) = row.ok_or(DomainError::NotFound("course"))?;
        Ok(CatalogSeoEntry {
            id: course_id,
            organization_id: Some(org_id),
            name_or_title: title,
            slug: slug.to_owned(),
            summary: summary.to_owned(),
            is_public_catalog: is_public,
            updated_at: now,
        })
    }

    async fn get_public_course_seo(
        &self,
        org_id: Uuid,
        course_id: Uuid,
    ) -> Result<Option<CatalogSeoEntry>, InfraError> {
        let row: Option<(
            Uuid,
            Uuid,
            String,
            Option<String>,
            Option<String>,
            DateTime<Utc>,
        )> = sqlx::query_as(
            "SELECT c.id, c.organization_id, c.title, c.slug, c.summary, c.created_at
                 FROM courses c
                 JOIN organizations o ON o.id = c.organization_id
                 WHERE c.organization_id = $1 AND c.id = $2
                   AND c.is_public_catalog = true AND c.status = 'active'
                   AND o.is_public_catalog = true AND o.status = 'active'",
        )
        .bind(org_id)
        .bind(course_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(
            |(id, oid, title, slug, summary, created_at)| CatalogSeoEntry {
                id,
                organization_id: Some(oid),
                name_or_title: title,
                slug: slug.unwrap_or_else(|| id.to_string()),
                summary: summary.unwrap_or_default(),
                is_public_catalog: true,
                updated_at: created_at,
            },
        ))
    }

    async fn list_public_courses_seo(&self) -> Result<Vec<CatalogSeoEntry>, InfraError> {
        let rows: Vec<(
            Uuid,
            Uuid,
            String,
            Option<String>,
            Option<String>,
            DateTime<Utc>,
        )> = sqlx::query_as(
            "SELECT c.id, c.organization_id, c.title, c.slug, c.summary, c.created_at
                 FROM courses c
                 JOIN organizations o ON o.id = c.organization_id
                 WHERE c.is_public_catalog = true AND c.status = 'active'
                   AND o.is_public_catalog = true AND o.status = 'active'
                 ORDER BY c.created_at DESC LIMIT 1000",
        )
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(
                |(id, oid, title, slug, summary, created_at)| CatalogSeoEntry {
                    id,
                    organization_id: Some(oid),
                    name_or_title: title,
                    slug: slug.unwrap_or_else(|| id.to_string()),
                    summary: summary.unwrap_or_default(),
                    is_public_catalog: true,
                    updated_at: created_at,
                },
            )
            .collect())
    }
}

// In-Memory Parity Implementation (Local Dev & Hermetic Tests)

#[derive(Default)]
struct MemoryIdentityState {
    users: HashMap<Uuid, User>,
    identities: HashMap<(String, String), (Uuid, Option<String>)>,
    sessions: HashMap<Vec<u8>, SessionRecord>,
    organizations: HashMap<Uuid, Organization>,
    memberships: HashMap<Uuid, Membership>,
    guardian_links: HashMap<Uuid, GuardianLink>,
    idempotency: HashMap<(Uuid, String, String), StoredIdempotency>,
    audit_logs: Vec<AuditLogEntry>,
    audit_chain: Vec<(i64, [u8; 32], [u8; 32], AuditLogEntry)>,
    refresh_families: HashMap<Uuid, MemoryRefreshFamily>,
    refresh_tokens: HashMap<[u8; 32], MemoryRefreshToken>,
    org_seo: HashMap<Uuid, CatalogSeoEntry>,
    course_seo: HashMap<(Uuid, Uuid), CatalogSeoEntry>,
}

struct MemoryRefreshFamily {
    dpop_jkt: Option<String>,
    revoked_at: Option<DateTime<Utc>>,
}

struct MemoryRefreshToken {
    family_id: Uuid,
    user_id: Uuid,
    expires_at: DateTime<Utc>,
    consumed_at: Option<DateTime<Utc>>,
}

struct StoredIdempotency {
    body_hash: Vec<u8>,
    status_code: u16,
    response_json: Value,
    expires_at: DateTime<Utc>,
}

#[derive(Clone, Default)]
pub struct InMemoryIdentityTenantRepository {
    state: Arc<RwLock<MemoryIdentityState>>,
}

impl InMemoryIdentityTenantRepository {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn tamper_audit_entry_for_test(&self, index: usize, new_action: &str) {
        let mut guard = self.state.write().await;
        if let Some((_, _, _, entry)) = guard.audit_chain.get_mut(index) {
            entry.action = new_action.to_owned();
        }
    }
}

#[async_trait]
impl IdentityTenantRepository for InMemoryIdentityTenantRepository {
    async fn create_user(
        &self,
        display_name: &str,
        provider: &str,
        subject: &str,
        password_phc: Option<&str>,
    ) -> Result<User, InfraError> {
        let mut guard = self.state.write().await;
        let key = (provider.to_owned(), subject.to_owned());
        if guard.identities.contains_key(&key) {
            return Err(DomainError::Conflict("identity already exists").into());
        }
        let user = User {
            id: new_id(),
            display_name: display_name.to_owned(),
            status: UserStatus::Active,
            created_at: Utc::now(),
        };
        guard.users.insert(user.id, user.clone());
        guard
            .identities
            .insert(key, (user.id, password_phc.map(ToOwned::to_owned)));
        Ok(user)
    }

    async fn find_login_identity(
        &self,
        provider: &str,
        subject: &str,
    ) -> Result<Option<LoginIdentityRecord>, InfraError> {
        let guard = self.state.read().await;
        let key = (provider.to_owned(), subject.to_owned());
        let Some((user_id, phc)) = guard.identities.get(&key) else {
            return Ok(None);
        };
        let Some(user) = guard.users.get(user_id) else {
            return Ok(None);
        };
        Ok(Some(LoginIdentityRecord {
            user: user.clone(),
            password_phc: phc.clone(),
        }))
    }

    async fn get_user(&self, user_id: Uuid) -> Result<Option<User>, InfraError> {
        let guard = self.state.read().await;
        Ok(guard.users.get(&user_id).cloned())
    }

    async fn create_session(&self, session: SessionRecord) -> Result<(), InfraError> {
        let mut guard = self.state.write().await;
        guard.sessions.insert(session.token_hash.clone(), session);
        Ok(())
    }

    async fn get_active_session(
        &self,
        token_hash: &[u8],
        now: DateTime<Utc>,
    ) -> Result<Option<SessionRecord>, InfraError> {
        let guard = self.state.read().await;
        Ok(guard
            .sessions
            .get(token_hash)
            .filter(|s| s.revoked_at.is_none() && s.expires_at > now)
            .cloned())
    }

    async fn revoke_session(
        &self,
        token_hash: &[u8],
        now: DateTime<Utc>,
    ) -> Result<(), InfraError> {
        let mut guard = self.state.write().await;
        if let Some(session) = guard.sessions.get_mut(token_hash)
            && session.revoked_at.is_none()
        {
            session.revoked_at = Some(now);
        }
        Ok(())
    }

    async fn revoke_all_user_sessions(
        &self,
        user_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<u64, InfraError> {
        let mut guard = self.state.write().await;
        let mut count = 0u64;
        for session in guard.sessions.values_mut() {
            if session.user_id == user_id && session.revoked_at.is_none() {
                session.revoked_at = Some(now);
                count += 1;
            }
        }
        Ok(count)
    }

    async fn create_organization(&self, org: Organization) -> Result<Organization, InfraError> {
        let mut guard = self.state.write().await;
        guard.organizations.insert(org.id, org.clone());
        Ok(org)
    }

    async fn get_organization(&self, org_id: Uuid) -> Result<Option<Organization>, InfraError> {
        let guard = self.state.read().await;
        Ok(guard.organizations.get(&org_id).cloned())
    }

    async fn set_org_p2p_enabled(
        &self,
        org_id: Uuid,
        enabled: bool,
    ) -> Result<Organization, InfraError> {
        let mut guard = self.state.write().await;
        let org = guard
            .organizations
            .get_mut(&org_id)
            .ok_or(DomainError::NotFound("organization"))?;
        org.p2p_enabled = enabled;
        Ok(org.clone())
    }

    async fn reserve_org_quota(&self, org_id: Uuid, bytes: i64) -> Result<i64, InfraError> {
        let mut guard = self.state.write().await;
        let org = guard
            .organizations
            .get_mut(&org_id)
            .ok_or(DomainError::NotFound("organization"))?;
        let next = reserve_quota(org.used_quota_bytes, org.storage_quota_bytes, bytes)?;
        org.used_quota_bytes = next;
        Ok(next)
    }

    async fn release_org_quota(&self, org_id: Uuid, bytes: i64) -> Result<i64, InfraError> {
        let mut guard = self.state.write().await;
        let Some(org) = guard.organizations.get_mut(&org_id) else {
            return Ok(0);
        };
        org.used_quota_bytes = release_quota(org.used_quota_bytes, bytes);
        Ok(org.used_quota_bytes)
    }

    async fn list_user_memberships(&self, user_id: Uuid) -> Result<Vec<Membership>, InfraError> {
        let guard = self.state.read().await;
        let mut items: Vec<Membership> = guard
            .memberships
            .values()
            .filter(|m| m.user_id == user_id)
            .cloned()
            .collect();
        items.sort_by_key(|m| m.created_at);
        Ok(items)
    }

    async fn get_membership(
        &self,
        org_id: Uuid,
        membership_id: Uuid,
    ) -> Result<Option<Membership>, InfraError> {
        let guard = self.state.read().await;
        Ok(guard
            .memberships
            .get(&membership_id)
            .filter(|m| m.organization_id == org_id)
            .cloned())
    }

    async fn find_user_membership_in_org(
        &self,
        org_id: Uuid,
        user_id: Uuid,
        role: Option<Role>,
    ) -> Result<Option<Membership>, InfraError> {
        let guard = self.state.read().await;
        Ok(guard
            .memberships
            .values()
            .find(|m| {
                m.organization_id == org_id
                    && m.user_id == user_id
                    && role.is_none_or(|r| m.role == r)
            })
            .cloned())
    }

    async fn create_membership(&self, membership: Membership) -> Result<Membership, InfraError> {
        let mut guard = self.state.write().await;
        if !guard
            .organizations
            .contains_key(&membership.organization_id)
        {
            return Err(DomainError::NotFound("organization").into());
        }
        if !guard.users.contains_key(&membership.user_id) {
            return Err(DomainError::NotFound("user").into());
        }
        let duplicate = guard.memberships.values().any(|m| {
            m.organization_id == membership.organization_id
                && m.user_id == membership.user_id
                && m.role == membership.role
        });
        if duplicate {
            return Err(DomainError::Conflict("membership already exists").into());
        }
        guard.memberships.insert(membership.id, membership.clone());
        Ok(membership)
    }

    async fn update_membership_role_and_status(
        &self,
        org_id: Uuid,
        membership_id: Uuid,
        new_role: Role,
        new_status: MembershipStatus,
        revoke_sessions: bool,
        now: DateTime<Utc>,
    ) -> Result<Membership, InfraError> {
        let mut guard = self.state.write().await;
        let duplicate = guard.memberships.values().any(|m| {
            m.id != membership_id
                && m.organization_id == org_id
                && guard
                    .memberships
                    .get(&membership_id)
                    .is_some_and(|target| target.user_id == m.user_id)
                && m.role == new_role
        });
        if duplicate {
            return Err(DomainError::Conflict("membership role already exists").into());
        }

        let target_user_id = {
            let member = guard
                .memberships
                .get_mut(&membership_id)
                .filter(|m| m.organization_id == org_id)
                .ok_or(DomainError::NotFound("membership"))?;
            member.role = new_role;
            member.status = new_status;
            member.user_id
        };

        if revoke_sessions {
            for session in guard.sessions.values_mut() {
                if session.user_id == target_user_id && session.revoked_at.is_none() {
                    session.revoked_at = Some(now);
                }
            }
        }

        Ok(guard.memberships[&membership_id].clone())
    }

    async fn create_guardian_link(
        &self,
        link: GuardianLink,
        guardian_membership_id: Uuid,
        learner_membership_id: Uuid,
    ) -> Result<GuardianLink, InfraError> {
        let mut guard = self.state.write().await;
        let g_ok = guard
            .memberships
            .get(&guardian_membership_id)
            .is_some_and(|m| m.organization_id == link.organization_id);
        let l_ok = guard
            .memberships
            .get(&learner_membership_id)
            .is_some_and(|m| m.organization_id == link.organization_id);
        if !g_ok || !l_ok {
            return Err(DomainError::Forbidden("cross-organization membership mismatch").into());
        }
        if link.guardian_user_id == link.learner_user_id {
            return Err(DomainError::InvalidInput(
                "guardian and learner cannot be the same user".into(),
            )
            .into());
        }
        let duplicate = guard.guardian_links.values().any(|gl| {
            gl.organization_id == link.organization_id
                && gl.guardian_user_id == link.guardian_user_id
                && gl.learner_user_id == link.learner_user_id
        });
        if duplicate {
            return Err(DomainError::Conflict("guardian link already exists").into());
        }
        guard.guardian_links.insert(link.id, link.clone());
        Ok(link)
    }

    async fn get_guardian_link(
        &self,
        org_id: Uuid,
        link_id: Uuid,
    ) -> Result<Option<GuardianLink>, InfraError> {
        let guard = self.state.read().await;
        Ok(guard
            .guardian_links
            .get(&link_id)
            .filter(|l| l.organization_id == org_id)
            .cloned())
    }

    async fn find_guardian_link_for_pair(
        &self,
        org_id: Uuid,
        guardian_user_id: Uuid,
        learner_user_id: Uuid,
    ) -> Result<Option<GuardianLink>, InfraError> {
        let guard = self.state.read().await;
        Ok(guard
            .guardian_links
            .values()
            .find(|l| {
                l.organization_id == org_id
                    && l.guardian_user_id == guardian_user_id
                    && l.learner_user_id == learner_user_id
            })
            .cloned())
    }

    async fn update_guardian_link_status(
        &self,
        org_id: Uuid,
        link_id: Uuid,
        status: GuardianLinkStatus,
        now: DateTime<Utc>,
    ) -> Result<GuardianLink, InfraError> {
        let mut guard = self.state.write().await;
        let link = guard
            .guardian_links
            .get_mut(&link_id)
            .filter(|l| l.organization_id == org_id)
            .ok_or(DomainError::NotFound("guardian link"))?;
        link.status = status;
        link.updated_at = now;
        Ok(link.clone())
    }

    async fn get_learner_guardian_summary(
        &self,
        org_id: Uuid,
        learner_user_id: Uuid,
    ) -> Result<Option<LearnerGuardianSummary>, InfraError> {
        let guard = self.state.read().await;
        let active_learner = guard.memberships.values().any(|m| {
            m.organization_id == org_id
                && m.user_id == learner_user_id
                && m.role == Role::Learner
                && m.status == MembershipStatus::Active
        });
        if !active_learner {
            return Ok(None);
        }
        let Some(user) = guard.users.get(&learner_user_id) else {
            return Ok(None);
        };
        Ok(Some(LearnerGuardianSummary {
            organization_id: org_id,
            learner_id: learner_user_id,
            display_name: user.display_name.clone(),
            active_course_count: 0,
            active_class_titles: Vec::new(),
        }))
    }

    async fn check_idempotency(
        &self,
        actor_id: Uuid,
        route: &str,
        key: &str,
        body_hash: &[u8],
        now: DateTime<Utc>,
    ) -> Result<IdempotencyLookup, InfraError> {
        let guard = self.state.read().await;
        let map_key = (actor_id, route.to_owned(), key.to_owned());
        let Some(stored) = guard.idempotency.get(&map_key) else {
            return Ok(IdempotencyLookup::Fresh);
        };
        if stored.expires_at <= now {
            return Ok(IdempotencyLookup::Fresh);
        }
        if stored.body_hash.as_slice() != body_hash {
            return Ok(IdempotencyLookup::BodyMismatchConflict);
        }
        Ok(IdempotencyLookup::Replay {
            status_code: stored.status_code,
            response_json: stored.response_json.clone(),
        })
    }

    async fn save_idempotency(
        &self,
        actor_id: Uuid,
        route: &str,
        key: &str,
        body_hash: &[u8],
        status_code: u16,
        response_json: Value,
        expires_at: DateTime<Utc>,
    ) -> Result<(), InfraError> {
        let mut guard = self.state.write().await;
        let map_key = (actor_id, route.to_owned(), key.to_owned());
        guard
            .idempotency
            .entry(map_key)
            .or_insert(StoredIdempotency {
                body_hash: body_hash.to_vec(),
                status_code,
                response_json,
                expires_at,
            });
        Ok(())
    }

    async fn append_audit_log(&self, entry: AuditLogEntry) -> Result<(), InfraError> {
        let mut guard = self.state.write().await;
        let normalized_meta: Value = serde_json::from_str(&entry.metadata_json)
            .unwrap_or_else(|_| Value::Object(Default::default()));
        let canonical = AuditLogEntry {
            metadata_json: normalized_meta.to_string(),
            ..entry
        };
        let (next_seq, prev_hash) = match guard.audit_chain.last() {
            Some((last_seq, _, last_hash, _)) => (last_seq.saturating_add(1), *last_hash),
            None => (1_i64, [0u8; 32]),
        };
        let entry_hash = compute_audit_chain_hash(&prev_hash, next_seq, &canonical);
        guard.audit_logs.push(canonical.clone());
        guard
            .audit_chain
            .push((next_seq, prev_hash, entry_hash, canonical));
        Ok(())
    }

    async fn list_audit_logs(
        &self,
        org_id: Option<Uuid>,
    ) -> Result<Vec<AuditLogEntry>, InfraError> {
        let guard = self.state.read().await;
        let mut items: Vec<AuditLogEntry> = guard
            .audit_logs
            .iter()
            .filter(|a| org_id.is_none_or(|oid| a.organization_id == Some(oid)))
            .cloned()
            .collect();
        items.reverse();
        Ok(items)
    }

    async fn verify_audit_log_chain(&self) -> Result<(usize, bool), InfraError> {
        let guard = self.state.read().await;
        let mut expected_prev = [0u8; 32];
        let mut expected_seq = 1_i64;
        for (seq, prev_hash, entry_hash, entry) in &guard.audit_chain {
            if *seq != expected_seq || *prev_hash != expected_prev {
                return Ok((guard.audit_chain.len(), false));
            }
            let computed = compute_audit_chain_hash(&expected_prev, *seq, entry);
            if !bool::from(entry_hash.ct_eq(&computed)) {
                return Ok((guard.audit_chain.len(), false));
            }
            expected_prev = computed;
            expected_seq = expected_seq.saturating_add(1);
        }
        Ok((guard.audit_chain.len(), true))
    }

    async fn issue_refresh_family(
        &self,
        user_id: Uuid,
        dpop_jkt: Option<String>,
        expires_at: DateTime<Utc>,
        _now: DateTime<Utc>,
    ) -> Result<(Uuid, String), InfraError> {
        let mut guard = self.state.write().await;
        let family_id = new_id();
        let (raw_token, token_hash) = generate_refresh_secret();
        guard.refresh_families.insert(
            family_id,
            MemoryRefreshFamily {
                dpop_jkt,
                revoked_at: None,
            },
        );
        guard.refresh_tokens.insert(
            token_hash,
            MemoryRefreshToken {
                family_id,
                user_id,
                expires_at,
                consumed_at: None,
            },
        );
        Ok((family_id, raw_token))
    }

    async fn rotate_refresh_token(
        &self,
        raw_refresh_token: &str,
        presented_dpop_jkt: Option<&str>,
        next_expires_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<RefreshRotationOutcome, InfraError> {
        let token_hash = *blake3::hash(raw_refresh_token.as_bytes()).as_bytes();
        let mut guard = self.state.write().await;

        let Some((family_id, user_id, expires_at, consumed_at)) = guard
            .refresh_tokens
            .get(&token_hash)
            .map(|t| (t.family_id, t.user_id, t.expires_at, t.consumed_at))
        else {
            return Ok(RefreshRotationOutcome::InvalidOrExpired);
        };

        let Some((family_revoked, dpop_jkt)) = guard
            .refresh_families
            .get(&family_id)
            .map(|f| (f.revoked_at, f.dpop_jkt.clone()))
        else {
            return Ok(RefreshRotationOutcome::InvalidOrExpired);
        };

        if family_revoked.is_some() {
            return Ok(RefreshRotationOutcome::InvalidOrExpired);
        }

        if consumed_at.is_some() {
            if let Some(fam) = guard.refresh_families.get_mut(&family_id) {
                fam.revoked_at = Some(now);
            }
            for sess in guard.sessions.values_mut() {
                if sess.user_id == user_id && sess.revoked_at.is_none() {
                    sess.revoked_at = Some(now);
                }
            }
            return Ok(RefreshRotationOutcome::ReuseDetected { user_id, family_id });
        }

        if expires_at <= now {
            return Ok(RefreshRotationOutcome::InvalidOrExpired);
        }

        if let Some(ref bound) = dpop_jkt {
            let Some(presented) = presented_dpop_jkt else {
                return Ok(RefreshRotationOutcome::InvalidOrExpired);
            };
            let ok = bound.len() == presented.len()
                && bool::from(bound.as_bytes().ct_eq(presented.as_bytes()));
            if !ok {
                return Ok(RefreshRotationOutcome::InvalidOrExpired);
            }
        }

        if let Some(tok) = guard.refresh_tokens.get_mut(&token_hash) {
            tok.consumed_at = Some(now);
        }

        let (next_raw, next_hash) = generate_refresh_secret();
        guard.refresh_tokens.insert(
            next_hash,
            MemoryRefreshToken {
                family_id,
                user_id,
                expires_at: next_expires_at,
                consumed_at: None,
            },
        );

        Ok(RefreshRotationOutcome::Rotated {
            user_id,
            family_id,
            dpop_jkt,
            refresh_token: next_raw,
        })
    }

    async fn upsert_org_catalog_seo(
        &self,
        org_id: Uuid,
        slug: &str,
        summary: &str,
        is_public: bool,
        now: DateTime<Utc>,
    ) -> Result<CatalogSeoEntry, InfraError> {
        let mut guard = self.state.write().await;
        let org = guard
            .organizations
            .get(&org_id)
            .ok_or(DomainError::NotFound("organization"))?
            .clone();
        let entry = CatalogSeoEntry {
            id: org_id,
            organization_id: None,
            name_or_title: org.name,
            slug: slug.to_owned(),
            summary: summary.to_owned(),
            is_public_catalog: is_public,
            updated_at: now,
        };
        guard.org_seo.insert(org_id, entry.clone());
        Ok(entry)
    }

    async fn get_public_org_seo(
        &self,
        org_id: Uuid,
    ) -> Result<Option<CatalogSeoEntry>, InfraError> {
        let guard = self.state.read().await;
        Ok(guard
            .org_seo
            .get(&org_id)
            .filter(|e| e.is_public_catalog)
            .cloned())
    }

    async fn list_public_orgs_seo(&self) -> Result<Vec<CatalogSeoEntry>, InfraError> {
        let guard = self.state.read().await;
        let mut list: Vec<CatalogSeoEntry> = guard
            .org_seo
            .values()
            .filter(|e| e.is_public_catalog)
            .cloned()
            .collect();
        list.sort_by_key(|e| std::cmp::Reverse(e.updated_at));
        Ok(list)
    }

    async fn upsert_course_catalog_seo(
        &self,
        org_id: Uuid,
        course_id: Uuid,
        course_title: &str,
        slug: &str,
        summary: &str,
        is_public: bool,
        now: DateTime<Utc>,
    ) -> Result<CatalogSeoEntry, InfraError> {
        let mut guard = self.state.write().await;
        let entry = CatalogSeoEntry {
            id: course_id,
            organization_id: Some(org_id),
            name_or_title: course_title.to_owned(),
            slug: slug.to_owned(),
            summary: summary.to_owned(),
            is_public_catalog: is_public,
            updated_at: now,
        };
        guard.course_seo.insert((org_id, course_id), entry.clone());
        Ok(entry)
    }

    async fn get_public_course_seo(
        &self,
        org_id: Uuid,
        course_id: Uuid,
    ) -> Result<Option<CatalogSeoEntry>, InfraError> {
        let guard = self.state.read().await;
        let org_public = guard
            .org_seo
            .get(&org_id)
            .is_some_and(|o| o.is_public_catalog);
        if !org_public {
            return Ok(None);
        }
        Ok(guard
            .course_seo
            .get(&(org_id, course_id))
            .filter(|c| c.is_public_catalog)
            .cloned())
    }

    async fn list_public_courses_seo(&self) -> Result<Vec<CatalogSeoEntry>, InfraError> {
        let guard = self.state.read().await;
        let mut list: Vec<CatalogSeoEntry> = guard
            .course_seo
            .values()
            .filter(|c| {
                c.is_public_catalog
                    && c.organization_id
                        .and_then(|oid| guard.org_seo.get(&oid))
                        .is_some_and(|o| o.is_public_catalog)
            })
            .cloned()
            .collect();
        list.sort_by_key(|e| std::cmp::Reverse(e.updated_at));
        Ok(list)
    }
}
