//! 恢复密钥（§3、§7.2）。只向用户展示一次，不在设备上长期保存。

use std::fmt;

use ed25519_dalek::SigningKey;
use lexora_crypto::{kdf, SecretKey};
use zeroize::Zeroizing;

use crate::identity::{DeviceId, SignOnly};
use crate::SyncError;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// 展示长度：256 位 → 52 个 Crockford Base32 字符，4 个一组共 13 组。
const CHARS: usize = 52;

/// 恢复密钥。`Debug` 不输出内容，离开作用域清零。
pub struct RecoveryKey(SecretKey);

impl fmt::Debug for RecoveryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecoveryKey(..)")
    }
}

impl RecoveryKey {
    pub fn generate() -> Result<Self, SyncError> {
        Ok(Self(SecretKey::generate()?))
    }

    /// 按组显示，例如 `XXXX-XXXX-…`，只在用户确认保存时调用。
    pub fn display(&self) -> Zeroizing<String> {
        let bytes = self.0.expose();
        let mut acc: u32 = 0;
        let mut bits = 0u32;
        let mut chars = Zeroizing::new(String::with_capacity(CHARS + 12));
        let mut n = 0;
        let mut push = |c: u8, s: &mut String| {
            if n > 0 && n % 4 == 0 {
                s.push('-');
            }
            s.push(c as char);
            n += 1;
        };
        for &b in bytes {
            acc = (acc << 8) | u32::from(b);
            bits += 8;
            while bits >= 5 {
                bits -= 5;
                push(ALPHABET[((acc >> bits) & 31) as usize], &mut chars);
            }
        }
        if bits > 0 {
            push(ALPHABET[((acc << (5 - bits)) & 31) as usize], &mut chars);
        }
        chars
    }

    /// 解析用户输入：忽略空格与连字符，不区分大小写，I/L 视为 1、O 视为 0。
    pub fn parse(input: &str) -> Result<Self, SyncError> {
        let mut out = Zeroizing::new([0u8; 32]);
        let mut acc: u32 = 0;
        let mut bits = 0u32;
        let mut i = 0usize;
        let mut count = 0usize;
        for c in input.chars() {
            if c == '-' || c.is_whitespace() {
                continue;
            }
            let c = match c.to_ascii_uppercase() {
                'I' | 'L' => '1',
                'O' => '0',
                c => c,
            };
            let v = ALPHABET
                .iter()
                .position(|&a| a as char == c)
                .ok_or(SyncError::BadRecoveryKey)? as u32;
            count += 1;
            if count > CHARS {
                return Err(SyncError::BadRecoveryKey);
            }
            acc = (acc << 5) | v;
            bits += 5;
            if bits >= 8 {
                bits -= 8;
                if i < 32 {
                    out[i] = (acc >> bits) as u8;
                }
                i += 1;
            }
        }
        // 最后 4 位填充必须为 0。
        if count != CHARS || i != 32 || acc & ((1 << bits) - 1) != 0 {
            return Err(SyncError::BadRecoveryKey);
        }
        Ok(Self(SecretKey::from_bytes(*out)))
    }

    /// 恢复封装密钥 RWK。
    pub fn wrap_key(&self) -> Result<SecretKey, SyncError> {
        Ok(kdf::derive(&self.0, b"", b"lexora/recovery-wrap/v1")?)
    }

    pub(crate) fn signer(&self) -> Result<SignOnly, SyncError> {
        let seed = kdf::derive(&self.0, b"", b"lexora/recovery-sign/v1")?;
        Ok(SignOnly(SigningKey::from_bytes(seed.expose())))
    }

    /// 恢复签名公钥 `recovery_pk`。
    pub fn public(&self) -> Result<[u8; 32], SyncError> {
        Ok(self.signer()?.public())
    }

    /// 恢复身份 ID（不是设备，不能上传信封）。
    pub fn recovery_id(&self) -> Result<DeviceId, SyncError> {
        Ok(DeviceId::from_sign_pk(&self.public()?))
    }

    /// 用恢复身份签名（认证挑战、设备日志 `add` 条目）。
    pub fn sign(&self, msg: &[u8]) -> Result<[u8; 64], SyncError> {
        Ok(self.signer()?.sign(msg))
    }
}
