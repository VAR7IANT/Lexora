//! 密钥封装：用另一把密钥（或口令派生的密钥）以 XChaCha20-Poly1305 加密一把
//! 32 字节密钥。封装结果可安全落盘；AAD 绑定格式版本、用途标签与 KDF 参数，
//! 任何字段被改动都会导致解封失败。

use serde::{Deserialize, Serialize};

use crate::passphrase::{self, KdfParams, Passphrase, SALT_LEN};
use crate::{aead, hex, key::random_bytes, CryptoError, SecretKey};

const VERSION: u32 = 1;

/// 封装密钥的来源。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kek {
    /// 由系统安全存储或上层密钥直接提供。
    Key,
    /// 由用户口令经 Argon2id 派生。
    Argon2id {
        #[serde(serialize_with = "hex::ser", deserialize_with = "hex::de")]
        salt: Vec<u8>,
        params: KdfParams,
    },
}

/// 封装后的密钥。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WrappedKey {
    pub v: u32,
    /// 用途标签，例如 `local-root`。
    pub label: String,
    pub kek: Kek,
    #[serde(serialize_with = "hex::ser", deserialize_with = "hex::de")]
    pub nonce: Vec<u8>,
    #[serde(serialize_with = "hex::ser", deserialize_with = "hex::de")]
    pub ct: Vec<u8>,
}

fn aad(v: u32, label: &str, kek: &Kek) -> Result<Vec<u8>, CryptoError> {
    let mut a = b"lexora/wrap-local/v1\0".to_vec();
    a.extend_from_slice(&v.to_be_bytes());
    a.extend_from_slice(label.as_bytes());
    a.push(0);
    a.extend_from_slice(&serde_json::to_vec(kek).map_err(|_| CryptoError::Malformed)?);
    Ok(a)
}

fn seal(
    kek_key: &SecretKey,
    key: &SecretKey,
    label: &str,
    kek: Kek,
) -> Result<WrappedKey, CryptoError> {
    let (nonce, ct) = aead::seal(kek_key, &aad(VERSION, label, &kek)?, key.expose())?;
    Ok(WrappedKey {
        v: VERSION,
        label: label.to_owned(),
        kek,
        nonce: nonce.to_vec(),
        ct,
    })
}

/// 用密钥封装。
pub fn wrap_with_key(
    kek: &SecretKey,
    key: &SecretKey,
    label: &str,
) -> Result<WrappedKey, CryptoError> {
    seal(kek, key, label, Kek::Key)
}

/// 用口令封装（推荐参数）。
pub fn wrap_with_passphrase(
    pass: &Passphrase,
    key: &SecretKey,
    label: &str,
) -> Result<WrappedKey, CryptoError> {
    wrap_with_passphrase_params(pass, key, label, KdfParams::RECOMMENDED)
}

/// 用口令封装并指定参数；参数必须达到最低强度。
pub fn wrap_with_passphrase_params(
    pass: &Passphrase,
    key: &SecretKey,
    label: &str,
    params: KdfParams,
) -> Result<WrappedKey, CryptoError> {
    if !params.meets_minimum() {
        return Err(CryptoError::BadParams);
    }
    wrap_passphrase_unchecked(pass, key, label, params)
}

/// 不检查最低强度，只供测试使用以缩短运行时间。
#[doc(hidden)]
pub fn wrap_passphrase_unchecked(
    pass: &Passphrase,
    key: &SecretKey,
    label: &str,
    params: KdfParams,
) -> Result<WrappedKey, CryptoError> {
    let salt: [u8; SALT_LEN] = random_bytes()?;
    let kek_key = passphrase::derive(pass, &salt, params)?;
    seal(
        &kek_key,
        key,
        label,
        Kek::Argon2id {
            salt: salt.to_vec(),
            params,
        },
    )
}

impl WrappedKey {
    fn check(&self, label: &str) -> Result<(), CryptoError> {
        if self.v != VERSION {
            return Err(CryptoError::UnsupportedVersion(self.v));
        }
        if self.label != label {
            return Err(CryptoError::Malformed);
        }
        Ok(())
    }

    fn open(&self, kek_key: &SecretKey) -> Result<SecretKey, CryptoError> {
        let plain = zeroize::Zeroizing::new(aead::open(
            kek_key,
            &self.nonce,
            &aad(self.v, &self.label, &self.kek)?,
            &self.ct,
        )?);
        SecretKey::from_slice(&plain)
    }

    /// 用密钥解封，`label` 必须与封装时一致。
    pub fn unwrap_with_key(&self, kek: &SecretKey, label: &str) -> Result<SecretKey, CryptoError> {
        self.check(label)?;
        if self.kek != Kek::Key {
            return Err(CryptoError::Malformed);
        }
        self.open(kek)
    }

    /// 用口令解封。
    pub fn unwrap_with_passphrase(
        &self,
        pass: &Passphrase,
        label: &str,
    ) -> Result<SecretKey, CryptoError> {
        self.check(label)?;
        let Kek::Argon2id { salt, params } = &self.kek else {
            return Err(CryptoError::Malformed);
        };
        let salt: [u8; SALT_LEN] = salt
            .as_slice()
            .try_into()
            .map_err(|_| CryptoError::BadLength { what: "盐" })?;
        self.open(&passphrase::derive(pass, &salt, *params)?)
    }

    pub fn to_json(&self) -> Result<String, CryptoError> {
        serde_json::to_string_pretty(self).map_err(|_| CryptoError::Malformed)
    }

    pub fn from_json(s: &str) -> Result<Self, CryptoError> {
        serde_json::from_str(s).map_err(|_| CryptoError::Malformed)
    }
}
