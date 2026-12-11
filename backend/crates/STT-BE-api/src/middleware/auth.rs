// Author: ahura
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use axum_extra::extract::CookieJar;
use chrono::Utc;
use stt_be_domain::entities::{Membership, User, UserStatus};
use stt_be_infra::crypto::{derive_csrf_token, hash_session_token, verify_csrf_token};
use stt_be_infra::tokens::{DEFAULT_TOKEN_AUDIENCE, compute_dpop_thumbprint};
use uuid::Uuid;

use crate::config::SecurityConfig;
use crate::error::{ApiError, RequestId};
use crate::state::AppState;

pub const CSRF_HEADER: &str = "x-csrf-token";
pub const DPOP_PUBLIC_KEY_HEADER: &str = "x-dpop-public-key";

#[derive(Debug, Clone)]
pub struct AuthContext {
    pub user: User,
    pub memberships: Vec<Membership>,
    pub session_token_hash: Vec<u8>,
    pub csrf_secret: [u8; 32],
    pub csrf_token: String,
}

#[must_use]
pub fn is_mutating_method(method: &Method) -> bool {
    matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    )
}

pub fn verify_origin_if_present(
    headers: &HeaderMap,
    security: &SecurityConfig,
    request_id: Uuid,
) -> Result<(), ApiError> {
    let Some(origin_val) = headers.get(header::ORIGIN) else {
        return Ok(());
    };
    let origin = origin_val.to_str().unwrap_or_default();
    if !security.is_origin_allowed(origin) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "ACCESS_DENIED",
            "request origin is not permitted",
            request_id,
        ));
    }
    Ok(())
}

pub async fn require_auth_and_csrf(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let request_id = RequestId::from_request(&req).0;
    let is_mutating = is_mutating_method(req.method());

    if is_mutating {
        verify_origin_if_present(req.headers(), &state.security, request_id)?;
    }

    let now = Utc::now();

    // Path 1: Short-lived Ed25519 asymmetric bearer token (+ optional DPoP thumbprint binding).
    if let Some(authz) = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        && let Some(raw_token) = authz.strip_prefix("Bearer ")
    {
        let presented_jkt = req
            .headers()
            .get(DPOP_PUBLIC_KEY_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(compute_dpop_thumbprint);

        let claims = state
            .fortress
            .token_signer
            .verify_access_token(
                raw_token.trim(),
                DEFAULT_TOKEN_AUDIENCE,
                presented_jkt.as_deref(),
                now,
            )
            .map_err(|_| {
                ApiError::new(
                    StatusCode::UNAUTHORIZED,
                    "UNAUTHENTICATED",
                    "invalid or expired access token",
                    request_id,
                )
            })?;

        let user = state
            .repo
            .get_user(claims.sub)
            .await
            .map_err(|e| ApiError::from_infra(e, request_id))?
            .filter(|u| u.status == UserStatus::Active)
            .ok_or_else(|| {
                ApiError::new(
                    StatusCode::UNAUTHORIZED,
                    "UNAUTHENTICATED",
                    "account unavailable",
                    request_id,
                )
            })?;

        let memberships = state
            .repo
            .list_user_memberships(user.id)
            .await
            .map_err(|e| ApiError::from_infra(e, request_id))?;

        req.extensions_mut().insert(AuthContext {
            user,
            memberships,
            session_token_hash: Vec::new(),
            csrf_secret: [0u8; 32],
            csrf_token: String::new(),
        });
        return Ok(next.run(req).await);
    }

    // Path 2: Host-only session cookie + double-submit HMAC CSRF verification.
    let jar = CookieJar::from_headers(req.headers());
    let Some(cookie) = jar.get(state.security.session_cookie_name()) else {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "UNAUTHENTICATED",
            "valid session cookie or access token required",
            request_id,
        ));
    };

    let token_hash = hash_session_token(cookie.value());
    let session = state
        .repo
        .get_active_session(&token_hash, now)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "UNAUTHENTICATED",
                "session expired or revoked",
                request_id,
            )
        })?;

    let user = state
        .repo
        .get_user(session.user_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .filter(|u| u.status == UserStatus::Active)
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "UNAUTHENTICATED",
                "account unavailable",
                request_id,
            )
        })?;

    if is_mutating {
        let presented_csrf = req
            .headers()
            .get(CSRF_HEADER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        if !verify_csrf_token(&session.csrf_secret, presented_csrf) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "ACCESS_DENIED",
                "missing or invalid CSRF token",
                request_id,
            ));
        }
    }

    let memberships = state
        .repo
        .list_user_memberships(user.id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    let csrf_token = derive_csrf_token(&session.csrf_secret);
    req.extensions_mut().insert(AuthContext {
        user,
        memberships,
        session_token_hash: token_hash,
        csrf_secret: session.csrf_secret,
        csrf_token,
    });

    Ok(next.run(req).await)
}
