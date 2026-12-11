// Author: ahura
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use aes_gcm::aead::rand_core::RngCore;
use aes_gcm::aead::{Aead, KeyInit, OsRng, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use chrono::{DateTime, Utc};
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::error::InfraError;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvelopePackage {
    pub kek_version: u32,
    pub wrapped_dek: Vec<u8>,
    pub dek_nonce: [u8; 12],
    pub payload_nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
}

/// Abstract KMS/HSM key-wrapping boundary supporting key rotation and crypto-shredding.
pub trait KeyWrappingProvider: Send + Sync {
    fn active_kek_version(&self) -> u32;

    fn wrap_dek(
        &self,
        subject_id: Uuid,
        raw_dek: &[u8; 32],
    ) -> Result<(u32, [u8; 12], Vec<u8>), InfraError>;

    fn unwrap_dek(
        &self,
        kek_version: u32,
        subject_id: Uuid,
        dek_nonce: &[u8; 12],
        wrapped_dek: &[u8],
    ) -> Result<Zeroizing<[u8; 32]>, InfraError>;

    fn shred_subject(&self, subject_id: Uuid);

    fn is_subject_shredded(&self, subject_id: Uuid) -> bool;
}

pub struct LocalKekRing {
    active_version: AtomicU32,
    keks: DashMap<u32, Zeroizing<[u8; 32]>>,
    shredded_subjects: DashMap<Uuid, DateTime<Utc>>,
}

impl LocalKekRing {
    #[must_use]
    pub fn from_master_secret(master_secret: &[u8]) -> Self {
        let derived = blake3::derive_key("STT-BE-kek-ring-v1", master_secret);
        let keks = DashMap::new();
        keks.insert(1, Zeroizing::new(derived));
        Self {
            active_version: AtomicU32::new(1),
            keks,
            shredded_subjects: DashMap::new(),
        }
    }

    pub fn rotate_kek(&self, new_master_material: &[u8]) -> u32 {
        let next_ver = self.active_version.fetch_add(1, Ordering::SeqCst) + 1;
        let context = format!("STT-BE-kek-ring-v{next_ver}");
        let derived = blake3::derive_key(&context, new_master_material);
        self.keks.insert(next_ver, Zeroizing::new(derived));
        next_ver
    }

    fn derive_subject_kek(
        &self,
        kek_version: u32,
        subject_id: Uuid,
    ) -> Result<Zeroizing<[u8; 32]>, InfraError> {
        if self.is_subject_shredded(subject_id) {
            return Err(InfraError::Crypto(
                "subject cryptographic key has been shredded".into(),
            ));
        }
        let root = self
            .keks
            .get(&kek_version)
            .ok_or_else(|| InfraError::Crypto(format!("unknown KEK version {kek_version}")))?;
        let tag = blake3::keyed_hash(&root, subject_id.as_bytes());
        Ok(Zeroizing::new(*tag.as_bytes()))
    }
}

impl KeyWrappingProvider for LocalKekRing {
    fn active_kek_version(&self) -> u32 {
        self.active_version.load(Ordering::SeqCst)
    }

    fn wrap_dek(
        &self,
        subject_id: Uuid,
        raw_dek: &[u8; 32],
    ) -> Result<(u32, [u8; 12], Vec<u8>), InfraError> {
        let ver = self.active_kek_version();
        let subject_kek = self.derive_subject_kek(ver, subject_id)?;
        let cipher = Aes256Gcm::new_from_slice(&*subject_kek)
            .map_err(|e| InfraError::Crypto(format!("KEK init error: {e}")))?;

        let mut nonce_bytes = [0u8; 12];
        OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let aad = format!("STT-BE-dek-wrap:v{ver}:{subject_id}");

        let wrapped = cipher
            .encrypt(
                nonce,
                Payload {
                    msg: raw_dek.as_slice(),
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| InfraError::Crypto("DEK wrap failed".into()))?;

        Ok((ver, nonce_bytes, wrapped))
    }

    fn unwrap_dek(
        &self,
        kek_version: u32,
        subject_id: Uuid,
        dek_nonce: &[u8; 12],
        wrapped_dek: &[u8],
    ) -> Result<Zeroizing<[u8; 32]>, InfraError> {
        let subject_kek = self.derive_subject_kek(kek_version, subject_id)?;
        let cipher = Aes256Gcm::new_from_slice(&*subject_kek)
            .map_err(|e| InfraError::Crypto(format!("KEK init error: {e}")))?;

        let nonce = Nonce::from_slice(dek_nonce);
        let aad = format!("STT-BE-dek-wrap:v{kek_version}:{subject_id}");
        let raw_vec = Zeroizing::new(
            cipher
                .decrypt(
                    nonce,
                    Payload {
                        msg: wrapped_dek,
                        aad: aad.as_bytes(),
                    },
                )
                .map_err(|_| InfraError::Crypto("DEK authentication or unwrap failed".into()))?,
        );

        let arr: [u8; 32] = raw_vec
            .as_slice()
            .try_into()
            .map_err(|_| InfraError::Crypto("unwrapped DEK invalid length".into()))?;
        Ok(Zeroizing::new(arr))
    }

    fn shred_subject(&self, subject_id: Uuid) {
        self.shredded_subjects.insert(subject_id, Utc::now());
    }

    fn is_subject_shredded(&self, subject_id: Uuid) -> bool {
        self.shredded_subjects.contains_key(&subject_id)
    }
}

#[derive(Clone)]
pub struct EnvelopeCipher {
    provider: Arc<dyn KeyWrappingProvider>,
}

impl EnvelopeCipher {
    #[must_use]
    pub fn new(provider: Arc<dyn KeyWrappingProvider>) -> Self {
        Self { provider }
    }

    pub fn encrypt(
        &self,
        org_id: Uuid,
        subject_id: Uuid,
        record_kind: &str,
        plaintext: &[u8],
    ) -> Result<EnvelopePackage, InfraError> {
        let mut dek_raw = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(&mut *dek_raw);

        let (kek_version, dek_nonce, wrapped_dek) = self.provider.wrap_dek(subject_id, &dek_raw)?;

        let cipher = Aes256Gcm::new_from_slice(&*dek_raw)
            .map_err(|e| InfraError::Crypto(format!("AES-256-GCM init error: {e}")))?;

        let mut payload_nonce = [0u8; 12];
        OsRng.fill_bytes(&mut payload_nonce);
        let aad = Self::build_aad(org_id, subject_id, record_kind);

        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&payload_nonce),
                Payload {
                    msg: plaintext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| InfraError::Crypto("AES-256-GCM payload encryption failed".into()))?;

        Ok(EnvelopePackage {
            kek_version,
            wrapped_dek,
            dek_nonce,
            payload_nonce,
            ciphertext,
        })
    }

    pub fn decrypt(
        &self,
        org_id: Uuid,
        subject_id: Uuid,
        record_kind: &str,
        pkg: &EnvelopePackage,
    ) -> Result<Zeroizing<Vec<u8>>, InfraError> {
        let dek = self.provider.unwrap_dek(
            pkg.kek_version,
            subject_id,
            &pkg.dek_nonce,
            &pkg.wrapped_dek,
        )?;
        let cipher = Aes256Gcm::new_from_slice(&*dek)
            .map_err(|e| InfraError::Crypto(format!("AES-256-GCM init error: {e}")))?;

        let aad = Self::build_aad(org_id, subject_id, record_kind);
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(&pkg.payload_nonce),
                Payload {
                    msg: pkg.ciphertext.as_slice(),
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| InfraError::Crypto("AES-256-GCM payload authentication failed".into()))?;

        Ok(Zeroizing::new(plaintext))
    }

    pub fn shred_subject(&self, subject_id: Uuid) {
        self.provider.shred_subject(subject_id);
    }

    fn build_aad(org_id: Uuid, subject_id: Uuid, record_kind: &str) -> String {
        format!("STT-BE-v1:{org_id}:{subject_id}:{record_kind}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes256_gcm_envelope_aad_rotation_and_crypto_shredding() {
        let ring = Arc::new(LocalKekRing::from_master_secret(b"fortress-kek-seed-01"));
        let cipher = EnvelopeCipher::new(ring.clone());
        let org_a = Uuid::now_v7();
        let org_b = Uuid::now_v7();
        let user_id = Uuid::now_v7();

        let pkg_v1 = cipher
            .encrypt(org_a, user_id, "pii.national_id", b"0012345678")
            .expect("encrypt v1");
        assert_eq!(pkg_v1.kek_version, 1);

        // Rotate KEK to version 2 and verify both v1 and v2 envelopes decrypt cleanly.
        let new_ver = ring.rotate_kek(b"fortress-kek-seed-02");
        assert_eq!(new_ver, 2);
        let pkg_v2 = cipher
            .encrypt(org_a, user_id, "pii.national_id", b"9988776655")
            .expect("encrypt v2");
        assert_eq!(pkg_v2.kek_version, 2);

        assert_eq!(
            cipher
                .decrypt(org_a, user_id, "pii.national_id", &pkg_v1)
                .expect("decrypt v1")
                .as_slice(),
            b"0012345678"
        );
        assert_eq!(
            cipher
                .decrypt(org_a, user_id, "pii.national_id", &pkg_v2)
                .expect("decrypt v2")
                .as_slice(),
            b"9988776655"
        );

        // Cross-tenant or cross-record AAD swap must fail authentication.
        assert!(
            cipher
                .decrypt(org_b, user_id, "pii.national_id", &pkg_v2)
                .is_err()
        );
        assert!(
            cipher
                .decrypt(org_a, user_id, "pii.other_field", &pkg_v2)
                .is_err()
        );

        // Crypto-shredding permanently destroys decryption capability for that subject.
        cipher.shred_subject(user_id);
        assert!(
            cipher
                .decrypt(org_a, user_id, "pii.national_id", &pkg_v1)
                .is_err()
        );
        assert!(
            cipher
                .decrypt(org_a, user_id, "pii.national_id", &pkg_v2)
                .is_err()
        );
        assert!(
            cipher
                .encrypt(org_a, user_id, "pii.national_id", b"blocked")
                .is_err()
        );
    }
}
