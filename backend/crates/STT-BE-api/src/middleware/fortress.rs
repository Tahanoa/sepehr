// Author: ahura
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum_extra::extract::CookieJar;
use chrono::{DateTime, Utc};
use dashmap::DashMap;
use http_body_util::BodyExt;
use stt_be_domain::entities::AuditLogEntry;
use stt_be_domain::ids::new_id;
use stt_be_infra::crypto::hash_session_token;
use stt_be_infra::envelope::{EnvelopeCipher, LocalKekRing};
use stt_be_infra::tokens::Ed25519TokenSigner;
use tokio::sync::RwLock;

use crate::error::{ApiError, RequestId};
use crate::state::AppState;

pub const MAX_JSON_NESTING_DEPTH: usize = 16;

pub struct LockdownController {
    active: AtomicBool,
    meta: RwLock<(String, DateTime<Utc>)>,
}

impl Default for LockdownController {
    fn default() -> Self {
        Self {
            active: AtomicBool::new(false),
            meta: RwLock::new(("nominal".to_owned(), Utc::now())),
        }
    }
}

impl LockdownController {
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    pub async fn set_state(&self, active: bool, reason: String) -> (bool, String, DateTime<Utc>) {
        self.active.store(active, Ordering::SeqCst);
        let now = Utc::now();
        let mut guard = self.meta.write().await;
        *guard = (reason.clone(), now);
        (active, reason, now)
    }
}

pub struct MultiTierRateBucket {
    capacity: f64,
    refill_per_sec: f64,
    buckets: DashMap<String, (f64, Instant)>,
}

impl MultiTierRateBucket {
    #[must_use]
    pub fn new(capacity: u32, refill_per_sec: u32) -> Self {
        Self {
            capacity: f64::from(capacity.max(1)),
            refill_per_sec: f64::from(refill_per_sec.max(1)),
            buckets: DashMap::new(),
        }
    }

    pub fn allow(&self, key: &str, cost: f64) -> bool {
        let now = Instant::now();
        let mut entry = self
            .buckets
            .entry(key.to_owned())
            .or_insert((self.capacity, now));

        let elapsed = now.duration_since(entry.1).as_secs_f64();
        entry.0 = (entry.0 + elapsed * self.refill_per_sec).min(self.capacity);
        entry.1 = now;

        if entry.0 >= cost {
            entry.0 -= cost;
            true
        } else {
            false
        }
    }

    pub fn penalize(&self, key: &str) {
        self.buckets.insert(key.to_owned(), (0.0, Instant::now()));
    }
}

pub struct FortressRuntime {
    pub envelope_cipher: EnvelopeCipher,
    pub token_signer: Ed25519TokenSigner,
    pub lockdown: LockdownController,
    pub rate_bucket: MultiTierRateBucket,
    pub require_login_pow: AtomicBool,
}

impl FortressRuntime {
    #[must_use]
    pub fn new(master_secret: &[u8]) -> Self {
        let kek_ring = Arc::new(LocalKekRing::from_master_secret(master_secret));
        Self {
            envelope_cipher: EnvelopeCipher::new(kek_ring),
            token_signer: Ed25519TokenSigner::from_seed_material(master_secret),
            lockdown: LockdownController::default(),
            rate_bucket: MultiTierRateBucket::new(600, 120),
            require_login_pow: AtomicBool::new(false),
        }
    }

    #[must_use]
    pub fn is_pow_required(&self) -> bool {
        self.require_login_pow.load(Ordering::Relaxed)
    }

    pub fn set_pow_required(&self, required: bool) {
        self.require_login_pow.store(required, Ordering::Relaxed);
    }
}

impl Default for FortressRuntime {
    fn default() -> Self {
        Self::new(b"STT-BE-default-ephemeral-dev-key-material")
    }
}

#[must_use]
pub fn validate_json_nesting_depth(payload: &[u8], max_depth: usize) -> bool {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;

    for &b in payload {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > max_depth {
                    return false;
                }
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    true
}

fn is_canary_trap_path(path: &str) -> bool {
    matches!(
        path,
        "/.env" | "/.git/config" | "/api/v1/internal/root-keys" | "/wp-admin" | "/actuator/env"
    )
}

pub async fn fortress_shield_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let request_id = RequestId::from_request(&req).0;
    let path = req.uri().path().to_owned();

    // 1. Sub-millisecond emergency lockdown kill-switch.
    if state.fortress.lockdown.is_active()
        && !matches!(
            path.as_str(),
            "/health/live" | "/health/ready" | "/metrics" | "/api/v1/system/lockdown"
        )
    {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "LOCKDOWN_ACTIVE",
            "system is in emergency lockdown mode",
            request_id,
        ));
    }

    let client_key = req
        .headers()
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map_or_else(|| "local-peer".to_owned(), |s| s.trim().to_owned());

    // 2. Active deception canary trap: revoke session, penalize bucket, log hash-chained alert.
    if is_canary_trap_path(&path) {
        state.metrics.inc_canary_triggers();
        state.fortress.rate_bucket.penalize(&client_key);

        let jar = CookieJar::from_headers(req.headers());
        if let Some(cookie) = jar.get(state.security.session_cookie_name()) {
            let token_hash = hash_session_token(cookie.value());
            if let Ok(Some(sess)) = state.repo.get_active_session(&token_hash, Utc::now()).await {
                let _ = state
                    .repo
                    .revoke_all_user_sessions(sess.user_id, Utc::now())
                    .await;
                state.ws_hub.evict_user(sess.user_id, None);
            }
        }

        let _ = state
            .repo
            .append_audit_log(AuditLogEntry {
                id: new_id(),
                organization_id: None,
                actor_user_id: None,
                action: "security.canary_triggered".to_owned(),
                target_type: "deception_route".to_owned(),
                target_id: None,
                metadata_json: serde_json::json!({ "path": path, "source": client_key })
                    .to_string(),
                created_at: Utc::now(),
            })
            .await;

        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "ACCESS_DENIED",
            "access denied",
            request_id,
        ));
    }

    // 3. Distributed-ready multi-tier token bucket rate limiter.
    if !state.fortress.rate_bucket.allow(&client_key, 1.0) {
        let mut resp = ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "request rate limit exceeded",
            request_id,
        )
        .into_response();
        resp.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        return Ok(resp);
    }

    // 4. Strict JSON nesting depth cap before parser deserialization.
    let is_json = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("application/json"));

    if is_json {
        let (parts, body) = req.into_parts();
        let bytes = body
            .collect()
            .await
            .map_err(|_| {
                ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "INVALID_BODY",
                    "unable to read request payload",
                    request_id,
                )
            })?
            .to_bytes();

        if !validate_json_nesting_depth(&bytes, MAX_JSON_NESTING_DEPTH) {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "JSON_DEPTH_EXCEEDED",
                "JSON payload exceeds maximum nesting depth of 16",
                request_id,
            ));
        }

        let rebuilt = Request::from_parts(parts, Body::from(bytes));
        return Ok(next.run(rebuilt).await);
    }

    Ok(next.run(req).await)
}
