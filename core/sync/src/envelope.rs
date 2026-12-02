//! 信封二进制格式（§4.1）。

use lexora_crypto::aead;
use sha2::{Digest, Sha256};

use crate::epoch::EpochKey;
use crate::identity::{AccountId, DeviceId, DeviceIdentity, DevicePublic};
use crate::SyncError;

pub const MAGIC: &[u8; 4] = b"LXE1";
pub const VERSION: u8 = 1;
const HEADER_LEN: usize = 106;
const SIG_LEN: usize = 64;
const PAD_BLOCK: usize = 256;
/// 单个信封明文上限（快照可能较大）。
pub const MAX_PLAINTEXT: usize = 64 * 1024 * 1024;

/// 信封类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvelopeKind {
    Delta = 1,
    Snapshot = 2,
    ChainHead = 3,
}

impl EnvelopeKind {
    fn from_u8(b: u8) -> Result<Self, SyncError> {
        match b {
            1 => Ok(Self::Delta),
            2 => Ok(Self::Snapshot),
            3 => Ok(Self::ChainHead),
            _ => Err(SyncError::Malformed("未知类型")),
        }
    }
}

/// 信封头（明文、已签名部分）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub kind: EnvelopeKind,
    pub account: AccountId,
    pub device: DeviceId,
    pub epoch: u32,
    pub seq: u64,
    pub prev_hash: [u8; 32],
}

/// 解析后、尚未验证的信封。
#[derive(Clone, Debug)]
pub struct Envelope {
    pub header: Header,
    bytes: Vec<u8>,
}

/// 信封哈希 = SHA-256(完整字节)。
pub fn hash(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn pad(payload: &[u8]) -> Result<Vec<u8>, SyncError> {
    if payload.len() > MAX_PLAINTEXT {
        return Err(SyncError::Payload);
    }
    let len = u32::try_from(payload.len()).map_err(|_| SyncError::Payload)?;
    let total = (4 + payload.len()).div_ceil(PAD_BLOCK) * PAD_BLOCK;
    let mut v = Vec::with_capacity(total);
    v.extend_from_slice(&len.to_be_bytes());
    v.extend_from_slice(payload);
    v.resize(total, 0);
    Ok(v)
}

fn unpad(mut v: Vec<u8>) -> Result<Vec<u8>, SyncError> {
    if v.len() < 4 || !v.len().is_multiple_of(PAD_BLOCK) {
        return Err(SyncError::Malformed("填充"));
    }
    let len = u32::from_be_bytes([v[0], v[1], v[2], v[3]]) as usize;
    if len > v.len() - 4 || v[4 + len..].iter().any(|&b| b != 0) {
        return Err(SyncError::Malformed("填充"));
    }
    v.truncate(4 + len);
    v.drain(..4);
    Ok(v)
}

/// 构造并签名信封。
pub fn seal(
    header: &Header,
    me: &DeviceIdentity,
    key: &EpochKey,
    payload: &[u8],
) -> Result<Vec<u8>, SyncError> {
    if header.device != me.device_id() || header.epoch != key.epoch || header.seq == 0 {
        return Err(SyncError::Malformed("信封头与身份不符"));
    }
    let nonce: [u8; aead::NONCE_LEN] = lexora_crypto::random_bytes()?;
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len() + 400);
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.push(header.kind as u8);
    out.extend_from_slice(&header.account.0);
    out.extend_from_slice(&header.device.0);
    out.extend_from_slice(&header.epoch.to_be_bytes());
    out.extend_from_slice(&header.seq.to_be_bytes());
    out.extend_from_slice(&header.prev_hash);
    out.extend_from_slice(&nonce);
    debug_assert_eq!(out.len(), HEADER_LEN);
    let plain = zeroize::Zeroizing::new(pad(payload)?);
    let ct = aead::seal_with_nonce(&key.envelope_key()?, &nonce, &out, &plain)?;
    out.extend_from_slice(&ct);
    let sig = me.sign(&out);
    out.extend_from_slice(&sig);
    Ok(out)
}

impl Envelope {
    /// 只解析格式，不验证签名，不解密。
    pub fn parse(bytes: Vec<u8>) -> Result<Self, SyncError> {
        if bytes.len() < HEADER_LEN + aead::TAG_LEN + SIG_LEN {
            return Err(SyncError::Malformed("长度不足"));
        }
        if &bytes[..4] != MAGIC {
            return Err(SyncError::Malformed("魔数"));
        }
        if bytes[4] != VERSION {
            return Err(SyncError::Version(bytes[4]));
        }
        let arr16 = |o: usize| -> [u8; 16] { bytes[o..o + 16].try_into().unwrap_or_default() };
        let header = Header {
            kind: EnvelopeKind::from_u8(bytes[5])?,
            account: AccountId(arr16(6)),
            device: DeviceId(arr16(22)),
            epoch: u32::from_be_bytes(bytes[38..42].try_into().unwrap_or_default()),
            seq: u64::from_be_bytes(bytes[42..50].try_into().unwrap_or_default()),
            prev_hash: bytes[50..82].try_into().unwrap_or_default(),
        };
        if header.seq == 0 {
            return Err(SyncError::Malformed("seq"));
        }
        Ok(Self { header, bytes })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn hash(&self) -> [u8; 32] {
        hash(&self.bytes)
    }

    /// 验证发送设备签名。
    pub fn verify(&self, sender: &DevicePublic) -> Result<(), SyncError> {
        if sender.device_id() != self.header.device {
            return Err(SyncError::UnknownDevice);
        }
        let split = self.bytes.len() - SIG_LEN;
        let sig: [u8; SIG_LEN] = self.bytes[split..]
            .try_into()
            .map_err(|_| SyncError::Malformed("签名"))?;
        sender.verify(&self.bytes[..split], &sig)
    }

    /// 解密（调用方必须先 [`Self::verify`]）。
    pub fn open(&self, key: &EpochKey) -> Result<Vec<u8>, SyncError> {
        if key.epoch != self.header.epoch {
            return Err(SyncError::MissingEpochKey(self.header.epoch));
        }
        let split = self.bytes.len() - SIG_LEN;
        let plain = aead::open(
            &key.envelope_key()?,
            &self.bytes[82..HEADER_LEN],
            &self.bytes[..HEADER_LEN],
            &self.bytes[HEADER_LEN..split],
        )?;
        unpad(plain)
    }
}
