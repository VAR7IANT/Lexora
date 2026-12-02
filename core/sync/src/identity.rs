//! 账户与设备身份。签名用 Ed25519（`ed25519-dalek`），密钥协商用 X25519（`x25519-dalek`）。

use std::fmt;

use ed25519_dalek::{Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey as XPublic, StaticSecret};

use crate::SyncError;

macro_rules! id16 {
    ($name:ident) => {
        /// JSON 中编码为 32 位小写十六进制字符串（与 Go 服务器一致）。
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub struct $name(
            #[serde(
                serialize_with = "crate::hexser::ser",
                deserialize_with = "crate::hexser::de"
            )]
            pub [u8; 16],
        );

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}(", stringify!($name))?;
                for b in &self.0[..4] {
                    write!(f, "{b:02x}")?;
                }
                f.write_str("…)")
            }
        }
    };
}

id16!(AccountId);
id16!(DeviceId);

impl AccountId {
    pub fn generate() -> Result<Self, SyncError> {
        Ok(Self(lexora_crypto::random_bytes()?))
    }
}

impl DeviceId {
    /// `SHA-256("lexora/device-id/v1" ‖ sign_pk)` 前 16 字节。
    pub fn from_sign_pk(pk: &[u8; 32]) -> Self {
        let mut h = Sha256::new();
        h.update(b"lexora/device-id/v1");
        h.update(pk);
        let d = h.finalize();
        let mut id = [0u8; 16];
        id.copy_from_slice(&d[..16]);
        Self(id)
    }
}

/// 设备的公开身份：签名公钥与密钥协商公钥。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct DevicePublic {
    #[serde(
        serialize_with = "crate::hexser::ser",
        deserialize_with = "crate::hexser::de"
    )]
    pub sign_pk: [u8; 32],
    #[serde(
        serialize_with = "crate::hexser::ser",
        deserialize_with = "crate::hexser::de"
    )]
    pub kx_pk: [u8; 32],
}

impl DevicePublic {
    pub fn device_id(&self) -> DeviceId {
        DeviceId::from_sign_pk(&self.sign_pk)
    }

    /// 验证 Ed25519 签名。
    pub fn verify(&self, msg: &[u8], sig: &[u8; 64]) -> Result<(), SyncError> {
        verify(&self.sign_pk, msg, sig)
    }
}

pub(crate) fn verify(pk: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> Result<(), SyncError> {
    let vk = VerifyingKey::from_bytes(pk).map_err(|_| SyncError::BadSignature)?;
    vk.verify(msg, &ed25519_dalek::Signature::from_bytes(sig))
        .map_err(|_| SyncError::BadSignature)
}

/// 设备私钥。由系统安全存储保护（模块 8），`Debug` 不输出内容，离开作用域清零。
pub struct DeviceIdentity {
    sign: SigningKey,
    kx: StaticSecret,
}

impl fmt::Debug for DeviceIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeviceIdentity({:?})", self.device_id())
    }
}

impl DeviceIdentity {
    /// 用系统安全随机数源生成新身份。
    pub fn generate() -> Self {
        Self::try_generate().expect("系统随机数源不可用")
    }

    pub fn try_generate() -> Result<Self, SyncError> {
        let s = zeroize::Zeroizing::new(lexora_crypto::random_bytes::<32>()?);
        let k = zeroize::Zeroizing::new(lexora_crypto::random_bytes::<32>()?);
        Ok(Self::from_seeds(&s, &k))
    }

    /// 从两段 32 字节种子恢复（从系统安全存储读出时使用）。
    pub fn from_seeds(sign_seed: &[u8; 32], kx_seed: &[u8; 32]) -> Self {
        Self {
            sign: SigningKey::from_bytes(sign_seed),
            kx: StaticSecret::from(*kx_seed),
        }
    }

    pub fn public(&self) -> DevicePublic {
        DevicePublic {
            sign_pk: self.sign.verifying_key().to_bytes(),
            kx_pk: XPublic::from(&self.kx).to_bytes(),
        }
    }

    pub fn device_id(&self) -> DeviceId {
        self.public().device_id()
    }

    pub fn sign(&self, msg: &[u8]) -> [u8; 64] {
        self.sign.sign(msg).to_bytes()
    }

    pub(crate) fn kx_secret(&self) -> &StaticSecret {
        &self.kx
    }
}

/// 只有签名能力的身份（恢复身份，§7.2）。
pub(crate) struct SignOnly(pub SigningKey);

impl SignOnly {
    pub fn public(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }

    pub fn sign(&self, msg: &[u8]) -> [u8; 64] {
        self.0.sign(msg).to_bytes()
    }
}
