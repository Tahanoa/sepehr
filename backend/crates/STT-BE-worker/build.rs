// Author: ahura
use std::fs;
use std::path::PathBuf;

use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;

#[derive(Deserialize)]
struct PublicSealKey {
    ed25519_public_key_hex: String,
}

#[derive(Deserialize)]
struct SignedIntegrityManifest {
    file_count: usize,
    merkle_root_blake3: String,
    ed25519_signature_hex: String,
}

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let root = manifest_dir
        .join("../..")
        .canonicalize()
        .unwrap_or_else(|_| manifest_dir.join("../.."));

    let pubkey_path = root.join("INTEGRITY.pubkey");
    let manifest_path = root.join("INTEGRITY.manifest.json");
    println!("cargo:rerun-if-changed={}", pubkey_path.display());
    println!("cargo:rerun-if-changed={}", manifest_path.display());

    if !pubkey_path.exists() {
        return;
    }

    let pk: PublicSealKey =
        serde_json::from_str(&fs::read_to_string(&pubkey_path).expect("read INTEGRITY.pubkey"))
            .expect("parse INTEGRITY.pubkey");
    let vk_arr: [u8; 32] = hex::decode(&pk.ed25519_public_key_hex)
        .expect("pubkey hex")
        .as_slice()
        .try_into()
        .expect("32-byte pubkey");
    let verifying_key = VerifyingKey::from_bytes(&vk_arr).expect("valid pubkey");

    let saved: SignedIntegrityManifest = serde_json::from_str(
        &fs::read_to_string(&manifest_path).expect("read INTEGRITY.manifest.json"),
    )
    .expect("parse INTEGRITY.manifest.json");
    let sig_arr: [u8; 64] = hex::decode(&saved.ed25519_signature_hex)
        .expect("sig hex")
        .as_slice()
        .try_into()
        .expect("64-byte sig");
    let signature = Signature::from_bytes(&sig_arr);

    let msg = format!(
        "STT-BE-manifest-v1:ahura:{}:{}",
        saved.file_count, saved.merkle_root_blake3
    );
    assert!(
        verifying_key
            .verify_strict(msg.as_bytes(), &signature)
            .is_ok(),
        "INTEGRITY VIOLATION: STT-BE worker build blocked (invalid Ed25519 owner signature)."
    );
}
