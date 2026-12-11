// Author: ahura
use axum::{
    extract::{Request, State},
    http::{HeaderName, HeaderValue, header},
    middleware::Next,
    response::Response,
};

use crate::state::AppState;

static X_CONTENT_TYPE_OPTIONS: HeaderName = header::X_CONTENT_TYPE_OPTIONS;
static X_FRAME_OPTIONS: HeaderName = header::X_FRAME_OPTIONS;
static REFERRER_POLICY: HeaderName = header::REFERRER_POLICY;
static CONTENT_SECURITY_POLICY: HeaderName = header::CONTENT_SECURITY_POLICY;
static STRICT_TRANSPORT_SECURITY: HeaderName = header::STRICT_TRANSPORT_SECURITY;

/// Attaches hardened HTTP security response headers required for API and media responses.
pub async fn security_headers_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.insert(
        X_CONTENT_TYPE_OPTIONS.clone(),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(X_FRAME_OPTIONS.clone(), HeaderValue::from_static("DENY"));
    headers.insert(
        REFERRER_POLICY.clone(),
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    headers.insert(
        CONTENT_SECURITY_POLICY.clone(),
        HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'"),
    );
    if state.security.cookie_secure {
        headers.insert(
            STRICT_TRANSPORT_SECURITY.clone(),
            HeaderValue::from_static("max-age=31536000; includeSubDomains"),
        );
    }
    response
}
