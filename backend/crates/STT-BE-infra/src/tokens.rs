// Author: ahura
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use stt_be_domain::ids::new_id;

use crate::error::InfraError;

pub const TOKEN_ISSUER: &str = "STT-BE";
pub const DEFAULT_TOKEN_AUDIENCE: &str = "stt-be-api";
pub const ACCESS_TOKEN_TTL_SECS: i64 = 300;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccessTokenClaims {
    pub iss: String,
    pub aud: String,
    pub sub: Uuid,
    pub family_id: Option<Uuid>,
    pub org_ids: Vec<Uuid>,
    pub iat: i64,
    pub exp: i64,
    pub jti: Uuid,
    pub dpop_jkt: Option<String>,
}

/// Asymmetric Ed25519 token issuer and strict verifier (immune to algorithm-confusion attacks).
#[derive(Clone)]
pub struct Ed25519TokenSigner {
    signing_key: Arc<SigningKey>,
    verifying_key: VerifyingKey,
}

impl Ed25519TokenSigner {
    #[must_use]
    pub fn from_seed_material(seed_material: &[u8]) -> Self {
        let derived = blake3::derive_key("STT-BE-ed25519-signing-seed-v1", seed_material);
        let signing_key = SigningKey::from_bytes(&derived);
        let verifying_key = signing_key.verifying_key();
        Self {
            signing_key: Arc::new(signing_key),
            verifying_key,
        }
    }

    #[must_use]
    pub fn public_key_base64(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.verifying_key.as_bytes())
    }

    pub fn mint_access_token(
        &self,
        sub: Uuid,
        family_id: Option<Uuid>,
        org_ids: Vec<Uuid>,
        dpop_jkt: Option<String>,
        now: DateTime<Utc>,
        ttl_secs: i64,
    ) -> Result<String, InfraError> {
        let iat = now.timestamp();
        let exp = iat.saturating_add(ttl_secs.clamp(30, ACCESS_TOKEN_TTL_SECS));
        let claims = AccessTokenClaims {
            iss: TOKEN_ISSUER.to_owned(),
            aud: DEFAULT_TOKEN_AUDIENCE.to_owned(),
            sub,
            family_id,
            org_ids,
            iat,
            exp,
            jti: new_id(),
            dpop_jkt,
        };
        let claims_json = serde_json::to_vec(&claims)?;
        let claims_b64 = URL_SAFE_NO_PAD.encode(&claims_json);
        let signing_input = format!("sttv1.{claims_b64}");
        let sig: Signature = self.signing_key.sign(signing_input.as_bytes());
        let sig_b64 = URL_SAFE_NO_PAD.encode(sig.to_bytes());
        Ok(format!("{signing_input}.{sig_b64}"))
    }

    pub fn verify_access_token(
        &self,
        token: &str,
        expected_aud: &str,
        presented_dpop_jkt: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<AccessTokenClaims, InfraError> {
        let mut parts = token.split('.');
        let (Some(prefix), Some(claims_b64), Some(sig_b64), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(InfraError::Crypto("malformed token format".into()));
        };
        if prefix != "sttv1" {
            return Err(InfraError::Crypto("unsupported token version".into()));
        }

        let sig_bytes = URL_SAFE_NO_PAD
            .decode(sig_b64)
            .map_err(|_| InfraError::Crypto("invalid token signature encoding".into()))?;
        let sig_arr: [u8; 64] = sig_bytes
            .as_slice()
            .try_into()
            .map_err(|_| InfraError::Crypto("invalid Ed25519 signature length".into()))?;
        let signature = Signature::from_bytes(&sig_arr);

        let signing_input = format!("{prefix}.{claims_b64}");
        self.verifying_key
            .verify_strict(signing_input.as_bytes(), &signature)
            .map_err(|_| InfraError::Crypto("Ed25519 signature verification failed".into()))?;

        let claims_bytes = URL_SAFE_NO_PAD
            .decode(claims_b64)
            .map_err(|_| InfraError::Crypto("invalid claims encoding".into()))?;
        let claims: AccessTokenClaims = serde_json::from_slice(&claims_bytes)?;

        if claims.iss != TOKEN_ISSUER || claims.aud != expected_aud {
            return Err(InfraError::Crypto(
                "token issuer or audience mismatch".into(),
            ));
        }
        if now.timestamp() > claims.exp {
            return Err(InfraError::Crypto("access token expired".into()));
        }

        if let Some(ref bound_jkt) = claims.dpop_jkt {
            let Some(presented) = presented_dpop_jkt else {
                return Err(InfraError::Crypto("DPoP proof thumbprint required".into()));
            };
            let matches = bound_jkt.len() == presented.len()
                && bool::from(bound_jkt.as_bytes().ct_eq(presented.as_bytes()));
            if !matches {
                return Err(InfraError::Crypto("DPoP thumbprint mismatch".into()));
            }
        }

        Ok(claims)
    }
}

#[must_use]
pub fn compute_dpop_thumbprint(public_key_material: &str) -> String {
    let digest = Sha256::digest(public_key_material.trim().as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

#[cfg(test)]
mod tests {
    use chrono::Duration;

    use super::*;

    #[test]
    fn ed25519_strict_verify_expiry_and_dpop_binding() {
        let signer = Ed25519TokenSigner::from_seed_material(b"stt-be-ed25519-test-seed");
        let now = Utc::now();
        let uid = Uuid::now_v7();
        let jkt = compute_dpop_thumbprint("ephemeral-client-pub-key-1");

        let token = signer
            .mint_access_token(uid, None, vec![], Some(jkt.clone()), now, 300)
            .expect("mint");

        let claims = signer
            .verify_access_token(&token, DEFAULT_TOKEN_AUDIENCE, Some(&jkt), now)
            .expect("verify ok");
        assert_eq!(claims.sub, uid);

        // Missing or wrong DPoP proof must fail.
        assert!(
            signer
                .verify_access_token(&token, DEFAULT_TOKEN_AUDIENCE, None, now)
                .is_err()
        );
        assert!(
            signer
                .verify_access_token(&token, DEFAULT_TOKEN_AUDIENCE, Some("wrong-jkt"), now)
                .is_err()
        );

        // Expired token must fail.
        assert!(
            signer
                .verify_access_token(
                    &token,
                    DEFAULT_TOKEN_AUDIENCE,
                    Some(&jkt),
                    now + Duration::seconds(301)
                )
                .is_err()
        );
    }
}
