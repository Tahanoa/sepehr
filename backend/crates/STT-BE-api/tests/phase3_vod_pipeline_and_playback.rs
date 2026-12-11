// Author: ahura
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::header::{COOKIE, ORIGIN, SET_COOKIE};
use axum::http::{Method, Request, StatusCode};
use chrono::{Duration, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use stt_be_api::app::build_router;
use stt_be_api::config::SecurityConfig;
use stt_be_api::middleware::rate_limit::LoginRateLimiter;
use stt_be_api::state::{AlwaysReadyCheck, AppState};
use stt_be_api::telemetry::TelemetryMetrics;
use stt_be_api::ws::WsHub;
use stt_be_contracts::auth::{LoginResponse, OrgDto};
use stt_be_contracts::education::{ClassDto, CourseDto};
use stt_be_contracts::media::{
    AssetDto, AssetStatusDto, CompleteUploadResponse, InitiateUploadResponse, JobStatusDto,
    JobStatusStateDto, PlaybackAuthorizationResponse,
};
use stt_be_infra::crypto::{CdnCookieSigner, PasswordHasherService};
use stt_be_infra::live_adapter::DisabledMvpLiveProvider;
use stt_be_infra::queue::{InMemoryJobQueue, JobQueue, NewJob, QueueName};
use stt_be_infra::repos::education_chat::InMemoryEducationChatRepository;
use stt_be_infra::repos::identity::{IdentityTenantRepository, InMemoryIdentityTenantRepository};
use stt_be_infra::repos::media::{
    InMemoryMediaAssetRepository, MediaAssetRepository, NewAssetInput,
};
use stt_be_infra::storage::ObjectStorage;
use stt_be_worker::pipelines::{
    MaintenanceJobHandler, MediaInspectJobHandler, MediaTranscodeJobHandler,
};
use stt_be_worker::{WorkerConfig, WorkerRunner};
use tempfile::tempdir;
use tokio::process::Command;
use tower::ServiceExt;
use uuid::Uuid;

struct VodHarness {
    app: Router,
    repo: Arc<InMemoryIdentityTenantRepository>,
    media_repo: Arc<InMemoryMediaAssetRepository>,
    queue: Arc<InMemoryJobQueue>,
    storage: ObjectStorage,
    hasher: PasswordHasherService,
    staging_root: std::path::PathBuf,
}

impl VodHarness {
    async fn new(staging_root: std::path::PathBuf) -> Self {
        let repo = Arc::new(InMemoryIdentityTenantRepository::new());
        let edu_chat_repo = Arc::new(InMemoryEducationChatRepository::new());
        let media_repo = Arc::new(InMemoryMediaAssetRepository::new());
        let queue = Arc::new(InMemoryJobQueue::new());
        let storage = ObjectStorage::local_fs(&staging_root.join("bucket")).expect("fs storage");
        let hasher = PasswordHasherService::new(2).expect("hasher");

        let state = AppState {
            repo: repo.clone(),
            edu_chat_repo,
            media_repo: media_repo.clone(),
            queue: queue.clone(),
            storage: storage.clone(),
            ws_hub: Arc::new(WsHub::new()),
            hasher: hasher.clone(),
            cdn_signer: CdnCookieSigner::new(b"phase3-vod-secret"),
            login_limiter: Arc::new(LoginRateLimiter::new(20, 60)),
            security: SecurityConfig {
                cookie_secure: false,
                allowed_origins: vec!["https://app.stt-be.local".to_owned()],
                session_ttl_hours: 24,
                login_rate_limit_max: 20,
                login_rate_limit_window_secs: 60,
            },
            readiness: Arc::new(AlwaysReadyCheck),
            staging_root: staging_root.clone(),
            metrics: Arc::new(TelemetryMetrics::new()),
            live_provider: Arc::new(DisabledMvpLiveProvider),
            fortress: Arc::new(stt_be_api::middleware::fortress::FortressRuntime::default()),
        };

        Self {
            app: build_router(state),
            repo,
            media_repo,
            queue,
            storage,
            hasher,
            staging_root,
        }
    }

    async fn seed_and_login(&self, name: &str, email: &str) -> (Uuid, String, String) {
        let phc = self.hasher.hash_password("Pass!1234").await.expect("hash");
        let uid = self
            .repo
            .create_user(name, "password", email, Some(&phc))
            .await
            .expect("user")
            .id;

        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/auth/login")
            .header("content-type", "application/json")
            .header(ORIGIN, "https://app.stt-be.local")
            .body(Body::from(
                json!({ "username_or_email": email, "password": "Pass!1234" }).to_string(),
            ))
            .expect("req");
        let resp = self.app.clone().oneshot(req).await.expect("oneshot");
        assert_eq!(resp.status(), StatusCode::OK);
        let cookie = resp
            .headers()
            .get(SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').next())
            .expect("cookie")
            .to_owned();
        let bytes = resp.into_body().collect().await.expect("body").to_bytes();
        let login: LoginResponse = serde_json::from_slice(&bytes).expect("json");
        (uid, cookie, login.csrf_token)
    }

    async fn call_json(
        &self,
        method: Method,
        uri: &str,
        cookie: &str,
        csrf: &str,
        body: Option<Value>,
    ) -> (StatusCode, Option<String>, Vec<u8>) {
        let builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(COOKIE, cookie)
            .header("x-csrf-token", csrf)
            .header(ORIGIN, "https://app.stt-be.local");
        let req = if let Some(b) = body {
            builder
                .header("content-type", "application/json")
                .body(Body::from(b.to_string()))
                .expect("req")
        } else {
            builder.body(Body::empty()).expect("req")
        };
        let resp = self.app.clone().oneshot(req).await.expect("oneshot");
        let status = resp.status();
        let set_cookie = resp
            .headers()
            .get(SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').next())
            .map(ToOwned::to_owned);
        let bytes = resp.into_body().collect().await.expect("body").to_bytes();
        (status, set_cookie, bytes.to_vec())
    }
}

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
        .expect("ffmpeg spawn");
    assert!(status.success(), "ffmpeg synthesize failed");
}

#[tokio::test]
async fn vod_quota_rejection_and_quarantine_releases_quota() {
    let tmp = tempdir().expect("tempdir");
    let h = VodHarness::new(tmp.path().to_path_buf()).await;
    let (_, c_admin, t_admin) = h.seed_and_login("Admin", "admin@stt-be.local").await;

    let (_, _, b_org) = h
        .call_json(
            Method::POST,
            "/api/v1/organizations",
            &c_admin,
            &t_admin,
            Some(json!({"name": "Tight Quota Org", "storage_quota_bytes": 1_000_000})),
        )
        .await;
    let org: OrgDto = serde_json::from_slice(&b_org).expect("org");

    let bogus = b"MZ\x90\x00not_a_real_mp4_binary_payload".to_vec();
    let bogus_sha = hex::encode(Sha256::digest(&bogus));

    // Over-quota upload fails with 422
    let (s_over, _, _) = h
        .call_json(
            Method::POST,
            "/api/v1/assets/uploads",
            &c_admin,
            &t_admin,
            Some(json!({
                "organization_id": org.id,
                "filename": "huge.mp4",
                "content_type": "video/mp4",
                "size_bytes": 2_000_000,
                "sha256_hex": bogus_sha,
            })),
        )
        .await;
    assert_eq!(s_over, StatusCode::UNPROCESSABLE_ENTITY);

    // Within-quota spoofed upload succeeds initiation -> rejected by MediaInspectJobHandler -> quota released
    let (s_init, _, b_init) = h
        .call_json(
            Method::POST,
            "/api/v1/assets/uploads",
            &c_admin,
            &t_admin,
            Some(json!({
                "organization_id": org.id,
                "filename": "spoofed.mp4",
                "content_type": "video/mp4",
                "size_bytes": 600_000,
                "sha256_hex": bogus_sha,
            })),
        )
        .await;
    assert_eq!(s_init, StatusCode::CREATED);
    let init_resp: InitiateUploadResponse = serde_json::from_slice(&b_init).expect("init");

    let org_reserved = h
        .repo
        .get_organization(org.id)
        .await
        .expect("get org")
        .expect("exists");
    assert_eq!(org_reserved.used_quota_bytes, 600_000);

    let put_req = Request::builder()
        .method(Method::PUT)
        .uri(&init_resp.parts[0].upload_url)
        .body(Body::from(bogus))
        .expect("put");
    let put_resp = h.app.clone().oneshot(put_req).await.expect("put");
    assert_eq!(put_resp.status(), StatusCode::NO_CONTENT);

    let (s_comp, _, _) = h
        .call_json(
            Method::POST,
            &format!("/api/v1/assets/{}/complete", init_resp.asset_id),
            &c_admin,
            &t_admin,
            Some(json!({
                "upload_id": init_resp.upload_id,
                "sha256_hex": bogus_sha,
            })),
        )
        .await;
    assert_eq!(s_comp, StatusCode::OK);

    let inspect_handler = MediaInspectJobHandler {
        identity_repo: h.repo.clone(),
        media_repo: h.media_repo.clone(),
        queue: h.queue.clone(),
        storage: h.storage.clone(),
        staging_root: h.staging_root.join("inspect-work"),
        max_bytes: 50_000_000,
        max_duration_secs: 3600.0,
    };
    let runner = WorkerRunner::new(
        h.queue.clone(),
        WorkerConfig {
            worker_id: "inspect-1".to_owned(),
            queue: QueueName::MediaInspect,
            ..WorkerConfig::default()
        },
    );
    assert!(
        runner
            .run_once(&inspect_handler)
            .await
            .expect("run inspect")
    );

    let (_, _, b_asset) = h
        .call_json(
            Method::GET,
            &format!("/api/v1/assets/{}", init_resp.asset_id),
            &c_admin,
            &t_admin,
            None,
        )
        .await;
    let asset: AssetDto = serde_json::from_slice(&b_asset).expect("asset");
    assert_eq!(asset.status, AssetStatusDto::Rejected);
    assert!(asset.rejection_code.is_some());

    let org_after = h
        .repo
        .get_organization(org.id)
        .await
        .expect("get org")
        .expect("exists");
    assert_eq!(
        org_after.used_quota_bytes, 0,
        "quota must be released on quarantine"
    );
}

#[tokio::test]
async fn vod_abandoned_upload_maintenance_releases_quota() {
    let tmp = tempdir().expect("tempdir");
    let h = VodHarness::new(tmp.path().to_path_buf()).await;
    let (admin_id, c_admin, t_admin) = h.seed_and_login("Admin", "admin@stt-be.local").await;

    let (_, _, b_org) = h
        .call_json(
            Method::POST,
            "/api/v1/organizations",
            &c_admin,
            &t_admin,
            Some(json!({"name": "Maint Org"})),
        )
        .await;
    let org: OrgDto = serde_json::from_slice(&b_org).expect("org");

    h.repo
        .reserve_org_quota(org.id, 123_456)
        .await
        .expect("reserve");
    let stale_id = stt_be_domain::ids::new_id();
    let part_key = format!("raw/{}/{stale_id}/part_000001", org.id);
    h.storage
        .put_bytes(&part_key, vec![1, 2, 3, 4])
        .await
        .expect("put part");
    h.media_repo
        .create_uploading_asset(NewAssetInput {
            id: stale_id,
            organization_id: org.id,
            owner_user_id: admin_id,
            class_id: None,
            filename: "stale.mp4".to_owned(),
            declared_mime: "video/mp4".to_owned(),
            declared_size_bytes: 123_456,
            expected_sha256: "b".repeat(64),
            raw_object_key: format!("raw/{}/{stale_id}.bin", org.id),
            upload_id: "stale-upload".to_owned(),
            expires_upload_at: Utc::now() - Duration::minutes(5),
        })
        .await
        .expect("create stale");

    h.queue
        .enqueue(NewJob {
            queue: QueueName::Maintenance,
            idempotency_key: "maint-test-1".to_owned(),
            payload: json!({}),
            max_attempts: 1,
        })
        .await
        .expect("enqueue");

    let maint_handler = MaintenanceJobHandler {
        identity_repo: h.repo.clone(),
        media_repo: h.media_repo.clone(),
        storage: h.storage.clone(),
    };
    let runner = WorkerRunner::new(
        h.queue.clone(),
        WorkerConfig {
            worker_id: "maint-1".to_owned(),
            queue: QueueName::Maintenance,
            ..WorkerConfig::default()
        },
    );
    assert!(runner.run_once(&maint_handler).await.expect("run maint"));

    let stale_after = h
        .media_repo
        .get_asset(stale_id)
        .await
        .expect("get")
        .expect("exists");
    assert_eq!(
        stale_after.status,
        stt_be_domain::media_fsm::AssetState::Deleted
    );
    assert!(!h.storage.exists(&part_key).await.expect("exists"));
    let org_after = h
        .repo
        .get_organization(org.id)
        .await
        .expect("get org")
        .expect("exists");
    assert_eq!(org_after.used_quota_bytes, 0);
}

#[tokio::test]
async fn vod_full_e2e_upload_transcode_playback_and_edge_cookie() {
    let tmp = tempdir().expect("tempdir");
    let h = VodHarness::new(tmp.path().to_path_buf()).await;
    let (_, c_admin, t_admin) = h.seed_and_login("Admin", "admin@stt-be.local").await;
    let (instr_id, c_instr, t_instr) = h.seed_and_login("Instr", "instr@stt-be.local").await;
    let (enrolled_id, c_enrolled, t_enrolled) =
        h.seed_and_login("Enrolled", "enrolled@stt-be.local").await;
    let (outsider_id, c_outsider, t_outsider) =
        h.seed_and_login("Outsider", "outsider@stt-be.local").await;

    let (_, _, b_org) = h
        .call_json(
            Method::POST,
            "/api/v1/organizations",
            &c_admin,
            &t_admin,
            Some(json!({"name": "VOD University"})),
        )
        .await;
    let org: OrgDto = serde_json::from_slice(&b_org).expect("org");

    for (uid, role) in [
        (instr_id, "instructor"),
        (enrolled_id, "learner"),
        (outsider_id, "learner"),
    ] {
        let (s, _, _) = h
            .call_json(
                Method::POST,
                &format!("/api/v1/organizations/{}/memberships", org.id),
                &c_admin,
                &t_admin,
                Some(json!({"user_id": uid, "role": role})),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED);
    }

    let (_, _, b_course) = h
        .call_json(
            Method::POST,
            &format!("/api/v1/organizations/{}/courses", org.id),
            &c_admin,
            &t_admin,
            Some(json!({"title": "Compilers"})),
        )
        .await;
    let course: CourseDto = serde_json::from_slice(&b_course).expect("course");

    let (_, _, b_cls) = h
        .call_json(
            Method::POST,
            &format!("/api/v1/organizations/{}/classes", org.id),
            &c_admin,
            &t_admin,
            Some(json!({"course_id": course.id, "title": "Lecture Hall 1", "instructor_user_id": instr_id})),
        )
        .await;
    let class: ClassDto = serde_json::from_slice(&b_cls).expect("class");

    let (s_enr, _, _) = h
        .call_json(
            Method::POST,
            &format!(
                "/api/v1/organizations/{}/classes/{}/enrollments",
                org.id, class.id
            ),
            &c_admin,
            &t_admin,
            Some(json!({"user_id": enrolled_id})),
        )
        .await;
    assert_eq!(s_enr, StatusCode::CREATED);

    // Synthesize 720p source lecture
    let mp4_path = tmp.path().join("lecture_720p.mp4");
    synthesize_720p_mp4(&mp4_path).await;
    let mp4_bytes = tokio::fs::read(&mp4_path).await.expect("read mp4");
    let mp4_sha = hex::encode(Sha256::digest(&mp4_bytes));

    let (s_init, _, b_init) = h
        .call_json(
            Method::POST,
            "/api/v1/assets/uploads",
            &c_instr,
            &t_instr,
            Some(json!({
                "organization_id": org.id,
                "class_id": class.id,
                "filename": "lecture1.mp4",
                "content_type": "video/mp4",
                "size_bytes": mp4_bytes.len() as i64,
                "sha256_hex": mp4_sha,
            })),
        )
        .await;
    assert_eq!(s_init, StatusCode::CREATED);
    let init_resp: InitiateUploadResponse = serde_json::from_slice(&b_init).expect("init");

    // Tampered token on part PUT fails with 403
    let bad_put = Request::builder()
        .method(Method::PUT)
        .uri(format!(
            "/api/v1/assets/{}/parts/1?token=bad.sig",
            init_resp.asset_id
        ))
        .body(Body::from(mp4_bytes.clone()))
        .expect("bad put");
    assert_eq!(
        h.app
            .clone()
            .oneshot(bad_put)
            .await
            .expect("oneshot")
            .status(),
        StatusCode::FORBIDDEN
    );

    // Valid part PUT succeeds
    let good_put = Request::builder()
        .method(Method::PUT)
        .uri(&init_resp.parts[0].upload_url)
        .body(Body::from(mp4_bytes))
        .expect("good put");
    assert_eq!(
        h.app
            .clone()
            .oneshot(good_put)
            .await
            .expect("oneshot")
            .status(),
        StatusCode::NO_CONTENT
    );

    let (s_comp, _, b_comp) = h
        .call_json(
            Method::POST,
            &format!("/api/v1/assets/{}/complete", init_resp.asset_id),
            &c_instr,
            &t_instr,
            Some(json!({
                "upload_id": init_resp.upload_id,
                "sha256_hex": mp4_sha,
            })),
        )
        .await;
    assert_eq!(s_comp, StatusCode::OK);
    let comp_resp: CompleteUploadResponse = serde_json::from_slice(&b_comp).expect("comp");
    assert_eq!(comp_resp.status, AssetStatusDto::Inspecting);

    // Run inspect worker then transcode worker
    let inspect_handler = MediaInspectJobHandler {
        identity_repo: h.repo.clone(),
        media_repo: h.media_repo.clone(),
        queue: h.queue.clone(),
        storage: h.storage.clone(),
        staging_root: h.staging_root.join("inspect"),
        max_bytes: 50_000_000,
        max_duration_secs: 3600.0,
    };
    let inspect_runner = WorkerRunner::new(
        h.queue.clone(),
        WorkerConfig {
            worker_id: "inspect-e2e".to_owned(),
            queue: QueueName::MediaInspect,
            ..WorkerConfig::default()
        },
    );
    assert!(
        inspect_runner
            .run_once(&inspect_handler)
            .await
            .expect("inspect")
    );

    let transcode_handler = MediaTranscodeJobHandler {
        identity_repo: h.repo.clone(),
        media_repo: h.media_repo.clone(),
        storage: h.storage.clone(),
        staging_root: h.staging_root.join("transcode"),
    };
    let transcode_runner = WorkerRunner::new(
        h.queue.clone(),
        WorkerConfig {
            worker_id: "transcode-e2e".to_owned(),
            queue: QueueName::MediaTranscode,
            ..WorkerConfig::default()
        },
    );
    assert!(
        transcode_runner
            .run_once(&transcode_handler)
            .await
            .expect("transcode")
    );

    // Sanitized job status endpoint checks ownership
    let (s_job_ok, _, b_job) = h
        .call_json(
            Method::GET,
            &format!("/api/v1/jobs/{}", comp_resp.inspect_job_id),
            &c_instr,
            &t_instr,
            None,
        )
        .await;
    assert_eq!(s_job_ok, StatusCode::OK);
    let job_dto: JobStatusDto = serde_json::from_slice(&b_job).expect("job");
    assert_eq!(job_dto.status, JobStatusStateDto::Succeeded);
    assert_eq!(job_dto.progress_pct, 100);

    let (s_job_deny, _, _) = h
        .call_json(
            Method::GET,
            &format!("/api/v1/jobs/{}", comp_resp.inspect_job_id),
            &c_outsider,
            &t_outsider,
            None,
        )
        .await;
    assert_eq!(s_job_deny, StatusCode::FORBIDDEN);

    // Non-enrolled learner cannot authorize playback for class-scoped video
    let (s_play_deny, _, _) = h
        .call_json(
            Method::GET,
            &format!("/api/v1/assets/{}/playback", init_resp.asset_id),
            &c_outsider,
            &t_outsider,
            None,
        )
        .await;
    assert_eq!(s_play_deny, StatusCode::FORBIDDEN);

    // Enrolled learner authorizes playback -> gets path-scoped signed cookie
    let (s_play_ok, media_cookie, b_play) = h
        .call_json(
            Method::GET,
            &format!("/api/v1/assets/{}/playback", init_resp.asset_id),
            &c_enrolled,
            &t_enrolled,
            None,
        )
        .await;
    assert_eq!(s_play_ok, StatusCode::OK);
    let media_cookie = media_cookie.expect("stt_be_media cookie");
    let play_resp: PlaybackAuthorizationResponse = serde_json::from_slice(&b_play).expect("play");
    assert!(!play_resp.p2p_enabled);

    // Fetch master.m3u8 & hashes.json WITH signed media cookie -> 200 OK
    let req_master = Request::builder()
        .method(Method::GET)
        .uri(&play_resp.master_playlist_url)
        .header(COOKIE, &media_cookie)
        .body(Body::empty())
        .expect("req");
    let resp_master = h.app.clone().oneshot(req_master).await.expect("oneshot");
    assert_eq!(resp_master.status(), StatusCode::OK);
    let master_txt = String::from_utf8(
        resp_master
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec(),
    )
    .expect("utf8");
    assert!(master_txt.contains("720p/playlist.m3u8"));
    assert!(!master_txt.contains("1080p"));

    let req_hashes = Request::builder()
        .method(Method::GET)
        .uri(&play_resp.p2p_hashes_url)
        .header(COOKIE, &media_cookie)
        .body(Body::empty())
        .expect("req");
    let resp_hashes = h.app.clone().oneshot(req_hashes).await.expect("oneshot");
    assert_eq!(resp_hashes.status(), StatusCode::OK);
    let hashes: BTreeMap<String, String> = serde_json::from_slice(
        &resp_hashes
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes(),
    )
    .expect("hashes");
    assert!(hashes.contains_key("720p/init.mp4"));

    // Fetch segment WITHOUT cookie -> 403 ACCESS_DENIED
    let seg_url = format!("/media/{}/{}/1/720p/init.mp4", org.id, init_resp.asset_id);
    let req_unsigned = Request::builder()
        .method(Method::GET)
        .uri(&seg_url)
        .body(Body::empty())
        .expect("req");
    assert_eq!(
        h.app
            .clone()
            .oneshot(req_unsigned)
            .await
            .expect("oneshot")
            .status(),
        StatusCode::FORBIDDEN
    );

    // Fetch WITH valid cookie -> 200 OK
    let req_signed_seg = Request::builder()
        .method(Method::GET)
        .uri(&seg_url)
        .header(COOKIE, &media_cookie)
        .body(Body::empty())
        .expect("req");
    assert_eq!(
        h.app
            .clone()
            .oneshot(req_signed_seg)
            .await
            .expect("oneshot")
            .status(),
        StatusCode::OK
    );
}
