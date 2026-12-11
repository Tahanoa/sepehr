// Author: ahura
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Duration, Utc};
use serde_json::json;
use stt_be_domain::ids::new_id;
use stt_be_domain::media_fsm::AssetState;
use stt_be_infra::crypto::CdnCookieSigner;
use stt_be_infra::error::InfraError;
use stt_be_infra::media_pipeline::{inspect_media, sha256_file, transcode_cmaf_hls};
use stt_be_infra::queue::{InMemoryJobQueue, JobQueue, JobRecord, JobStatus, NewJob, QueueName};
use stt_be_infra::storage::ObjectStorage;
use stt_be_worker::{JobHandler, ProgressReporter, WorkerConfig, WorkerJobError, WorkerRunner};
use tempfile::tempdir;
use tokio::process::Command;
use uuid::Uuid;

async fn synthesize_720p_mp4(path: &Path) {
    let status = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=2:size=1280x720:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
        ])
        .arg(path)
        .status()
        .await
        .expect("ffmpeg command must spawn");
    assert!(status.success(), "ffmpeg failed synthesizing test mp4");
}

#[tokio::test]
async fn phase0_quarantines_spoofed_or_corrupt_media() {
    let dir = tempdir().expect("tempdir");
    let spoofed = dir.path().join("lecture.mp4");
    tokio::fs::write(&spoofed, b"MZ\x90\x00this_is_not_a_video_container")
        .await
        .expect("write spoofed");

    let state = AssetState::Created
        .transition(AssetState::Uploading)
        .and_then(|s| s.transition(AssetState::Inspecting))
        .expect("valid transition");

    let err = inspect_media(&spoofed, None, 10_000_000, 3600.0)
        .await
        .expect_err("spoofed binary must be quarantined");
    assert!(matches!(err, InfraError::MediaQuarantined { .. }));

    let rejected = state
        .transition(AssetState::Rejected)
        .expect("transition to rejected");
    assert_eq!(rejected, AssetState::Rejected);

    // Also verify checksum mismatch rejection on a valid file
    let valid_mp4 = dir.path().join("valid.mp4");
    synthesize_720p_mp4(&valid_mp4).await;
    let mismatch = inspect_media(&valid_mp4, Some("00000000"), 10_000_000, 3600.0)
        .await
        .expect_err("checksum mismatch must be rejected");
    assert!(matches!(
        mismatch,
        InfraError::MediaQuarantined { ref code, .. } if code == "MEDIA_CHECKSUM_MISMATCH"
    ));
}

#[tokio::test]
async fn phase0_worker_crash_reclaims_lease_and_deduplicates_enqueue() {
    let queue = Arc::new(InMemoryJobQueue::new());
    let asset_id = new_id();
    let idem_key = format!("asset:{asset_id}:v1:transcode");

    let job_a = queue
        .enqueue(NewJob {
            queue: QueueName::MediaTranscode,
            idempotency_key: idem_key.clone(),
            payload: json!({ "asset_id": asset_id }),
            max_attempts: 3,
        })
        .await
        .expect("enqueue 1");

    let job_b = queue
        .enqueue(NewJob {
            queue: QueueName::MediaTranscode,
            idempotency_key: idem_key,
            payload: json!({ "asset_id": asset_id }),
            max_attempts: 3,
        })
        .await
        .expect("enqueue 2");

    assert_eq!(job_a.id, job_b.id, "duplicate enqueue must deduplicate");

    // Worker 1 leases with 150ms lease and crashes without completing
    let leased_1 = queue
        .lease_next(
            QueueName::MediaTranscode,
            "worker-crash-1",
            Duration::milliseconds(150),
            Utc::now(),
        )
        .await
        .expect("lease 1")
        .expect("job present");
    assert_eq!(leased_1.attempt, 1);

    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let reclaimed = queue
        .reclaim_expired_leases(Utc::now())
        .await
        .expect("reclaim");
    assert_eq!(reclaimed, 1);

    let leased_2 = queue
        .lease_next(
            QueueName::MediaTranscode,
            "worker-recovery-2",
            Duration::seconds(30),
            Utc::now(),
        )
        .await
        .expect("lease 2")
        .expect("reclaimed job present");
    assert_eq!(leased_2.id, job_a.id);
    assert_eq!(leased_2.attempt, 2);
}

struct SpikeTranscodeHandler {
    storage: ObjectStorage,
    staging_root: std::path::PathBuf,
    publish_root: std::path::PathBuf,
}

#[async_trait]
impl JobHandler for SpikeTranscodeHandler {
    async fn handle(
        &self,
        job: &JobRecord,
        progress: ProgressReporter,
    ) -> Result<(), WorkerJobError> {
        let raw_key = job.payload["raw_key"]
            .as_str()
            .ok_or_else(|| WorkerJobError::permanent("INVALID_PAYLOAD", "missing raw_key"))?;
        let asset_id: Uuid = job.payload["asset_id"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| WorkerJobError::permanent("INVALID_PAYLOAD", "missing asset_id"))?;
        let org_max_height = job.payload["org_max_height"].as_u64().unwrap_or(1080) as u32;

        let raw_bytes = self
            .storage
            .get_bytes(raw_key)
            .await
            .map_err(WorkerJobError::from)?;
        let input_path = self.staging_root.join(format!("{asset_id}_input.mp4"));
        tokio::fs::write(&input_path, raw_bytes)
            .await
            .map_err(|e| WorkerJobError::retryable("IO_WRITE", e.to_string()))?;

        progress.set(20);
        let report = inspect_media(&input_path, None, 100 * 1024 * 1024, 3600.0)
            .await
            .map_err(WorkerJobError::from)?;

        progress.set(50);
        let staging_dir = self.staging_root.join(job.id.to_string());
        let publish_dir = self.publish_root.join(asset_id.to_string()).join("1");
        transcode_cmaf_hls(
            &input_path,
            &staging_dir,
            &publish_dir,
            &report,
            org_max_height,
        )
        .await
        .map_err(WorkerJobError::from)?;

        progress.set(100);
        Ok(())
    }
}

#[tokio::test]
async fn phase0_end_to_end_cmaf_hls_hashes_and_signed_cookie() {
    let dir = tempdir().expect("tempdir");
    let raw_mp4_path = dir.path().join("source_720p.mp4");
    synthesize_720p_mp4(&raw_mp4_path).await;
    let raw_bytes = tokio::fs::read(&raw_mp4_path).await.expect("read mp4");

    let storage_root = dir.path().join("s3_bucket");
    let storage = ObjectStorage::local_fs(&storage_root).expect("opendal fs");
    let org_id = new_id();
    let asset_id = new_id();
    let raw_key = format!("raw/{org_id}/{asset_id}.mp4");
    storage
        .put_bytes(&raw_key, raw_bytes)
        .await
        .expect("put raw");

    let queue = Arc::new(InMemoryJobQueue::new());
    let job = queue
        .enqueue(NewJob {
            queue: QueueName::MediaTranscode,
            idempotency_key: format!("asset:{asset_id}:v1:transcode"),
            payload: json!({
                "asset_id": asset_id.to_string(),
                "raw_key": raw_key,
                "org_max_height": 1080
            }),
            max_attempts: 3,
        })
        .await
        .expect("enqueue");

    let publish_root = dir.path().join("published").join(org_id.to_string());
    let handler = SpikeTranscodeHandler {
        storage,
        staging_root: dir.path().join("staging"),
        publish_root: publish_root.clone(),
    };
    tokio::fs::create_dir_all(&handler.staging_root)
        .await
        .expect("staging dir");

    let runner = WorkerRunner::new(
        queue.clone(),
        WorkerConfig {
            worker_id: "spike-worker-1".to_owned(),
            queue: QueueName::MediaTranscode,
            lease_duration: Duration::seconds(30),
            ..WorkerConfig::default()
        },
    );

    let processed = runner.run_once(&handler).await.expect("run_once");
    assert!(processed);

    let finished = queue
        .get_job(job.id)
        .await
        .expect("get job")
        .expect("exists");
    assert_eq!(finished.status, JobStatus::Succeeded);
    assert_eq!(finished.progress_pct, 100);

    let asset_pub = publish_root.join(asset_id.to_string()).join("1");
    let master = tokio::fs::read_to_string(asset_pub.join("master.m3u8"))
        .await
        .expect("master playlist");
    assert!(master.contains("480p/playlist.m3u8"));
    assert!(master.contains("720p/playlist.m3u8"));
    assert!(!master.contains("1080p"), "must never upscale 720p input");
    assert!(!asset_pub.join("1080p").exists());

    let hashes_raw = tokio::fs::read(asset_pub.join("hashes.json"))
        .await
        .expect("hashes.json");
    let hashes: BTreeMap<String, String> =
        serde_json::from_slice(&hashes_raw).expect("parse hashes");
    assert!(hashes.contains_key("480p/init.mp4"));
    assert!(hashes.contains_key("720p/init.mp4"));
    assert!(
        hashes
            .keys()
            .any(|k| k.starts_with("720p/seg_") && k.ends_with(".m4s"))
    );

    for (rel_path, expected_hex) in &hashes {
        let (_, actual_hex) = sha256_file(&asset_pub.join(rel_path))
            .await
            .expect("hash segment");
        assert_eq!(&actual_hex, expected_hex, "hash mismatch for {rel_path}");
    }

    // Verify path-scoped CDN Signed Cookie authorization
    let signer = CdnCookieSigner::new(b"pilot-edge-secret");
    let now = Utc::now();
    let prefix = format!("/media/{org_id}/{asset_id}/1/");
    let cookie_val = signer.sign_path_prefix(&prefix, now + Duration::minutes(15));

    assert!(signer.verify_request_path(&cookie_val, &format!("{prefix}master.m3u8"), now));
    assert!(signer.verify_request_path(&cookie_val, &format!("{prefix}720p/seg_0000.m4s"), now));
    assert!(!signer.verify_request_path(
        &cookie_val,
        &format!("/media/{org_id}/{}/1/720p/seg_0000.m4s", new_id()),
        now
    ));
    assert!(!signer.verify_request_path(
        &cookie_val,
        &format!("{prefix}master.m3u8"),
        now + Duration::minutes(16)
    ));
}
