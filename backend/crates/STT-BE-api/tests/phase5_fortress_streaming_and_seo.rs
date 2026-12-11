// Author: ahura
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::header::{
    ACCEPT_ENCODING, AUTHORIZATION, CONTENT_ENCODING, CONTENT_RANGE, COOKIE, ETAG, IF_NONE_MATCH,
    ORIGIN, RANGE, SET_COOKIE,
};
use axum::http::{Method, Request, StatusCode};
use chrono::Utc;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use stt_be_api::app::build_router;
use stt_be_api::config::SecurityConfig;
use stt_be_api::middleware::fortress::FortressRuntime;
use stt_be_api::middleware::rate_limit::LoginRateLimiter;
use stt_be_api::state::{AlwaysReadyCheck, AppState};
use stt_be_api::telemetry::TelemetryMetrics;
use stt_be_api::ws::WsHub;
use stt_be_contracts::auth::{
    LockdownStatusResponse, LoginResponse, OrgDto, PowChallengeResponse, TokenPairResponse,
};
use stt_be_contracts::education::{ClassDto, CourseDto};
use stt_be_contracts::media::{
    CompleteUploadResponse, InitiateUploadResponse, PlaybackAuthorizationResponse,
};
use stt_be_contracts::seo::SeoPayloadDto;
use stt_be_domain::entities::{Membership, MembershipStatus, Role};
use stt_be_domain::ids::new_id;
use stt_be_infra::crypto::{CdnCookieSigner, PasswordHasherService};
use stt_be_infra::live_adapter::DisabledMvpLiveProvider;
use stt_be_infra::queue::{InMemoryJobQueue, JobQueue, QueueName};
use stt_be_infra::repos::education_chat::InMemoryEducationChatRepository;
use stt_be_infra::repos::identity::{IdentityTenantRepository, InMemoryIdentityTenantRepository};
use stt_be_infra::repos::media::InMemoryMediaAssetRepository;
use stt_be_infra::storage::ObjectStorage;
use tokio::process::Command;
use tower::ServiceExt;
use uuid::Uuid;

struct FortressHarness {
    app: Router,
    repo: Arc<InMemoryIdentityTenantRepository>,
    queue: Arc<InMemoryJobQueue>,
    storage: ObjectStorage,
    hasher: PasswordHasherService,
    fortress: Arc<FortressRuntime>,
    staging_root: std::path::PathBuf,
}

impl FortressHarness {
    async fn new(staging_root: std::path::PathBuf) -> Self {
        let repo = Arc::new(InMemoryIdentityTenantRepository::new());
        let edu_chat_repo = Arc::new(InMemoryEducationChatRepository::new());
        let media_repo = Arc::new(InMemoryMediaAssetRepository::new());
        let queue = Arc::new(InMemoryJobQueue::new());
        let storage = ObjectStorage::local_fs(&staging_root.join("bucket")).expect("fs storage");
        let hasher = PasswordHasherService::with_pepper(2, Some(b"fortress-pepper".to_vec()))
            .expect("hasher");
        let fortress = Arc::new(FortressRuntime::new(b"fortress-master-seed-99"));

        let state = AppState {
            repo: repo.clone(),
            edu_chat_repo,
            media_repo,
            queue: queue.clone(),
            storage: storage.clone(),
            ws_hub: Arc::new(WsHub::new()),
            hasher: hasher.clone(),
            cdn_signer: CdnCookieSigner::new(b"fortress-cdn-seed-99"),
            login_limiter: Arc::new(LoginRateLimiter::new(50, 60)),
            security: SecurityConfig {
                cookie_secure: true,
                allowed_origins: vec!["https://app.stt-be.local".to_owned()],
                session_ttl_hours: 24,
                login_rate_limit_max: 50,
                login_rate_limit_window_secs: 60,
            },
            readiness: Arc::new(AlwaysReadyCheck),
            staging_root: staging_root.clone(),
            metrics: Arc::new(TelemetryMetrics::new()),
            live_provider: Arc::new(DisabledMvpLiveProvider),
            fortress: fortress.clone(),
        };

        Self {
            app: build_router(state),
            repo,
            queue,
            storage,
            hasher,
            fortress,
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
        let set_cookie_full = resp
            .headers()
            .get(SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .expect("set-cookie")
            .to_owned();
        assert!(set_cookie_full.contains("__Host-stt_be_sid="));
        assert!(set_cookie_full.contains("SameSite=Strict"));
        let cookie = set_cookie_full
            .split(';')
            .next()
            .expect("cookie kv")
            .to_owned();
        let bytes = resp.into_body().collect().await.expect("body").to_bytes();
        let login: LoginResponse = serde_json::from_slice(&bytes).expect("login json");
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

fn solve_pow_challenge(challenge: &str, difficulty_bits: u8) -> String {
    for counter in 0u64..2_000_000 {
        let counter_s = counter.to_string();
        let candidate = format!("{challenge}:{counter_s}");
        let digest = Sha256::digest(candidate.as_bytes());
        let mut zeros = 0u32;
        for &b in &digest {
            if b == 0 {
                zeros += 8;
            } else {
                zeros += b.leading_zeros();
                break;
            }
        }
        if zeros >= u32::from(difficulty_bits) {
            return candidate;
        }
    }
    panic!("unable to solve PoW challenge within iteration bound");
}

async fn synthesize_low_res_lecture(path: &Path) {
    let status = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=256x144:rate=15:duration=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=44100:duration=2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-shortest",
        ])
        .arg(path)
        .status()
        .await
        .expect("ffmpeg synth");
    assert!(status.success());
}

#[tokio::test]
async fn ed25519_dpop_refresh_reuse_detection_and_hash_chained_audit_ledger() {
    let tmp = tempfile::tempdir().expect("tmp");
    let h = FortressHarness::new(tmp.path().to_path_buf()).await;
    let (uid, cookie, csrf) = h.seed_and_login("Ahura Sec", "sec@stt-be.local").await;

    // Exchange session for DPoP-bound 5-minute Ed25519 access + rotating refresh token family.
    let dpop_pub = "device-ed25519-pub-key-alpha";
    let (st_ex, b_ex) = h
        .call(
            Method::POST,
            "/api/v1/auth/tokens/exchange",
            &cookie,
            &csrf,
            Some(json!({ "dpop_public_key": dpop_pub })),
        )
        .await;
    assert_eq!(st_ex, StatusCode::OK);
    let pair1: TokenPairResponse = serde_json::from_slice(&b_ex).expect("pair1");
    assert_eq!(pair1.token_type, "DPoP");
    assert_eq!(pair1.expires_in_secs, 300);

    // Access /api/v1/me using Ed25519 bearer + matching DPoP public key.
    let ok_req = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/me")
        .header(AUTHORIZATION, format!("Bearer {}", pair1.access_token))
        .header("x-dpop-public-key", dpop_pub)
        .body(Body::empty())
        .expect("req");
    let ok_resp = h.app.clone().oneshot(ok_req).await.expect("oneshot");
    assert_eq!(ok_resp.status(), StatusCode::OK);

    // Replay of bearer token WITHOUT DPoP header must be rejected with 401.
    let missing_dpop_req = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/me")
        .header(AUTHORIZATION, format!("Bearer {}", pair1.access_token))
        .body(Body::empty())
        .expect("req");
    let missing_dpop_resp = h
        .app
        .clone()
        .oneshot(missing_dpop_req)
        .await
        .expect("oneshot");
    assert_eq!(missing_dpop_resp.status(), StatusCode::UNAUTHORIZED);

    // Legitimate refresh rotation #1 succeeds and issues refresh_token #2.
    let rot1_req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/tokens/refresh")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "refresh_token": pair1.refresh_token,
                "dpop_public_key": dpop_pub
            })
            .to_string(),
        ))
        .expect("req");
    let rot1_resp = h.app.clone().oneshot(rot1_req).await.expect("oneshot");
    assert_eq!(rot1_resp.status(), StatusCode::OK);
    let pair2: TokenPairResponse = serde_json::from_slice(
        &rot1_resp
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes(),
    )
    .expect("pair2");

    // Stolen/replayed refresh_token #1 triggers family revocation + session revocation!
    let replay_req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/tokens/refresh")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "refresh_token": pair1.refresh_token,
                "dpop_public_key": dpop_pub
            })
            .to_string(),
        ))
        .expect("req");
    let replay_resp = h.app.clone().oneshot(replay_req).await.expect("oneshot");
    assert_eq!(replay_resp.status(), StatusCode::UNAUTHORIZED);
    let replay_err: Value = serde_json::from_slice(
        &replay_resp
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes(),
    )
    .expect("err json");
    assert_eq!(replay_err["error"]["code"], "TOKEN_REUSE_DETECTED");

    // Now even refresh_token #2 in that family is dead, AND the browser session was revoked!
    let dead_fam_req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/tokens/refresh")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "refresh_token": pair2.refresh_token,
                "dpop_public_key": dpop_pub
            })
            .to_string(),
        ))
        .expect("req");
    let dead_fam_resp = h.app.clone().oneshot(dead_fam_req).await.expect("oneshot");
    assert_eq!(dead_fam_resp.status(), StatusCode::UNAUTHORIZED);

    let (st_me_cookie, _) = h
        .call(Method::GET, "/api/v1/me", &cookie, &csrf, None)
        .await;
    assert_eq!(st_me_cookie, StatusCode::UNAUTHORIZED);
    let _ = uid;

    // Verify BLAKE3 cryptographic audit chain passes, and tampering any historical entry breaks it.
    let (chain_len, valid_before) = h.repo.verify_audit_log_chain().await.expect("verify chain");
    assert!(chain_len >= 2);
    assert!(valid_before);

    h.repo.tamper_audit_entry_for_test(0, "forged.action").await;
    let (_, valid_after) = h.repo.verify_audit_log_chain().await.expect("verify chain");
    assert!(
        !valid_after,
        "tampered audit entry must break BLAKE3 hash chain"
    );
}

#[tokio::test]
async fn canary_deception_pow_json_depth_and_emergency_lockdown() {
    let tmp = tempfile::tempdir().expect("tmp");
    let h = FortressHarness::new(tmp.path().to_path_buf()).await;
    let (_, victim_cookie, victim_csrf) = h.seed_and_login("Scout", "scout@stt-be.local").await;

    // 1. Deeply nested JSON (>16 levels) rejected before deserialization.
    let deep_json = format!("{}1{}", "[".repeat(20), "]".repeat(20));
    let deep_req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/login")
        .header("content-type", "application/json")
        .header(ORIGIN, "https://app.stt-be.local")
        .body(Body::from(deep_json))
        .expect("req");
    let deep_resp = h.app.clone().oneshot(deep_req).await.expect("oneshot");
    assert_eq!(deep_resp.status(), StatusCode::BAD_REQUEST);

    // 2. Touching canary decoy path /.env revokes attached session and increments canary metric.
    let canary_req = Request::builder()
        .method(Method::GET)
        .uri("/.env")
        .header(COOKIE, &victim_cookie)
        .header("x-forwarded-for", "198.51.100.77")
        .body(Body::empty())
        .expect("req");
    let canary_resp = h.app.clone().oneshot(canary_req).await.expect("oneshot");
    assert_eq!(canary_resp.status(), StatusCode::FORBIDDEN);

    let (st_after_canary, _) = h
        .call(
            Method::GET,
            "/api/v1/me",
            &victim_cookie,
            &victim_csrf,
            None,
        )
        .await;
    assert_eq!(st_after_canary, StatusCode::UNAUTHORIZED);

    let metrics_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/metrics")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("oneshot");
    let metrics_txt = String::from_utf8(
        metrics_resp
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec(),
    )
    .expect("utf8");
    assert!(metrics_txt.contains("stt_be_canary_triggers_total 1"));

    // 3. Proof-of-Work enforcement on login when burst protection is enabled.
    h.fortress.set_pow_required(true);
    let no_pow_login = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/login")
        .header("content-type", "application/json")
        .header(ORIGIN, "https://app.stt-be.local")
        .body(Body::from(
            json!({ "username_or_email": "scout@stt-be.local", "password": "Pass!1234" })
                .to_string(),
        ))
        .expect("req");
    let no_pow_resp = h.app.clone().oneshot(no_pow_login).await.expect("oneshot");
    assert_eq!(no_pow_resp.status(), StatusCode::PRECONDITION_REQUIRED);

    let chal_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/v1/auth/pow-challenge")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("oneshot");
    let chal: PowChallengeResponse = serde_json::from_slice(
        &chal_resp
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes(),
    )
    .expect("chal");
    let solution = solve_pow_challenge(&chal.challenge, chal.difficulty_bits);

    let pow_login = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/login")
        .header("content-type", "application/json")
        .header(ORIGIN, "https://app.stt-be.local")
        .header("x-stt-be-pow", solution)
        .body(Body::from(
            json!({ "username_or_email": "scout@stt-be.local", "password": "Pass!1234" })
                .to_string(),
        ))
        .expect("req");
    let pow_login_resp = h.app.clone().oneshot(pow_login).await.expect("oneshot");
    assert_eq!(pow_login_resp.status(), StatusCode::OK);
    h.fortress.set_pow_required(false);

    // 4. PlatformOperator triggers emergency lockdown -> API drops with 503 while /health/live stays 200.
    let (op_id, op_cookie, op_csrf) = h.seed_and_login("Operator", "op@stt-be.local").await;
    let org_res = h
        .call(
            Method::POST,
            "/api/v1/organizations",
            &op_cookie,
            &op_csrf,
            Some(json!({ "name": "Ops Root" })),
        )
        .await;
    let ops_org: OrgDto = serde_json::from_slice(&org_res.1).expect("org");
    h.repo
        .create_membership(Membership {
            id: new_id(),
            organization_id: ops_org.id,
            user_id: op_id,
            role: Role::PlatformOperator,
            status: MembershipStatus::Active,
            created_at: Utc::now(),
        })
        .await
        .expect("op membership");

    let (st_lock, b_lock) = h
        .call(
            Method::POST,
            "/api/v1/system/lockdown",
            &op_cookie,
            &op_csrf,
            Some(json!({ "active": true, "reason": "incident_drill" })),
        )
        .await;
    assert_eq!(st_lock, StatusCode::OK);
    let lock_dto: LockdownStatusResponse = serde_json::from_slice(&b_lock).expect("lock dto");
    assert!(lock_dto.active);

    let (st_blocked, b_blocked) = h
        .call(Method::GET, "/api/v1/me", &op_cookie, &op_csrf, None)
        .await;
    assert_eq!(st_blocked, StatusCode::SERVICE_UNAVAILABLE);
    let err_blocked: Value = serde_json::from_slice(&b_blocked).expect("err");
    assert_eq!(err_blocked["error"]["code"], "LOCKDOWN_ACTIVE");

    let live_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/health/live")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("oneshot");
    assert_eq!(live_resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn ultra_low_bandwidth_streaming_range_etag_brotli_and_headless_seo() {
    let tmp = tempfile::tempdir().expect("tmp");
    let h = FortressHarness::new(tmp.path().to_path_buf()).await;
    let (_, c_admin, t_admin) = h
        .seed_and_login("Academy Admin", "seo-admin@stt-be.local")
        .await;

    let (_, b_org) = h
        .call(
            Method::POST,
            "/api/v1/organizations",
            &c_admin,
            &t_admin,
            Some(json!({ "name": "STT-BE Engineering Institute" })),
        )
        .await;
    let org: OrgDto = serde_json::from_slice(&b_org).expect("org");

    let (_, b_course) = h
        .call(
            Method::POST,
            &format!("/api/v1/organizations/{}/courses", org.id),
            &c_admin,
            &t_admin,
            Some(json!({ "title": "Systems Security & Resilient Streaming" })),
        )
        .await;
    let course: CourseDto = serde_json::from_slice(&b_course).expect("course");

    let (_, b_cls) = h
        .call(
            Method::POST,
            &format!("/api/v1/organizations/{}/classes", org.id),
            &c_admin,
            &t_admin,
            Some(json!({ "course_id": course.id, "title": "Cohort 1" })),
        )
        .await;
    let cls: ClassDto = serde_json::from_slice(&b_cls).expect("class");

    // 1. Headless SEO: private by default -> 404, then 200 with 100/100 JSON-LD & calibrated bounds.
    let (st_priv_seo, _) = h
        .call(
            Method::GET,
            &format!("/api/v1/public/seo/organizations/{}", org.id),
            &c_admin,
            &t_admin,
            None,
        )
        .await;
    assert_eq!(st_priv_seo, StatusCode::NOT_FOUND);

    let (st_org_seo, b_org_seo) = h
        .call(
            Method::PUT,
            &format!("/api/v1/organizations/{}/seo", org.id),
            &c_admin,
            &t_admin,
            Some(json!({
                "slug": "stt-be-engineering",
                "summary": "Hands-on systems security, Rust cryptography, and low-bandwidth media delivery.",
                "is_public_catalog": true
            })),
        )
        .await;
    assert_eq!(st_org_seo, StatusCode::OK);
    let org_seo: SeoPayloadDto = serde_json::from_slice(&b_org_seo).expect("org seo");
    assert!((50..=60).contains(&org_seo.title.chars().count()));
    assert!((150..=160).contains(&org_seo.meta_description.chars().count()));
    assert!(org_seo.json_ld_graph["@graph"].is_array());

    let (st_course_seo, _) = h
        .call(
            Method::PUT,
            &format!(
                "/api/v1/organizations/{}/courses/{}/seo",
                org.id, course.id
            ),
            &c_admin,
            &t_admin,
            Some(json!({
                "slug": "systems-security-streaming",
                "summary": "Master AES-256-GCM envelope encryption and packet-loss resilient CMAF streaming.",
                "is_public_catalog": true
            })),
        )
        .await;
    assert_eq!(st_course_seo, StatusCode::OK);

    // Check /robots.txt, /.well-known/security.txt, and /sitemap.xml
    for (uri, needle) in [
        ("/robots.txt", "Sitemap: https://stt-be.local/sitemap.xml"),
        (
            "/.well-known/security.txt",
            "Contact: mailto:security@stt-be.local",
        ),
        ("/sitemap.xml", "systems-security-streaming"),
    ] {
        let resp = h
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(uri)
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("oneshot");
        assert_eq!(resp.status(), StatusCode::OK);
        let txt = String::from_utf8(
            resp.into_body()
                .collect()
                .await
                .expect("body")
                .to_bytes()
                .to_vec(),
        )
        .expect("utf8");
        assert!(txt.contains(needle), "{uri} missing `{needle}`");
    }

    // 2. Synthesize ultra-low-res 256x144 lecture, run full upload -> inspect -> transcode pipeline.
    let mp4_path = tmp.path().join("low_res_144p.mp4");
    synthesize_low_res_lecture(&mp4_path).await;
    let raw_bytes = tokio::fs::read(&mp4_path).await.expect("read mp4");
    let sha_hex = hex::encode(Sha256::digest(&raw_bytes));

    let (st_init, b_init) = h
        .call(
            Method::POST,
            "/api/v1/assets/uploads",
            &c_admin,
            &t_admin,
            Some(json!({
                "organization_id": org.id,
                "class_id": cls.id,
                "filename": "low_res_144p.mp4",
                "content_type": "video/mp4",
                "size_bytes": raw_bytes.len(),
                "sha256_hex": sha_hex,
                "part_count": 1
            })),
        )
        .await;
    assert_eq!(st_init, StatusCode::CREATED);
    let init_dto: InitiateUploadResponse = serde_json::from_slice(&b_init).expect("init");

    let put_part = Request::builder()
        .method(Method::PUT)
        .uri(&init_dto.parts[0].upload_url)
        .body(Body::from(raw_bytes))
        .expect("put req");
    let put_resp = h.app.clone().oneshot(put_part).await.expect("put");
    assert_eq!(put_resp.status(), StatusCode::NO_CONTENT);

    let (st_comp, b_comp) = h
        .call(
            Method::POST,
            &format!("/api/v1/assets/{}/complete", init_dto.asset_id),
            &c_admin,
            &t_admin,
            Some(json!({
                "upload_id": init_dto.upload_id,
                "sha256_hex": sha_hex
            })),
        )
        .await;
    assert_eq!(st_comp, StatusCode::OK);
    let _: CompleteUploadResponse = serde_json::from_slice(&b_comp).expect("comp");

    // Verify the inspect job was enqueued cleanly, then run 256x144 inspect + CMAF packaging.
    let leased = h
        .queue
        .lease_next(
            QueueName::MediaInspect,
            "w1",
            chrono::Duration::seconds(60),
            Utc::now(),
        )
        .await
        .expect("lease")
        .expect("job");
    assert_eq!(leased.queue, QueueName::MediaInspect);

    let bundle = stt_be_infra::media_pipeline::transcode_cmaf_hls(
        &mp4_path,
        &h.staging_root.join("stage-144"),
        &h.staging_root.join("pub-144"),
        &stt_be_infra::media_pipeline::inspect_media(&mp4_path, Some(&sha_hex), 50_000_000, 600.0)
            .await
            .expect("inspect 256x144"),
        1080,
    )
    .await
    .expect("transcode 144p + audio_only");

    assert!(bundle.renditions.contains(&"audio_only".to_owned()));
    assert!(bundle.renditions.contains(&"144p".to_owned()));
    assert!(!bundle.renditions.contains(&"240p".to_owned()));

    // Upload published bundle to storage under version 1 and verify Range (206), ETag (304), and Brotli!
    let pub_dir = h.staging_root.join("pub-144");
    for rel in [
        "master.m3u8",
        "hashes.json",
        "audio_only/playlist.m3u8",
        "144p/init.mp4",
    ] {
        let data = tokio::fs::read(pub_dir.join(rel)).await.expect("read pub");
        h.storage
            .put_bytes(
                &format!("published/{}/{}/1/{rel}", org.id, init_dto.asset_id),
                data,
            )
            .await
            .expect("put storage");
    }
    let prefix = format!("/media/{}/{}/1/", org.id, init_dto.asset_id);
    let media_token = h.fortress.token_signer.public_key_base64();
    let _ = media_token;
    let signed_media_cookie = format!(
        "stt_be_media={}",
        CdnCookieSigner::new(b"fortress-cdn-seed-99")
            .sign_path_prefix(&prefix, Utc::now() + chrono::Duration::minutes(10))
    );

    // Request master.m3u8 with Accept-Encoding: br -> Brotli compressed + ETag!
    let m3u8_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{prefix}master.m3u8"))
        .header(COOKIE, &signed_media_cookie)
        .header(ACCEPT_ENCODING, "br")
        .body(Body::empty())
        .expect("m3u8 req");
    let m3u8_resp = h.app.clone().oneshot(m3u8_req).await.expect("oneshot");
    assert_eq!(m3u8_resp.status(), StatusCode::OK);
    assert_eq!(
        m3u8_resp
            .headers()
            .get(CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok()),
        Some("br")
    );
    let etag = m3u8_resp
        .headers()
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .expect("etag")
        .to_owned();

    // Conditional If-None-Match returns 304 Not Modified!
    let cond_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{prefix}master.m3u8"))
        .header(COOKIE, &signed_media_cookie)
        .header(IF_NONE_MATCH, &etag)
        .body(Body::empty())
        .expect("cond req");
    let cond_resp = h.app.clone().oneshot(cond_req).await.expect("oneshot");
    assert_eq!(cond_resp.status(), StatusCode::NOT_MODIFIED);

    // Byte-Range request on 144p/init.mp4 returns 206 Partial Content with exact 64 bytes!
    let range_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{prefix}144p/init.mp4"))
        .header(COOKIE, &signed_media_cookie)
        .header(RANGE, "bytes=0-63")
        .body(Body::empty())
        .expect("range req");
    let range_resp = h.app.clone().oneshot(range_req).await.expect("oneshot");
    assert_eq!(range_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert!(
        range_resp
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|cr| cr.starts_with("bytes 0-63/"))
    );
    let slice_bytes = range_resp
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    assert_eq!(slice_bytes.len(), 64);

    let _ = PlaybackAuthorizationResponse {
        asset_id: init_dto.asset_id,
        master_playlist_url: String::new(),
        p2p_hashes_url: String::new(),
        p2p_enabled: false,
        low_bandwidth_hints: stt_be_contracts::media::LowBandwidthHintsDto {
            audio_fallback_url: None,
            lowest_video_rendition: "144p".into(),
            recommended_start_bandwidth_bps: 160_000,
            supports_byte_range: true,
            frag_timeout_ms: 20_000,
            target_segment_duration_secs: 2,
        },
        expires_at: Utc::now(),
    };
}
