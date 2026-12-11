// Author: ahura
use axum::Json;
use axum::extract::{Extension, State};
use axum::http::StatusCode;
use serde::Serialize;

use crate::error::{ApiError, RequestId};
use crate::state::AppState;

#[derive(Serialize)]
pub struct HealthResponse {
    pub status: &'static str,
}

pub async fn liveness() -> (StatusCode, Json<HealthResponse>) {
    (StatusCode::OK, Json(HealthResponse { status: "ok" }))
}

pub async fn readiness(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
) -> Result<(StatusCode, Json<HealthResponse>), ApiError> {
    if state.readiness.is_ready().await {
        return Ok((StatusCode::OK, Json(HealthResponse { status: "ready" })));
    }
    Err(ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "DEPENDENCY_NOT_READY",
        "required dependencies are not ready",
        request_id,
    ))
}
