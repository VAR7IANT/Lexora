//! HKDF-SHA256（`hkdf` crate）。所有 `info` 均带 `lexora/…/v1` 域分隔前缀。

use hkdf::Hkdf;
use sha2::Sha256;

use crate::{CryptoError, SecretKey, KEY_LEN};

/// 从高熵输入派生 32 字节子密钥。
pub fn derive(ikm: &SecretKey, salt: &[u8], info: &[u8]) -> Result<SecretKey, CryptoError> {
    let hk = Hkdf::<Sha256>::new(Some(salt), ikm.expose());
    let mut out = [0u8; KEY_LEN];
    hk.expand(info, &mut out).map_err(|_| CryptoError::Kdf)?;
    let key = SecretKey::from_bytes(out);
    zeroize::Zeroize::zeroize(&mut out);
    Ok(key)
}

/// 已登记的派生用途，避免各处手写字符串导致密钥复用。
pub mod info {
    /// 本地数据库记录加密密钥。
    pub const LOCAL_RECORDS: &[u8] = b"lexora/local-records/v1";
    /// 本地加密备份。
    pub const LOCAL_BACKUP: &[u8] = b"lexora/local-backup/v1";
}
