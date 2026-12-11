// Author: ahura
use std::sync::Arc;

use argon2::password_hash::SaltString;
use argon2::password_hash::rand_core::{OsRng, RngCore};
use argon2::{Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

use crate::error::InfraError;

#[derive(Clone)]
pub struct PasswordHasherService {
    semaphore: Arc<Semaphore>,
    dummy_hash: Arc<String>,
    pepper: Option<Arc<Zeroizing<Vec<u8>>>>,
}

impl PasswordHasherService {
    pub fn new(max_concurrent_hashes: usize) -> Result<Self, InfraError> {
        Self::with_pepper(max_concurrent_hashes, None)
    }

    pub fn with_pepper(
        max_concurrent_hashes: usize,
        pepper: Option<Vec<u8>>,
    ) -> Result<Self, InfraError> {
        let permits = max_concurrent_hashes.max(1);
        let pepper_arc = pepper
            .filter(|p| !p.is_empty())
            .map(|p| Arc::new(Zeroizing::new(p)));
        let dummy = hash_password_sync(
            "stt-be-dummy-timing-guard-password",
            pepper_arc.as_deref().map(|z| z.as_slice()),
        )?;
        Ok(Self {
            semaphore: Arc::new(Semaphore::new(permits)),
            dummy_hash: Arc::new(dummy),
            pepper: pepper_arc,
        })
    }

    pub async fn hash_password(&self, password: &str) -> Result<String, InfraError> {
        let _permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|_| InfraError::Crypto("hash semaphore closed".into()))?;
        let owned = Zeroizing::new(password.to_owned());
        let pepper = self.pepper.clone();
        tokio::task::spawn_blocking(move || {
            hash_password_sync(&owned, pepper.as_deref().map(|z| z.as_slice()))
        })
        .await
        .map_err(|e| InfraError::Crypto(format!("hash join failure: {e}")))?
    }

    /// Always performs an Argon2id verify inside the bounded semaphore, even when
    /// no user record exists, preventing account enumeration via timing side-channels.
    pub async fn verify_login_password(
        &self,
        candidate: &str,
        stored_phc: Option<&str>,
    ) -> Result<bool, InfraError> {
        let _permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|_| InfraError::Crypto("hash semaphore closed".into()))?;
        let candidate_owned = Zeroizing::new(candidate.to_owned());
        let has_real_record = stored_phc.is_some();
        let target_hash = stored_phc
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| (*self.dummy_hash).clone());
        let pepper = self.pepper.clone();

        let matched = tokio::task::spawn_blocking(move || {
            let parsed = PasswordHash::new(&target_hash)
                .map_err(|e| InfraError::Crypto(format!("invalid PHC hash: {e}")))?;
            let prepared =
                prepare_password_bytes(&candidate_owned, pepper.as_deref().map(|z| z.as_slice()));
            Ok::<bool, InfraError>(
                argon2_instance()
                    .verify_password(&prepared, &parsed)
                    .is_ok(),
            )
        })
        .await
        .map_err(|e| InfraError::Crypto(format!("verify join failure: {e}")))??;

        Ok(has_real_record && matched)
    }
}

fn prepare_password_bytes(password: &str, pepper: Option<&[u8]>) -> Zeroizing<Vec<u8>> {
    if let Some(secret_pepper) = pepper {
        let key = blake3::derive_key("STT-BE-password-pepper-v1", secret_pepper);
        let mac = blake3::keyed_hash(&key, password.as_bytes());
        Zeroizing::new(mac.as_bytes().to_vec())
    } else {
        Zeroizing::new(password.as_bytes().to_vec())
    }
}

fn argon2_instance() -> Argon2<'static> {
    let params = Params::new(19_456, 2, 1, None).unwrap_or_default();
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

fn hash_password_sync(password: &str, pepper: Option<&[u8]>) -> Result<String, InfraError> {
    let salt = SaltString::generate(&mut OsRng);
    let prepared = prepare_password_bytes(password, pepper);
    argon2_instance()
        .hash_password(&prepared, &salt)
        .map(|h| h.to_string())
        .map_err(|e| InfraError::Crypto(format!("argon2 hash failed: {e}")))
}

#[derive(Debug, Clone)]
pub struct SessionTokenPair {
    pub raw_cookie_token: String,
    pub token_hash: Vec<u8>,
    pub csrf_secret: [u8; 32],
    pub csrf_token: String,
}

impl SessionTokenPair {
    #[must_use]
    pub fn generate() -> Self {
        let mut raw_bytes = Zeroizing::new([0u8; 32]);
        let mut csrf_secret = [0u8; 32];
        OsRng.fill_bytes(&mut *raw_bytes);
        OsRng.fill_bytes(&mut csrf_secret);

        let raw_cookie_token = URL_SAFE_NO_PAD.encode(*raw_bytes);
        let token_hash = hash_session_token(&raw_cookie_token);
        let csrf_token = derive_csrf_token(&csrf_secret);

        Self {
            raw_cookie_token,
            token_hash,
            csrf_secret,
            csrf_token,
        }
    }
}

#[must_use]
pub fn hash_session_token(raw_cookie_token: &str) -> Vec<u8> {
    blake3::hash(raw_cookie_token.as_bytes())
        .as_bytes()
        .to_vec()
}

#[must_use]
pub fn derive_csrf_token(csrf_secret: &[u8; 32]) -> String {
    let tag = blake3::keyed_hash(csrf_secret, b"STT-BE-csrf-v1");
    URL_SAFE_NO_PAD.encode(tag.as_bytes())
}

#[must_use]
pub fn verify_csrf_token(csrf_secret: &[u8; 32], presented_token: &str) -> bool {
    let expected = derive_csrf_token(csrf_secret);
    let expected_bytes = expected.as_bytes();
    let presented_bytes = presented_token.as_bytes();
    expected_bytes.len() == presented_bytes.len()
        && bool::from(expected_bytes.ct_eq(presented_bytes))
}

#[derive(Clone)]
pub struct CdnCookieSigner {
    signing_key: Arc<Zeroizing<[u8; 32]>>,
}

impl CdnCookieSigner {
    #[must_use]
    pub fn new(master_secret: &[u8]) -> Self {
        let derived = blake3::derive_key("STT-BE-cdn-cookie-v1", master_secret);
        Self {
            signing_key: Arc::new(Zeroizing::new(derived)),
        }
    }

    #[must_use]
    pub fn sign_path_prefix(&self, path_prefix: &str, expires_at: DateTime<Utc>) -> String {
        let exp = expires_at.timestamp();
        let prefix_b64 = URL_SAFE_NO_PAD.encode(path_prefix.as_bytes());
        let payload = format!("{prefix_b64}.{exp}");
        let mac = blake3::keyed_hash(&self.signing_key, payload.as_bytes());
        let mac_b64 = URL_SAFE_NO_PAD.encode(mac.as_bytes());
        format!("{payload}.{mac_b64}")
    }

    #[must_use]
    pub fn verify_request_path(
        &self,
        cookie_value: &str,
        request_path: &str,
        now: DateTime<Utc>,
    ) -> bool {
        let mut parts = cookie_value.split('.');
        let (Some(prefix_b64), Some(exp_str), Some(mac_b64), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return false;
        };

        let Ok(expires_unix) = exp_str.parse::<i64>() else {
            return false;
        };
        if now.timestamp() > expires_unix {
            return false;
        }

        let Ok(prefix_bytes) = URL_SAFE_NO_PAD.decode(prefix_b64) else {
            return false;
        };
        let Ok(allowed_prefix) = std::str::from_utf8(&prefix_bytes) else {
            return false;
        };

        let payload = format!("{prefix_b64}.{exp_str}");
        let expected_mac = blake3::keyed_hash(&self.signing_key, payload.as_bytes());
        let expected_b64 = URL_SAFE_NO_PAD.encode(expected_mac.as_bytes());
        let mac_matches = expected_b64.len() == mac_b64.len()
            && bool::from(expected_b64.as_bytes().ct_eq(mac_b64.as_bytes()));

        mac_matches && !request_path.contains("..") && request_path.starts_with(allowed_prefix)
    }

    #[must_use]
    pub fn sign_upload_part(
        &self,
        asset_id: uuid::Uuid,
        part_number: u32,
        expires_at: DateTime<Utc>,
    ) -> String {
        let exp = expires_at.timestamp();
        let payload = format!("part:{asset_id}:{part_number}:{exp}");
        let mac = blake3::keyed_hash(&self.signing_key, payload.as_bytes());
        format!("{exp}.{}", URL_SAFE_NO_PAD.encode(mac.as_bytes()))
    }

    #[must_use]
    pub fn verify_upload_part(
        &self,
        asset_id: uuid::Uuid,
        part_number: u32,
        token: &str,
        now: DateTime<Utc>,
    ) -> bool {
        let mut split = token.split('.');
        let (Some(exp_str), Some(mac_b64), None) = (split.next(), split.next(), split.next())
        else {
            return false;
        };
        let Ok(exp) = exp_str.parse::<i64>() else {
            return false;
        };
        if now.timestamp() > exp {
            return false;
        }
        let payload = format!("part:{asset_id}:{part_number}:{exp}");
        let expected_mac = blake3::keyed_hash(&self.signing_key, payload.as_bytes());
        let expected_b64 = URL_SAFE_NO_PAD.encode(expected_mac.as_bytes());
        expected_b64.len() == mac_b64.len()
            && bool::from(expected_b64.as_bytes().ct_eq(mac_b64.as_bytes()))
    }

    #[must_use]
    pub fn sign_p2p_swarm_token(
        &self,
        org_id: uuid::Uuid,
        asset_id: uuid::Uuid,
        version: i32,
        user_id: uuid::Uuid,
        expires_at: DateTime<Utc>,
    ) -> String {
        let exp = expires_at.timestamp();
        let payload = format!("p2p:{org_id}:{asset_id}:v{version}:{user_id}:{exp}");
        let mac = blake3::keyed_hash(&self.signing_key, payload.as_bytes());
        format!("{exp}.{}", URL_SAFE_NO_PAD.encode(mac.as_bytes()))
    }

    #[must_use]
    pub fn sign_pow_challenge(&self, nonce_hex: &str, difficulty_bits: u8, exp: i64) -> String {
        let payload = format!("pow:{nonce_hex}:{difficulty_bits}:{exp}");
        let mac = blake3::keyed_hash(&self.signing_key, payload.as_bytes());
        format!(
            "{nonce_hex}.{difficulty_bits}.{exp}.{}",
            URL_SAFE_NO_PAD.encode(mac.as_bytes())
        )
    }

    #[must_use]
    pub fn verify_pow_solution(
        &self,
        challenge_token: &str,
        counter: &str,
        now: DateTime<Utc>,
    ) -> bool {
        let mut parts = challenge_token.split('.');
        let (Some(nonce_hex), Some(diff_str), Some(exp_str), Some(mac_b64), None) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            return false;
        };
        let (Ok(difficulty_bits), Ok(exp)) = (diff_str.parse::<u8>(), exp_str.parse::<i64>())
        else {
            return false;
        };
        if now.timestamp() > exp || difficulty_bits > 28 {
            return false;
        }
        let payload = format!("pow:{nonce_hex}:{difficulty_bits}:{exp}");
        let expected_mac = blake3::keyed_hash(&self.signing_key, payload.as_bytes());
        let expected_b64 = URL_SAFE_NO_PAD.encode(expected_mac.as_bytes());
        let mac_ok = expected_b64.len() == mac_b64.len()
            && bool::from(expected_b64.as_bytes().ct_eq(mac_b64.as_bytes()));
        if !mac_ok {
            return false;
        }

        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(format!("{challenge_token}:{counter}").as_bytes());
        leading_zero_bits(&digest) >= u32::from(difficulty_bits)
    }
}

fn leading_zero_bits(bytes: &[u8]) -> u32 {
    let mut total = 0u32;
    for &b in bytes {
        if b == 0 {
            total += 8;
        } else {
            total += b.leading_zeros();
            break;
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use chrono::Duration;

    use super::*;

    #[tokio::test]
    async fn argon2_hash_and_dummy_verification() {
        let service =
            PasswordHasherService::with_pepper(2, Some(b"test-pepper".to_vec())).expect("hasher");
        let phc = service
            .hash_password("CorrectHorseBattery!99")
            .await
            .expect("hash");

        assert!(
            service
                .verify_login_password("CorrectHorseBattery!99", Some(&phc))
                .await
                .expect("verify")
        );
        assert!(
            !service
                .verify_login_password("WrongPassword", Some(&phc))
                .await
                .expect("verify wrong")
        );
        assert!(
            !service
                .verify_login_password("Anything", None)
                .await
                .expect("verify dummy")
        );
    }

    #[test]
    fn session_csrf_and_cdn_cookie_signing() {
        let pair = SessionTokenPair::generate();
        assert!(verify_csrf_token(&pair.csrf_secret, &pair.csrf_token));
        assert!(!verify_csrf_token(&pair.csrf_secret, "tampered-token"));

        let signer = CdnCookieSigner::new(b"test-master-secret");
        let now = Utc::now();
        let token = signer.sign_path_prefix("/media/org1/asset1/v1/", now + Duration::minutes(10));

        assert!(signer.verify_request_path(&token, "/media/org1/asset1/v1/720p/seg_0001.m4s", now));
        assert!(!signer.verify_request_path(
            &token,
            "/media/org1/asset2/v1/720p/seg_0001.m4s",
            now
        ));
        assert!(!signer.verify_request_path(
            &token,
            "/media/org1/asset1/v1/../../org2/secret.m4s",
            now
        ));
        assert!(!signer.verify_request_path(
            &token,
            "/media/org1/asset1/v1/720p/seg_0001.m4s",
            now + Duration::minutes(11)
        ));
    }
}
