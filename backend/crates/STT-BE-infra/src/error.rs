// Author: ahura
use stt_be_domain::error::DomainError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum InfraError {
    #[error(transparent)]
    Domain(#[from] DomainError),

    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),

    #[error("storage error: {0}")]
    Storage(#[from] opendal::Error),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("cryptography error: {0}")]
    Crypto(String),

    #[error("media inspection rejected ({code}): {reason}")]
    MediaQuarantined { code: String, reason: String },

    #[error("media processing failed ({code}): {reason}")]
    MediaProcessingFailed {
        code: String,
        reason: String,
        retryable: bool,
    },

    #[error("feature disabled: {0}")]
    FeatureDisabled(String),
}
