// Author: ahura
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::header::{COOKIE, ORIGIN, SET_COOKIE};
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use stt_be_api::app::build_router;
use stt_be_api::config::SecurityConfig;
use stt_be_api::middleware::rate_limit::LoginRateLimiter;
use stt_be_api::state::{AlwaysReadyCheck, AppState};
use stt_be_api::telemetry::TelemetryMetrics;
use stt_be_api::ws::WsHub;
use stt_be_contracts::auth::{
    GuardianLinkDto, GuardianLinkStatusDto, LearnerGuardianSummaryDto, LoginResponse,
    MembershipDto, MembershipStatusDto, OrgDto, RoleDto,
};
use stt_be_contracts::error::ApiErrorEnvelope;
use stt_be_infra::crypto::{CdnCookieSigner, PasswordHasherService};
use stt_be_infra::live_adapter::DisabledMvpLiveProvider;
use stt_be_infra::queue::InMemoryJobQueue;
use stt_be_infra::repos::education_chat::InMemoryEducationChatRepository;
use stt_be_infra::repos::identity::{IdentityTenantRepository, InMemoryIdentityTenantRepository};
use stt_be_infra::repos::media::InMemoryMediaAssetRepository;
use stt_be_infra::storage::ObjectStorage;
use tower::ServiceExt;
use uuid::Uuid;

struct TestHarness {
    app: Router,
    repo: Arc<InMemoryIdentityTenantRepository>,
    hasher: PasswordHasherService,
}

impl TestHarness {
    async fn new() -> Self {
        let repo = Arc::new(InMemoryIdentityTenantRepository::new());
        let hasher = PasswordHasherService::new(2).expect("hasher");
        let state = AppState {
            repo: repo.clone(),
            edu_chat_repo: Arc::new(InMemoryEducationChatRepository::new()),
            media_repo: Arc::new(InMemoryMediaAssetRepository::new()),
            queue: Arc::new(InMemoryJobQueue::new()),
            storage: ObjectStorage::memory().expect("memory storage"),
            ws_hub: Arc::new(WsHub::new()),
            hasher: hasher.clone(),
            cdn_signer: CdnCookieSigner::new(b"test-cdn-secret"),
            login_limiter: Arc::new(LoginRateLimiter::new(5, 60)),
            security: SecurityConfig {
                cookie_secure: false,
                allowed_origins: vec!["https://app.stt-be.local".to_owned()],
                session_ttl_hours: 24,
                login_rate_limit_max: 5,
                login_rate_limit_window_secs: 60,
            },
            readiness: Arc::new(AlwaysReadyCheck),
            staging_root: std::env::temp_dir().join("stt-be-phase1-tests"),
            metrics: Arc::new(TelemetryMetrics::new()),
            live_provider: Arc::new(DisabledMvpLiveProvider),
            fortress: Arc::new(stt_be_api::middleware::fortress::FortressRuntime::default()),
        };
        let app = build_router(state);
        Self { app, repo, hasher }
    }

    async fn seed_user(&self, name: &str, email: &str, password: &str) -> Uuid {
        let phc = self.hasher.hash_password(password).await.expect("hash");
        self.repo
            .create_user(name, "password", email, Some(&phc))
            .await
            .expect("create user")
            .id
    }

    async fn login(&self, email: &str, password: &str) -> (StatusCode, Option<String>, Vec<u8>) {
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/auth/login")
            .header("content-type", "application/json")
            .header(ORIGIN, "https://app.stt-be.local")
            .body(Body::from(
                json!({ "username_or_email": email, "password": password }).to_string(),
            ))
            .expect("request");

        let resp = self.app.clone().oneshot(req).await.expect("oneshot");
        let status = resp.status();
        let cookie = resp
            .headers()
            .get(SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').next())
            .map(ToOwned::to_owned);
        let bytes = resp.into_body().collect().await.expect("body").to_bytes();
        (status, cookie, bytes.to_vec())
    }

    async fn call_json(
        &self,
        method: Method,
        uri: &str,
        cookie: Option<&str>,
        csrf: Option<&str>,
        origin: Option<&str>,
        idem_key: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Vec<u8>) {
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(c) = cookie {
            builder = builder.header(COOKIE, c);
        }
        if let Some(t) = csrf {
            builder = builder.header("x-csrf-token", t);
        }
        if let Some(o) = origin {
            builder = builder.header(ORIGIN, o);
        }
        if let Some(k) = idem_key {
            builder = builder.header("idempotency-key", k);
        }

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
        let bytes = resp.into_body().collect().await.expect("body").to_bytes();
        (status, bytes.to_vec())
    }
}

#[tokio::test]
async fn login_success_anti_enumeration_and_rate_limiting() {
    let h = TestHarness::new().await;
    h.seed_user("Ali", "ali@stt-be.local", "StrongPass!2026")
        .await;

    let (status, cookie, body) = h.login("ali@stt-be.local", "StrongPass!2026").await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("session cookie set");
    assert!(cookie.starts_with("stt_be_sid="));
    let login_resp: LoginResponse = serde_json::from_slice(&body).expect("json");
    assert!(!login_resp.csrf_token.is_empty());

    // Wrong password vs unknown account yield identical 401 envelope
    let (s_wrong, _, b_wrong) = h.login("ali@stt-be.local", "wrong").await;
    let (s_missing, _, b_missing) = h.login("nobody@stt-be.local", "wrong").await;
    assert_eq!(s_wrong, StatusCode::UNAUTHORIZED);
    assert_eq!(s_missing, StatusCode::UNAUTHORIZED);
    let e_wrong: ApiErrorEnvelope = serde_json::from_slice(&b_wrong).expect("err");
    let e_missing: ApiErrorEnvelope = serde_json::from_slice(&b_missing).expect("err");
    assert_eq!(e_wrong.error.code, "INVALID_CREDENTIALS");
    assert_eq!(e_missing.error.code, "INVALID_CREDENTIALS");

    // Exhaust remaining rate limit (max 5 in harness) for "victim@stt-be.local"
    for _ in 0..5 {
        let (s, _, _) = h.login("victim@stt-be.local", "bad").await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }
    let (s_limited, _, b_limited) = h.login("victim@stt-be.local", "bad").await;
    assert_eq!(s_limited, StatusCode::TOO_MANY_REQUESTS);
    let e_limited: ApiErrorEnvelope = serde_json::from_slice(&b_limited).expect("err");
    assert_eq!(e_limited.error.code, "RATE_LIMITED");

    let audits = h.repo.list_audit_logs(None).await.expect("audits");
    assert!(audits.iter().any(|a| a.action == "auth.login.rate_limited"));
}

#[tokio::test]
async fn csrf_and_origin_enforcement() {
    let h = TestHarness::new().await;
    h.seed_user("Admin", "admin@stt-be.local", "Pass!1234")
        .await;
    let (_, cookie, body) = h.login("admin@stt-be.local", "Pass!1234").await;
    let cookie = cookie.expect("cookie");
    let csrf = serde_json::from_slice::<LoginResponse>(&body)
        .expect("login")
        .csrf_token;

    // Disallowed Origin rejected with 403
    let (s_origin, b_origin) = h
        .call_json(
            Method::POST,
            "/api/v1/organizations",
            Some(&cookie),
            Some(&csrf),
            Some("https://evil.example"),
            None,
            Some(json!({"name": "Bad Origin Org"})),
        )
        .await;
    assert_eq!(s_origin, StatusCode::FORBIDDEN);
    let err: ApiErrorEnvelope = serde_json::from_slice(&b_origin).expect("err");
    assert_eq!(err.error.code, "ACCESS_DENIED");

    // Missing CSRF token rejected with 403
    let (s_csrf, _) = h
        .call_json(
            Method::POST,
            "/api/v1/organizations",
            Some(&cookie),
            None,
            Some("https://app.stt-be.local"),
            None,
            Some(json!({"name": "No CSRF Org"})),
        )
        .await;
    assert_eq!(s_csrf, StatusCode::FORBIDDEN);

    // Valid Origin + CSRF succeeds
    let (s_ok, _) = h
        .call_json(
            Method::POST,
            "/api/v1/organizations",
            Some(&cookie),
            Some(&csrf),
            Some("https://app.stt-be.local"),
            None,
            Some(json!({"name": "Valid Org"})),
        )
        .await;
    assert_eq!(s_ok, StatusCode::CREATED);
}

#[tokio::test]
async fn cross_tenant_idor_and_idempotency_enforcement() {
    let h = TestHarness::new().await;
    h.seed_user("Admin A", "a@stt-be.local", "Pass!1234").await;
    let user_b_id = h.seed_user("Admin B", "b@stt-be.local", "Pass!1234").await;

    let (_, cookie_a, body_a) = h.login("a@stt-be.local", "Pass!1234").await;
    let cookie_a = cookie_a.expect("cookie_a");
    let csrf_a = serde_json::from_slice::<LoginResponse>(&body_a)
        .expect("login")
        .csrf_token;

    let (_, cookie_b, body_b) = h.login("b@stt-be.local", "Pass!1234").await;
    let cookie_b = cookie_b.expect("cookie_b");
    let csrf_b = serde_json::from_slice::<LoginResponse>(&body_b)
        .expect("login")
        .csrf_token;

    // Admin A creates Org A using Idempotency-Key
    let (s1, b1) = h
        .call_json(
            Method::POST,
            "/api/v1/organizations",
            Some(&cookie_a),
            Some(&csrf_a),
            Some("https://app.stt-be.local"),
            Some("org-create-key-1"),
            Some(json!({"name": "Danesh Org"})),
        )
        .await;
    assert_eq!(s1, StatusCode::CREATED);
    let org_a: OrgDto = serde_json::from_slice(&b1).expect("org_a");
    assert_eq!(org_a.max_video_height, 1080);
    assert!(!org_a.p2p_enabled);

    // Exact replay returns identical org id
    let (s_replay, b_replay) = h
        .call_json(
            Method::POST,
            "/api/v1/organizations",
            Some(&cookie_a),
            Some(&csrf_a),
            Some("https://app.stt-be.local"),
            Some("org-create-key-1"),
            Some(json!({"name": "Danesh Org"})),
        )
        .await;
    assert_eq!(s_replay, StatusCode::CREATED);
    let org_a_replay: OrgDto = serde_json::from_slice(&b_replay).expect("replay");
    assert_eq!(org_a.id, org_a_replay.id);

    // Mutated body with same Idempotency-Key returns 409 IDEMPOTENCY_CONFLICT
    let (s_conflict, b_conflict) = h
        .call_json(
            Method::POST,
            "/api/v1/organizations",
            Some(&cookie_a),
            Some(&csrf_a),
            Some("https://app.stt-be.local"),
            Some("org-create-key-1"),
            Some(json!({"name": "Changed Org"})),
        )
        .await;
    assert_eq!(s_conflict, StatusCode::CONFLICT);
    let err_conflict: ApiErrorEnvelope = serde_json::from_slice(&b_conflict).expect("err");
    assert_eq!(err_conflict.error.code, "IDEMPOTENCY_CONFLICT");

    // Admin B creates Org B
    let (s_b, b_b) = h
        .call_json(
            Method::POST,
            "/api/v1/organizations",
            Some(&cookie_b),
            Some(&csrf_b),
            Some("https://app.stt-be.local"),
            None,
            Some(json!({"name": "Org B"})),
        )
        .await;
    assert_eq!(s_b, StatusCode::CREATED);
    let org_b: OrgDto = serde_json::from_slice(&b_b).expect("org_b");

    // Cross-tenant negative IDOR checks: Admin A cannot read or mutate Org B
    let (s_get_b, _) = h
        .call_json(
            Method::GET,
            &format!("/api/v1/organizations/{}", org_b.id),
            Some(&cookie_a),
            None,
            None,
            None,
            None,
        )
        .await;
    assert_eq!(s_get_b, StatusCode::FORBIDDEN);

    let (s_add_b, _) = h
        .call_json(
            Method::POST,
            &format!("/api/v1/organizations/{}/memberships", org_b.id),
            Some(&cookie_a),
            Some(&csrf_a),
            Some("https://app.stt-be.local"),
            None,
            Some(json!({"user_id": user_b_id, "role": "learner"})),
        )
        .await;
    assert_eq!(s_add_b, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn session_cascade_revocation_on_role_downgrade_and_logout_all() {
    let h = TestHarness::new().await;
    h.seed_user("Admin", "admin@stt-be.local", "Pass!1234")
        .await;
    let user_c_id = h
        .seed_user("Instructor C", "c@stt-be.local", "Pass!1234")
        .await;

    let (_, cookie_a, body_a) = h.login("admin@stt-be.local", "Pass!1234").await;
    let cookie_a = cookie_a.expect("cookie_a");
    let csrf_a = serde_json::from_slice::<LoginResponse>(&body_a)
        .expect("login")
        .csrf_token;

    // Also log Admin in on a second device to verify logout-all later
    let (_, cookie_a_dev2, _) = h.login("admin@stt-be.local", "Pass!1234").await;
    let cookie_a_dev2 = cookie_a_dev2.expect("cookie_a_dev2");

    let (_, b_org) = h
        .call_json(
            Method::POST,
            "/api/v1/organizations",
            Some(&cookie_a),
            Some(&csrf_a),
            Some("https://app.stt-be.local"),
            None,
            Some(json!({"name": "Academy"})),
        )
        .await;
    let org: OrgDto = serde_json::from_slice(&b_org).expect("org");

    let (s_mem, b_mem) = h
        .call_json(
            Method::POST,
            &format!("/api/v1/organizations/{}/memberships", org.id),
            Some(&cookie_a),
            Some(&csrf_a),
            Some("https://app.stt-be.local"),
            None,
            Some(json!({"user_id": user_c_id, "role": "instructor"})),
        )
        .await;
    assert_eq!(s_mem, StatusCode::CREATED);
    let mem_c: MembershipDto = serde_json::from_slice(&b_mem).expect("mem_c");

    // Instructor C logs in and verifies /me succeeds
    let (_, cookie_c, _) = h.login("c@stt-be.local", "Pass!1234").await;
    let cookie_c = cookie_c.expect("cookie_c");
    let (s_me_before, _) = h
        .call_json(
            Method::GET,
            "/api/v1/me",
            Some(&cookie_c),
            None,
            None,
            None,
            None,
        )
        .await;
    assert_eq!(s_me_before, StatusCode::OK);

    // Admin downgrades C from instructor -> learner; C's sessions must revoke immediately
    let (s_patch, _) = h
        .call_json(
            Method::PATCH,
            &format!("/api/v1/organizations/{}/memberships/{}", org.id, mem_c.id),
            Some(&cookie_a),
            Some(&csrf_a),
            Some("https://app.stt-be.local"),
            None,
            Some(json!({"role": RoleDto::Learner, "status": MembershipStatusDto::Active})),
        )
        .await;
    assert_eq!(s_patch, StatusCode::OK);

    let (s_me_after, _) = h
        .call_json(
            Method::GET,
            "/api/v1/me",
            Some(&cookie_c),
            None,
            None,
            None,
            None,
        )
        .await;
    assert_eq!(s_me_after, StatusCode::UNAUTHORIZED);

    // Admin calls logout-all on device 1 -> device 2 immediately invalidated
    let (s_logout_all, _) = h
        .call_json(
            Method::POST,
            "/api/v1/auth/logout-all",
            Some(&cookie_a),
            Some(&csrf_a),
            Some("https://app.stt-be.local"),
            None,
            None,
        )
        .await;
    assert_eq!(s_logout_all, StatusCode::NO_CONTENT);

    let (s_dev2_after, _) = h
        .call_json(
            Method::GET,
            "/api/v1/me",
            Some(&cookie_a_dev2),
            None,
            None,
            None,
            None,
        )
        .await;
    assert_eq!(s_dev2_after, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn guardian_link_lifecycle_enforces_pending_active_revoked() {
    let h = TestHarness::new().await;
    h.seed_user("Admin", "admin@stt-be.local", "Pass!1234")
        .await;
    let guardian_id = h
        .seed_user("Parent", "parent@stt-be.local", "Pass!1234")
        .await;
    let learner_id = h
        .seed_user("Student Sara", "sara@stt-be.local", "Pass!1234")
        .await;

    let (_, cookie_a, body_a) = h.login("admin@stt-be.local", "Pass!1234").await;
    let cookie_a = cookie_a.expect("cookie_a");
    let csrf_a = serde_json::from_slice::<LoginResponse>(&body_a)
        .expect("login")
        .csrf_token;

    let (_, b_org) = h
        .call_json(
            Method::POST,
            "/api/v1/organizations",
            Some(&cookie_a),
            Some(&csrf_a),
            Some("https://app.stt-be.local"),
            None,
            Some(json!({"name": "High School"})),
        )
        .await;
    let org: OrgDto = serde_json::from_slice(&b_org).expect("org");

    for (uid, role) in [(guardian_id, "guardian"), (learner_id, "learner")] {
        let (s, _) = h
            .call_json(
                Method::POST,
                &format!("/api/v1/organizations/{}/memberships", org.id),
                Some(&cookie_a),
                Some(&csrf_a),
                Some("https://app.stt-be.local"),
                None,
                Some(json!({"user_id": uid, "role": role})),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED);
    }

    let (_, cookie_g, _) = h.login("parent@stt-be.local", "Pass!1234").await;
    let cookie_g = cookie_g.expect("cookie_g");

    // Admin creates guardian link in Pending status
    let (s_link, b_link) = h
        .call_json(
            Method::POST,
            &format!("/api/v1/organizations/{}/guardian-links", org.id),
            Some(&cookie_a),
            Some(&csrf_a),
            Some("https://app.stt-be.local"),
            None,
            Some(json!({"guardian_user_id": guardian_id, "learner_user_id": learner_id})),
        )
        .await;
    assert_eq!(s_link, StatusCode::CREATED);
    let link: GuardianLinkDto = serde_json::from_slice(&b_link).expect("link");
    assert_eq!(link.status, GuardianLinkStatusDto::Pending);

    let summary_uri = format!(
        "/api/v1/organizations/{}/guardian/learners/{}",
        org.id, learner_id
    );

    // Pending -> denied
    let (s_pending, _) = h
        .call_json(
            Method::GET,
            &summary_uri,
            Some(&cookie_g),
            None,
            None,
            None,
            None,
        )
        .await;
    assert_eq!(s_pending, StatusCode::FORBIDDEN);

    // Activate -> allowed
    let (s_act, _) = h
        .call_json(
            Method::PATCH,
            &format!(
                "/api/v1/organizations/{}/guardian-links/{}",
                org.id, link.id
            ),
            Some(&cookie_a),
            Some(&csrf_a),
            Some("https://app.stt-be.local"),
            None,
            Some(json!({"status": "active"})),
        )
        .await;
    assert_eq!(s_act, StatusCode::OK);

    let (s_ok, b_ok) = h
        .call_json(
            Method::GET,
            &summary_uri,
            Some(&cookie_g),
            None,
            None,
            None,
            None,
        )
        .await;
    assert_eq!(s_ok, StatusCode::OK);
    let summary: LearnerGuardianSummaryDto = serde_json::from_slice(&b_ok).expect("summary");
    assert_eq!(summary.display_name, "Student Sara");

    // Revoke -> denied again
    let (s_rev, _) = h
        .call_json(
            Method::PATCH,
            &format!(
                "/api/v1/organizations/{}/guardian-links/{}",
                org.id, link.id
            ),
            Some(&cookie_a),
            Some(&csrf_a),
            Some("https://app.stt-be.local"),
            None,
            Some(json!({"status": "revoked"})),
        )
        .await;
    assert_eq!(s_rev, StatusCode::OK);

    let (s_rev_check, _) = h
        .call_json(
            Method::GET,
            &summary_uri,
            Some(&cookie_g),
            None,
            None,
            None,
            None,
        )
        .await;
    assert_eq!(s_rev_check, StatusCode::FORBIDDEN);
}
