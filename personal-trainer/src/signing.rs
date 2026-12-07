//! Ed25519 detached signing and verification for `PersonalAdapter` LXMD artifacts.
//!
//! Domain-separates adapter signatures so a compromised transport or storage bucket
//! cannot substitute an untrusted or mismatched adapter onto a client device.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::Zeroize;

const SIG_DOMAIN: &[u8] = b"lexora/personal-adapter-sig/v1\0";

#[derive(Debug, Error)]
pub enum SigningError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid hex encoding or key length")]
    InvalidKey,
    #[error("signature verification failed")]
    InvalidSignature,
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Detached signature manifest written alongside every promoted `.lxmd` personal adapter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterSignatureManifest {
    pub schema: String,
    pub version: String,
    pub adapter_sha256: String,
    pub base_model_sha256: String,
    pub public_key_hex: String,
    pub signature_hex: String,
    pub signed_unix_sec: u64,
}

/// Generates a fresh Ed25519 keypair and saves `(signing.key, verifying.pub)` under `out_dir`.
/// Returns `(private_key_path, public_key_hex)`.
pub fn generate_keypair_files(
    out_dir: &Path,
) -> Result<(std::path::PathBuf, String), SigningError> {
    fs::create_dir_all(out_dir)?;
    let mut seed = [0u8; 32];
    OsRng.fill_bytes(&mut seed);
    let signing = SigningKey::from_bytes(&seed);
    let verifying = signing.verifying_key();

    let priv_hex = encode_hex(&seed);
    seed.zeroize();
    let pub_hex = encode_hex(verifying.as_bytes());

    let priv_path = out_dir.join("adapter_signing.key");
    let pub_path = out_dir.join("adapter_verifying.pub");
    fs::write(&priv_path, format!("{priv_hex}\n"))?;
    fs::write(&pub_path, format!("{pub_hex}\n"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&priv_path, fs::Permissions::from_mode(0o600));
    }
    Ok((priv_path, pub_hex))
}

/// Loads a 32-byte hex Ed25519 signing key from disk.
pub fn load_signing_key(path: &Path) -> Result<SigningKey, SigningError> {
    let mut text = fs::read_to_string(path)?;
    let bytes = decode_hex_32(text.trim());
    text.zeroize();
    let mut seed = bytes?;
    let key = SigningKey::from_bytes(&seed);
    seed.zeroize();
    Ok(key)
}

/// Signs an adapter binary artifact and returns its detached `AdapterSignatureManifest`.
pub fn sign_adapter_bytes(
    signing_key: &SigningKey,
    adapter_bytes: &[u8],
    base_model_sha256: &str,
    version: &str,
    signed_unix_sec: u64,
) -> Result<AdapterSignatureManifest, SigningError> {
    let adapter_sha = sha256_hex(adapter_bytes);
    let base_sha = base_model_sha256.trim().to_ascii_lowercase();
    if base_sha.len() != 64 || !base_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(SigningError::InvalidKey);
    }
    let msg = signing_message(&adapter_sha, &base_sha, version);
    let sig: Signature = signing_key.sign(&msg);
    let pub_hex = encode_hex(signing_key.verifying_key().as_bytes());
    Ok(AdapterSignatureManifest {
        schema: "lexora-personal-adapter-sig-v1".to_owned(),
        version: version.to_owned(),
        adapter_sha256: adapter_sha,
        base_model_sha256: base_sha,
        public_key_hex: pub_hex,
        signature_hex: encode_hex(&sig.to_bytes()),
        signed_unix_sec,
    })
}

/// Verifies an adapter binary against a detached manifest, pinned public key, and expected base SHA-256.
pub fn verify_adapter_bytes(
    adapter_bytes: &[u8],
    manifest: &AdapterSignatureManifest,
    pinned_pubkey_hex: &str,
    expected_base_sha256: &str,
) -> Result<(), SigningError> {
    let pub_bytes = decode_hex_32(pinned_pubkey_hex.trim())?;
    let verifying = VerifyingKey::from_bytes(&pub_bytes).map_err(|_| SigningError::InvalidKey)?;

    let actual_sha = sha256_hex(adapter_bytes);
    let expected_base = expected_base_sha256.trim().to_ascii_lowercase();
    if !ct_eq_lower(actual_sha.as_bytes(), manifest.adapter_sha256.as_bytes())
        || !ct_eq_lower(
            expected_base.as_bytes(),
            manifest.base_model_sha256.as_bytes(),
        )
        || !ct_eq_lower(
            encode_hex(&pub_bytes).as_bytes(),
            manifest.public_key_hex.as_bytes(),
        )
    {
        return Err(SigningError::InvalidSignature);
    }

    let sig_bytes = decode_hex_64(manifest.signature_hex.trim())?;
    let sig = Signature::from_bytes(&sig_bytes);
    let msg = signing_message(&actual_sha, &expected_base, &manifest.version);
    verifying
        .verify(&msg, &sig)
        .map_err(|_| SigningError::InvalidSignature)
}

fn signing_message(adapter_sha: &str, base_sha: &str, version: &str) -> Vec<u8> {
    let mut msg = Vec::with_capacity(SIG_DOMAIN.len() + 64 + 1 + 64 + 1 + version.len());
    msg.extend_from_slice(SIG_DOMAIN);
    msg.extend_from_slice(adapter_sha.as_bytes());
    msg.push(0);
    msg.extend_from_slice(base_sha.as_bytes());
    msg.push(0);
    msg.extend_from_slice(version.as_bytes());
    msg
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    encode_hex(&Sha256::digest(bytes))
}

pub fn encode_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn decode_hex_32(hex: &str) -> Result<[u8; 32], SigningError> {
    let raw = decode_hex(hex)?;
    raw.try_into().map_err(|_| SigningError::InvalidKey)
}

fn decode_hex_64(hex: &str) -> Result<[u8; 64], SigningError> {
    let raw = decode_hex(hex)?;
    raw.try_into().map_err(|_| SigningError::InvalidSignature)
}

fn decode_hex(hex: &str) -> Result<Vec<u8>, SigningError> {
    if !hex.len().is_multiple_of(2) {
        return Err(SigningError::InvalidKey);
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    let bytes = hex.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let hi = hex_nibble(pair[0]).ok_or(SigningError::InvalidKey)?;
        let lo = hex_nibble(pair[1]).ok_or(SigningError::InvalidKey)?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn ct_eq_lower(a_lower: &[u8], b_any: &[u8]) -> bool {
    if a_lower.len() != b_any.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a_lower.iter().zip(b_any.iter()) {
        diff |= x ^ y.to_ascii_lowercase();
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_and_verify_roundtrip_and_tamper_detection() {
        let dir = tempfile::tempdir().unwrap();
        let (priv_path, pub_hex) = generate_keypair_files(dir.path()).unwrap();
        let sk = load_signing_key(&priv_path).unwrap();
        let base_sha = "1".repeat(64);
        let payload = b"fake-lxmd-adapter-payload";

        let manifest = sign_adapter_bytes(&sk, payload, &base_sha, "v1", 1_700_000_000).unwrap();
        verify_adapter_bytes(payload, &manifest, &pub_hex, &base_sha).unwrap();

        // Tampered payload MUST fail
        assert!(verify_adapter_bytes(b"tampered", &manifest, &pub_hex, &base_sha).is_err());
        // Wrong base SHA MUST fail
        assert!(verify_adapter_bytes(payload, &manifest, &pub_hex, &"2".repeat(64)).is_err());
    }
}
