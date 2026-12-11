// Author: ahura
use axum::Json;
use axum::extract::{Extension, State};
use axum::http::{HeaderMap, StatusCode};
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};
use chrono::{Duration, Utc};
use stt_be_contracts::auth::{
    LockdownRequest, LockdownStatusResponse, LoginRequest, LoginResponse, MeResponse,
    PowChallengeResponse, RefreshTokenRequest, TokenExchangeRequest, TokenPairResponse,
};
use stt_be_domain::entities::{AuditLogEntry, MembershipStatus, SessionRecord, UserStatus};
use stt_be_domain::error::DomainError;
use stt_be_domain::ids::new_id;
use stt_be_domain::policy::is_platform_operator;
use stt_be_infra::crypto::SessionTokenPair;
use stt_be_infra::repos::identity::RefreshRotationOutcome;
use stt_be_infra::tokens::{ACCESS_TOKEN_TTL_SECS, compute_dpop_thumbprint};
use uuid::Uuid;

use crate::error::{ApiError, RequestId};
use crate::handlers::mappers::{membership_to_dto, user_to_dto};
use crate::middleware::auth::{AuthContext, verify_origin_if_present};
use crate::state::AppState;

pub const POW_HEADER: &str = "x-stt-be-pow";

fn build_session_cookie(name: &'static str, value: String, secure: bool) -> Cookie<'static> {
    Cookie::build((name, value))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Strict)
        .secure(secure)
        .build()
}

fn build_cleared_cookie(name: &'static str, secure: bool) -> Cookie<'static> {
    Cookie::build((name, ""))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Strict)
        .secure(secure)
        .removal()
        .build()
}

async fn write_security_audit(
    state: &AppState,
    actor_user_id: Option<Uuid>,
    action: &str,
    target_id: Option<Uuid>,
    metadata_json: String,
) {
    let entry = AuditLogEntry {
        id: new_id(),
        organization_id: None,
        actor_user_id,
        action: action.to_owned(),
        target_type: "session".to_owned(),
        target_id,
        metadata_json,
        created_at: Utc::now(),
    };
    let _ = state.repo.append_audit_log(entry).await;
}

/// Issue a stateless HMAC-signed SHA-256 Hashcash Proof-of-Work challenge for authentication defense.
#[utoipa::path(
    get,
    path = "/api/v1/auth/pow-challenge",
    responses((status = 200, body = PowChallengeResponse))
)]
pub async fn pow_challenge(State(state): State<AppState>) -> Json<PowChallengeResponse> {
    let expires_at = Utc::now() + Duration::minutes(5);
    let difficulty_bits = 12_u8;
    let nonce_hex = new_id().simple().to_string();
    let challenge =
        state
            .cdn_signer
            .sign_pow_challenge(&nonce_hex, difficulty_bits, expires_at.timestamp());

    Json(PowChallengeResponse {
        challenge,
        difficulty_bits,
        expires_at,
    })
}

/// Authenticate a user with credentials and issue HttpOnly SameSite=Strict session and CSRF tokens.
#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    request_body = LoginRequest,
    responses(
        (status = 200, body = LoginResponse),
        (status = 401, body = stt_be_contracts::error::ApiErrorEnvelope),
        (status = 428, body = stt_be_contracts::error::ApiErrorEnvelope),
        (status = 429, body = stt_be_contracts::error::ApiErrorEnvelope),
    )
)]
pub async fn login(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    headers: HeaderMap,
    jar: CookieJar,
    Json(req): Json<LoginRequest>,
) -> Result<(CookieJar, Json<LoginResponse>), ApiError> {
    verify_origin_if_present(&headers, &state.security, request_id)?;

    let now = Utc::now();
    let pow_hdr = headers.get(POW_HEADER).and_then(|v| v.to_str().ok());
    if state.fortress.is_pow_required() || pow_hdr.is_some() {
        let valid_pow =
            pow_hdr
                .and_then(|raw| raw.rsplit_once(':'))
                .is_some_and(|(chal, counter)| {
                    state.cdn_signer.verify_pow_solution(chal, counter, now)
                });
        if !valid_pow {
            return Err(ApiError::new(
                StatusCode::PRECONDITION_REQUIRED,
                "POW_REQUIRED",
                "valid X-STT-BE-PoW proof-of-work solution required",
                request_id,
            ));
        }
    }

    let normalized_subject = req.username_or_email.trim().to_lowercase();
    if normalized_subject.is_empty() || req.password.is_empty() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
            "credentials cannot be empty",
            request_id,
        ));
    }

    if !state
        .login_limiter
        .check_and_increment(&normalized_subject, now)
    {
        write_security_audit(
            &state,
            None,
            "auth.login.rate_limited",
            None,
            r#"{"reason":"rate_limit_exceeded"}"#.to_owned(),
        )
        .await;
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "too many login attempts; please try again shortly",
            request_id,
        ));
    }

    let identity = state
        .repo
        .find_login_identity("password", &normalized_subject)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    let stored_phc = identity.as_ref().and_then(|i| i.password_phc.as_deref());
    let password_ok = state
        .hasher
        .verify_login_password(&req.password, stored_phc)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    let Some(record) = identity.filter(|r| password_ok && r.user.status == UserStatus::Active)
    else {
        write_security_audit(
            &state,
            None,
            "auth.login.failed",
            None,
            r#"{"reason":"invalid_credentials"}"#.to_owned(),
        )
        .await;
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "INVALID_CREDENTIALS",
            "invalid credentials",
            request_id,
        ));
    };

    let pair = SessionTokenPair::generate();
    let user_agent = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.chars().take(256).collect());

    let session = SessionRecord {
        token_hash: pair.token_hash.clone(),
        user_id: record.user.id,
        csrf_secret: pair.csrf_secret,
        user_agent,
        ip_prefix: None,
        expires_at: now + Duration::hours(state.security.session_ttl_hours),
        revoked_at: None,
    };

    state
        .repo
        .create_session(session)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    let memberships = state
        .repo
        .list_user_memberships(record.user.id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    write_security_audit(
        &state,
        Some(record.user.id),
        "auth.login.succeeded",
        Some(record.user.id),
        "{}".to_owned(),
    )
    .await;

    let cookie = build_session_cookie(
        state.security.session_cookie_name(),
        pair.raw_cookie_token,
        state.security.cookie_secure,
    );

    let body = LoginResponse {
        user: user_to_dto(&record.user),
        memberships: memberships.iter().map(membership_to_dto).collect(),
        csrf_token: pair.csrf_token,
    };

    Ok((jar.add(cookie), Json(body)))
}

/// Mint a 5-minute Ed25519 access token and rotating refresh token family for the authenticated caller.
#[utoipa::path(
    post,
    path = "/api/v1/auth/tokens/exchange",
    request_body = TokenExchangeRequest,
    responses((status = 200, body = TokenPairResponse))
)]
pub async fn exchange_tokens(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Json(req): Json<TokenExchangeRequest>,
) -> Result<Json<TokenPairResponse>, ApiError> {
    let now = Utc::now();
    let dpop_jkt = req
        .dpop_public_key
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(compute_dpop_thumbprint);

    let (family_id, refresh_token) = state
        .repo
        .issue_refresh_family(
            auth.user.id,
            dpop_jkt.clone(),
            now + Duration::hours(state.security.session_ttl_hours),
            now,
        )
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    let active_orgs: Vec<Uuid> = auth
        .memberships
        .iter()
        .filter(|m| m.status == MembershipStatus::Active)
        .map(|m| m.organization_id)
        .collect();

    let access_token = state
        .fortress
        .token_signer
        .mint_access_token(
            auth.user.id,
            Some(family_id),
            active_orgs,
            dpop_jkt.clone(),
            now,
            ACCESS_TOKEN_TTL_SECS,
        )
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok(Json(TokenPairResponse {
        access_token,
        refresh_token,
        expires_in_secs: ACCESS_TOKEN_TTL_SECS,
        token_type: if dpop_jkt.is_some() {
            "DPoP".into()
        } else {
            "Bearer".into()
        },
    }))
}

/// Rotate a refresh token with automatic replay detection that revokes the entire token family.
#[utoipa::path(
    post,
    path = "/api/v1/auth/tokens/refresh",
    request_body = RefreshTokenRequest,
    responses(
        (status = 200, body = TokenPairResponse),
        (status = 401, body = stt_be_contracts::error::ApiErrorEnvelope),
    )
)]
pub async fn refresh_tokens(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Json(req): Json<RefreshTokenRequest>,
) -> Result<Json<TokenPairResponse>, ApiError> {
    let now = Utc::now();
    let presented_jkt = req
        .dpop_public_key
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(compute_dpop_thumbprint);

    let outcome = state
        .repo
        .rotate_refresh_token(
            req.refresh_token.trim(),
            presented_jkt.as_deref(),
            now + Duration::hours(state.security.session_ttl_hours),
            now,
        )
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    match outcome {
        RefreshRotationOutcome::Rotated {
            user_id,
            family_id,
            dpop_jkt,
            refresh_token,
        } => {
            let memberships = state
                .repo
                .list_user_memberships(user_id)
                .await
                .map_err(|e| ApiError::from_infra(e, request_id))?;
            let active_orgs: Vec<Uuid> = memberships
                .into_iter()
                .filter(|m| m.status == MembershipStatus::Active)
                .map(|m| m.organization_id)
                .collect();

            let access_token = state
                .fortress
                .token_signer
                .mint_access_token(
                    user_id,
                    Some(family_id),
                    active_orgs,
                    dpop_jkt.clone(),
                    now,
                    ACCESS_TOKEN_TTL_SECS,
                )
                .map_err(|e| ApiError::from_infra(e, request_id))?;

            Ok(Json(TokenPairResponse {
                access_token,
                refresh_token,
                expires_in_secs: ACCESS_TOKEN_TTL_SECS,
                token_type: if dpop_jkt.is_some() {
                    "DPoP".into()
                } else {
                    "Bearer".into()
                },
            }))
        }
        RefreshRotationOutcome::ReuseDetected { user_id, family_id } => {
            state.ws_hub.evict_user(user_id, None);
            write_security_audit(
                &state,
                Some(user_id),
                "security.refresh_token_reuse_detected",
                Some(family_id),
                r#"{"action":"family_and_sessions_revoked"}"#.to_owned(),
            )
            .await;
            Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                "TOKEN_REUSE_DETECTED",
                "refresh token replay detected; token family revoked",
                request_id,
            ))
        }
        RefreshRotationOutcome::InvalidOrExpired => Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "UNAUTHENTICATED",
            "invalid or expired refresh token",
            request_id,
        )),
    }
}

/// Activate or clear the sub-millisecond platform emergency lockdown gate (PlatformOperator only).
#[utoipa::path(
    post,
    path = "/api/v1/system/lockdown",
    request_body = LockdownRequest,
    responses(
        (status = 200, body = LockdownStatusResponse),
        (status = 403, body = stt_be_contracts::error::ApiErrorEnvelope),
    )
)]
pub async fn set_system_lockdown(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Json(req): Json<LockdownRequest>,
) -> Result<Json<LockdownStatusResponse>, ApiError> {
    if !is_platform_operator(&auth.memberships) {
        return Err(ApiError::from_domain(
            DomainError::Forbidden("platform operator privilege required"),
            request_id,
        ));
    }

    let reason = req.reason.trim().to_owned();
    let (active, saved_reason, updated_at) = state
        .fortress
        .lockdown
        .set_state(req.active, reason.clone())
        .await;

    if active {
        state.ws_hub.evict_all();
    }

    write_security_audit(
        &state,
        Some(auth.user.id),
        "system.lockdown.toggled",
        Some(auth.user.id),
        serde_json::json!({ "active": active, "reason": saved_reason }).to_string(),
    )
    .await;

    Ok(Json(LockdownStatusResponse {
        active,
        reason: saved_reason,
        updated_at,
    }))
}

/// Revoke the current session and disconnect active WebSocket streams for this session.
#[utoipa::path(
    post,
    path = "/api/v1/auth/logout",
    responses((status = 204))
)]
pub async fn logout(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    jar: CookieJar,
) -> Result<(CookieJar, StatusCode), ApiError> {
    if !auth.session_token_hash.is_empty() {
        state
            .repo
            .revoke_session(&auth.session_token_hash, Utc::now())
            .await
            .map_err(|e| ApiError::from_infra(e, request_id))?;
    }

    state.ws_hub.evict_user(auth.user.id, None);

    write_security_audit(
        &state,
        Some(auth.user.id),
        "auth.logout",
        Some(auth.user.id),
        "{}".to_owned(),
    )
    .await;

    let cleared = build_cleared_cookie(
        state.security.session_cookie_name(),
        state.security.cookie_secure,
    );
    Ok((jar.add(cleared), StatusCode::NO_CONTENT))
}

/// Revoke every active session and WebSocket stream belonging to the authenticated user.
#[utoipa::path(
    post,
    path = "/api/v1/auth/logout-all",
    responses((status = 204))
)]
pub async fn logout_all(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    jar: CookieJar,
) -> Result<(CookieJar, StatusCode), ApiError> {
    let revoked_count = state
        .repo
        .revoke_all_user_sessions(auth.user.id, Utc::now())
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    state.ws_hub.evict_user(auth.user.id, None);

    write_security_audit(
        &state,
        Some(auth.user.id),
        "auth.logout_all",
        Some(auth.user.id),
        format!(r#"{{"revoked_sessions":{revoked_count}}}"#),
    )
    .await;

    let cleared = build_cleared_cookie(
        state.security.session_cookie_name(),
        state.security.cookie_secure,
    );
    Ok((jar.add(cleared), StatusCode::NO_CONTENT))
}

/// Return the authenticated user profile, tenant memberships, and CSRF token.
#[utoipa::path(
    get,
    path = "/api/v1/me",
    responses((status = 200, body = MeResponse))
)]
pub async fn me(Extension(auth): Extension<AuthContext>) -> Json<MeResponse> {
    Json(MeResponse {
        user: user_to_dto(&auth.user),
        memberships: auth.memberships.iter().map(membership_to_dto).collect(),
        csrf_token: auth.csrf_token,
    })
}
