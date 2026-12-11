// Author: ahura
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use serde_json::json;
use stt_be_domain::media_fsm::AssetState;
use stt_be_infra::error::InfraError;
use stt_be_infra::media_pipeline::{MediaInspectionReport, inspect_media, transcode_cmaf_hls};
use stt_be_infra::queue::{JobQueue, JobRecord, NewJob, QueueName};
use stt_be_infra::repos::identity::IdentityTenantRepository;
use stt_be_infra::repos::media::MediaAssetRepository;
use stt_be_infra::storage::ObjectStorage;
use tempfile::tempdir_in;
use uuid::Uuid;

use crate::{JobHandler, ProgressReporter, WorkerJobError};

pub struct MediaInspectJobHandler {
    pub identity_repo: Arc<dyn IdentityTenantRepository>,
    pub media_repo: Arc<dyn MediaAssetRepository>,
    pub queue: Arc<dyn JobQueue>,
    pub storage: ObjectStorage,
    pub staging_root: PathBuf,
    pub max_bytes: u64,
    pub max_duration_secs: f64,
}

#[async_trait]
impl JobHandler for MediaInspectJobHandler {
    async fn handle(
        &self,
        job: &JobRecord,
        progress: ProgressReporter,
    ) -> Result<(), WorkerJobError> {
        let asset_id = parse_uuid_field(&job.payload, "asset_id")?;
        let org_id = parse_uuid_field(&job.payload, "organization_id")?;
        let actor_user_id = parse_uuid_field(&job.payload, "actor_user_id")?;
        let raw_key = job.payload["raw_key"]
            .as_str()
            .ok_or_else(|| WorkerJobError::permanent("INVALID_PAYLOAD", "missing raw_key"))?;
        let expected_sha256 = job.payload["expected_sha256"].as_str().ok_or_else(|| {
            WorkerJobError::permanent("INVALID_PAYLOAD", "missing expected_sha256")
        })?;
        let pipeline_version = job.payload["pipeline_version"].as_i64().unwrap_or(1);

        tokio::fs::create_dir_all(&self.staging_root)
            .await
            .map_err(|e| WorkerJobError::retryable("STAGING_IO", e.to_string()))?;
        let work_dir = tempdir_in(&self.staging_root)
            .map_err(|e| WorkerJobError::retryable("TEMPDIR_IO", e.to_string()))?;

        progress.set(15);
        let raw_bytes = self
            .storage
            .get_bytes(raw_key)
            .await
            .map_err(WorkerJobError::from)?;
        let input_path = work_dir.path().join("input.bin");
        tokio::fs::write(&input_path, raw_bytes)
            .await
            .map_err(|e| WorkerJobError::retryable("INPUT_WRITE_IO", e.to_string()))?;

        progress.set(45);
        match inspect_media(
            &input_path,
            Some(expected_sha256),
            self.max_bytes,
            self.max_duration_secs,
        )
        .await
        {
            Ok(report) => {
                self.media_repo
                    .transition_asset_status(asset_id, AssetState::Queued, Utc::now())
                    .await
                    .map_err(WorkerJobError::from)?;

                self.queue
                    .enqueue(NewJob {
                        queue: QueueName::MediaTranscode,
                        idempotency_key: format!("asset:{asset_id}:v{pipeline_version}:transcode"),
                        payload: json!({
                            "asset_id": asset_id,
                            "organization_id": org_id,
                            "actor_user_id": actor_user_id,
                            "raw_key": raw_key,
                            "pipeline_version": pipeline_version,
                            "report": {
                                "size_bytes": report.size_bytes,
                                "sha256_hex": report.sha256_hex,
                                "container_format": report.container_format,
                                "video_codec": report.video_codec,
                                "audio_codec": report.audio_codec,
                                "width": report.width,
                                "height": report.height,
                                "duration_secs": report.duration_secs,
                            }
                        }),
                        max_attempts: 3,
                    })
                    .await
                    .map_err(WorkerJobError::from)?;

                progress.set(100);
                Ok(())
            }
            Err(InfraError::MediaQuarantined { code, .. }) => {
                let (_, released_bytes) = self
                    .media_repo
                    .mark_asset_rejected(asset_id, &code, Utc::now())
                    .await
                    .map_err(WorkerJobError::from)?;
                self.identity_repo
                    .release_org_quota(org_id, released_bytes)
                    .await
                    .map_err(WorkerJobError::from)?;
                let _ = self.storage.delete(raw_key).await;
                progress.set(100);
                Ok(())
            }
            Err(other) => Err(WorkerJobError::from(other)),
        }
    }
}

pub struct MediaTranscodeJobHandler {
    pub identity_repo: Arc<dyn IdentityTenantRepository>,
    pub media_repo: Arc<dyn MediaAssetRepository>,
    pub storage: ObjectStorage,
    pub staging_root: PathBuf,
}

#[async_trait]
impl JobHandler for MediaTranscodeJobHandler {
    async fn handle(
        &self,
        job: &JobRecord,
        progress: ProgressReporter,
    ) -> Result<(), WorkerJobError> {
        let asset_id = parse_uuid_field(&job.payload, "asset_id")?;
        let org_id = parse_uuid_field(&job.payload, "organization_id")?;
        let raw_key = job.payload["raw_key"]
            .as_str()
            .ok_or_else(|| WorkerJobError::permanent("INVALID_PAYLOAD", "missing raw_key"))?;
        let pipeline_version = job.payload["pipeline_version"].as_i64().unwrap_or(1);

        let report_val = &job.payload["report"];
        let report = MediaInspectionReport {
            size_bytes: report_val["size_bytes"].as_u64().unwrap_or(0),
            sha256_hex: report_val["sha256_hex"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            container_format: report_val["container_format"]
                .as_str()
                .unwrap_or("mp4")
                .to_owned(),
            video_codec: report_val["video_codec"]
                .as_str()
                .unwrap_or("h264")
                .to_owned(),
            audio_codec: report_val["audio_codec"].as_str().map(ToOwned::to_owned),
            width: u32::try_from(report_val["width"].as_u64().unwrap_or(0)).unwrap_or(0),
            height: u32::try_from(report_val["height"].as_u64().unwrap_or(0)).unwrap_or(0),
            duration_secs: report_val["duration_secs"].as_f64().unwrap_or(0.0),
        };

        let asset = self
            .media_repo
            .get_asset(asset_id)
            .await
            .map_err(WorkerJobError::from)?
            .ok_or_else(|| WorkerJobError::permanent("ASSET_NOT_FOUND", "asset missing"))?;
        if asset.status == AssetState::Queued {
            self.media_repo
                .transition_asset_status(asset_id, AssetState::Processing, Utc::now())
                .await
                .map_err(WorkerJobError::from)?;
        } else if asset.status != AssetState::Processing {
            return Err(WorkerJobError::permanent(
                "INVALID_ASSET_STATE",
                format!("cannot transcode asset in status {}", asset.status.as_str()),
            ));
        }

        let org = self
            .identity_repo
            .get_organization(org_id)
            .await
            .map_err(WorkerJobError::from)?
            .ok_or_else(|| WorkerJobError::permanent("ORG_NOT_FOUND", "organization missing"))?;

        tokio::fs::create_dir_all(&self.staging_root)
            .await
            .map_err(|e| WorkerJobError::retryable("STAGING_IO", e.to_string()))?;
        let work_dir = tempdir_in(&self.staging_root)
            .map_err(|e| WorkerJobError::retryable("TEMPDIR_IO", e.to_string()))?;

        progress.set(15);
        let raw_bytes = self
            .storage
            .get_bytes(raw_key)
            .await
            .map_err(WorkerJobError::from)?;
        let input_path = work_dir.path().join("source.mp4");
        tokio::fs::write(&input_path, raw_bytes)
            .await
            .map_err(|e| WorkerJobError::retryable("INPUT_WRITE_IO", e.to_string()))?;

        progress.set(35);
        let staging_dir = work_dir.path().join("staging");
        let publish_dir = work_dir.path().join("published");
        let bundle = transcode_cmaf_hls(
            &input_path,
            &staging_dir,
            &publish_dir,
            &report,
            org.max_video_height,
        )
        .await
        .map_err(WorkerJobError::from)?;

        progress.set(80);
        let published_prefix = format!("published/{org_id}/{asset_id}/{pipeline_version}/");
        upload_directory_tree(&self.storage, &publish_dir, &published_prefix).await?;

        let mut variants = Vec::new();
        for rendition in &bundle.renditions {
            variants.push((
                format!("hls_{rendition}"),
                format!("{published_prefix}{rendition}/playlist.m3u8"),
                json!({ "rendition": rendition }),
            ));
        }
        variants.push((
            "p2p_hashes".to_owned(),
            format!("{published_prefix}hashes.json"),
            json!({ "segment_count": bundle.segment_hashes.len() }),
        ));

        self.media_repo
            .mark_asset_ready(asset_id, &published_prefix, variants, Utc::now())
            .await
            .map_err(WorkerJobError::from)?;

        progress.set(100);
        Ok(())
    }
}

pub struct MaintenanceJobHandler {
    pub identity_repo: Arc<dyn IdentityTenantRepository>,
    pub media_repo: Arc<dyn MediaAssetRepository>,
    pub storage: ObjectStorage,
}

#[async_trait]
impl JobHandler for MaintenanceJobHandler {
    async fn handle(
        &self,
        _job: &JobRecord,
        progress: ProgressReporter,
    ) -> Result<(), WorkerJobError> {
        let expired = self
            .media_repo
            .reclaim_abandoned_uploads(Utc::now())
            .await
            .map_err(WorkerJobError::from)?;

        for asset in expired {
            let part_prefix = format!("raw/{}/{}/", asset.organization_id, asset.id);
            if let Ok(keys) = self.storage.list_prefix(&part_prefix).await {
                for key in keys {
                    let _ = self.storage.delete(&key).await;
                }
            }
            let _ = self.storage.delete(&asset.raw_object_key).await;
            self.identity_repo
                .release_org_quota(asset.organization_id, asset.reserved_quota_bytes)
                .await
                .map_err(WorkerJobError::from)?;
        }

        progress.set(100);
        Ok(())
    }
}

async fn upload_directory_tree(
    storage: &ObjectStorage,
    local_root: &Path,
    remote_prefix: &str,
) -> Result<(), WorkerJobError> {
    let mut stack = vec![local_root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut entries = tokio::fs::read_dir(&dir)
            .await
            .map_err(|e| WorkerJobError::retryable("READ_PUBLISH_DIR", e.to_string()))?;
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| WorkerJobError::retryable("READ_PUBLISH_ENTRY", e.to_string()))?
        {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(rel) = path.strip_prefix(local_root) {
                let rel_slash = rel.to_string_lossy().replace('\\', "/");
                let key = format!("{remote_prefix}{rel_slash}");
                let bytes = tokio::fs::read(&path)
                    .await
                    .map_err(|e| WorkerJobError::retryable("READ_SEGMENT", e.to_string()))?;
                storage
                    .put_bytes(&key, bytes)
                    .await
                    .map_err(WorkerJobError::from)?;
            }
        }
    }
    Ok(())
}

fn parse_uuid_field(payload: &serde_json::Value, key: &str) -> Result<Uuid, WorkerJobError> {
    payload[key]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| WorkerJobError::permanent("INVALID_PAYLOAD", format!("missing {key}")))
}
