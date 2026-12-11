// Author: ahura
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::header::{COOKIE, ORIGIN, SET_COOKIE};
use axum::http::{Method, Request, StatusCode};
use chrono::{Duration, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use stt_be_api::app::build_router;
use stt_be_api::config::SecurityConfig;
use stt_be_api::middleware::rate_limit::LoginRateLimiter;
use stt_be_api::state::{AlwaysReadyCheck, AppState};
use stt_be_api::telemetry::TelemetryMetrics;
use stt_be_api::ws::WsHub;
use stt_be_contracts::auth::{LoginResponse, OrgDto};
use stt_be_contracts::education::{ClassDto, CourseDto};
use stt_be_contracts::extensions::{JoinLiveSessionResponse, P2pRendezvousResponse};
use stt_be_contracts::media::{InitiateUploadResponse, PlaybackAuthorizationResponse};
use stt_be_domain::ids::new_id;
use stt_be_domain::media_fsm::AssetState;
use stt_be_infra::crypto::{CdnCookieSigner, PasswordHasherService};
use stt_be_infra::live_adapter::{DisabledMvpLiveProvider, LiveRoomProvider, MockLiveKitProvider};
use stt_be_infra::queue::InMemoryJobQueue;
use stt_be_infra::repos::education_chat::InMemoryEducationChatRepository;
use stt_be_infra::repos::identity::{IdentityTenantRepository, InMemoryIdentityTenantRepository};
use stt_be_infra::repos::media::{
    InMemoryMediaAssetRepository, MediaAssetRepository, NewAssetInput,
};
use stt_be_infra::storage::ObjectStorage;
use tower::ServiceExt;
use uuid::Uuid;

struct PilotHarness {
    app: Router,
    repo: Arc<InMemoryIdentityTenantRepository>,
    media_repo: Arc<InMemoryMediaAssetRepository>,
    hasher: PasswordHasherService,
}

impl PilotHarness {
    async fn with_config(cookie_secure: bool, live_provider: Arc<dyn LiveRoomProvider>) -> Self {
        let repo = Arc::new(InMemoryIdentityTenantRepository::new());
        let edu_chat_repo = Arc::new(InMemoryEducationChatRepository::new());
        let media_repo = Arc::new(InMemoryMediaAssetRepository::new());
        let hasher = PasswordHasherService::new(2).expect("hasher");

        let state = AppState {
            repo: repo.clone(),
            edu_chat_repo,
            media_repo: media_repo.clone(),
            queue: Arc::new(InMemoryJobQueue::new()),
            storage: ObjectStorage::memory().expect("memory storage"),
            ws_hub: Arc::new(WsHub::new()),
            hasher: hasher.clone(),
            cdn_signer: CdnCookieSigner::new(b"phase4-test-master-secret"),
            login_limiter: Arc::new(LoginRateLimiter::new(50, 60)),
            security: SecurityConfig {
                cookie_secure,
                allowed_origins: vec!["https://app.stt-be.local".to_owned()],
                session_ttl_hours: 24,
                login_rate_limit_max: 50,
                login_rate_limit_window_secs: 60,
            },
            readiness: Arc::new(AlwaysReadyCheck),
            staging_root: std::env::temp_dir().join("stt-be-phase4-tests"),
            metrics: Arc::new(TelemetryMetrics::new()),
            live_provider,
            fortress: Arc::new(stt_be_api::middleware::fortress::FortressRuntime::default()),
        };

        Self {
            app: build_router(state),
            repo,
            media_repo,
            hasher,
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

    async fn call(
        &self,
        method: Method,
        uri: &str,
        cookie: &str,
        csrf: &str,
        body: Option<Value>,
    ) -> (StatusCode, Vec<u8>) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(COOKIE, cookie)
            .header("x-csrf-token", csrf)
            .header(ORIGIN, "https://app.stt-be.local");
        let req = if let Some(b) = body {
            builder = builder.header("content-type", "application/json");
            builder.body(Body::from(b.to_string())).expect("req")
        } else {
            builder.body(Body::empty()).expect("req")
        };
        let resp = self.app.clone().oneshot(req).await.expect("oneshot");
        let status = resp.status();
        let bytes = resp.into_body().collect().await.expect("body").to_bytes();
        (status, bytes.to_vec())
    }
}

#[tokio::test]
async fn security_headers_and_metrics_prometheus_export_without_secret_leakage() {
    let secure_harness = PilotHarness::with_config(true, Arc::new(DisabledMvpLiveProvider)).await;
    let health_req = Request::builder()
        .method(Method::GET)
        .uri("/health/live")
        .body(Body::empty())
        .expect("req");
    let health_resp = secure_harness
        .app
        .clone()
        .oneshot(health_req)
        .await
        .expect("oneshot");
    assert_eq!(health_resp.status(), StatusCode::OK);
    let headers = health_resp.headers();
    assert_eq!(
        headers
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        headers.get("x-frame-options").and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    assert_eq!(
        headers.get("referrer-policy").and_then(|v| v.to_str().ok()),
        Some("strict-origin-when-cross-origin")
    );
    assert_eq!(
        headers
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok()),
        Some("default-src 'none'; frame-ancestors 'none'")
    );
    assert!(
        headers
            .get("strict-transport-security")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.contains("max-age=31536000"))
    );

    let h = PilotHarness::with_config(false, Arc::new(DisabledMvpLiveProvider)).await;
    let (_, c_admin, t_admin) = h
        .seed_and_login("Telemetry Admin", "metrics-admin@stt-be.local")
        .await;

    let (st_org, b_org) = h
        .call(
            Method::POST,
            "/api/v1/organizations",
            &c_admin,
            &t_admin,
            Some(json!({ "name": "Metrics Org" })),
        )
        .await;
    assert_eq!(st_org, StatusCode::CREATED);
    let org: OrgDto = serde_json::from_slice(&b_org).expect("org");

    let (st_up, b_up) = h
        .call(
            Method::POST,
            "/api/v1/assets/uploads",
            &c_admin,
            &t_admin,
            Some(json!({
                "organization_id": org.id,
                "filename": "lecture.mp4",
                "content_type": "video/mp4",
                "size_bytes": 1024,
                "sha256_hex": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            })),
        )
        .await;
    assert_eq!(st_up, StatusCode::CREATED);
    let _: InitiateUploadResponse = serde_json::from_slice(&b_up).expect("upload");

    // Trigger a 4xx response so stt_be_http_4xx_total increments cleanly.
    let (st_404, _) = h
        .call(
            Method::GET,
            &format!("/api/v1/organizations/{}", Uuid::nil()),
            &c_admin,
            &t_admin,
            None,
        )
        .await;
    assert_eq!(st_404, StatusCode::FORBIDDEN);

    let metrics_req = Request::builder()
        .method(Method::GET)
        .uri("/metrics")
        .body(Body::empty())
        .expect("metrics req");
    let metrics_resp = h.app.clone().oneshot(metrics_req).await.expect("oneshot");
    assert_eq!(metrics_resp.status(), StatusCode::OK);
    let ct = metrics_resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .expect("ct");
    assert!(ct.starts_with("text/plain"));
    assert!(
        metrics_resp
            .headers()
            .get("strict-transport-security")
            .is_none()
    );

    let body = String::from_utf8(
        metrics_resp
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec(),
    )
    .expect("utf8");

    for metric_name in [
        "stt_be_http_requests_total",
        "stt_be_http_4xx_total",
        "stt_be_http_5xx_total",
        "stt_be_http_duration_ms_sum",
        "stt_be_vod_uploads_initiated_total 1",
        "stt_be_vod_playback_grants_total 0",
        "stt_be_ws_active_connections 0",
        "stt_be_outbox_unpublished_events 0",
        "stt_be_outbox_oldest_age_ms 0",
    ] {
        assert!(body.contains(metric_name), "missing metric `{metric_name}`");
    }

    for sensitive in [
        "metrics-admin@stt-be.local",
        "Pass!1234",
        "phase4-test-master-secret",
        &c_admin,
        &t_admin,
    ] {
        assert!(
            !body.contains(sensitive),
            "metrics endpoint must not expose sensitive value `{sensitive}`"
        );
    }
}

#[tokio::test]
async fn openapi_spec_export_and_completeness_checks() {
    let h = PilotHarness::with_config(false, Arc::new(DisabledMvpLiveProvider)).await;
    let req = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/openapi.json")
        .body(Body::empty())
        .expect("req");
    let resp = h.app.clone().oneshot(req).await.expect("oneshot");
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    let spec: Value = serde_json::from_slice(&bytes).expect("openapi json");

    assert_eq!(spec["info"]["title"], "STT-BE Educational Platform API");
    assert_eq!(spec["info"]["version"], "1.0.0");
    assert!(
        spec["info"]["description"]
            .as_str()
            .is_some_and(|d| !d.trim().is_empty())
    );

    let paths = spec["paths"].as_object().expect("paths object");
    for required_path in [
        "/api/v1/auth/login",
        "/api/v1/organizations",
        "/api/v1/organizations/{org_id}/settings",
        "/api/v1/assets/uploads",
        "/api/v1/assets/{asset_id}/playback",
        "/api/v1/p2p/rendezvous",
        "/api/v1/live/sessions/{session_id}/join",
    ] {
        assert!(
            paths.contains_key(required_path),
            "missing OpenAPI path `{required_path}`"
        );
    }

    for (path_key, item) in paths {
        let ops = item.as_object().expect("path item object");
        for method in ["get", "post", "put", "patch", "delete"] {
            if let Some(op) = ops.get(method) {
                assert!(
                    op.get("responses").is_some(),
                    "{method} {path_key} missing responses"
                );
                let has_doc = op.get("summary").is_some() || op.get("description").is_some();
                assert!(
                    has_doc,
                    "{method} {path_key} missing summary or description"
                );
            }
        }
    }

    let formatted = serde_json::to_string_pretty(&spec).expect("pretty openapi");
    let root_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::create_dir_all(root_dir.join("contracts")).expect("create contracts dir");
    std::fs::write(root_dir.join("openapi.json"), &formatted).expect("write root openapi.json");
    std::fs::write(root_dir.join("contracts/openapi.v1.json"), &formatted)
        .expect("write contracts/openapi.v1.json");
}

#[tokio::test]
async fn phase5_p2p_kill_switch_and_phase6_live_sfu_adapter_seams() {
    let h = PilotHarness::with_config(false, Arc::new(DisabledMvpLiveProvider)).await;
    let (_, c_admin, t_admin) = h.seed_and_login("Admin", "p2p-admin@stt-be.local").await;
    let (instr_id, _, _) = h
        .seed_and_login("Instructor", "p2p-instr@stt-be.local")
        .await;
    let (learner_id, c_learner, t_learner) = h
        .seed_and_login("Learner", "p2p-learner@stt-be.local")
        .await;
    let (_, c_outsider, t_outsider) = h
        .seed_and_login("Outsider", "p2p-outsider@stt-be.local")
        .await;

    let (st_org, b_org) = h
        .call(
            Method::POST,
            "/api/v1/organizations",
            &c_admin,
            &t_admin,
            Some(json!({ "name": "P2P Academy" })),
        )
        .await;
    assert_eq!(st_org, StatusCode::CREATED);
    let org: OrgDto = serde_json::from_slice(&b_org).expect("org");
    assert!(!org.p2p_enabled);

    for (uid, role) in [(instr_id, "instructor"), (learner_id, "learner")] {
        let (st, _) = h
            .call(
                Method::POST,
                &format!("/api/v1/organizations/{}/memberships", org.id),
                &c_admin,
                &t_admin,
                Some(json!({ "user_id": uid, "role": role })),
            )
            .await;
        assert_eq!(st, StatusCode::CREATED);
    }

    let (st_course, b_course) = h
        .call(
            Method::POST,
            &format!("/api/v1/organizations/{}/courses", org.id),
            &c_admin,
            &t_admin,
            Some(json!({ "title": "Distributed Systems" })),
        )
        .await;
    assert_eq!(st_course, StatusCode::CREATED);
    let course: CourseDto = serde_json::from_slice(&b_course).expect("course");

    let (st_cls, b_cls) = h
        .call(
            Method::POST,
            &format!("/api/v1/organizations/{}/classes", org.id),
            &c_admin,
            &t_admin,
            Some(json!({
                "course_id": course.id,
                "title": "Section A",
                "instructor_user_id": instr_id
            })),
        )
        .await;
    assert_eq!(st_cls, StatusCode::CREATED);
    let cls: ClassDto = serde_json::from_slice(&b_cls).expect("class");

    let (st_enr, _) = h
        .call(
            Method::POST,
            &format!(
                "/api/v1/organizations/{}/classes/{}/enrollments",
                org.id, cls.id
            ),
            &c_admin,
            &t_admin,
            Some(json!({ "user_id": learner_id })),
        )
        .await;
    assert_eq!(st_enr, StatusCode::CREATED);

    // Seed a Ready VOD asset scoped to the class.
    let asset_id = new_id();
    let now = Utc::now();
    h.media_repo
        .create_uploading_asset(NewAssetInput {
            id: asset_id,
            organization_id: org.id,
            owner_user_id: instr_id,
            class_id: Some(cls.id),
            filename: "lesson1.mp4".into(),
            declared_mime: "video/mp4".into(),
            declared_size_bytes: 2048,
            expected_sha256: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                .into(),
            raw_object_key: format!("raw/{}/{}.bin", org.id, asset_id),
            upload_id: new_id().to_string(),
            expires_upload_at: now + Duration::minutes(30),
        })
        .await
        .expect("asset");
    for state in [
        AssetState::Inspecting,
        AssetState::Queued,
        AssetState::Processing,
    ] {
        h.media_repo
            .transition_asset_status(asset_id, state, now)
            .await
            .expect("transition");
    }
    let published_prefix = format!("/media/{}/{}/1/", org.id, asset_id);
    h.media_repo
        .mark_asset_ready(asset_id, &published_prefix, vec![], now)
        .await
        .expect("ready");

    // 1. P2P kill-switch is off by default -> 403 FEATURE_DISABLED.
    let (st_disabled, b_disabled) = h
        .call(
            Method::POST,
            "/api/v1/p2p/rendezvous",
            &c_learner,
            &t_learner,
            Some(json!({ "asset_id": asset_id })),
        )
        .await;
    assert_eq!(st_disabled, StatusCode::FORBIDDEN);
    let v_disabled: Value = serde_json::from_slice(&b_disabled).expect("err json");
    assert_eq!(v_disabled["error"]["code"], "FEATURE_DISABLED");

    // 2. Learner cannot toggle org P2P setting -> 403 ACCESS_DENIED.
    let (st_forbidden_toggle, _) = h
        .call(
            Method::PATCH,
            &format!("/api/v1/organizations/{}/settings", org.id),
            &c_learner,
            &t_learner,
            Some(json!({ "p2p_enabled": true })),
        )
        .await;
    assert_eq!(st_forbidden_toggle, StatusCode::FORBIDDEN);

    // 3. OrgAdmin enables P2P delivery -> 200 OK.
    let (st_toggle, b_toggle) = h
        .call(
            Method::PATCH,
            &format!("/api/v1/organizations/{}/settings", org.id),
            &c_admin,
            &t_admin,
            Some(json!({ "p2p_enabled": true })),
        )
        .await;
    assert_eq!(st_toggle, StatusCode::OK);
    let updated_org: OrgDto = serde_json::from_slice(&b_toggle).expect("updated org");
    assert!(updated_org.p2p_enabled);

    // 4. Playback authorization now reflects p2p_enabled = true.
    let (st_pb, b_pb) = h
        .call(
            Method::GET,
            &format!("/api/v1/assets/{asset_id}/playback"),
            &c_learner,
            &t_learner,
            None,
        )
        .await;
    assert_eq!(st_pb, StatusCode::OK);
    let pb: PlaybackAuthorizationResponse = serde_json::from_slice(&b_pb).expect("playback");
    assert!(pb.p2p_enabled);

    // 5. Enrolled learner receives swarm capability token -> 200 OK.
    let (st_swarm, b_swarm) = h
        .call(
            Method::POST,
            "/api/v1/p2p/rendezvous",
            &c_learner,
            &t_learner,
            Some(json!({ "asset_id": asset_id })),
        )
        .await;
    assert_eq!(st_swarm, StatusCode::OK);
    let swarm: P2pRendezvousResponse = serde_json::from_slice(&b_swarm).expect("swarm");
    assert_eq!(swarm.asset_id, asset_id);
    assert!(
        swarm
            .swarm_id
            .starts_with(&format!("{}:{asset_id}", org.id))
    );
    assert!(!swarm.rendezvous_token.is_empty());

    // 6. Outsider is rejected -> 403 ACCESS_DENIED.
    let (st_outsider, b_outsider) = h
        .call(
            Method::POST,
            "/api/v1/p2p/rendezvous",
            &c_outsider,
            &t_outsider,
            Some(json!({ "asset_id": asset_id })),
        )
        .await;
    assert_eq!(st_outsider, StatusCode::FORBIDDEN);
    let v_outsider: Value = serde_json::from_slice(&b_outsider).expect("outsider err");
    assert_eq!(v_outsider["error"]["code"], "ACCESS_DENIED");

    // 7. Phase 6 Live SFU seam: DisabledMvpLiveProvider returns 503 FEATURE_DISABLED.
    let session_id = new_id();
    let (st_live_off, b_live_off) = h
        .call(
            Method::POST,
            &format!("/api/v1/live/sessions/{session_id}/join"),
            &c_learner,
            &t_learner,
            None,
        )
        .await;
    assert_eq!(st_live_off, StatusCode::SERVICE_UNAVAILABLE);
    let v_live_off: Value = serde_json::from_slice(&b_live_off).expect("live err");
    assert_eq!(v_live_off["error"]["code"], "FEATURE_DISABLED");

    // 8. Swap to MockLiveKitProvider -> returns 200 LiveKit-shaped grant.
    let live_harness = PilotHarness::with_config(
        false,
        Arc::new(MockLiveKitProvider::new(
            "wss://live.stt-be.local",
            b"livekit-test-secret",
        )),
    )
    .await;
    let (live_admin_id, c_live_admin, t_live_admin) = live_harness
        .seed_and_login("Live Admin", "live-admin@stt-be.local")
        .await;
    let (st_live_org, _) = live_harness
        .call(
            Method::POST,
            "/api/v1/organizations",
            &c_live_admin,
            &t_live_admin,
            Some(json!({ "name": "Live Academy" })),
        )
        .await;
    assert_eq!(st_live_org, StatusCode::CREATED);
    let _ = live_admin_id;

    let (st_live_on, b_live_on) = live_harness
        .call(
            Method::POST,
            &format!("/api/v1/live/sessions/{session_id}/join"),
            &c_live_admin,
            &t_live_admin,
            None,
        )
        .await;
    assert_eq!(st_live_on, StatusCode::OK);
    let live_grant: JoinLiveSessionResponse =
        serde_json::from_slice(&b_live_on).expect("live grant");
    assert_eq!(live_grant.session_id, session_id);
    assert_eq!(live_grant.provider, "livekit");
    assert_eq!(live_grant.endpoint_url, "wss://live.stt-be.local");
    assert!(live_grant.participant_token.starts_with("lk_"));
}
