// Author: ahura
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::header::{COOKIE, ORIGIN, SET_COOKIE};
use axum::http::{Method, Request, StatusCode};
use chrono::Utc;
use futures_util::StreamExt;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use stt_be_api::app::build_router;
use stt_be_api::config::SecurityConfig;
use stt_be_api::middleware::rate_limit::LoginRateLimiter;
use stt_be_api::state::{AlwaysReadyCheck, AppState};
use stt_be_api::telemetry::TelemetryMetrics;
use stt_be_api::ws::{OutboxDispatcher, WsHub};
use stt_be_contracts::auth::{LearnerGuardianSummaryDto, LoginResponse, OrgDto};
use stt_be_contracts::chat::{ChannelDto, MessageDto, ReadReceiptDto, WsEventEnvelope};
use stt_be_contracts::education::{ClassDto, CourseDto};
use stt_be_infra::crypto::{CdnCookieSigner, PasswordHasherService};
use stt_be_infra::live_adapter::DisabledMvpLiveProvider;
use stt_be_infra::queue::InMemoryJobQueue;
use stt_be_infra::repos::education_chat::{
    EducationChatRepository, InMemoryEducationChatRepository,
};
use stt_be_infra::repos::identity::{IdentityTenantRepository, InMemoryIdentityTenantRepository};
use stt_be_infra::repos::media::{
    InMemoryMediaAssetRepository, MediaAssetRepository, NewAssetInput,
};
use stt_be_infra::storage::ObjectStorage;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::Message as TungsteniteMessage;
use tower::ServiceExt;
use uuid::Uuid;

struct ChatHarness {
    app: Router,
    repo: Arc<InMemoryIdentityTenantRepository>,
    edu_repo: Arc<InMemoryEducationChatRepository>,
    media_repo: Arc<InMemoryMediaAssetRepository>,
    ws_hub: Arc<WsHub>,
    hasher: PasswordHasherService,
}

impl ChatHarness {
    async fn new() -> Self {
        let repo = Arc::new(InMemoryIdentityTenantRepository::new());
        let edu_repo = Arc::new(InMemoryEducationChatRepository::new());
        let media_repo = Arc::new(InMemoryMediaAssetRepository::new());
        let ws_hub = Arc::new(WsHub::new());
        let hasher = PasswordHasherService::new(2).expect("hasher");

        let state = AppState {
            repo: repo.clone(),
            edu_chat_repo: edu_repo.clone(),
            media_repo: media_repo.clone(),
            queue: Arc::new(InMemoryJobQueue::new()),
            storage: ObjectStorage::memory().expect("memory storage"),
            ws_hub: ws_hub.clone(),
            hasher: hasher.clone(),
            cdn_signer: CdnCookieSigner::new(b"phase2-test-secret"),
            login_limiter: Arc::new(LoginRateLimiter::new(20, 60)),
            security: SecurityConfig {
                cookie_secure: false,
                allowed_origins: vec!["https://app.stt-be.local".to_owned()],
                session_ttl_hours: 24,
                login_rate_limit_max: 20,
                login_rate_limit_window_secs: 60,
            },
            readiness: Arc::new(AlwaysReadyCheck),
            staging_root: std::env::temp_dir().join("stt-be-phase2-tests"),
            metrics: Arc::new(TelemetryMetrics::new()),
            live_provider: Arc::new(DisabledMvpLiveProvider),
            fortress: Arc::new(stt_be_api::middleware::fortress::FortressRuntime::default()),
        };

        Self {
            app: build_router(state),
            repo,
            edu_repo,
            media_repo,
            ws_hub,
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
        idem_key: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Vec<u8>) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(COOKIE, cookie)
            .header("x-csrf-token", csrf)
            .header(ORIGIN, "https://app.stt-be.local");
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
async fn education_rbac_and_guardian_active_classes_summary() {
    let h = ChatHarness::new().await;
    let (_, c_admin, t_admin) = h.seed_and_login("Admin", "admin@stt-be.local").await;
    let (instr_id, _, _) = h.seed_and_login("Instr 1", "i1@stt-be.local").await;
    let (other_instr_id, c_other_instr, t_other_instr) =
        h.seed_and_login("Instr 2", "i2@stt-be.local").await;
    let (learner_id, c_learner, t_learner) = h.seed_and_login("Sara", "sara@stt-be.local").await;
    let (guardian_id, c_guard, t_guard) = h.seed_and_login("Parent", "parent@stt-be.local").await;

    let (_, b_org) = h
        .call(
            Method::POST,
            "/api/v1/organizations",
            &c_admin,
            &t_admin,
            None,
            Some(json!({"name": "STT-BE Academy"})),
        )
        .await;
    let org: OrgDto = serde_json::from_slice(&b_org).expect("org");

    for (uid, role) in [
        (instr_id, "instructor"),
        (other_instr_id, "instructor"),
        (learner_id, "learner"),
        (guardian_id, "guardian"),
    ] {
        let (s, _) = h
            .call(
                Method::POST,
                &format!("/api/v1/organizations/{}/memberships", org.id),
                &c_admin,
                &t_admin,
                None,
                Some(json!({"user_id": uid, "role": role})),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED);
    }

    // Learner cannot create a course
    let (s_deny, _) = h
        .call(
            Method::POST,
            &format!("/api/v1/organizations/{}/courses", org.id),
            &c_learner,
            &t_learner,
            None,
            Some(json!({"title": "Unauthorized Course"})),
        )
        .await;
    assert_eq!(s_deny, StatusCode::FORBIDDEN);

    let (s_course, b_course) = h
        .call(
            Method::POST,
            &format!("/api/v1/organizations/{}/courses", org.id),
            &c_admin,
            &t_admin,
            None,
            Some(json!({"title": "Distributed Rust"})),
        )
        .await;
    assert_eq!(s_course, StatusCode::CREATED);
    let course: CourseDto = serde_json::from_slice(&b_course).expect("course");

    let (s_cls, b_cls) = h
        .call(
            Method::POST,
            &format!("/api/v1/organizations/{}/classes", org.id),
            &c_admin,
            &t_admin,
            None,
            Some(json!({"course_id": course.id, "title": "Cohort Alpha", "instructor_user_id": instr_id})),
        )
        .await;
    assert_eq!(s_cls, StatusCode::CREATED);
    let class: ClassDto = serde_json::from_slice(&b_cls).expect("class");

    // Unassigned Instructor 2 cannot enroll learners into Cohort Alpha
    let (s_unassigned, _) = h
        .call(
            Method::POST,
            &format!(
                "/api/v1/organizations/{}/classes/{}/enrollments",
                org.id, class.id
            ),
            &c_other_instr,
            &t_other_instr,
            None,
            Some(json!({"user_id": learner_id})),
        )
        .await;
    assert_eq!(s_unassigned, StatusCode::FORBIDDEN);

    let (s_enr, _) = h
        .call(
            Method::POST,
            &format!(
                "/api/v1/organizations/{}/classes/{}/enrollments",
                org.id, class.id
            ),
            &c_admin,
            &t_admin,
            None,
            Some(json!({"user_id": learner_id})),
        )
        .await;
    assert_eq!(s_enr, StatusCode::CREATED);

    // Link & activate guardian -> verify real course count + class title returned
    let (_, b_link) = h
        .call(
            Method::POST,
            &format!("/api/v1/organizations/{}/guardian-links", org.id),
            &c_admin,
            &t_admin,
            None,
            Some(json!({"guardian_user_id": guardian_id, "learner_user_id": learner_id})),
        )
        .await;
    let link_id = serde_json::from_slice::<Value>(&b_link).expect("json")["id"]
        .as_str()
        .expect("id")
        .to_owned();
    let (s_act, _) = h
        .call(
            Method::PATCH,
            &format!("/api/v1/organizations/{}/guardian-links/{link_id}", org.id),
            &c_admin,
            &t_admin,
            None,
            Some(json!({"status": "active"})),
        )
        .await;
    assert_eq!(s_act, StatusCode::OK);

    let (s_sum, b_sum) = h
        .call(
            Method::GET,
            &format!(
                "/api/v1/organizations/{}/guardian/learners/{}",
                org.id, learner_id
            ),
            &c_guard,
            &t_guard,
            None,
            None,
        )
        .await;
    assert_eq!(s_sum, StatusCode::OK);
    let summary: LearnerGuardianSummaryDto = serde_json::from_slice(&b_sum).expect("summary");
    assert_eq!(summary.active_course_count, 1);
    assert_eq!(summary.active_class_titles, vec!["Cohort Alpha"]);
}

#[tokio::test]
async fn durable_chat_sequencing_xss_concurrency_attachments_and_resync() {
    let h = ChatHarness::new().await;
    let (admin_id, c_admin, t_admin) = h.seed_and_login("Admin", "admin@stt-be.local").await;
    let (learner_id, c_learner, t_learner) = h.seed_and_login("Reza", "reza@stt-be.local").await;

    let (_, b_org) = h
        .call(
            Method::POST,
            "/api/v1/organizations",
            &c_admin,
            &t_admin,
            None,
            Some(json!({"name": "Chat Org"})),
        )
        .await;
    let org: OrgDto = serde_json::from_slice(&b_org).expect("org");

    let (s_m, _) = h
        .call(
            Method::POST,
            &format!("/api/v1/organizations/{}/memberships", org.id),
            &c_admin,
            &t_admin,
            None,
            Some(json!({"user_id": learner_id, "role": "learner"})),
        )
        .await;
    assert_eq!(s_m, StatusCode::CREATED);

    let (s_ch, b_ch) = h
        .call(
            Method::POST,
            &format!("/api/v1/organizations/{}/channels", org.id),
            &c_admin,
            &t_admin,
            None,
            Some(json!({
                "name": "general",
                "visibility": "org_public",
                "member_user_ids": [learner_id]
            })),
        )
        .await;
    assert_eq!(s_ch, StatusCode::CREATED);
    let channel: ChannelDto = serde_json::from_slice(&b_ch).expect("channel");

    // Create a pending (non-Ready) asset -> attaching must be blocked (422)
    let pending_asset = h
        .media_repo
        .create_uploading_asset(NewAssetInput {
            id: stt_be_domain::ids::new_id(),
            organization_id: org.id,
            owner_user_id: admin_id,
            class_id: None,
            filename: "unverified.mp4".to_owned(),
            declared_mime: "video/mp4".to_owned(),
            declared_size_bytes: 1024,
            expected_sha256: "a".repeat(64),
            raw_object_key: "raw/pending.bin".to_owned(),
            upload_id: "u1".to_owned(),
            expires_upload_at: Utc::now() + chrono::Duration::hours(1),
        })
        .await
        .expect("asset");

    let (s_att_block, _) = h
        .call(
            Method::POST,
            &format!("/api/v1/channels/{}/messages", channel.id),
            &c_learner,
            &t_learner,
            None,
            Some(json!({"body": "check video", "attachment_asset_id": pending_asset.id})),
        )
        .await;
    assert_eq!(s_att_block, StatusCode::UNPROCESSABLE_ENTITY);

    // Send 3 durable messages (with idempotency retry on #2 and XSS payload on #1)
    let (s1, b1) = h
        .call(
            Method::POST,
            &format!("/api/v1/channels/{}/messages", channel.id),
            &c_learner,
            &t_learner,
            None,
            Some(json!({"body": "Hi <script>alert(1)</script>"})),
        )
        .await;
    assert_eq!(s1, StatusCode::CREATED);
    let m1: MessageDto = serde_json::from_slice(&b1).expect("m1");
    assert_eq!(m1.seq, 1);
    assert_eq!(m1.body, "Hi &lt;script&gt;alert(1)&lt;/script&gt;");

    let (s2, b2) = h
        .call(
            Method::POST,
            &format!("/api/v1/channels/{}/messages", channel.id),
            &c_learner,
            &t_learner,
            Some("msg-retry-2"),
            Some(json!({"body": "Second"})),
        )
        .await;
    assert_eq!(s2, StatusCode::CREATED);
    let m2: MessageDto = serde_json::from_slice(&b2).expect("m2");
    assert_eq!(m2.seq, 2);

    let (s2_retry, b2_retry) = h
        .call(
            Method::POST,
            &format!("/api/v1/channels/{}/messages", channel.id),
            &c_learner,
            &t_learner,
            Some("msg-retry-2"),
            Some(json!({"body": "Second"})),
        )
        .await;
    assert_eq!(s2_retry, StatusCode::CREATED);
    let m2_retry: MessageDto = serde_json::from_slice(&b2_retry).expect("m2_retry");
    assert_eq!(m2_retry.id, m2.id);

    let (_, b3) = h
        .call(
            Method::POST,
            &format!("/api/v1/channels/{}/messages", channel.id),
            &c_learner,
            &t_learner,
            None,
            Some(json!({"body": "Third"})),
        )
        .await;
    let m3: MessageDto = serde_json::from_slice(&b3).expect("m3");
    assert_eq!(m3.seq, 3);

    // Optimistic concurrency edit
    let (s_edit, b_edit) = h
        .call(
            Method::PATCH,
            &format!("/api/v1/messages/{}", m1.id),
            &c_learner,
            &t_learner,
            None,
            Some(json!({"body": "Edited clean text", "expected_version": 1})),
        )
        .await;
    assert_eq!(s_edit, StatusCode::OK);
    let m1_edited: MessageDto = serde_json::from_slice(&b_edit).expect("edited");
    assert_eq!(m1_edited.version, 2);

    let (s_stale, _) = h
        .call(
            Method::PATCH,
            &format!("/api/v1/messages/{}", m1.id),
            &c_learner,
            &t_learner,
            None,
            Some(json!({"body": "Stale overwrite", "expected_version": 1})),
        )
        .await;
    assert_eq!(s_stale, StatusCode::CONFLICT);

    // Simulate dispatcher stopped prior to outbox publish -> verify outbox backlog + after_seq resync
    let (backlog, _) = h
        .edu_repo
        .outbox_backlog_stats(Utc::now())
        .await
        .expect("stats");
    assert!(backlog >= 3);

    let (s_resync, b_resync) = h
        .call(
            Method::GET,
            &format!(
                "/api/v1/channels/{}/messages?after_seq=1&limit=10",
                channel.id
            ),
            &c_learner,
            &t_learner,
            None,
            None,
        )
        .await;
    assert_eq!(s_resync, StatusCode::OK);
    let missed: Vec<MessageDto> = serde_json::from_slice(&b_resync).expect("missed");
    let seqs: Vec<i64> = missed.iter().map(|m| m.seq).collect();
    assert_eq!(seqs, vec![2, 3]);

    // Monotonic read receipt cannot regress
    let (_, b_r1) = h
        .call(
            Method::PUT,
            &format!("/api/v1/channels/{}/receipts", channel.id),
            &c_learner,
            &t_learner,
            None,
            Some(json!({"last_read_seq": 3})),
        )
        .await;
    assert_eq!(
        serde_json::from_slice::<ReadReceiptDto>(&b_r1)
            .expect("r1")
            .last_read_seq,
        3
    );

    let (_, b_r2) = h
        .call(
            Method::PUT,
            &format!("/api/v1/channels/{}/receipts", channel.id),
            &c_learner,
            &t_learner,
            None,
            Some(json!({"last_read_seq": 1})),
        )
        .await;
    assert_eq!(
        serde_json::from_slice::<ReadReceiptDto>(&b_r2)
            .expect("r2")
            .last_read_seq,
        3
    );
}

#[tokio::test]
async fn realtime_websocket_origin_fanout_slow_consumer_and_revocation() {
    let h = ChatHarness::new().await;
    let (_, c_admin, t_admin) = h.seed_and_login("Admin", "admin@stt-be.local").await;

    let (_, b_org) = h
        .call(
            Method::POST,
            "/api/v1/organizations",
            &c_admin,
            &t_admin,
            None,
            Some(json!({"name": "WS Org"})),
        )
        .await;
    let org: OrgDto = serde_json::from_slice(&b_org).expect("org");

    let (_, b_ch) = h
        .call(
            Method::POST,
            &format!("/api/v1/organizations/{}/channels", org.id),
            &c_admin,
            &t_admin,
            None,
            Some(json!({"name": "live-room", "visibility": "org_public"})),
        )
        .await;
    let channel: ChannelDto = serde_json::from_slice(&b_ch).expect("channel");

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let app_clone = h.app.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app_clone).await;
    });

    // 1. Disallowed Origin rejected with 403
    let mut bad_req = format!("ws://{addr}/api/v1/channels/{}/ws", channel.id)
        .into_client_request()
        .expect("ws req");
    bad_req
        .headers_mut()
        .insert("Origin", "https://evil.example".parse().expect("hdr"));
    bad_req
        .headers_mut()
        .insert("Cookie", c_admin.parse().expect("cookie"));
    let bad_err = tokio_tungstenite::connect_async(bad_req)
        .await
        .expect_err("evil origin must fail handshake");
    assert!(bad_err.to_string().contains("403"));

    // 2. Valid Origin + session cookie connects and receives OutboxDispatcher event
    let mut ok_req = format!("ws://{addr}/api/v1/channels/{}/ws", channel.id)
        .into_client_request()
        .expect("ws req");
    ok_req
        .headers_mut()
        .insert("Origin", "https://app.stt-be.local".parse().expect("hdr"));
    ok_req
        .headers_mut()
        .insert("Cookie", c_admin.parse().expect("cookie"));
    let (mut ws_stream, _) = tokio_tungstenite::connect_async(ok_req)
        .await
        .expect("ws handshake");

    let (s_msg, _) = h
        .call(
            Method::POST,
            &format!("/api/v1/channels/{}/messages", channel.id),
            &c_admin,
            &t_admin,
            None,
            Some(json!({"body": "Hello WebSocket!"})),
        )
        .await;
    assert_eq!(s_msg, StatusCode::CREATED);

    let dispatched = OutboxDispatcher::dispatch_batch(h.edu_repo.as_ref(), &h.ws_hub, 50)
        .await
        .expect("dispatch");
    assert_eq!(dispatched, 1);

    let frame = tokio::time::timeout(std::time::Duration::from_secs(3), ws_stream.next())
        .await
        .expect("ws timeout")
        .expect("frame")
        .expect("ok frame");
    let text = frame.into_text().expect("text frame");
    let env: WsEventEnvelope = serde_json::from_str(&text).expect("envelope");
    assert_eq!(env.version, 1);
    assert_eq!(env.event_type, "message.created");
    assert_eq!(env.seq, 1);

    // 3. Logout-all immediately evicts active WebSocket with code 4001
    let (s_logout, _) = h
        .call(
            Method::POST,
            "/api/v1/auth/logout-all",
            &c_admin,
            &t_admin,
            None,
            None,
        )
        .await;
    assert_eq!(s_logout, StatusCode::NO_CONTENT);

    let closed_frame = tokio::time::timeout(std::time::Duration::from_secs(3), ws_stream.next())
        .await
        .expect("eviction timeout")
        .expect("close item")
        .expect("close frame");
    match closed_frame {
        TungsteniteMessage::Close(Some(cf)) => {
            assert_eq!(u16::from(cf.code), 4001);
        }
        other => panic!("expected close frame 4001, got {other:?}"),
    }

    // 4. Slow-consumer bounded queue eviction (300 x 32KB bursts > 128 capacity => close 4008)
    let (admin2_id, c_admin2, _) = h.seed_and_login("Admin2", "admin2@stt-be.local").await;
    h.repo
        .create_membership(stt_be_domain::entities::Membership {
            id: stt_be_domain::ids::new_id(),
            organization_id: org.id,
            user_id: admin2_id,
            role: stt_be_domain::entities::Role::Learner,
            status: stt_be_domain::entities::MembershipStatus::Active,
            created_at: Utc::now(),
        })
        .await
        .expect("admin2 org membership");
    let mut slow_req = format!("ws://{addr}/api/v1/channels/{}/ws", channel.id)
        .into_client_request()
        .expect("ws req");
    slow_req
        .headers_mut()
        .insert("Origin", "https://app.stt-be.local".parse().expect("hdr"));
    slow_req
        .headers_mut()
        .insert("Cookie", c_admin2.parse().expect("cookie"));
    let (mut slow_stream, _) = tokio_tungstenite::connect_async(slow_req)
        .await
        .expect("slow ws connect");

    // Pause reading and flood 300 32KB events (> 256 broadcast & > 128 bounded mpsc => close 4008)
    let filler = "x".repeat(32 * 1024);
    for i in 10..=310 {
        h.ws_hub.publish_event(&WsEventEnvelope {
            version: 1,
            event_id: stt_be_domain::ids::new_id(),
            event_type: "message.created".to_owned(),
            channel_id: channel.id,
            seq: i,
            occurred_at: Utc::now(),
            payload: json!({"seq": i, "pad": filler}),
        });
    }
    // Give forwarder a moment to saturate bounded 128-slot channel and trigger eviction
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    let mut saw_4008 = false;
    while let Ok(Some(Ok(msg))) =
        tokio::time::timeout(std::time::Duration::from_secs(2), slow_stream.next()).await
    {
        if let TungsteniteMessage::Close(Some(cf)) = msg
            && u16::from(cf.code) == 4008
        {
            saw_4008 = true;
            break;
        }
    }
    assert!(
        saw_4008,
        "slow consumer must be evicted with close code 4008"
    );
}
