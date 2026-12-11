// Author: ahura
use axum::Json;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use stt_be_contracts::error::{ApiErrorEnvelope, ErrorDetail};
use stt_be_domain::error::DomainError;
use stt_be_infra::error::InfraError;
use uuid::Uuid;

#[derive(Debug, Clone, Copy)]
pub struct RequestId(pub Uuid);

impl RequestId {
    #[must_use]
    pub fn from_request(req: &Request) -> Self {
        req.extensions()
            .get::<Self>()
            .copied()
            .unwrap_or_else(|| Self(stt_be_domain::ids::new_id()))
    }
}

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub request_id: Uuid,
    pub details: Vec<ErrorDetail>,
}

impl ApiError {
    #[must_use]
    pub fn new(
        status: StatusCode,
        code: &'static str,
        message: impl Into<String>,
        request_id: Uuid,
    ) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            request_id,
            details: Vec::new(),
        }
    }

    #[must_use]
    pub fn from_domain(err: DomainError, request_id: Uuid) -> Self {
        match err {
            DomainError::Unauthorized => Self::new(
                StatusCode::UNAUTHORIZED,
                "UNAUTHENTICATED",
                "authentication required",
                request_id,
            ),
            DomainError::Forbidden(_) => Self::new(
                StatusCode::FORBIDDEN,
                "ACCESS_DENIED",
                "access to this resource is denied",
                request_id,
            ),
            DomainError::NotFound(_) => Self::new(
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                "resource not found",
                request_id,
            ),
            DomainError::Conflict(msg) => {
                Self::new(StatusCode::CONFLICT, "CONFLICT", msg, request_id)
            }
            DomainError::InvalidTransition { .. } | DomainError::QuotaExceeded => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "DOMAIN_RULE_VIOLATION",
                err.to_string(),
                request_id,
            ),
            DomainError::InvalidInput(msg) => {
                Self::new(StatusCode::BAD_REQUEST, "VALIDATION_ERROR", msg, request_id)
            }
        }
    }

    #[must_use]
    pub fn from_infra(err: InfraError, request_id: Uuid) -> Self {
        match err {
            InfraError::Domain(d) => Self::from_domain(d, request_id),
            InfraError::MediaQuarantined { code: _, reason } => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "MEDIA_REJECTED",
                reason,
                request_id,
            ),
            InfraError::FeatureDisabled(msg) => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "FEATURE_DISABLED",
                msg,
                request_id,
            ),
            other => {
                tracing::error!(request_id = %request_id, error = %other, "internal infrastructure failure");
                Self::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "SERVICE_UNAVAILABLE",
                    "service temporarily unavailable",
                    request_id,
                )
            }
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = ApiErrorEnvelope::new(self.code, self.message, self.request_id, self.details);
        (self.status, Json(body)).into_response()
    }
}
