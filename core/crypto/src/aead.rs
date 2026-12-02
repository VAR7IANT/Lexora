//! XChaCha20-Poly1305（`chacha20poly1305` crate），24 字节随机 nonce。

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

use crate::key::random_bytes;
use crate::{CryptoError, SecretKey};

/// nonce 长度（字节）。
pub const NONCE_LEN: usize = 24;
/// 认证标签长度（字节）。
pub const TAG_LEN: usize = 16;

/// 加密，返回 `(nonce, 密文‖标签)`。每次调用使用新的随机 nonce。
pub fn seal(
    key: &SecretKey,
    aad: &[u8],
    plain: &[u8],
) -> Result<([u8; NONCE_LEN], Vec<u8>), CryptoError> {
    let nonce: [u8; NONCE_LEN] = random_bytes()?;
    let ct = seal_with_nonce(key, &nonce, aad, plain)?;
    Ok((nonce, ct))
}

/// 用指定 nonce 加密。只供测试与确定性场景使用，调用方必须保证 nonce 不重复。
pub fn seal_with_nonce(
    key: &SecretKey,
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
    plain: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    let cipher = XChaCha20Poly1305::new(key.expose().into());
    cipher
        .encrypt(XNonce::from_slice(nonce), Payload { msg: plain, aad })
        .map_err(|_| CryptoError::Encrypt)
}

/// 解密并校验。密钥、nonce、AAD 或密文任一不符都返回 [`CryptoError::Decrypt`]。
pub fn open(key: &SecretKey, nonce: &[u8], aad: &[u8], ct: &[u8]) -> Result<Vec<u8>, CryptoError> {
    if nonce.len() != NONCE_LEN {
        return Err(CryptoError::BadLength { what: "nonce" });
    }
    if ct.len() < TAG_LEN {
        return Err(CryptoError::Decrypt);
    }
    let cipher = XChaCha20Poly1305::new(key.expose().into());
    cipher
        .decrypt(XNonce::from_slice(nonce), Payload { msg: ct, aad })
        .map_err(|_| CryptoError::Decrypt)
}
