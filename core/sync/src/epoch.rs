//! 纪元密钥与密钥封装（§3、§4.2）。

use lexora_crypto::{aead, kdf, SecretKey};
use x25519_dalek::{PublicKey as XPublic, StaticSecret};

use crate::identity::{AccountId, DeviceId, DeviceIdentity, DevicePublic};
use crate::SyncError;

/// 某个纪元的密钥。
#[derive(Debug, Clone)]
pub struct EpochKey {
    pub epoch: u32,
    key: SecretKey,
}

impl EpochKey {
    pub fn generate(epoch: u32) -> Result<Self, SyncError> {
        Ok(Self {
            epoch,
            key: SecretKey::generate()?,
        })
    }

    /// 信封加密密钥 `DK_e = HKDF(EK_e, info = "lexora/envelope/v1")`。
    pub fn envelope_key(&self) -> Result<SecretKey, SyncError> {
        Ok(kdf::derive(&self.key, b"", b"lexora/envelope/v1")?)
    }

    fn device_ctx(account: AccountId, epoch: u32, dev: DeviceId) -> Vec<u8> {
        let mut c = account.0.to_vec();
        c.extend_from_slice(&epoch.to_be_bytes());
        c.extend_from_slice(&dev.0);
        c
    }

    fn recovery_ctx(account: AccountId, epoch: u32) -> Vec<u8> {
        let mut c = account.0.to_vec();
        c.extend_from_slice(&epoch.to_be_bytes());
        c.extend_from_slice(b"recovery");
        c
    }

    fn wrap_key(epk: &[u8; 32], xpk: &[u8; 32], ss: [u8; 32]) -> Result<SecretKey, SyncError> {
        let mut salt = epk.to_vec();
        salt.extend_from_slice(xpk);
        Ok(kdf::derive(
            &SecretKey::from_bytes(ss),
            &salt,
            b"lexora/wrap/v1",
        )?)
    }

    /// 封装给设备：`epk ‖ nonce ‖ AEAD(k, EK, aad = account ‖ epoch ‖ device_id)`。
    pub fn wrap_for_device(
        &self,
        account: AccountId,
        to: &DevicePublic,
    ) -> Result<Vec<u8>, SyncError> {
        // 临时密钥：用后即丢弃（离开作用域清零）。
        let esk = StaticSecret::from(*zeroize::Zeroizing::new(
            lexora_crypto::random_bytes::<32>()?
        ));
        let epk = XPublic::from(&esk).to_bytes();
        let ss = esk.diffie_hellman(&XPublic::from(to.kx_pk));
        if !ss.was_contributory() {
            return Err(SyncError::Malformed("密钥协商公钥无效"));
        }
        let k = Self::wrap_key(&epk, &to.kx_pk, ss.to_bytes())?;
        let ctx = Self::device_ctx(account, self.epoch, to.device_id());
        let (nonce, ct) = aead::seal(&k, &ctx, self.key.expose())?;
        let mut out = epk.to_vec();
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    /// 设备解封。
    pub fn unwrap_for_device(
        account: AccountId,
        epoch: u32,
        me: &DeviceIdentity,
        blob: &[u8],
    ) -> Result<Self, SyncError> {
        if blob.len() < 32 + aead::NONCE_LEN + aead::TAG_LEN {
            return Err(SyncError::Malformed("封装密钥过短"));
        }
        let epk: [u8; 32] = blob[..32]
            .try_into()
            .map_err(|_| SyncError::Malformed("epk"))?;
        let ss = me.kx_secret().diffie_hellman(&XPublic::from(epk));
        if !ss.was_contributory() {
            return Err(SyncError::Malformed("密钥协商公钥无效"));
        }
        let pub_ = me.public();
        let k = Self::wrap_key(&epk, &pub_.kx_pk, ss.to_bytes())?;
        let ctx = Self::device_ctx(account, epoch, pub_.device_id());
        let n = &blob[32..32 + aead::NONCE_LEN];
        let plain =
            zeroize::Zeroizing::new(aead::open(&k, n, &ctx, &blob[32 + aead::NONCE_LEN..])?);
        Ok(Self {
            epoch,
            key: SecretKey::from_slice(&plain)?,
        })
    }

    /// 封装给恢复封装密钥 RWK：`nonce ‖ AEAD(RWK, EK, aad = account ‖ epoch ‖ "recovery")`。
    pub fn wrap_for_recovery(
        &self,
        account: AccountId,
        rwk: &SecretKey,
    ) -> Result<Vec<u8>, SyncError> {
        let (nonce, ct) = aead::seal(
            rwk,
            &Self::recovery_ctx(account, self.epoch),
            self.key.expose(),
        )?;
        let mut out = nonce.to_vec();
        out.extend_from_slice(&ct);
        Ok(out)
    }

    pub fn unwrap_for_recovery(
        account: AccountId,
        epoch: u32,
        rwk: &SecretKey,
        blob: &[u8],
    ) -> Result<Self, SyncError> {
        if blob.len() < aead::NONCE_LEN + aead::TAG_LEN {
            return Err(SyncError::Malformed("封装密钥过短"));
        }
        let ctx = Self::recovery_ctx(account, epoch);
        let plain = zeroize::Zeroizing::new(aead::open(
            rwk,
            &blob[..aead::NONCE_LEN],
            &ctx,
            &blob[aead::NONCE_LEN..],
        )?);
        Ok(Self {
            epoch,
            key: SecretKey::from_slice(&plain)?,
        })
    }
}
