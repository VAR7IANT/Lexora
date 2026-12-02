//! 设备日志（§5）：只追加、哈希链、由有效设备（或恢复身份）签名。
//! 服务器只存储，无法伪造设备；客户端缓存已验证的链头，发现回滚或分叉即拒绝。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::identity::{self, AccountId, DeviceId, DeviceIdentity, DevicePublic};
use crate::recovery::RecoveryKey;
use crate::{hexser, SyncError};

/// 日志动作。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum Action {
    /// 添加设备；创世条目同时写入恢复签名公钥。
    Add {
        device: DevicePublic,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            serialize_with = "hexser::opt::ser",
            deserialize_with = "hexser::opt::de"
        )]
        recovery_pk: Option<[u8; 32]>,
    },
    Revoke {
        device: DeviceId,
    },
    RecoveryRotate {
        #[serde(serialize_with = "hexser::ser", deserialize_with = "hexser::de")]
        recovery_pk: [u8; 32],
    },
}

/// 一条日志。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub account: AccountId,
    pub index: u64,
    #[serde(serialize_with = "hexser::ser", deserialize_with = "hexser::de")]
    pub prev: [u8; 32],
    #[serde(flatten)]
    pub action: Action,
    pub issuer: DeviceId,
    pub issued_at: u64,
    #[serde(serialize_with = "hexser::ser", deserialize_with = "hexser::de")]
    pub sig: [u8; 64],
}

impl LogEntry {
    /// 规范化的签名字节（不依赖 JSON 序列化细节）。
    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut b = b"lexora/device-log/v1\0".to_vec();
        b.extend_from_slice(&self.account.0);
        b.extend_from_slice(&self.index.to_be_bytes());
        b.extend_from_slice(&self.prev);
        match &self.action {
            Action::Add {
                device,
                recovery_pk,
            } => {
                b.push(1);
                b.extend_from_slice(&device.sign_pk);
                b.extend_from_slice(&device.kx_pk);
                b.extend_from_slice(&recovery_pk.unwrap_or([0; 32]));
            }
            Action::Revoke { device } => {
                b.push(2);
                b.extend_from_slice(&device.0);
            }
            Action::RecoveryRotate { recovery_pk } => {
                b.push(3);
                b.extend_from_slice(recovery_pk);
            }
        }
        b.extend_from_slice(&self.issuer.0);
        b.extend_from_slice(&self.issued_at.to_be_bytes());
        b
    }

    /// 条目哈希 = SHA-256(签名字节 ‖ 签名)。
    pub fn hash(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(self.signing_bytes());
        h.update(self.sig);
        h.finalize().into()
    }
}

/// 已验证的链头，客户端持久化保存。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogHead {
    pub index: u64,
    #[serde(serialize_with = "hexser::ser", deserialize_with = "hexser::de")]
    pub hash: [u8; 32],
}

/// 验证后的设备日志状态。
#[derive(Clone, Debug)]
pub struct DeviceLog {
    account: AccountId,
    entries: Vec<LogEntry>,
    active: BTreeMap<DeviceId, DevicePublic>,
    /// 设备 → 撤销条目的序号。
    revoked: BTreeMap<DeviceId, u64>,
    ever: BTreeSet<DeviceId>,
    recovery_pk: [u8; 32],
}

/// 签发者：设备或恢复身份。
#[derive(Debug)]
pub enum Issuer<'a> {
    Device(&'a DeviceIdentity),
    Recovery(&'a RecoveryKey),
}

impl Issuer<'_> {
    fn id(&self) -> Result<DeviceId, SyncError> {
        match self {
            Self::Device(d) => Ok(d.device_id()),
            Self::Recovery(r) => r.recovery_id(),
        }
    }

    fn sign(&self, msg: &[u8]) -> Result<[u8; 64], SyncError> {
        match self {
            Self::Device(d) => Ok(d.sign(msg)),
            Self::Recovery(r) => r.sign(msg),
        }
    }
}

impl DeviceLog {
    /// 首台设备创建账户：创世条目自签名，写入恢复签名公钥。
    pub fn genesis(
        account: AccountId,
        first: &DeviceIdentity,
        recovery: &RecoveryKey,
        now_ms: u64,
    ) -> Result<Self, SyncError> {
        let mut e = LogEntry {
            account,
            index: 0,
            prev: [0; 32],
            action: Action::Add {
                device: first.public(),
                recovery_pk: Some(recovery.public()?),
            },
            issuer: first.device_id(),
            issued_at: now_ms,
            sig: [0; 64],
        };
        e.sig = first.sign(&e.signing_bytes());
        Self::verify(account, vec![e])
    }

    /// 从服务器返回的条目重建并逐条验证。
    pub fn verify(account: AccountId, entries: Vec<LogEntry>) -> Result<Self, SyncError> {
        let mut it = entries.into_iter();
        let first = it.next().ok_or(SyncError::BadLog("日志为空"))?;
        let mut log = Self::from_genesis(account, first)?;
        for e in it {
            log.apply(e)?;
        }
        Ok(log)
    }

    fn from_genesis(account: AccountId, e: LogEntry) -> Result<Self, SyncError> {
        if e.account != account {
            return Err(SyncError::WrongAccount);
        }
        let Action::Add {
            device,
            recovery_pk: Some(rpk),
        } = e.action
        else {
            return Err(SyncError::BadLog("创世条目必须添加设备并包含恢复公钥"));
        };
        if e.index != 0 || e.prev != [0; 32] || e.issuer != device.device_id() {
            return Err(SyncError::BadLog("创世条目格式"));
        }
        device.verify(&e.signing_bytes(), &e.sig)?;
        let id = device.device_id();
        Ok(Self {
            account,
            active: BTreeMap::from([(id, device)]),
            revoked: BTreeMap::new(),
            ever: BTreeSet::from([id]),
            recovery_pk: rpk,
            entries: vec![e],
        })
    }

    fn recovery_id(&self) -> DeviceId {
        DeviceId::from_sign_pk(&self.recovery_pk)
    }

    /// 追加一条已签名条目（本地签发或从服务器取回），验证失败则不改变状态。
    pub fn apply(&mut self, e: LogEntry) -> Result<(), SyncError> {
        if e.account != self.account {
            return Err(SyncError::WrongAccount);
        }
        let head = self.head();
        if e.index != head.index + 1 || e.prev != head.hash {
            return Err(SyncError::BadLog("哈希链不连续"));
        }
        let by_recovery = e.issuer == self.recovery_id();
        let issuer_pk = if by_recovery {
            if !matches!(
                e.action,
                Action::Add {
                    recovery_pk: None,
                    ..
                }
            ) {
                return Err(SyncError::BadLog("恢复身份只能添加设备"));
            }
            self.recovery_pk
        } else {
            self.active
                .get(&e.issuer)
                .ok_or(SyncError::UnknownDevice)?
                .sign_pk
        };
        identity::verify(&issuer_pk, &e.signing_bytes(), &e.sig)?;
        match &e.action {
            Action::Add {
                device,
                recovery_pk,
            } => {
                let id = device.device_id();
                if recovery_pk.is_some() {
                    return Err(SyncError::BadLog("只有创世条目可包含恢复公钥"));
                }
                if self.ever.contains(&id) || id == self.recovery_id() {
                    return Err(SyncError::BadLog("设备已存在或曾被撤销"));
                }
                self.active.insert(id, *device);
                self.ever.insert(id);
            }
            Action::Revoke { device } => {
                if self.active.remove(device).is_none() {
                    return Err(SyncError::BadLog("撤销的设备不在有效集合中"));
                }
                self.revoked.insert(*device, e.index);
            }
            Action::RecoveryRotate { recovery_pk } => {
                self.recovery_pk = *recovery_pk;
            }
        }
        self.entries.push(e);
        Ok(())
    }

    /// 签发并追加新条目。
    pub fn append(
        &mut self,
        action: Action,
        by: Issuer<'_>,
        now_ms: u64,
    ) -> Result<&LogEntry, SyncError> {
        let head = self.head();
        let mut e = LogEntry {
            account: self.account,
            index: head.index + 1,
            prev: head.hash,
            action,
            issuer: by.id()?,
            issued_at: now_ms,
            sig: [0; 64],
        };
        e.sig = by.sign(&e.signing_bytes())?;
        self.apply(e)?;
        Ok(self.entries.last().expect("刚追加"))
    }

    pub fn head(&self) -> LogHead {
        let last = self.entries.last().expect("至少有创世条目");
        LogHead {
            index: last.index,
            hash: last.hash(),
        }
    }

    /// 检查新取回的日志是否延续了本地已知的链头；更短或分叉均视为回滚/篡改。
    pub fn check_extends(&self, known: &LogHead) -> Result<(), SyncError> {
        match self.entries.get(known.index as usize) {
            Some(e) if e.hash() == known.hash => Ok(()),
            Some(_) => Err(SyncError::BadLog("日志分叉")),
            None => Err(SyncError::Rollback),
        }
    }

    pub fn account(&self) -> AccountId {
        self.account
    }

    pub fn entries(&self) -> &[LogEntry] {
        &self.entries
    }

    /// 当前有效设备。
    pub fn active(&self) -> impl Iterator<Item = (&DeviceId, &DevicePublic)> {
        self.active.iter()
    }

    pub fn device(&self, id: &DeviceId) -> Option<&DevicePublic> {
        self.active.get(id)
    }

    pub fn is_revoked(&self, id: &DeviceId) -> bool {
        self.revoked.contains_key(id)
    }

    pub fn recovery_pk(&self) -> [u8; 32] {
        self.recovery_pk
    }
}
