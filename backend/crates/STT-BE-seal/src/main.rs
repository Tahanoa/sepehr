// Author: ahura
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use aes_gcm::aead::rand_core::RngCore;
use aes_gcm::aead::{Aead, KeyInit, OsRng, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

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
const VAULT_DIRS: &[&str] = &[
    "crates/STT-BE-contracts",
    "crates/STT-BE-domain",
    "crates/STT-BE-infra",
    "crates/STT-BE-api",
    "crates/STT-BE-worker",
    "migrations",
    "sdk/STT-BE-client",
];
const EXCLUDED_DIRS: &[&str] = &["target", ".git", "node_modules", "dist", ".stt-be-staging"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicSealKey {
    pub schema_version: u32,
    pub owner: String,
    pub algorithm: String,
    pub kdf_salt_hex: String,
    pub ed25519_public_key_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SealedFileDigest {
    pub blake3: String,
    pub bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedIntegrityManifest {
    pub schema_version: u32,
    pub project: String,
    pub author: String,
    pub file_count: usize,
    pub merkle_root_blake3: String,
    pub ed25519_signature_hex: String,
    pub files: BTreeMap<String, SealedFileDigest>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VaultArchive {
    files: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EncryptedVaultFile {
    schema_version: u32,
    owner: String,
    kdf_salt_hex: String,
    nonce_hex: String,
    ciphertext_b64: String,
}

fn workspace_root() -> PathBuf {
    if let Ok(custom) = std::env::var("STT_BE_SEAL_ROOT") {
        return PathBuf::from(custom);
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from("."))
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

fn walk_dir_sorted(
    root: &Path,
    dir: &Path,
    acc: &mut Vec<(String, PathBuf)>,
) -> Result<(), String> {
    if !dir.exists() {
        return Ok(());
    }
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| format!("read_dir {}: {e}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("dir entry error: {e}"))?;
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let path = entry.path();
        let name = entry.file_name();
        let name_s = name.to_string_lossy();
        if path.is_dir() {
            if EXCLUDED_DIRS.iter().any(|d| *d == name_s) {
                continue;
            }
            walk_dir_sorted(root, &path, acc)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| format!("strip_prefix: {e}"))?
                .to_string_lossy()
                .replace('\\', "/");
            acc.push((rel, path));
        }
    }
    Ok(())
}

pub fn collect_sealed_digests(
    root: &Path,
) -> Result<(BTreeMap<String, SealedFileDigest>, String), String> {
    let mut pairs = Vec::new();
    for f in SEALED_ROOT_FILES {
        let p = root.join(f);
        if p.is_file() {
            pairs.push(((*f).to_owned(), p));
        }
    }
    for d in SEALED_DIRS {
        walk_dir_sorted(root, &root.join(d), &mut pairs)?;
    }
    pairs.sort_by(|a, b| a.0.cmp(&b.0));

    let mut map = BTreeMap::new();
    let mut merkle = blake3::Hasher::new();
    merkle.update(b"STT-BE-ed25519-merkle-v1\n");

    for (rel, path) in pairs {
        let raw = fs::read(&path).map_err(|e| format!("read {rel}: {e}"))?;
        let norm = normalize_bytes(raw);
        let digest = blake3::hash(&norm).to_hex().to_string();
        merkle.update(format!("{rel}:{digest}\n").as_bytes());
        map.insert(
            rel,
            SealedFileDigest {
                blake3: digest,
                bytes: norm.len(),
            },
        );
    }

    Ok((map, merkle.finalize().to_hex().to_string()))
}

fn derive_master_seed(owner_key: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>, String> {
    if owner_key.trim().len() < 16 {
        return Err("STT_BE_OWNER_KEY must be at least 16 characters".into());
    }
    let params = Params::new(19_456, 2, 1, Some(32)).map_err(|e| format!("argon2 params: {e}"))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = Zeroizing::new([0u8; 32]);
    argon
        .hash_password_into(owner_key.trim().as_bytes(), salt, &mut *out)
        .map_err(|e| format!("argon2 kdf failed: {e}"))?;
    Ok(out)
}

fn derive_signing_key(owner_key: &str, salt: &[u8]) -> Result<SigningKey, String> {
    let master = derive_master_seed(owner_key, salt)?;
    let ed_seed = Zeroizing::new(blake3::derive_key("STT-BE-seal-ed25519-v1", &*master));
    Ok(SigningKey::from_bytes(&ed_seed))
}

fn derive_vault_key(owner_key: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>, String> {
    let master = derive_master_seed(owner_key, salt)?;
    Ok(Zeroizing::new(blake3::derive_key(
        "STT-BE-seal-aes256gcm-vault-v1",
        &*master,
    )))
}

fn signing_payload(merkle_root: &str, file_count: usize) -> String {
    format!("STT-BE-manifest-v1:ahura:{file_count}:{merkle_root}")
}

fn read_owner_key_env(var_name: &str) -> Result<Zeroizing<String>, String> {
    let val = std::env::var(var_name)
        .map_err(|_| format!("environment variable {var_name} is required for this operation"))?;
    if val.trim().is_empty() {
        return Err(format!("{var_name} cannot be empty"));
    }
    Ok(Zeroizing::new(val))
}

fn load_pubkey(root: &Path) -> Result<(PublicSealKey, Vec<u8>, VerifyingKey), String> {
    let raw = fs::read_to_string(root.join("INTEGRITY.pubkey"))
        .map_err(|_| "INTEGRITY.pubkey missing; run 'stt-be-seal init' first".to_owned())?;
    let pk: PublicSealKey =
        serde_json::from_str(&raw).map_err(|e| format!("invalid INTEGRITY.pubkey: {e}"))?;
    let salt = hex::decode(&pk.kdf_salt_hex).map_err(|_| "invalid kdf_salt_hex".to_owned())?;
    let vk_bytes =
        hex::decode(&pk.ed25519_public_key_hex).map_err(|_| "invalid public key hex".to_owned())?;
    let vk_arr: [u8; 32] = vk_bytes
        .as_slice()
        .try_into()
        .map_err(|_| "Ed25519 public key must be 32 bytes".to_owned())?;
    let vk =
        VerifyingKey::from_bytes(&vk_arr).map_err(|_| "malformed Ed25519 public key".to_owned())?;
    Ok((pk, salt, vk))
}

pub fn init_with_key(root: &Path, owner_key: &str) -> Result<(), String> {
    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    let signing_key = derive_signing_key(owner_key, &salt)?;
    let verifying_key = signing_key.verifying_key();

    let pubkey_doc = PublicSealKey {
        schema_version: 1,
        owner: "ahura".into(),
        algorithm: "Ed25519+Argon2id+BLAKE3".into(),
        kdf_salt_hex: hex::encode(salt),
        ed25519_public_key_hex: hex::encode(verifying_key.as_bytes()),
    };
    let pub_json =
        serde_json::to_string_pretty(&pubkey_doc).map_err(|e| format!("json error: {e}"))?;
    fs::write(root.join("INTEGRITY.pubkey"), format!("{pub_json}\n"))
        .map_err(|e| format!("write INTEGRITY.pubkey: {e}"))?;

    sign_with_key(root, owner_key)
}

pub fn sign_with_key(root: &Path, owner_key: &str) -> Result<(), String> {
    let (_, salt, expected_vk) = load_pubkey(root)?;
    let signing_key = derive_signing_key(owner_key, &salt)?;
    if signing_key.verifying_key() != expected_vk {
        return Err(
            "ACCESS DENIED: provided STT_BE_OWNER_KEY does not match ahura's Ed25519 public key"
                .into(),
        );
    }

    let (files, merkle_root) = collect_sealed_digests(root)?;
    let msg = signing_payload(&merkle_root, files.len());
    let sig: Signature = signing_key.sign(msg.as_bytes());

    let manifest = SignedIntegrityManifest {
        schema_version: 2,
        project: "STT-BE".into(),
        author: "ahura".into(),
        file_count: files.len(),
        merkle_root_blake3: merkle_root.clone(),
        ed25519_signature_hex: hex::encode(sig.to_bytes()),
        files,
    };
    let json = serde_json::to_string_pretty(&manifest).map_err(|e| format!("json error: {e}"))?;
    fs::write(root.join("INTEGRITY.manifest.json"), format!("{json}\n"))
        .map_err(|e| format!("write INTEGRITY.manifest.json: {e}"))?;
    println!(
        "[OK] Signed INTEGRITY.manifest.json ({} files, merkle={}...)",
        manifest.file_count,
        &merkle_root[..16]
    );
    Ok(())
}

pub fn verify_workspace(root: &Path) -> Result<usize, String> {
    let (_, _, verifying_key) = load_pubkey(root)?;
    let raw_manifest = fs::read_to_string(root.join("INTEGRITY.manifest.json"))
        .map_err(|_| "INTEGRITY.manifest.json missing".to_owned())?;
    let saved: SignedIntegrityManifest = serde_json::from_str(&raw_manifest)
        .map_err(|e| format!("invalid INTEGRITY.manifest.json: {e}"))?;

    let sig_bytes = hex::decode(&saved.ed25519_signature_hex)
        .map_err(|_| "invalid Ed25519 signature hex".to_owned())?;
    let sig_arr: [u8; 64] = sig_bytes
        .as_slice()
        .try_into()
        .map_err(|_| "Ed25519 signature must be 64 bytes".to_owned())?;
    let signature = Signature::from_bytes(&sig_arr);

    let msg = signing_payload(&saved.merkle_root_blake3, saved.file_count);
    verifying_key
        .verify_strict(msg.as_bytes(), &signature)
        .map_err(|_| {
            "INTEGRITY VIOLATION: Ed25519 signature invalid for STT-BE (Author: ahura)".to_owned()
        })?;

    let (actual_files, actual_root) = collect_sealed_digests(root)?;
    if actual_files.len() != saved.file_count || actual_root != saved.merkle_root_blake3 {
        let mut diffs = Vec::new();
        for (rel, exp) in &saved.files {
            match actual_files.get(rel) {
                None => diffs.push(format!("deleted: {rel}")),
                Some(act) if act.blake3 != exp.blake3 => diffs.push(format!("modified: {rel}")),
                _ => {}
            }
        }
        for rel in actual_files.keys() {
            if !saved.files.contains_key(rel) {
                diffs.push(format!("untracked addition: {rel}"));
            }
        }
        return Err(format!(
            "INTEGRITY VIOLATION: STT-BE source code (Author: ahura) modified without valid owner signature [{}]",
            diffs.join(", ")
        ));
    }

    Ok(actual_files.len())
}

fn toggle_readonly(root: &Path, owner_key: &str, readonly: bool) -> Result<usize, String> {
    let (_, salt, expected_vk) = load_pubkey(root)?;
    let signing_key = derive_signing_key(owner_key, &salt)?;
    if signing_key.verifying_key() != expected_vk {
        return Err("ACCESS DENIED: invalid STT_BE_OWNER_KEY".into());
    }

    let mut files = Vec::new();
    for d in VAULT_DIRS {
        walk_dir_sorted(root, &root.join(d), &mut files)?;
    }
    for (_, path) in &files {
        if let Ok(meta) = fs::metadata(path) {
            let mut perms = meta.permissions();
            perms.set_readonly(readonly);
            let _ = fs::set_permissions(path, perms);
        }
    }
    Ok(files.len())
}

pub fn vault_lock(root: &Path, owner_key: &str) -> Result<usize, String> {
    verify_workspace(root)?;
    let (pk, salt, expected_vk) = load_pubkey(root)?;
    let signing_key = derive_signing_key(owner_key, &salt)?;
    if signing_key.verifying_key() != expected_vk {
        return Err("ACCESS DENIED: invalid STT_BE_OWNER_KEY".into());
    }

    let mut pairs = Vec::new();
    for d in VAULT_DIRS {
        walk_dir_sorted(root, &root.join(d), &mut pairs)?;
    }
    if pairs.is_empty() {
        return Err("no source files found to lock (workspace may already be vault-locked)".into());
    }

    let mut archive_map = BTreeMap::new();
    for (rel, path) in &pairs {
        let bytes = fs::read(path).map_err(|e| format!("read {rel}: {e}"))?;
        archive_map.insert(rel.clone(), URL_SAFE_NO_PAD.encode(bytes));
    }

    let archive_json = Zeroizing::new(
        serde_json::to_vec(&VaultArchive { files: archive_map })
            .map_err(|e| format!("serialize vault: {e}"))?,
    );
    let aes_key = derive_vault_key(owner_key, &salt)?;
    let cipher = Aes256Gcm::new_from_slice(&*aes_key).map_err(|e| format!("cipher init: {e}"))?;
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);

    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: &archive_json,
                aad: b"STT-BE-vault-v1:ahura",
            },
        )
        .map_err(|_| "AES-256-GCM vault encryption failed".to_owned())?;

    let envelope = EncryptedVaultFile {
        schema_version: 1,
        owner: "ahura".into(),
        kdf_salt_hex: pk.kdf_salt_hex,
        nonce_hex: hex::encode(nonce_bytes),
        ciphertext_b64: URL_SAFE_NO_PAD.encode(ciphertext),
    };
    let out_json =
        serde_json::to_string_pretty(&envelope).map_err(|e| format!("json error: {e}"))?;
    fs::write(root.join("STT-BE.vault.aes256"), format!("{out_json}\n"))
        .map_err(|e| format!("write vault: {e}"))?;

    for d in VAULT_DIRS {
        let p = root.join(d);
        if p.exists() {
            let _ = toggle_readonly(root, owner_key, false);
            fs::remove_dir_all(&p).map_err(|e| format!("remove {}: {e}", p.display()))?;
        }
    }

    Ok(pairs.len())
}

pub fn vault_unlock(root: &Path, owner_key: &str) -> Result<usize, String> {
    let vault_path = root.join("STT-BE.vault.aes256");
    let raw_vault =
        fs::read_to_string(&vault_path).map_err(|_| "STT-BE.vault.aes256 not found".to_owned())?;
    let env: EncryptedVaultFile =
        serde_json::from_str(&raw_vault).map_err(|e| format!("invalid vault JSON: {e}"))?;

    let salt = hex::decode(&env.kdf_salt_hex).map_err(|_| "invalid vault salt".to_owned())?;
    let nonce_vec = hex::decode(&env.nonce_hex).map_err(|_| "invalid vault nonce".to_owned())?;
    let nonce_arr: [u8; 12] = nonce_vec
        .as_slice()
        .try_into()
        .map_err(|_| "invalid nonce length".to_owned())?;
    let ciphertext = URL_SAFE_NO_PAD
        .decode(&env.ciphertext_b64)
        .map_err(|_| "invalid vault ciphertext encoding".to_owned())?;

    let aes_key = derive_vault_key(owner_key, &salt)?;
    let cipher = Aes256Gcm::new_from_slice(&*aes_key).map_err(|e| format!("cipher init: {e}"))?;
    let decrypted = Zeroizing::new(
        cipher
            .decrypt(
                Nonce::from_slice(&nonce_arr),
                Payload {
                    msg: &ciphertext,
                    aad: b"STT-BE-vault-v1:ahura",
                },
            )
            .map_err(|_| {
                "ACCESS DENIED: AES-256-GCM authentication failed (wrong STT_BE_OWNER_KEY)"
                    .to_owned()
            })?,
    );

    let archive: VaultArchive =
        serde_json::from_slice(&decrypted).map_err(|e| format!("vault parse error: {e}"))?;

    for (rel, b64) in &archive.files {
        if rel.contains("..") || rel.starts_with('/') {
            return Err("unsafe path inside vault".into());
        }
        let data = URL_SAFE_NO_PAD
            .decode(b64)
            .map_err(|_| format!("corrupt entry {rel}"))?;
        let target = root.join(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir: {e}"))?;
        }
        fs::write(&target, data).map_err(|e| format!("restore {rel}: {e}"))?;
    }

    fs::remove_file(&vault_path).map_err(|e| format!("cleanup vault file: {e}"))?;
    verify_workspace(root)?;
    Ok(archive.files.len())
}

fn generate_random_owner_key() -> String {
    let mut raw = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *raw);
    format!("stt_owner_{}", URL_SAFE_NO_PAD.encode(*raw))
}

fn run_cli() -> Result<(), String> {
    let cmd = std::env::args().nth(1).unwrap_or_else(|| "verify".into());
    let root = workspace_root();

    match cmd.as_str() {
        "generate-key" => {
            println!("{}", generate_random_owner_key());
            Ok(())
        }
        "init" => {
            let key = read_owner_key_env("STT_BE_OWNER_KEY")?;
            init_with_key(&root, &key)
        }
        "sign" => {
            let key = read_owner_key_env("STT_BE_OWNER_KEY")?;
            sign_with_key(&root, &key)
        }
        "verify" => {
            let count = verify_workspace(&root)?;
            println!(
                "[OK] Ed25519 signature & BLAKE3 digests verified ({count} sealed files, owner: ahura)"
            );
            Ok(())
        }
        "readonly-lock" => {
            let key = read_owner_key_env("STT_BE_OWNER_KEY")?;
            let count = toggle_readonly(&root, &key, true)?;
            println!("[OK] Set OS read-only protection on {count} source files.");
            Ok(())
        }
        "readonly-unlock" => {
            let key = read_owner_key_env("STT_BE_OWNER_KEY")?;
            let count = toggle_readonly(&root, &key, false)?;
            println!("[OK] Cleared OS read-only attribute on {count} source files.");
            Ok(())
        }
        "vault-lock" => {
            let key = read_owner_key_env("STT_BE_OWNER_KEY")?;
            let count = vault_lock(&root, &key)?;
            println!(
                "[OK] Encrypted {count} source files into STT-BE.vault.aes256 (AES-256-GCM + Argon2id) and removed plaintext."
            );
            Ok(())
        }
        "vault-unlock" => {
            let key = read_owner_key_env("STT_BE_OWNER_KEY")?;
            let count = vault_unlock(&root, &key)?;
            println!("[OK] Decrypted and verified {count} source files from STT-BE.vault.aes256.");
            Ok(())
        }
        "rotate-key" => {
            let old_key = read_owner_key_env("STT_BE_OWNER_KEY")?;
            let new_key = read_owner_key_env("STT_BE_NEW_OWNER_KEY")?;
            let (_, salt, expected_vk) = load_pubkey(&root)?;
            let old_sk = derive_signing_key(&old_key, &salt)?;
            if old_sk.verifying_key() != expected_vk {
                return Err("ACCESS DENIED: current STT_BE_OWNER_KEY is invalid".into());
            }
            init_with_key(&root, &new_key)?;
            println!("[OK] Rotated Ed25519 seal key and re-signed INTEGRITY.manifest.json.");
            Ok(())
        }
        _ => Err(
            "Usage: stt-be-seal [generate-key|init|sign|verify|readonly-lock|readonly-unlock|vault-lock|vault-unlock|rotate-key]"
                .into(),
        ),
    }
}

fn main() -> ExitCode {
    match run_cli() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("[STT-BE SEAL BLOCKED] {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ed25519_seal_tamper_rejection_and_aes256_vault_roundtrip() {
        let tmp = tempfile::tempdir().expect("tmp");
        let root = tmp.path();

        fs::write(root.join("Cargo.toml"), "# Author: ahura\n[workspace]\n").expect("cargo");
        fs::write(root.join("deny.toml"), "# Author: ahura\n").expect("deny");
        fs::create_dir_all(root.join("crates/STT-BE-domain/src")).expect("mkdir");
        fs::write(
            root.join("crates/STT-BE-domain/src/lib.rs"),
            "// Author: ahura\npub fn core_logic() -> u32 { 42 }\n",
        )
        .expect("write lib");
        fs::create_dir_all(root.join("migrations")).expect("mkdir mig");
        fs::write(
            root.join("migrations/0001_init.sql"),
            "-- Author: ahura\nSELECT 1;\n",
        )
        .expect("write sql");

        let owner_key = generate_random_owner_key();
        let wrong_key = generate_random_owner_key();

        init_with_key(root, &owner_key).expect("init seal");
        assert_eq!(verify_workspace(root).expect("verify clean"), 4);

        // Wrong key cannot re-sign.
        assert!(sign_with_key(root, &wrong_key).is_err());

        // 1-byte unauthorized edit immediately fails verification!
        fs::write(
            root.join("crates/STT-BE-domain/src/lib.rs"),
            "// Author: ahura\npub fn core_logic() -> u32 { 99 }\n",
        )
        .expect("tamper");
        assert!(verify_workspace(root).is_err());

        // Restore original file -> verification passes again.
        fs::write(
            root.join("crates/STT-BE-domain/src/lib.rs"),
            "// Author: ahura\npub fn core_logic() -> u32 { 42 }\n",
        )
        .expect("restore");
        assert!(verify_workspace(root).is_ok());

        // Vault lock encrypts with AES-256-GCM + Argon2id and wipes plaintext dirs.
        let locked_count = vault_lock(root, &owner_key).expect("vault lock");
        assert_eq!(locked_count, 2);
        assert!(!root.join("crates/STT-BE-domain").exists());
        assert!(root.join("STT-BE.vault.aes256").exists());

        // Wrong key cannot unlock the AES-256-GCM vault!
        assert!(vault_unlock(root, &wrong_key).is_err());
        assert!(!root.join("crates/STT-BE-domain").exists());

        // Owner key unlocks bit-for-bit and verifies Ed25519 signature!
        let unlocked_count = vault_unlock(root, &owner_key).expect("vault unlock");
        assert_eq!(unlocked_count, 2);
        assert!(root.join("crates/STT-BE-domain/src/lib.rs").exists());
        assert!(!root.join("STT-BE.vault.aes256").exists());
    }
}
