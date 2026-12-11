// Author: ahura
use axum::Json;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use chrono::{Duration, Utc};
use stt_be_infra::repos::identity::IdempotencyLookup;

use crate::error::{ApiError, RequestId};
use crate::middleware::auth::{AuthContext, is_mutating_method};
use crate::state::AppState;

pub const IDEMPOTENCY_HEADER: &str = "idempotency-key";
const MAX_BODY_BYTES: usize = 1_048_576;

pub async fn idempotency_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if !is_mutating_method(req.method()) {
        return Ok(next.run(req).await);
    }

    let Some(raw_key) = req
        .headers()
        .get(IDEMPOTENCY_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
    else {
        return Ok(next.run(req).await);
    };

    let request_id = RequestId::from_request(&req).0;
    if raw_key.trim().is_empty() || raw_key.len() > 128 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
            "Idempotency-Key must be between 1 and 128 characters",
            request_id,
        ));
    }

    let Some(auth) = req.extensions().get::<AuthContext>().cloned() else {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "UNAUTHENTICATED",
            "authentication required",
            request_id,
        ));
    };

    let route_key = format!("{} {}", req.method(), req.uri().path());
    let (parts, body) = req.into_parts();
    let req_bytes = to_bytes(body, MAX_BODY_BYTES).await.map_err(|_| {
        ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "PAYLOAD_TOO_LARGE",
            "request body exceeds limit",
            request_id,
        )
    })?;

    let body_hash = blake3::hash(&req_bytes).as_bytes().to_vec();
    let now = Utc::now();

    match state
        .repo
        .check_idempotency(auth.user.id, &route_key, &raw_key, &body_hash, now)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
    {
        IdempotencyLookup::BodyMismatchConflict => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "IDEMPOTENCY_CONFLICT",
                "idempotency key was reused with a different request payload",
                request_id,
            ));
        }
        IdempotencyLookup::Replay {
            status_code,
            response_json,
        } => {
            let status = StatusCode::from_u16(status_code).unwrap_or(StatusCode::OK);
            return Ok((status, Json(response_json)).into_response());
        }
        IdempotencyLookup::Fresh => {}
    }

    let rebuilt_req = Request::from_parts(parts, Body::from(req_bytes));
    let response = next.run(rebuilt_req).await;

    if !response.status().is_success() {
        return Ok(response);
    }

    let status = response.status();
    let (resp_parts, resp_body) = response.into_parts();
    let resp_bytes = to_bytes(resp_body, MAX_BODY_BYTES).await.map_err(|_| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "SERVICE_UNAVAILABLE",
            "failed to buffer response",
            request_id,
        )
    })?;

    if let Ok(json_val) = serde_json::from_slice::<serde_json::Value>(&resp_bytes) {
        let _ = state
            .repo
            .save_idempotency(
                auth.user.id,
                &route_key,
                &raw_key,
                &body_hash,
                status.as_u16(),
                json_val,
                now + Duration::hours(24),
            )
            .await;
    }

    Ok(Response::from_parts(resp_parts, Body::from(resp_bytes)))
}
