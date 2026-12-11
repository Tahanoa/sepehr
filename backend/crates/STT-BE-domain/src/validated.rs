// Author: ahura
use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::error::DomainError;

pub struct RedactedSecret<T: Zeroize> {
    inner: T,
}

impl<T: Zeroize> RedactedSecret<T> {
    #[must_use]
    pub const fn new(inner: T) -> Self {
        Self { inner }
    }

    #[must_use]
    pub const fn expose(&self) -> &T {
        &self.inner
    }
}

impl<T: Zeroize + Clone> Clone for RedactedSecret<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<T: Zeroize> Drop for RedactedSecret<T> {
    fn drop(&mut self) {
        self.inner.zeroize();
    }
}

impl<T: Zeroize> fmt::Debug for RedactedSecret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl<T: Zeroize> fmt::Display for RedactedSecret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct VerifiedEmail(String);

impl VerifiedEmail {
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let trimmed = raw.trim().to_ascii_lowercase();
        if !(3..=254).contains(&trimmed.len())
            || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(DomainError::InvalidInput("invalid email format".into()));
        }
        let Some((local, domain)) = trimmed.split_once('@') else {
            return Err(DomainError::InvalidInput(
                "email missing '@' separator".into(),
            ));
        };
        if local.is_empty()
            || domain.len() < 3
            || domain.contains('@')
            || !domain.contains('.')
            || domain.starts_with('.')
            || domain.ends_with('.')
        {
            return Err(DomainError::InvalidInput(
                "invalid email domain or local part".into(),
            ));
        }
        Ok(Self(trimmed))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SafeSlug(String);

impl SafeSlug {
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let s = raw.trim();
        if !(2..=80).contains(&s.len())
            || s.starts_with('-')
            || s.ends_with('-')
            || s.contains("--")
            || !s
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(DomainError::InvalidInput(
                "slug must be 2..80 lowercase alphanumeric characters separated by single hyphens"
                    .into(),
            ));
        }
        Ok(Self(s.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizedRelativePath(String);

impl SanitizedRelativePath {
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        if raw.is_empty()
            || raw.len() > 256
            || raw.starts_with('/')
            || raw.contains('\\')
            || raw.contains("..")
            || raw.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            return Err(DomainError::InvalidInput("unsafe relative path".into()));
        }
        if raw.split('/').any(str::is_empty) {
            return Err(DomainError::InvalidInput("empty path segment".into()));
        }
        Ok(Self(raw.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacted_secret_never_leaks_and_newtypes_enforce_invariants() {
        let secret = RedactedSecret::new("TopSecretKeyMaterial".to_owned());
        assert_eq!(format!("{secret:?}"), "[REDACTED]");
        assert_eq!(format!("{secret}"), "[REDACTED]");
        assert_eq!(secret.expose(), "TopSecretKeyMaterial");

        assert!(VerifiedEmail::parse("User@STT-BE.Local").is_ok());
        assert!(VerifiedEmail::parse("bad@@domain").is_err());

        assert!(SafeSlug::parse("distributed-systems-101").is_ok());
        assert!(SafeSlug::parse("-bad--slug").is_err());

        assert!(SanitizedRelativePath::parse("720p/seg_0001.m4s").is_ok());
        assert!(SanitizedRelativePath::parse("../etc/passwd").is_err());
    }
}
