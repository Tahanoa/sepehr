// Author: ahura
use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{FromRow, PgPool};
use tokio::sync::RwLock;
use uuid::Uuid;

use stt_be_domain::error::DomainError;
use stt_be_domain::ids::new_id;
use stt_be_domain::media_fsm::AssetState;

use crate::error::InfraError;

#[derive(Debug, Clone)]
pub struct AssetRecord {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub owner_user_id: Uuid,
    pub class_id: Option<Uuid>,
    pub filename: String,
    pub declared_mime: String,
    pub declared_size_bytes: i64,
    pub reserved_quota_bytes: i64,
    pub expected_sha256: String,
    pub raw_object_key: String,
    pub upload_id: String,
    pub status: AssetState,
    pub pipeline_version: i32,
    pub published_prefix: Option<String>,
    pub rejection_code: Option<String>,
    pub expires_upload_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct AssetVariantRecord {
    pub id: Uuid,
    pub asset_id: Uuid,
    pub variant_kind: String,
    pub object_key: String,
    pub metadata: Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct NewAssetInput {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub owner_user_id: Uuid,
    pub class_id: Option<Uuid>,
    pub filename: String,
    pub declared_mime: String,
    pub declared_size_bytes: i64,
    pub expected_sha256: String,
    pub raw_object_key: String,
    pub upload_id: String,
    pub expires_upload_at: DateTime<Utc>,
}

pub fn parse_asset_state(value: &str) -> Result<AssetState, InfraError> {
    match value {
        "created" => Ok(AssetState::Created),
        "uploading" => Ok(AssetState::Uploading),
        "inspecting" => Ok(AssetState::Inspecting),
        "queued" => Ok(AssetState::Queued),
        "processing" => Ok(AssetState::Processing),
        "ready" => Ok(AssetState::Ready),
        "failed" => Ok(AssetState::Failed),
        "rejected" => Ok(AssetState::Rejected),
        "deleted" => Ok(AssetState::Deleted),
        _ => Err(DomainError::InvalidInput("unknown asset status".into()).into()),
    }
}

#[async_trait]
pub trait MediaAssetRepository: Send + Sync {
    async fn create_uploading_asset(&self, input: NewAssetInput)
    -> Result<AssetRecord, InfraError>;

    async fn get_asset(&self, asset_id: Uuid) -> Result<Option<AssetRecord>, InfraError>;

    async fn get_asset_in_org(
        &self,
        org_id: Uuid,
        asset_id: Uuid,
    ) -> Result<Option<AssetRecord>, InfraError>;

    async fn transition_asset_status(
        &self,
        asset_id: Uuid,
        next: AssetState,
        now: DateTime<Utc>,
    ) -> Result<AssetRecord, InfraError>;

    async fn mark_asset_ready(
        &self,
        asset_id: Uuid,
        published_prefix: &str,
        variants: Vec<(String, String, Value)>,
        now: DateTime<Utc>,
    ) -> Result<AssetRecord, InfraError>;

    async fn mark_asset_rejected(
        &self,
        asset_id: Uuid,
        rejection_code: &str,
        now: DateTime<Utc>,
    ) -> Result<(AssetRecord, i64), InfraError>;

    async fn reclaim_abandoned_uploads(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<AssetRecord>, InfraError>;

    async fn list_variants(&self, asset_id: Uuid) -> Result<Vec<AssetVariantRecord>, InfraError>;
}

// PostgreSQL Implementation (sqlx 0.9)

#[derive(Clone)]
pub struct PgMediaAssetRepository {
    pool: PgPool,
}

impl PgMediaAssetRepository {
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[derive(FromRow)]
struct AssetRow {
    id: Uuid,
    organization_id: Uuid,
    owner_user_id: Uuid,
    class_id: Option<Uuid>,
    filename: String,
    declared_mime: String,
    declared_size_bytes: i64,
    reserved_quota_bytes: i64,
    expected_sha256: String,
    raw_object_key: String,
    upload_id: String,
    status: String,
    pipeline_version: i32,
    published_prefix: Option<String>,
    rejection_code: Option<String>,
    expires_upload_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl TryFrom<AssetRow> for AssetRecord {
    type Error = InfraError;

    fn try_from(r: AssetRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: r.id,
            organization_id: r.organization_id,
            owner_user_id: r.owner_user_id,
            class_id: r.class_id,
            filename: r.filename,
            declared_mime: r.declared_mime,
            declared_size_bytes: r.declared_size_bytes,
            reserved_quota_bytes: r.reserved_quota_bytes,
            expected_sha256: r.expected_sha256,
            raw_object_key: r.raw_object_key,
            upload_id: r.upload_id,
            status: parse_asset_state(&r.status)?,
            pipeline_version: r.pipeline_version,
            published_prefix: r.published_prefix,
            rejection_code: r.rejection_code,
            expires_upload_at: r.expires_upload_at,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(FromRow)]
struct VariantRow {
    id: Uuid,
    asset_id: Uuid,
    variant_kind: String,
    object_key: String,
    metadata: Value,
    created_at: DateTime<Utc>,
}

#[async_trait]
impl MediaAssetRepository for PgMediaAssetRepository {
    async fn create_uploading_asset(
        &self,
        input: NewAssetInput,
    ) -> Result<AssetRecord, InfraError> {
        let now = Utc::now();
        let row: AssetRow = sqlx::query_as(
            "INSERT INTO assets
             (id, organization_id, owner_user_id, class_id, filename, declared_mime, declared_size_bytes,
              reserved_quota_bytes, expected_sha256, raw_object_key, upload_id, status, pipeline_version,
              expires_upload_at, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $7, $8, $9, $10, 'uploading', 1, $11, $12, $12)
             RETURNING id, organization_id, owner_user_id, class_id, filename, declared_mime, declared_size_bytes,
                       reserved_quota_bytes, expected_sha256, raw_object_key, upload_id, status, pipeline_version,
                       published_prefix, rejection_code, expires_upload_at, created_at, updated_at",
        )
        .bind(input.id)
        .bind(input.organization_id)
        .bind(input.owner_user_id)
        .bind(input.class_id)
        .bind(input.filename)
        .bind(input.declared_mime)
        .bind(input.declared_size_bytes)
        .bind(input.expected_sha256)
        .bind(input.raw_object_key)
        .bind(input.upload_id)
        .bind(input.expires_upload_at)
        .bind(now)
        .fetch_one(&self.pool)
        .await?;
        row.try_into()
    }

    async fn get_asset(&self, asset_id: Uuid) -> Result<Option<AssetRecord>, InfraError> {
        let row: Option<AssetRow> = sqlx::query_as(
            "SELECT id, organization_id, owner_user_id, class_id, filename, declared_mime, declared_size_bytes,
                    reserved_quota_bytes, expected_sha256, raw_object_key, upload_id, status, pipeline_version,
                    published_prefix, rejection_code, expires_upload_at, created_at, updated_at
             FROM assets WHERE id = $1",
        )
        .bind(asset_id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(TryInto::try_into).transpose()
    }

    async fn get_asset_in_org(
        &self,
        org_id: Uuid,
        asset_id: Uuid,
    ) -> Result<Option<AssetRecord>, InfraError> {
        let row: Option<AssetRow> = sqlx::query_as(
            "SELECT id, organization_id, owner_user_id, class_id, filename, declared_mime, declared_size_bytes,
                    reserved_quota_bytes, expected_sha256, raw_object_key, upload_id, status, pipeline_version,
                    published_prefix, rejection_code, expires_upload_at, created_at, updated_at
             FROM assets WHERE organization_id = $1 AND id = $2",
        )
        .bind(org_id)
        .bind(asset_id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(TryInto::try_into).transpose()
    }

    async fn transition_asset_status(
        &self,
        asset_id: Uuid,
        next: AssetState,
        now: DateTime<Utc>,
    ) -> Result<AssetRecord, InfraError> {
        let mut tx = self.pool.begin().await?;
        let current_row: Option<AssetRow> = sqlx::query_as(
            "SELECT id, organization_id, owner_user_id, class_id, filename, declared_mime, declared_size_bytes,
                    reserved_quota_bytes, expected_sha256, raw_object_key, upload_id, status, pipeline_version,
                    published_prefix, rejection_code, expires_upload_at, created_at, updated_at
             FROM assets WHERE id = $1 FOR UPDATE",
        )
        .bind(asset_id)
        .fetch_optional(&mut *tx)
        .await?;

        let current = current_row
            .ok_or(DomainError::NotFound("asset"))?
            .try_into()
            .map(|r: AssetRecord| r)?;
        let validated = current.status.transition(next)?;

        let updated: AssetRow = sqlx::query_as(
            "UPDATE assets SET status = $2, updated_at = $3 WHERE id = $1
             RETURNING id, organization_id, owner_user_id, class_id, filename, declared_mime, declared_size_bytes,
                       reserved_quota_bytes, expected_sha256, raw_object_key, upload_id, status, pipeline_version,
                       published_prefix, rejection_code, expires_upload_at, created_at, updated_at",
        )
        .bind(asset_id)
        .bind(validated.as_str())
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        updated.try_into()
    }

    async fn mark_asset_ready(
        &self,
        asset_id: Uuid,
        published_prefix: &str,
        variants: Vec<(String, String, Value)>,
        now: DateTime<Utc>,
    ) -> Result<AssetRecord, InfraError> {
        let mut tx = self.pool.begin().await?;
        let current_row: Option<AssetRow> = sqlx::query_as(
            "SELECT id, organization_id, owner_user_id, class_id, filename, declared_mime, declared_size_bytes,
                    reserved_quota_bytes, expected_sha256, raw_object_key, upload_id, status, pipeline_version,
                    published_prefix, rejection_code, expires_upload_at, created_at, updated_at
             FROM assets WHERE id = $1 FOR UPDATE",
        )
        .bind(asset_id)
        .fetch_optional(&mut *tx)
        .await?;

        let current: AssetRecord = current_row
            .ok_or(DomainError::NotFound("asset"))?
            .try_into()?;
        current.status.transition(AssetState::Ready)?;

        for (kind, object_key, metadata) in variants {
            sqlx::query(
                "INSERT INTO asset_variants (id, asset_id, variant_kind, object_key, metadata, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (asset_id, variant_kind)
                 DO UPDATE SET object_key = EXCLUDED.object_key, metadata = EXCLUDED.metadata",
            )
            .bind(new_id())
            .bind(asset_id)
            .bind(kind)
            .bind(object_key)
            .bind(metadata)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }

        let updated: AssetRow = sqlx::query_as(
            "UPDATE assets
             SET status = 'ready', published_prefix = $2, rejection_code = NULL, updated_at = $3
             WHERE id = $1
             RETURNING id, organization_id, owner_user_id, class_id, filename, declared_mime, declared_size_bytes,
                       reserved_quota_bytes, expected_sha256, raw_object_key, upload_id, status, pipeline_version,
                       published_prefix, rejection_code, expires_upload_at, created_at, updated_at",
        )
        .bind(asset_id)
        .bind(published_prefix)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        updated.try_into()
    }

    async fn mark_asset_rejected(
        &self,
        asset_id: Uuid,
        rejection_code: &str,
        now: DateTime<Utc>,
    ) -> Result<(AssetRecord, i64), InfraError> {
        let mut tx = self.pool.begin().await?;
        let current_row: Option<AssetRow> = sqlx::query_as(
            "SELECT id, organization_id, owner_user_id, class_id, filename, declared_mime, declared_size_bytes,
                    reserved_quota_bytes, expected_sha256, raw_object_key, upload_id, status, pipeline_version,
                    published_prefix, rejection_code, expires_upload_at, created_at, updated_at
             FROM assets WHERE id = $1 FOR UPDATE",
        )
        .bind(asset_id)
        .fetch_optional(&mut *tx)
        .await?;

        let current: AssetRecord = current_row
            .ok_or(DomainError::NotFound("asset"))?
            .try_into()?;
        current.status.transition(AssetState::Rejected)?;
        let released = current.reserved_quota_bytes;

        let updated: AssetRow = sqlx::query_as(
            "UPDATE assets
             SET status = 'rejected', rejection_code = $2, reserved_quota_bytes = 0, updated_at = $3
             WHERE id = $1
             RETURNING id, organization_id, owner_user_id, class_id, filename, declared_mime, declared_size_bytes,
                       reserved_quota_bytes, expected_sha256, raw_object_key, upload_id, status, pipeline_version,
                       published_prefix, rejection_code, expires_upload_at, created_at, updated_at",
        )
        .bind(asset_id)
        .bind(rejection_code)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok((updated.try_into()?, released))
    }

    async fn reclaim_abandoned_uploads(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<AssetRecord>, InfraError> {
        let rows: Vec<AssetRow> = sqlx::query_as(
            "WITH expired AS (
                SELECT id, reserved_quota_bytes
                FROM assets
                WHERE status IN ('created', 'uploading') AND expires_upload_at <= $1
                FOR UPDATE SKIP LOCKED
             )
             UPDATE assets a
             SET status = 'deleted', reserved_quota_bytes = 0, updated_at = $1
             FROM expired e
             WHERE a.id = e.id
             RETURNING a.id, a.organization_id, a.owner_user_id, a.class_id, a.filename, a.declared_mime,
                       a.declared_size_bytes, e.reserved_quota_bytes, a.expected_sha256, a.raw_object_key,
                       a.upload_id, a.status, a.pipeline_version, a.published_prefix, a.rejection_code,
                       a.expires_upload_at, a.created_at, a.updated_at",
        )
        .bind(now)
        .fetch_all(&self.pool)
        .await?;

        rows.into_iter().map(TryInto::try_into).collect()
    }

    async fn list_variants(&self, asset_id: Uuid) -> Result<Vec<AssetVariantRecord>, InfraError> {
        let rows: Vec<VariantRow> = sqlx::query_as(
            "SELECT id, asset_id, variant_kind, object_key, metadata, created_at
             FROM asset_variants WHERE asset_id = $1 ORDER BY created_at ASC",
        )
        .bind(asset_id)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| AssetVariantRecord {
                id: r.id,
                asset_id: r.asset_id,
                variant_kind: r.variant_kind,
                object_key: r.object_key,
                metadata: r.metadata,
                created_at: r.created_at,
            })
            .collect())
    }
}

// In-Memory Parity Implementation

#[derive(Default)]
struct MemoryMediaState {
    assets: HashMap<Uuid, AssetRecord>,
    variants: HashMap<(Uuid, String), AssetVariantRecord>,
}

#[derive(Clone, Default)]
pub struct InMemoryMediaAssetRepository {
    state: Arc<RwLock<MemoryMediaState>>,
}

impl InMemoryMediaAssetRepository {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl MediaAssetRepository for InMemoryMediaAssetRepository {
    async fn create_uploading_asset(
        &self,
        input: NewAssetInput,
    ) -> Result<AssetRecord, InfraError> {
        let now = Utc::now();
        let rec = AssetRecord {
            id: input.id,
            organization_id: input.organization_id,
            owner_user_id: input.owner_user_id,
            class_id: input.class_id,
            filename: input.filename,
            declared_mime: input.declared_mime,
            declared_size_bytes: input.declared_size_bytes,
            reserved_quota_bytes: input.declared_size_bytes,
            expected_sha256: input.expected_sha256,
            raw_object_key: input.raw_object_key,
            upload_id: input.upload_id,
            status: AssetState::Uploading,
            pipeline_version: 1,
            published_prefix: None,
            rejection_code: None,
            expires_upload_at: input.expires_upload_at,
            created_at: now,
            updated_at: now,
        };
        let mut guard = self.state.write().await;
        guard.assets.insert(rec.id, rec.clone());
        Ok(rec)
    }

    async fn get_asset(&self, asset_id: Uuid) -> Result<Option<AssetRecord>, InfraError> {
        let guard = self.state.read().await;
        Ok(guard.assets.get(&asset_id).cloned())
    }

    async fn get_asset_in_org(
        &self,
        org_id: Uuid,
        asset_id: Uuid,
    ) -> Result<Option<AssetRecord>, InfraError> {
        let guard = self.state.read().await;
        Ok(guard
            .assets
            .get(&asset_id)
            .filter(|a| a.organization_id == org_id)
            .cloned())
    }

    async fn transition_asset_status(
        &self,
        asset_id: Uuid,
        next: AssetState,
        now: DateTime<Utc>,
    ) -> Result<AssetRecord, InfraError> {
        let mut guard = self.state.write().await;
        let asset = guard
            .assets
            .get_mut(&asset_id)
            .ok_or(DomainError::NotFound("asset"))?;
        asset.status = asset.status.transition(next)?;
        asset.updated_at = now;
        Ok(asset.clone())
    }

    async fn mark_asset_ready(
        &self,
        asset_id: Uuid,
        published_prefix: &str,
        variants: Vec<(String, String, Value)>,
        now: DateTime<Utc>,
    ) -> Result<AssetRecord, InfraError> {
        let mut guard = self.state.write().await;
        let updated = {
            let asset = guard
                .assets
                .get_mut(&asset_id)
                .ok_or(DomainError::NotFound("asset"))?;
            asset.status = asset.status.transition(AssetState::Ready)?;
            asset.published_prefix = Some(published_prefix.to_owned());
            asset.rejection_code = None;
            asset.updated_at = now;
            asset.clone()
        };

        for (kind, object_key, metadata) in variants {
            guard.variants.insert(
                (asset_id, kind.clone()),
                AssetVariantRecord {
                    id: new_id(),
                    asset_id,
                    variant_kind: kind,
                    object_key,
                    metadata,
                    created_at: now,
                },
            );
        }
        Ok(updated)
    }

    async fn mark_asset_rejected(
        &self,
        asset_id: Uuid,
        rejection_code: &str,
        now: DateTime<Utc>,
    ) -> Result<(AssetRecord, i64), InfraError> {
        let mut guard = self.state.write().await;
        let asset = guard
            .assets
            .get_mut(&asset_id)
            .ok_or(DomainError::NotFound("asset"))?;
        asset.status = asset.status.transition(AssetState::Rejected)?;
        let released = asset.reserved_quota_bytes;
        asset.reserved_quota_bytes = 0;
        asset.rejection_code = Some(rejection_code.to_owned());
        asset.updated_at = now;
        Ok((asset.clone(), released))
    }

    async fn reclaim_abandoned_uploads(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<AssetRecord>, InfraError> {
        let mut guard = self.state.write().await;
        let mut reclaimed = Vec::new();
        for asset in guard.assets.values_mut() {
            if matches!(asset.status, AssetState::Created | AssetState::Uploading)
                && asset.expires_upload_at <= now
            {
                let mut snapshot = asset.clone();
                snapshot.status = AssetState::Deleted;
                snapshot.updated_at = now;
                asset.status = AssetState::Deleted;
                asset.reserved_quota_bytes = 0;
                asset.updated_at = now;
                reclaimed.push(snapshot);
            }
        }
        Ok(reclaimed)
    }

    async fn list_variants(&self, asset_id: Uuid) -> Result<Vec<AssetVariantRecord>, InfraError> {
        let guard = self.state.read().await;
        let mut items: Vec<AssetVariantRecord> = guard
            .variants
            .values()
            .filter(|v| v.asset_id == asset_id)
            .cloned()
            .collect();
        items.sort_by_key(|v| v.created_at);
        Ok(items)
    }
}
