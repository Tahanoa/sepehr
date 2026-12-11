// Author: ahura
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DomainError {
    #[error("authentication required")]
    Unauthorized,

    #[error("access denied: {0}")]
    Forbidden(&'static str),

    #[error("resource not found: {0}")]
    NotFound(&'static str),

    #[error("conflict: {0}")]
    Conflict(&'static str),

    #[error("invalid state transition from {from} to {to}")]
    InvalidTransition {
        from: &'static str,
        to: &'static str,
    },

    #[error("storage quota exceeded")]
    QuotaExceeded,

    #[error("invalid input: {0}")]
    InvalidInput(String),
}
