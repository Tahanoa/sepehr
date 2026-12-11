// Author: ahura
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::{FromRow, PgPool};
use tokio::sync::RwLock;
use uuid::Uuid;

use stt_be_domain::error::DomainError;
use stt_be_domain::ids::new_id;

use crate::error::InfraError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnrollmentStatus {
    Active,
    Completed,
    Suspended,
    Revoked,
}

impl EnrollmentStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Completed => "completed",
            Self::Suspended => "suspended",
            Self::Revoked => "revoked",
        }
    }

    pub fn parse(value: &str) -> Result<Self, InfraError> {
        match value {
            "active" => Ok(Self::Active),
            "completed" => Ok(Self::Completed),
            "suspended" => Ok(Self::Suspended),
            "revoked" => Ok(Self::Revoked),
            _ => Err(DomainError::InvalidInput("unknown enrollment status".into()).into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelVisibility {
    Private,
    ClassScoped,
    OrgPublic,
}

impl ChannelVisibility {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::ClassScoped => "class_scoped",
            Self::OrgPublic => "org_public",
        }
    }

    pub fn parse(value: &str) -> Result<Self, InfraError> {
        match value {
            "private" => Ok(Self::Private),
            "class_scoped" => Ok(Self::ClassScoped),
            "org_public" => Ok(Self::OrgPublic),
            _ => Err(DomainError::InvalidInput("unknown channel visibility".into()).into()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CourseRecord {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub title: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct ClassRecord {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub course_id: Uuid,
    pub title: String,
    pub instructor_user_id: Option<Uuid>,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct EnrollmentRecord {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub class_id: Uuid,
    pub user_id: Uuid,
    pub membership_id: Uuid,
    pub status: EnrollmentStatus,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct ChannelRecord {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub class_id: Option<Uuid>,
    pub name: String,
    pub visibility: ChannelVisibility,
    pub last_seq: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct MessageRecord {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub channel_id: Uuid,
    pub seq: i64,
    pub sender_id: Uuid,
    pub body: String,
    pub attachment_asset_id: Option<Uuid>,
    pub version: i32,
    pub created_at: DateTime<Utc>,
    pub edited_at: Option<DateTime<Utc>>,
    pub deleted_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct ReadReceiptRecord {
    pub channel_id: Uuid,
    pub user_id: Uuid,
    pub last_read_seq: i64,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct OutboxEventRecord {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub channel_id: Uuid,
    pub seq: i64,
    pub event_type: String,
    pub payload: Value,
    pub created_at: DateTime<Utc>,
    pub published_at: Option<DateTime<Utc>>,
}

#[async_trait]
pub trait EducationChatRepository: Send + Sync {
    async fn create_course(&self, org_id: Uuid, title: &str) -> Result<CourseRecord, InfraError>;

    async fn get_course(
        &self,
        org_id: Uuid,
        course_id: Uuid,
    ) -> Result<Option<CourseRecord>, InfraError>;

    async fn list_courses_cursor(
        &self,
        org_id: Uuid,
        cursor: Option<Uuid>,
        limit: u32,
    ) -> Result<(Vec<CourseRecord>, Option<Uuid>), InfraError>;

    async fn create_class(
        &self,
        org_id: Uuid,
        course_id: Uuid,
        title: &str,
        instructor_user_id: Option<Uuid>,
    ) -> Result<ClassRecord, InfraError>;

    async fn get_class(
        &self,
        org_id: Uuid,
        class_id: Uuid,
    ) -> Result<Option<ClassRecord>, InfraError>;

    async fn list_classes_cursor(
        &self,
        org_id: Uuid,
        cursor: Option<Uuid>,
        limit: u32,
    ) -> Result<(Vec<ClassRecord>, Option<Uuid>), InfraError>;

    async fn upsert_enrollment(
        &self,
        org_id: Uuid,
        class_id: Uuid,
        user_id: Uuid,
        membership_id: Uuid,
        status: EnrollmentStatus,
    ) -> Result<EnrollmentRecord, InfraError>;

    async fn is_user_enrolled_active(
        &self,
        org_id: Uuid,
        class_id: Uuid,
        user_id: Uuid,
    ) -> Result<bool, InfraError>;

    async fn list_learner_active_class_titles(
        &self,
        org_id: Uuid,
        learner_user_id: Uuid,
    ) -> Result<(u32, Vec<String>), InfraError>;

    async fn create_channel(
        &self,
        org_id: Uuid,
        class_id: Option<Uuid>,
        name: &str,
        visibility: ChannelVisibility,
        member_pairs: Vec<(Uuid, Uuid)>,
    ) -> Result<ChannelRecord, InfraError>;

    async fn get_channel(&self, channel_id: Uuid) -> Result<Option<ChannelRecord>, InfraError>;

    async fn is_channel_member(&self, channel_id: Uuid, user_id: Uuid) -> Result<bool, InfraError>;

    async fn append_message_with_outbox(
        &self,
        org_id: Uuid,
        channel_id: Uuid,
        sender_id: Uuid,
        body: &str,
        attachment_asset_id: Option<Uuid>,
        now: DateTime<Utc>,
    ) -> Result<MessageRecord, InfraError>;

    async fn get_message(&self, message_id: Uuid) -> Result<Option<MessageRecord>, InfraError>;

    async fn edit_message_with_outbox(
        &self,
        message_id: Uuid,
        actor_id: Uuid,
        is_org_admin: bool,
        new_body: &str,
        expected_version: i32,
        now: DateTime<Utc>,
    ) -> Result<MessageRecord, InfraError>;

    async fn delete_message_with_outbox(
        &self,
        message_id: Uuid,
        actor_id: Uuid,
        is_org_admin: bool,
        now: DateTime<Utc>,
    ) -> Result<MessageRecord, InfraError>;

    async fn list_messages(
        &self,
        channel_id: Uuid,
        before_seq: Option<i64>,
        after_seq: Option<i64>,
        limit: u32,
    ) -> Result<Vec<MessageRecord>, InfraError>;

    async fn update_read_receipt_monotonic(
        &self,
        channel_id: Uuid,
        user_id: Uuid,
        last_read_seq: i64,
        now: DateTime<Utc>,
    ) -> Result<ReadReceiptRecord, InfraError>;

    async fn claim_unpublished_outbox(
        &self,
        limit: usize,
    ) -> Result<Vec<OutboxEventRecord>, InfraError>;

    async fn mark_outbox_published(
        &self,
        ids: &[Uuid],
        now: DateTime<Utc>,
    ) -> Result<(), InfraError>;

    async fn outbox_backlog_stats(&self, now: DateTime<Utc>) -> Result<(u64, u64), InfraError>;
}

// PostgreSQL Implementation (sqlx 0.9)

#[derive(Clone)]
pub struct PgEducationChatRepository {
    pool: PgPool,
}

impl PgEducationChatRepository {
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[derive(FromRow)]
struct CourseRow {
    id: Uuid,
    organization_id: Uuid,
    title: String,
    status: String,
    created_at: DateTime<Utc>,
}

impl From<CourseRow> for CourseRecord {
    fn from(r: CourseRow) -> Self {
        Self {
            id: r.id,
            organization_id: r.organization_id,
            title: r.title,
            status: r.status,
            created_at: r.created_at,
        }
    }
}

#[derive(FromRow)]
struct ClassRow {
    id: Uuid,
    organization_id: Uuid,
    course_id: Uuid,
    title: String,
    instructor_user_id: Option<Uuid>,
    status: String,
    created_at: DateTime<Utc>,
}

impl From<ClassRow> for ClassRecord {
    fn from(r: ClassRow) -> Self {
        Self {
            id: r.id,
            organization_id: r.organization_id,
            course_id: r.course_id,
            title: r.title,
            instructor_user_id: r.instructor_user_id,
            status: r.status,
            created_at: r.created_at,
        }
    }
}

#[derive(FromRow)]
struct EnrollmentRow {
    id: Uuid,
    organization_id: Uuid,
    class_id: Uuid,
    user_id: Uuid,
    membership_id: Uuid,
    status: String,
    created_at: DateTime<Utc>,
}

impl TryFrom<EnrollmentRow> for EnrollmentRecord {
    type Error = InfraError;

    fn try_from(r: EnrollmentRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: r.id,
            organization_id: r.organization_id,
            class_id: r.class_id,
            user_id: r.user_id,
            membership_id: r.membership_id,
            status: EnrollmentStatus::parse(&r.status)?,
            created_at: r.created_at,
        })
    }
}

#[derive(FromRow)]
struct ChannelRow {
    id: Uuid,
    organization_id: Uuid,
    class_id: Option<Uuid>,
    name: String,
    visibility: String,
    last_seq: i64,
    created_at: DateTime<Utc>,
}

impl TryFrom<ChannelRow> for ChannelRecord {
    type Error = InfraError;

    fn try_from(r: ChannelRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: r.id,
            organization_id: r.organization_id,
            class_id: r.class_id,
            name: r.name,
            visibility: ChannelVisibility::parse(&r.visibility)?,
            last_seq: r.last_seq,
            created_at: r.created_at,
        })
    }
}

#[derive(FromRow)]
struct MessageRow {
    id: Uuid,
    organization_id: Uuid,
    channel_id: Uuid,
    seq: i64,
    sender_id: Uuid,
    body: String,
    attachment_asset_id: Option<Uuid>,
    version: i32,
    created_at: DateTime<Utc>,
    edited_at: Option<DateTime<Utc>>,
    deleted_at: Option<DateTime<Utc>>,
}

impl From<MessageRow> for MessageRecord {
    fn from(r: MessageRow) -> Self {
        Self {
            id: r.id,
            organization_id: r.organization_id,
            channel_id: r.channel_id,
            seq: r.seq,
            sender_id: r.sender_id,
            body: r.body,
            attachment_asset_id: r.attachment_asset_id,
            version: r.version,
            created_at: r.created_at,
            edited_at: r.edited_at,
            deleted_at: r.deleted_at,
        }
    }
}

#[derive(FromRow)]
struct ReadReceiptRow {
    channel_id: Uuid,
    user_id: Uuid,
    last_read_seq: i64,
    updated_at: DateTime<Utc>,
}

#[derive(FromRow)]
struct OutboxRow {
    id: Uuid,
    organization_id: Uuid,
    channel_id: Uuid,
    seq: i64,
    event_type: String,
    payload: Value,
    created_at: DateTime<Utc>,
    published_at: Option<DateTime<Utc>>,
}

impl From<OutboxRow> for OutboxEventRecord {
    fn from(r: OutboxRow) -> Self {
        Self {
            id: r.id,
            organization_id: r.organization_id,
            channel_id: r.channel_id,
            seq: r.seq,
            event_type: r.event_type,
            payload: r.payload,
            created_at: r.created_at,
            published_at: r.published_at,
        }
    }
}

#[async_trait]
impl EducationChatRepository for PgEducationChatRepository {
    async fn create_course(&self, org_id: Uuid, title: &str) -> Result<CourseRecord, InfraError> {
        let id = new_id();
        let now = Utc::now();
        let row: CourseRow = sqlx::query_as(
            "INSERT INTO courses (id, organization_id, title, status, created_at)
             VALUES ($1, $2, $3, 'active', $4)
             RETURNING id, organization_id, title, status, created_at",
        )
        .bind(id)
        .bind(org_id)
        .bind(title)
        .bind(now)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.into())
    }

    async fn get_course(
        &self,
        org_id: Uuid,
        course_id: Uuid,
    ) -> Result<Option<CourseRecord>, InfraError> {
        let row: Option<CourseRow> = sqlx::query_as(
            "SELECT id, organization_id, title, status, created_at
             FROM courses WHERE organization_id = $1 AND id = $2",
        )
        .bind(org_id)
        .bind(course_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(Into::into))
    }

    async fn list_courses_cursor(
        &self,
        org_id: Uuid,
        cursor: Option<Uuid>,
        limit: u32,
    ) -> Result<(Vec<CourseRecord>, Option<Uuid>), InfraError> {
        let clamped = i64::from(limit.clamp(1, 100));
        let rows: Vec<CourseRow> = match cursor {
            Some(c) => {
                sqlx::query_as(
                    "SELECT id, organization_id, title, status, created_at
                     FROM courses
                     WHERE organization_id = $1 AND id < $2
                     ORDER BY id DESC LIMIT $3",
                )
                .bind(org_id)
                .bind(c)
                .bind(clamped + 1)
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(
                    "SELECT id, organization_id, title, status, created_at
                     FROM courses
                     WHERE organization_id = $1
                     ORDER BY id DESC LIMIT $2",
                )
                .bind(org_id)
                .bind(clamped + 1)
                .fetch_all(&self.pool)
                .await?
            }
        };

        let mut items: Vec<CourseRecord> = rows.into_iter().map(Into::into).collect();
        let next_cursor = if items.len() > clamped as usize {
            items.pop();
            items.last().map(|c| c.id)
        } else {
            None
        };
        Ok((items, next_cursor))
    }

    async fn create_class(
        &self,
        org_id: Uuid,
        course_id: Uuid,
        title: &str,
        instructor_user_id: Option<Uuid>,
    ) -> Result<ClassRecord, InfraError> {
        let id = new_id();
        let now = Utc::now();
        let row: ClassRow = sqlx::query_as(
            "INSERT INTO classes (id, organization_id, course_id, title, instructor_user_id, status, created_at)
             VALUES ($1, $2, $3, $4, $5, 'active', $6)
             RETURNING id, organization_id, course_id, title, instructor_user_id, status, created_at",
        )
        .bind(id)
        .bind(org_id)
        .bind(course_id)
        .bind(title)
        .bind(instructor_user_id)
        .bind(now)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.into())
    }

    async fn get_class(
        &self,
        org_id: Uuid,
        class_id: Uuid,
    ) -> Result<Option<ClassRecord>, InfraError> {
        let row: Option<ClassRow> = sqlx::query_as(
            "SELECT id, organization_id, course_id, title, instructor_user_id, status, created_at
             FROM classes WHERE organization_id = $1 AND id = $2",
        )
        .bind(org_id)
        .bind(class_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(Into::into))
    }

    async fn list_classes_cursor(
        &self,
        org_id: Uuid,
        cursor: Option<Uuid>,
        limit: u32,
    ) -> Result<(Vec<ClassRecord>, Option<Uuid>), InfraError> {
        let clamped = i64::from(limit.clamp(1, 100));
        let rows: Vec<ClassRow> = match cursor {
            Some(c) => {
                sqlx::query_as(
                    "SELECT id, organization_id, course_id, title, instructor_user_id, status, created_at
                     FROM classes
                     WHERE organization_id = $1 AND id < $2
                     ORDER BY id DESC LIMIT $3",
                )
                .bind(org_id)
                .bind(c)
                .bind(clamped + 1)
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(
                    "SELECT id, organization_id, course_id, title, instructor_user_id, status, created_at
                     FROM classes
                     WHERE organization_id = $1
                     ORDER BY id DESC LIMIT $2",
                )
                .bind(org_id)
                .bind(clamped + 1)
                .fetch_all(&self.pool)
                .await?
            }
        };

        let mut items: Vec<ClassRecord> = rows.into_iter().map(Into::into).collect();
        let next_cursor = if items.len() > clamped as usize {
            items.pop();
            items.last().map(|c| c.id)
        } else {
            None
        };
        Ok((items, next_cursor))
    }

    async fn upsert_enrollment(
        &self,
        org_id: Uuid,
        class_id: Uuid,
        user_id: Uuid,
        membership_id: Uuid,
        status: EnrollmentStatus,
    ) -> Result<EnrollmentRecord, InfraError> {
        let id = new_id();
        let now = Utc::now();
        let row: EnrollmentRow = sqlx::query_as(
            "INSERT INTO enrollments (id, organization_id, class_id, user_id, membership_id, status, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (class_id, user_id)
             DO UPDATE SET status = EXCLUDED.status, membership_id = EXCLUDED.membership_id
             RETURNING id, organization_id, class_id, user_id, membership_id, status, created_at",
        )
        .bind(id)
        .bind(org_id)
        .bind(class_id)
        .bind(user_id)
        .bind(membership_id)
        .bind(status.as_str())
        .bind(now)
        .fetch_one(&self.pool)
        .await?;
        row.try_into()
    }

    async fn is_user_enrolled_active(
        &self,
        org_id: Uuid,
        class_id: Uuid,
        user_id: Uuid,
    ) -> Result<bool, InfraError> {
        let found: Option<(i32,)> = sqlx::query_as(
            "SELECT 1 FROM enrollments
             WHERE organization_id = $1 AND class_id = $2 AND user_id = $3 AND status = 'active'
             LIMIT 1",
        )
        .bind(org_id)
        .bind(class_id)
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(found.is_some())
    }

    async fn list_learner_active_class_titles(
        &self,
        org_id: Uuid,
        learner_user_id: Uuid,
    ) -> Result<(u32, Vec<String>), InfraError> {
        let rows: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT cl.course_id, cl.title
             FROM enrollments e
             JOIN classes cl ON cl.id = e.class_id AND cl.organization_id = e.organization_id
             WHERE e.organization_id = $1 AND e.user_id = $2 AND e.status = 'active'
             ORDER BY cl.created_at ASC",
        )
        .bind(org_id)
        .bind(learner_user_id)
        .fetch_all(&self.pool)
        .await?;

        let distinct_courses: HashSet<Uuid> = rows.iter().map(|(cid, _)| *cid).collect();
        let titles = rows.into_iter().map(|(_, t)| t).collect();
        Ok((u32::try_from(distinct_courses.len()).unwrap_or(0), titles))
    }

    async fn create_channel(
        &self,
        org_id: Uuid,
        class_id: Option<Uuid>,
        name: &str,
        visibility: ChannelVisibility,
        member_pairs: Vec<(Uuid, Uuid)>,
    ) -> Result<ChannelRecord, InfraError> {
        let id = new_id();
        let now = Utc::now();
        let mut tx = self.pool.begin().await?;

        let row: ChannelRow = sqlx::query_as(
            "INSERT INTO channels (id, organization_id, class_id, name, visibility, last_seq, created_at)
             VALUES ($1, $2, $3, $4, $5, 0, $6)
             RETURNING id, organization_id, class_id, name, visibility, last_seq, created_at",
        )
        .bind(id)
        .bind(org_id)
        .bind(class_id)
        .bind(name)
        .bind(visibility.as_str())
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;

        for (user_id, membership_id) in member_pairs {
            sqlx::query(
                "INSERT INTO channel_members (channel_id, organization_id, user_id, membership_id, added_at)
                 VALUES ($1, $2, $3, $4, $5)
                 ON CONFLICT (channel_id, user_id) DO NOTHING",
            )
            .bind(id)
            .bind(org_id)
            .bind(user_id)
            .bind(membership_id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        row.try_into()
    }

    async fn get_channel(&self, channel_id: Uuid) -> Result<Option<ChannelRecord>, InfraError> {
        let row: Option<ChannelRow> = sqlx::query_as(
            "SELECT id, organization_id, class_id, name, visibility, last_seq, created_at
             FROM channels WHERE id = $1",
        )
        .bind(channel_id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(TryInto::try_into).transpose()
    }

    async fn is_channel_member(&self, channel_id: Uuid, user_id: Uuid) -> Result<bool, InfraError> {
        let found: Option<(i32,)> = sqlx::query_as(
            "SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2 LIMIT 1",
        )
        .bind(channel_id)
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(found.is_some())
    }

    async fn append_message_with_outbox(
        &self,
        org_id: Uuid,
        channel_id: Uuid,
        sender_id: Uuid,
        body: &str,
        attachment_asset_id: Option<Uuid>,
        now: DateTime<Utc>,
    ) -> Result<MessageRecord, InfraError> {
        let mut tx = self.pool.begin().await?;
        let seq_row: Option<(i64,)> = sqlx::query_as(
            "UPDATE channels SET last_seq = last_seq + 1
             WHERE id = $1 AND organization_id = $2
             RETURNING last_seq",
        )
        .bind(channel_id)
        .bind(org_id)
        .fetch_optional(&mut *tx)
        .await?;

        let Some((seq,)) = seq_row else {
            return Err(DomainError::NotFound("channel").into());
        };

        let msg_id = new_id();
        let msg_row: MessageRow = sqlx::query_as(
            "INSERT INTO messages
             (id, organization_id, channel_id, seq, sender_id, body, attachment_asset_id, version, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, 1, $8)
             RETURNING id, organization_id, channel_id, seq, sender_id, body, attachment_asset_id, version, created_at, edited_at, deleted_at",
        )
        .bind(msg_id)
        .bind(org_id)
        .bind(channel_id)
        .bind(seq)
        .bind(sender_id)
        .bind(body)
        .bind(attachment_asset_id)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;

        let payload = json!({
            "message_id": msg_id,
            "sender_id": sender_id,
            "body": body,
            "attachment_asset_id": attachment_asset_id,
            "version": 1,
        });
        sqlx::query(
            "INSERT INTO outbox_events (id, organization_id, channel_id, seq, event_type, payload, created_at)
             VALUES ($1, $2, $3, $4, 'message.created', $5, $6)",
        )
        .bind(new_id())
        .bind(org_id)
        .bind(channel_id)
        .bind(seq)
        .bind(payload)
        .bind(now)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(msg_row.into())
    }

    async fn get_message(&self, message_id: Uuid) -> Result<Option<MessageRecord>, InfraError> {
        let row: Option<MessageRow> = sqlx::query_as(
            "SELECT id, organization_id, channel_id, seq, sender_id, body, attachment_asset_id, version, created_at, edited_at, deleted_at
             FROM messages WHERE id = $1",
        )
        .bind(message_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(Into::into))
    }

    async fn edit_message_with_outbox(
        &self,
        message_id: Uuid,
        actor_id: Uuid,
        is_org_admin: bool,
        new_body: &str,
        expected_version: i32,
        now: DateTime<Utc>,
    ) -> Result<MessageRecord, InfraError> {
        let mut tx = self.pool.begin().await?;
        let existing: Option<MessageRow> = sqlx::query_as(
            "SELECT id, organization_id, channel_id, seq, sender_id, body, attachment_asset_id, version, created_at, edited_at, deleted_at
             FROM messages WHERE id = $1 FOR UPDATE",
        )
        .bind(message_id)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(msg) = existing else {
            return Err(DomainError::NotFound("message").into());
        };
        if msg.sender_id != actor_id && !is_org_admin {
            return Err(DomainError::Forbidden("only sender or org admin can edit").into());
        }
        if msg.deleted_at.is_some() {
            return Err(DomainError::Conflict("deleted message cannot be edited").into());
        }
        if msg.version != expected_version {
            return Err(DomainError::Conflict("message version conflict").into());
        }

        let updated: MessageRow = sqlx::query_as(
            "UPDATE messages
             SET body = $2, version = version + 1, edited_at = $3
             WHERE id = $1
             RETURNING id, organization_id, channel_id, seq, sender_id, body, attachment_asset_id, version, created_at, edited_at, deleted_at",
        )
        .bind(message_id)
        .bind(new_body)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;

        let (event_seq,): (i64,) = sqlx::query_as(
            "UPDATE channels SET last_seq = last_seq + 1 WHERE id = $1 RETURNING last_seq",
        )
        .bind(updated.channel_id)
        .fetch_one(&mut *tx)
        .await?;

        let payload = json!({
            "message_id": updated.id,
            "message_seq": updated.seq,
            "body": updated.body,
            "version": updated.version,
        });
        sqlx::query(
            "INSERT INTO outbox_events (id, organization_id, channel_id, seq, event_type, payload, created_at)
             VALUES ($1, $2, $3, $4, 'message.updated', $5, $6)",
        )
        .bind(new_id())
        .bind(updated.organization_id)
        .bind(updated.channel_id)
        .bind(event_seq)
        .bind(payload)
        .bind(now)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(updated.into())
    }

    async fn delete_message_with_outbox(
        &self,
        message_id: Uuid,
        actor_id: Uuid,
        is_org_admin: bool,
        now: DateTime<Utc>,
    ) -> Result<MessageRecord, InfraError> {
        let mut tx = self.pool.begin().await?;
        let existing: Option<MessageRow> = sqlx::query_as(
            "SELECT id, organization_id, channel_id, seq, sender_id, body, attachment_asset_id, version, created_at, edited_at, deleted_at
             FROM messages WHERE id = $1 FOR UPDATE",
        )
        .bind(message_id)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(msg) = existing else {
            return Err(DomainError::NotFound("message").into());
        };
        if msg.sender_id != actor_id && !is_org_admin {
            return Err(DomainError::Forbidden("only sender or org admin can delete").into());
        }
        if msg.deleted_at.is_some() {
            return Ok(msg.into());
        }

        let updated: MessageRow = sqlx::query_as(
            "UPDATE messages
             SET body = '[deleted]', attachment_asset_id = NULL, version = version + 1, deleted_at = $2
             WHERE id = $1
             RETURNING id, organization_id, channel_id, seq, sender_id, body, attachment_asset_id, version, created_at, edited_at, deleted_at",
        )
        .bind(message_id)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;

        let (event_seq,): (i64,) = sqlx::query_as(
            "UPDATE channels SET last_seq = last_seq + 1 WHERE id = $1 RETURNING last_seq",
        )
        .bind(updated.channel_id)
        .fetch_one(&mut *tx)
        .await?;

        let payload = json!({
            "message_id": updated.id,
            "message_seq": updated.seq,
            "version": updated.version,
        });
        sqlx::query(
            "INSERT INTO outbox_events (id, organization_id, channel_id, seq, event_type, payload, created_at)
             VALUES ($1, $2, $3, $4, 'message.deleted', $5, $6)",
        )
        .bind(new_id())
        .bind(updated.organization_id)
        .bind(updated.channel_id)
        .bind(event_seq)
        .bind(payload)
        .bind(now)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(updated.into())
    }

    async fn list_messages(
        &self,
        channel_id: Uuid,
        before_seq: Option<i64>,
        after_seq: Option<i64>,
        limit: u32,
    ) -> Result<Vec<MessageRecord>, InfraError> {
        let clamped = i64::from(limit.clamp(1, 100));
        if let Some(after) = after_seq {
            let rows: Vec<MessageRow> = sqlx::query_as(
                "SELECT id, organization_id, channel_id, seq, sender_id, body, attachment_asset_id, version, created_at, edited_at, deleted_at
                 FROM messages
                 WHERE channel_id = $1 AND seq > $2
                 ORDER BY seq ASC LIMIT $3",
            )
            .bind(channel_id)
            .bind(after)
            .bind(clamped)
            .fetch_all(&self.pool)
            .await?;
            return Ok(rows.into_iter().map(Into::into).collect());
        }

        let mut rows: Vec<MessageRow> = match before_seq {
            Some(before) => {
                sqlx::query_as(
                    "SELECT id, organization_id, channel_id, seq, sender_id, body, attachment_asset_id, version, created_at, edited_at, deleted_at
                     FROM messages
                     WHERE channel_id = $1 AND seq < $2
                     ORDER BY seq DESC LIMIT $3",
                )
                .bind(channel_id)
                .bind(before)
                .bind(clamped)
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(
                    "SELECT id, organization_id, channel_id, seq, sender_id, body, attachment_asset_id, version, created_at, edited_at, deleted_at
                     FROM messages
                     WHERE channel_id = $1
                     ORDER BY seq DESC LIMIT $2",
                )
                .bind(channel_id)
                .bind(clamped)
                .fetch_all(&self.pool)
                .await?
            }
        };
        rows.reverse();
        Ok(rows.into_iter().map(Into::into).collect())
    }

    async fn update_read_receipt_monotonic(
        &self,
        channel_id: Uuid,
        user_id: Uuid,
        last_read_seq: i64,
        now: DateTime<Utc>,
    ) -> Result<ReadReceiptRecord, InfraError> {
        let row: ReadReceiptRow = sqlx::query_as(
            "INSERT INTO message_receipts (channel_id, user_id, last_read_seq, updated_at)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (channel_id, user_id)
             DO UPDATE SET
                 last_read_seq = GREATEST(message_receipts.last_read_seq, EXCLUDED.last_read_seq),
                 updated_at = EXCLUDED.updated_at
             RETURNING channel_id, user_id, last_read_seq, updated_at",
        )
        .bind(channel_id)
        .bind(user_id)
        .bind(last_read_seq)
        .bind(now)
        .fetch_one(&self.pool)
        .await?;

        Ok(ReadReceiptRecord {
            channel_id: row.channel_id,
            user_id: row.user_id,
            last_read_seq: row.last_read_seq,
            updated_at: row.updated_at,
        })
    }

    async fn claim_unpublished_outbox(
        &self,
        limit: usize,
    ) -> Result<Vec<OutboxEventRecord>, InfraError> {
        let lim = i64::try_from(limit.clamp(1, 500)).unwrap_or(100);
        let rows: Vec<OutboxRow> = sqlx::query_as(
            "SELECT id, organization_id, channel_id, seq, event_type, payload, created_at, published_at
             FROM outbox_events
             WHERE published_at IS NULL
             ORDER BY created_at ASC, id ASC
             LIMIT $1",
        )
        .bind(lim)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    async fn mark_outbox_published(
        &self,
        ids: &[Uuid],
        now: DateTime<Utc>,
    ) -> Result<(), InfraError> {
        if ids.is_empty() {
            return Ok(());
        }
        sqlx::query(
            "UPDATE outbox_events SET published_at = $2 WHERE id = ANY($1) AND published_at IS NULL",
        )
        .bind(ids)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn outbox_backlog_stats(&self, now: DateTime<Utc>) -> Result<(u64, u64), InfraError> {
        let row: (i64, Option<DateTime<Utc>>) = sqlx::query_as(
            "SELECT COUNT(*), MIN(created_at) FROM outbox_events WHERE published_at IS NULL",
        )
        .fetch_one(&self.pool)
        .await?;
        let count = u64::try_from(row.0.max(0)).unwrap_or(0);
        let oldest_ms = row
            .1
            .map(|t| (now - t).num_milliseconds().max(0) as u64)
            .unwrap_or(0);
        Ok((count, oldest_ms))
    }
}

// In-Memory Parity Implementation

#[derive(Default)]
struct MemoryEduChatState {
    courses: HashMap<Uuid, CourseRecord>,
    classes: HashMap<Uuid, ClassRecord>,
    enrollments: HashMap<(Uuid, Uuid), EnrollmentRecord>,
    channels: HashMap<Uuid, ChannelRecord>,
    channel_members: HashSet<(Uuid, Uuid)>,
    messages: HashMap<Uuid, MessageRecord>,
    receipts: HashMap<(Uuid, Uuid), ReadReceiptRecord>,
    outbox: Vec<OutboxEventRecord>,
}

#[derive(Clone, Default)]
pub struct InMemoryEducationChatRepository {
    state: Arc<RwLock<MemoryEduChatState>>,
}

impl InMemoryEducationChatRepository {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl EducationChatRepository for InMemoryEducationChatRepository {
    async fn create_course(&self, org_id: Uuid, title: &str) -> Result<CourseRecord, InfraError> {
        let mut guard = self.state.write().await;
        let rec = CourseRecord {
            id: new_id(),
            organization_id: org_id,
            title: title.trim().to_owned(),
            status: "active".to_owned(),
            created_at: Utc::now(),
        };
        guard.courses.insert(rec.id, rec.clone());
        Ok(rec)
    }

    async fn get_course(
        &self,
        org_id: Uuid,
        course_id: Uuid,
    ) -> Result<Option<CourseRecord>, InfraError> {
        let guard = self.state.read().await;
        Ok(guard
            .courses
            .get(&course_id)
            .filter(|c| c.organization_id == org_id)
            .cloned())
    }

    async fn list_courses_cursor(
        &self,
        org_id: Uuid,
        cursor: Option<Uuid>,
        limit: u32,
    ) -> Result<(Vec<CourseRecord>, Option<Uuid>), InfraError> {
        let guard = self.state.read().await;
        let clamped = limit.clamp(1, 100) as usize;
        let mut items: Vec<CourseRecord> = guard
            .courses
            .values()
            .filter(|c| c.organization_id == org_id && cursor.is_none_or(|cur| c.id < cur))
            .cloned()
            .collect();
        items.sort_by(|a, b| b.id.cmp(&a.id));
        let next_cursor = if items.len() > clamped {
            items.truncate(clamped);
            items.last().map(|c| c.id)
        } else {
            None
        };
        Ok((items, next_cursor))
    }

    async fn create_class(
        &self,
        org_id: Uuid,
        course_id: Uuid,
        title: &str,
        instructor_user_id: Option<Uuid>,
    ) -> Result<ClassRecord, InfraError> {
        let mut guard = self.state.write().await;
        let course_ok = guard
            .courses
            .get(&course_id)
            .is_some_and(|c| c.organization_id == org_id);
        if !course_ok {
            return Err(DomainError::NotFound("course").into());
        }
        let rec = ClassRecord {
            id: new_id(),
            organization_id: org_id,
            course_id,
            title: title.trim().to_owned(),
            instructor_user_id,
            status: "active".to_owned(),
            created_at: Utc::now(),
        };
        guard.classes.insert(rec.id, rec.clone());
        Ok(rec)
    }

    async fn get_class(
        &self,
        org_id: Uuid,
        class_id: Uuid,
    ) -> Result<Option<ClassRecord>, InfraError> {
        let guard = self.state.read().await;
        Ok(guard
            .classes
            .get(&class_id)
            .filter(|c| c.organization_id == org_id)
            .cloned())
    }

    async fn list_classes_cursor(
        &self,
        org_id: Uuid,
        cursor: Option<Uuid>,
        limit: u32,
    ) -> Result<(Vec<ClassRecord>, Option<Uuid>), InfraError> {
        let guard = self.state.read().await;
        let clamped = limit.clamp(1, 100) as usize;
        let mut items: Vec<ClassRecord> = guard
            .classes
            .values()
            .filter(|c| c.organization_id == org_id && cursor.is_none_or(|cur| c.id < cur))
            .cloned()
            .collect();
        items.sort_by(|a, b| b.id.cmp(&a.id));
        let next_cursor = if items.len() > clamped {
            items.truncate(clamped);
            items.last().map(|c| c.id)
        } else {
            None
        };
        Ok((items, next_cursor))
    }

    async fn upsert_enrollment(
        &self,
        org_id: Uuid,
        class_id: Uuid,
        user_id: Uuid,
        membership_id: Uuid,
        status: EnrollmentStatus,
    ) -> Result<EnrollmentRecord, InfraError> {
        let mut guard = self.state.write().await;
        let class_ok = guard
            .classes
            .get(&class_id)
            .is_some_and(|c| c.organization_id == org_id);
        if !class_ok {
            return Err(DomainError::NotFound("class").into());
        }
        let rec = guard
            .enrollments
            .entry((class_id, user_id))
            .and_modify(|e| {
                e.status = status;
                e.membership_id = membership_id;
            })
            .or_insert_with(|| EnrollmentRecord {
                id: new_id(),
                organization_id: org_id,
                class_id,
                user_id,
                membership_id,
                status,
                created_at: Utc::now(),
            })
            .clone();
        Ok(rec)
    }

    async fn is_user_enrolled_active(
        &self,
        org_id: Uuid,
        class_id: Uuid,
        user_id: Uuid,
    ) -> Result<bool, InfraError> {
        let guard = self.state.read().await;
        Ok(guard
            .enrollments
            .get(&(class_id, user_id))
            .is_some_and(|e| e.organization_id == org_id && e.status == EnrollmentStatus::Active))
    }

    async fn list_learner_active_class_titles(
        &self,
        org_id: Uuid,
        learner_user_id: Uuid,
    ) -> Result<(u32, Vec<String>), InfraError> {
        let guard = self.state.read().await;
        let mut courses = HashSet::new();
        let mut classes = Vec::new();
        for enr in guard.enrollments.values() {
            if enr.organization_id == org_id
                && enr.user_id == learner_user_id
                && enr.status == EnrollmentStatus::Active
                && let Some(cls) = guard.classes.get(&enr.class_id)
            {
                courses.insert(cls.course_id);
                classes.push(cls.title.clone());
            }
        }
        Ok((u32::try_from(courses.len()).unwrap_or(0), classes))
    }

    async fn create_channel(
        &self,
        org_id: Uuid,
        class_id: Option<Uuid>,
        name: &str,
        visibility: ChannelVisibility,
        member_pairs: Vec<(Uuid, Uuid)>,
    ) -> Result<ChannelRecord, InfraError> {
        let mut guard = self.state.write().await;
        if let Some(cid) = class_id {
            let class_ok = guard
                .classes
                .get(&cid)
                .is_some_and(|c| c.organization_id == org_id);
            if !class_ok {
                return Err(DomainError::NotFound("class").into());
            }
        }
        let rec = ChannelRecord {
            id: new_id(),
            organization_id: org_id,
            class_id,
            name: name.trim().to_owned(),
            visibility,
            last_seq: 0,
            created_at: Utc::now(),
        };
        guard.channels.insert(rec.id, rec.clone());
        for (uid, _) in member_pairs {
            guard.channel_members.insert((rec.id, uid));
        }
        Ok(rec)
    }

    async fn get_channel(&self, channel_id: Uuid) -> Result<Option<ChannelRecord>, InfraError> {
        let guard = self.state.read().await;
        Ok(guard.channels.get(&channel_id).cloned())
    }

    async fn is_channel_member(&self, channel_id: Uuid, user_id: Uuid) -> Result<bool, InfraError> {
        let guard = self.state.read().await;
        Ok(guard.channel_members.contains(&(channel_id, user_id)))
    }

    async fn append_message_with_outbox(
        &self,
        org_id: Uuid,
        channel_id: Uuid,
        sender_id: Uuid,
        body: &str,
        attachment_asset_id: Option<Uuid>,
        now: DateTime<Utc>,
    ) -> Result<MessageRecord, InfraError> {
        let mut guard = self.state.write().await;
        let seq = {
            let chan = guard
                .channels
                .get_mut(&channel_id)
                .filter(|c| c.organization_id == org_id)
                .ok_or(DomainError::NotFound("channel"))?;
            chan.last_seq += 1;
            chan.last_seq
        };

        let msg = MessageRecord {
            id: new_id(),
            organization_id: org_id,
            channel_id,
            seq,
            sender_id,
            body: body.to_owned(),
            attachment_asset_id,
            version: 1,
            created_at: now,
            edited_at: None,
            deleted_at: None,
        };
        guard.messages.insert(msg.id, msg.clone());
        guard.outbox.push(OutboxEventRecord {
            id: new_id(),
            organization_id: org_id,
            channel_id,
            seq,
            event_type: "message.created".to_owned(),
            payload: json!({
                "message_id": msg.id,
                "sender_id": sender_id,
                "body": body,
                "attachment_asset_id": attachment_asset_id,
                "version": 1,
            }),
            created_at: now,
            published_at: None,
        });
        Ok(msg)
    }

    async fn get_message(&self, message_id: Uuid) -> Result<Option<MessageRecord>, InfraError> {
        let guard = self.state.read().await;
        Ok(guard.messages.get(&message_id).cloned())
    }

    async fn edit_message_with_outbox(
        &self,
        message_id: Uuid,
        actor_id: Uuid,
        is_org_admin: bool,
        new_body: &str,
        expected_version: i32,
        now: DateTime<Utc>,
    ) -> Result<MessageRecord, InfraError> {
        let mut guard = self.state.write().await;
        let updated = {
            let msg = guard
                .messages
                .get_mut(&message_id)
                .ok_or(DomainError::NotFound("message"))?;
            if msg.sender_id != actor_id && !is_org_admin {
                return Err(DomainError::Forbidden("only sender or org admin can edit").into());
            }
            if msg.deleted_at.is_some() {
                return Err(DomainError::Conflict("deleted message cannot be edited").into());
            }
            if msg.version != expected_version {
                return Err(DomainError::Conflict("message version conflict").into());
            }
            msg.body = new_body.to_owned();
            msg.version += 1;
            msg.edited_at = Some(now);
            msg.clone()
        };

        let event_seq = {
            let chan = guard
                .channels
                .get_mut(&updated.channel_id)
                .ok_or(DomainError::NotFound("channel"))?;
            chan.last_seq += 1;
            chan.last_seq
        };

        guard.outbox.push(OutboxEventRecord {
            id: new_id(),
            organization_id: updated.organization_id,
            channel_id: updated.channel_id,
            seq: event_seq,
            event_type: "message.updated".to_owned(),
            payload: json!({
                "message_id": updated.id,
                "message_seq": updated.seq,
                "body": updated.body,
                "version": updated.version,
            }),
            created_at: now,
            published_at: None,
        });
        Ok(updated)
    }

    async fn delete_message_with_outbox(
        &self,
        message_id: Uuid,
        actor_id: Uuid,
        is_org_admin: bool,
        now: DateTime<Utc>,
    ) -> Result<MessageRecord, InfraError> {
        let mut guard = self.state.write().await;
        let updated = {
            let msg = guard
                .messages
                .get_mut(&message_id)
                .ok_or(DomainError::NotFound("message"))?;
            if msg.sender_id != actor_id && !is_org_admin {
                return Err(DomainError::Forbidden("only sender or org admin can delete").into());
            }
            if msg.deleted_at.is_some() {
                return Ok(msg.clone());
            }
            msg.body = "[deleted]".to_owned();
            msg.attachment_asset_id = None;
            msg.version += 1;
            msg.deleted_at = Some(now);
            msg.clone()
        };

        let event_seq = {
            let chan = guard
                .channels
                .get_mut(&updated.channel_id)
                .ok_or(DomainError::NotFound("channel"))?;
            chan.last_seq += 1;
            chan.last_seq
        };

        guard.outbox.push(OutboxEventRecord {
            id: new_id(),
            organization_id: updated.organization_id,
            channel_id: updated.channel_id,
            seq: event_seq,
            event_type: "message.deleted".to_owned(),
            payload: json!({
                "message_id": updated.id,
                "message_seq": updated.seq,
                "version": updated.version,
            }),
            created_at: now,
            published_at: None,
        });
        Ok(updated)
    }

    async fn list_messages(
        &self,
        channel_id: Uuid,
        before_seq: Option<i64>,
        after_seq: Option<i64>,
        limit: u32,
    ) -> Result<Vec<MessageRecord>, InfraError> {
        let guard = self.state.read().await;
        let clamped = limit.clamp(1, 100) as usize;

        if let Some(after) = after_seq {
            let mut items: Vec<MessageRecord> = guard
                .messages
                .values()
                .filter(|m| m.channel_id == channel_id && m.seq > after)
                .cloned()
                .collect();
            items.sort_by_key(|m| m.seq);
            items.truncate(clamped);
            return Ok(items);
        }

        let mut items: Vec<MessageRecord> = guard
            .messages
            .values()
            .filter(|m| m.channel_id == channel_id && before_seq.is_none_or(|b| m.seq < b))
            .cloned()
            .collect();
        items.sort_by(|a, b| b.seq.cmp(&a.seq));
        items.truncate(clamped);
        items.reverse();
        Ok(items)
    }

    async fn update_read_receipt_monotonic(
        &self,
        channel_id: Uuid,
        user_id: Uuid,
        last_read_seq: i64,
        now: DateTime<Utc>,
    ) -> Result<ReadReceiptRecord, InfraError> {
        let mut guard = self.state.write().await;
        let rec = guard
            .receipts
            .entry((channel_id, user_id))
            .and_modify(|r| {
                if last_read_seq > r.last_read_seq {
                    r.last_read_seq = last_read_seq;
                }
                r.updated_at = now;
            })
            .or_insert_with(|| ReadReceiptRecord {
                channel_id,
                user_id,
                last_read_seq: last_read_seq.max(0),
                updated_at: now,
            })
            .clone();
        Ok(rec)
    }

    async fn claim_unpublished_outbox(
        &self,
        limit: usize,
    ) -> Result<Vec<OutboxEventRecord>, InfraError> {
        let guard = self.state.read().await;
        let items: Vec<OutboxEventRecord> = guard
            .outbox
            .iter()
            .filter(|e| e.published_at.is_none())
            .take(limit.clamp(1, 500))
            .cloned()
            .collect();
        Ok(items)
    }

    async fn mark_outbox_published(
        &self,
        ids: &[Uuid],
        now: DateTime<Utc>,
    ) -> Result<(), InfraError> {
        let set: HashSet<Uuid> = ids.iter().copied().collect();
        let mut guard = self.state.write().await;
        for ev in &mut guard.outbox {
            if set.contains(&ev.id) && ev.published_at.is_none() {
                ev.published_at = Some(now);
            }
        }
        Ok(())
    }

    async fn outbox_backlog_stats(&self, now: DateTime<Utc>) -> Result<(u64, u64), InfraError> {
        let guard = self.state.read().await;
        let mut count = 0u64;
        let mut oldest: Option<DateTime<Utc>> = None;
        for ev in &guard.outbox {
            if ev.published_at.is_none() {
                count += 1;
                oldest = Some(match oldest {
                    Some(prev) => prev.min(ev.created_at),
                    None => ev.created_at,
                });
            }
        }
        let oldest_ms = oldest
            .map(|t| (now - t).num_milliseconds().max(0) as u64)
            .unwrap_or(0);
        Ok((count, oldest_ms))
    }
}
