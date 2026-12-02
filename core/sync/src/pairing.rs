//! 设备配对（§7.1）。目标：恶意服务器无法把自己的签名公钥或密钥协商公钥替换进来。
//!
//! - 方式 A（二维码）：配对秘密 `ps` 只出现在二维码里，新设备用它对双方公钥做 HMAC。
//! - 方式 B（配对码 + SAS）：新设备先提交承诺，旧设备再给出随机数，双方显示 6 位数字比对。

use hmac::{Hmac, Mac};
use lexora_crypto::{kdf, SecretKey};
use sha2::{Digest, Sha256};

use crate::devicelog::LogHead;
use crate::identity::DevicePublic;
use crate::SyncError;

type HmacSha256 = Hmac<Sha256>;

fn transcript(
    pairing_id: &[u8; 16],
    head: &LogHead,
    a: &DevicePublic,
    b: &DevicePublic,
) -> Vec<u8> {
    let mut t = b"lexora/pair/v1".to_vec();
    t.extend_from_slice(pairing_id);
    t.extend_from_slice(&head.hash);
    for k in [a.sign_pk, a.kx_pk, b.sign_pk, b.kx_pk] {
        t.extend_from_slice(&k);
    }
    t
}

fn mac_key(ps: &SecretKey) -> Result<SecretKey, SyncError> {
    Ok(kdf::derive(ps, b"", b"lexora/pair-mac/v1")?)
}

/// 二维码配对：新设备 B 计算 MAC。
pub fn qr_mac(
    ps: &SecretKey,
    pairing_id: &[u8; 16],
    head: &LogHead,
    a: &DevicePublic,
    b: &DevicePublic,
) -> Result<[u8; 32], SyncError> {
    let mut m =
        HmacSha256::new_from_slice(mac_key(ps)?.expose()).map_err(|_| SyncError::PairingFailed)?;
    m.update(&transcript(pairing_id, head, a, b));
    Ok(m.finalize().into_bytes().into())
}

/// 二维码配对：旧设备 A 验证 MAC（常数时间比较）。失败时调用方必须作废该配对。
pub fn qr_verify(
    ps: &SecretKey,
    pairing_id: &[u8; 16],
    head: &LogHead,
    a: &DevicePublic,
    b: &DevicePublic,
    mac: &[u8; 32],
) -> Result<(), SyncError> {
    let mut m =
        HmacSha256::new_from_slice(mac_key(ps)?.expose()).map_err(|_| SyncError::PairingFailed)?;
    m.update(&transcript(pairing_id, head, a, b));
    m.verify_slice(mac).map_err(|_| SyncError::PairingFailed)
}

/// SAS 配对：新设备的承诺 `C_B = SHA-256("lexora/pair-commit/v1" ‖ sign_pk_B ‖ kx_pk_B ‖ n_B)`。
pub fn sas_commit(b: &DevicePublic, n_b: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"lexora/pair-commit/v1");
    h.update(b.sign_pk);
    h.update(b.kx_pk);
    h.update(n_b);
    h.finalize().into()
}

/// 旧设备在 B 公开后验证承诺。
pub fn sas_check_commit(
    commit: &[u8; 32],
    b: &DevicePublic,
    n_b: &[u8; 32],
) -> Result<(), SyncError> {
    let got = sas_commit(b, n_b);
    // 承诺不是秘密，但仍逐字节比较全部内容。
    if got
        .iter()
        .zip(commit)
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
    {
        Ok(())
    } else {
        Err(SyncError::PairingFailed)
    }
}

/// 双方显示的 6 位短认证串。
pub fn sas_code(
    head: &LogHead,
    a: &DevicePublic,
    b: &DevicePublic,
    n_a: &[u8; 32],
    n_b: &[u8; 32],
) -> String {
    let mut h = Sha256::new();
    h.update(b"lexora/sas/v1");
    h.update(head.hash);
    for k in [a.sign_pk, a.kx_pk, b.sign_pk, b.kx_pk] {
        h.update(k);
    }
    h.update(n_a);
    h.update(n_b);
    let d = h.finalize();
    let v = u64::from_be_bytes([d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]) % 1_000_000;
    format!("{v:06}")
}
