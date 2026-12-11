// Author: ahura
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;

const SEALED_ROOT_FILES: &[&str] = &["Cargo.toml", "deny.toml"];
const SEALED_DIRS: &[&str] = &[
    "crates/STT-BE-contracts",
    "crates/STT-BE-domain",
    "crates/STT-BE-infra",
    "crates/STT-BE-api",
    "crates/STT-BE-worker",
    "crates/STT-BE-seal",
    "migrations",
    "sdk/STT-BE-client",
];
const EXCLUDED_DIRS: &[&str] = &["target", ".git", "node_modules", "dist", ".stt-be-staging"];

#[derive(Deserialize)]
struct PublicSealKey {
    ed25519_public_key_hex: String,
}

#[derive(Deserialize)]
struct SealedFileDigest {
    blake3: String,
}

#[derive(Deserialize)]
struct SignedIntegrityManifest {
    file_count: usize,
    merkle_root_blake3: String,
    ed25519_signature_hex: String,
    files: BTreeMap<String, SealedFileDigest>,
}

fn normalize_bytes(raw: Vec<u8>) -> Vec<u8> {
    if std::str::from_utf8(&raw).is_ok() {
        let mut out = Vec::with_capacity(raw.len());
        let mut i = 0;
        while i < raw.len() {
            if raw[i] == b'\r' && i + 1 < raw.len() && raw[i + 1] == b'\n' {
                out.push(b'\n');
                i += 2;
            } else {
                out.push(raw[i]);
                i += 1;
            }
        }
        out
    } else {
        raw
    }
}

fn walk_dir_sorted(root: &Path, dir: &Path, acc: &mut Vec<(String, PathBuf)>) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = read_dir.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let path = entry.path();
        let name = entry.file_name();
        let name_s = name.to_string_lossy();
        if path.is_dir() {
            if EXCLUDED_DIRS.iter().any(|d| *d == name_s) {
                continue;
            }
            walk_dir_sorted(root, &path, acc);
        } else if path.is_file()
            && let Ok(stripped) = path.strip_prefix(root)
        {
            acc.push((stripped.to_string_lossy().replace('\\', "/"), path));
        }
    }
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
    for d in SEALED_DIRS {
        println!("cargo:rerun-if-changed={}", root.join(d).display());
    }

    if !pubkey_path.exists() {
        return;
    }

    let raw_pk = fs::read_to_string(&pubkey_path).expect("failed to read INTEGRITY.pubkey");
    let pk: PublicSealKey = serde_json::from_str(&raw_pk).expect("invalid INTEGRITY.pubkey");
    let vk_bytes = hex::decode(&pk.ed25519_public_key_hex).expect("invalid pubkey hex");
    let vk_arr: [u8; 32] = vk_bytes
        .as_slice()
        .try_into()
        .expect("Ed25519 pubkey must be 32 bytes");
    let verifying_key = VerifyingKey::from_bytes(&vk_arr).expect("invalid Ed25519 pubkey");

    let raw_manifest = fs::read_to_string(&manifest_path).expect(
        "INTEGRITY VIOLATION: INTEGRITY.manifest.json missing while INTEGRITY.pubkey is active",
    );
    let saved: SignedIntegrityManifest =
        serde_json::from_str(&raw_manifest).expect("invalid INTEGRITY.manifest.json");

    let sig_bytes = hex::decode(&saved.ed25519_signature_hex).expect("invalid signature hex");
    let sig_arr: [u8; 64] = sig_bytes
        .as_slice()
        .try_into()
        .expect("Ed25519 signature must be 64 bytes");
    let signature = Signature::from_bytes(&sig_arr);

    let msg = format!(
        "STT-BE-manifest-v1:ahura:{}:{}",
        saved.file_count, saved.merkle_root_blake3
    );
    assert!(
        verifying_key
            .verify_strict(msg.as_bytes(), &signature)
            .is_ok(),
        "INTEGRITY VIOLATION: STT-BE code (Author: ahura) failed Ed25519 signature check. Re-sign with STT_BE_OWNER_KEY via 'cargo run -p stt-be-seal -- sign'."
    );

    let mut pairs = Vec::new();
    for f in SEALED_ROOT_FILES {
        let p = root.join(f);
        if p.is_file() {
            pairs.push(((*f).to_owned(), p));
        }
    }
    for d in SEALED_DIRS {
        walk_dir_sorted(&root, &root.join(d), &mut pairs);
    }
    pairs.sort_by(|a, b| a.0.cmp(&b.0));

    let mut merkle = blake3::Hasher::new();
    merkle.update(b"STT-BE-ed25519-merkle-v1\n");
    for (rel, path) in &pairs {
        let raw = fs::read(path).expect("read sealed file");
        let norm = normalize_bytes(raw);
        let digest = blake3::hash(&norm).to_hex().to_string();
        if let Some(exp) = saved.files.get(rel) {
            assert_eq!(
                &digest, &exp.blake3,
                "INTEGRITY VIOLATION: '{rel}' (Author: ahura) was modified without valid Ed25519 signature. Authorized owner must run 'cargo run -p stt-be-seal -- sign'."
            );
        }
        merkle.update(format!("{rel}:{digest}\n").as_bytes());
    }

    let actual_root = merkle.finalize().to_hex().to_string();
    assert_eq!(
        actual_root, saved.merkle_root_blake3,
        "INTEGRITY VIOLATION: STT-BE Merkle root mismatch (Author: ahura). Unauthorized file addition, deletion, or edit detected."
    );
}
