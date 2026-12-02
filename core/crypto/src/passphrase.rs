//! 口令派生：Argon2id（`argon2` crate）。仅用于无系统安全存储时封装本地密钥，
//! 以及加密备份。

use std::fmt;

use argon2::{Algorithm, Argon2, Params, Version};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

use crate::{CryptoError, SecretKey, KEY_LEN};

/// 盐长度（字节）。
pub const SALT_LEN: usize = 16;

/// 用户口令。内存中按 NFC 规范化（同一口令在 macOS/Windows 上输入结果一致），
/// 离开作用域清零，`Debug` 不输出内容。
pub struct Passphrase(Zeroizing<String>);

impl Passphrase {
    pub fn new(s: &str) -> Result<Self, CryptoError> {
        if s.is_empty() {
            return Err(CryptoError::BadParams);
        }
        Ok(Self(Zeroizing::new(s.nfc().collect())))
    }

    fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl fmt::Debug for Passphrase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Passphrase(..)")
    }
}

/// Argon2id 参数，随封装数据一起保存。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    /// 内存（KiB）。
    pub m_kib: u32,
    /// 迭代次数。
    pub t: u32,
    /// 并行度。
    pub p: u32,
}

impl KdfParams {
    /// 推荐参数：m = 64 MiB，t = 3，p = 1（见 docs/sync-protocol.md）。
    pub const RECOMMENDED: Self = Self {
        m_kib: 64 * 1024,
        t: 3,
        p: 1,
    };

    /// 解封时接受的上限，防止被篡改的文件让设备耗尽内存。
    const MAX_M_KIB: u32 = 1024 * 1024;
    const MAX_T: u32 = 16;
    const MAX_P: u32 = 8;

    /// 新建封装时要求的最低强度（OWASP 建议下限：19 MiB、t = 2）。
    pub fn meets_minimum(&self) -> bool {
        self.m_kib >= 19 * 1024 && self.t >= 2
    }

    pub fn validate(&self) -> Result<(), CryptoError> {
        let ok = (8..=Self::MAX_M_KIB).contains(&self.m_kib)
            && (1..=Self::MAX_T).contains(&self.t)
            && (1..=Self::MAX_P).contains(&self.p)
            && self.m_kib >= 8 * self.p;
        if ok {
            Ok(())
        } else {
            Err(CryptoError::BadParams)
        }
    }
}

/// 由口令与盐派生 32 字节密钥。
pub fn derive(
    pass: &Passphrase,
    salt: &[u8; SALT_LEN],
    params: KdfParams,
) -> Result<SecretKey, CryptoError> {
    params.validate()?;
    let p = Params::new(params.m_kib, params.t, params.p, Some(KEY_LEN))
        .map_err(|_| CryptoError::BadParams)?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, p);
    let mut out = Zeroizing::new([0u8; KEY_LEN]);
    argon
        .hash_password_into(pass.as_bytes(), salt, out.as_mut())
        .map_err(|_| CryptoError::Kdf)?;
    Ok(SecretKey::from_bytes(*out))
}
