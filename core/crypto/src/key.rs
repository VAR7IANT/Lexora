use std::fmt;

use rand_core::{OsRng, RngCore};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::CryptoError;

/// 对称密钥长度（字节）。
pub const KEY_LEN: usize = 32;

/// 256 位对称密钥。离开作用域时清零；`Debug` 不输出内容；不实现序列化，
/// 只能通过 [`crate::wrap`] 以封装形式落盘。
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SecretKey([u8; KEY_LEN]);

impl SecretKey {
    /// 从系统安全随机数源生成新密钥。
    pub fn generate() -> Result<Self, CryptoError> {
        let mut k = [0u8; KEY_LEN];
        OsRng.try_fill_bytes(&mut k).map_err(|_| CryptoError::Rng)?;
        Ok(Self(k))
    }

    /// 从字节构造。调用方负责清理传入的缓冲区。
    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self(bytes)
    }

    pub fn from_slice(bytes: &[u8]) -> Result<Self, CryptoError> {
        let arr: [u8; KEY_LEN] = bytes
            .try_into()
            .map_err(|_| CryptoError::BadLength { what: "密钥" })?;
        Ok(Self(arr))
    }

    /// 只在交给系统安全存储或 AEAD 实现时使用。
    pub fn expose(&self) -> &[u8; KEY_LEN] {
        &self.0
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey(..)")
    }
}

/// 用系统安全随机数源填充缓冲区。
pub fn random_bytes<const N: usize>() -> Result<[u8; N], CryptoError> {
    let mut b = [0u8; N];
    OsRng.try_fill_bytes(&mut b).map_err(|_| CryptoError::Rng)?;
    Ok(b)
}
