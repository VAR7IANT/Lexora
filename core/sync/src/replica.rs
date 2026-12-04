//! 客户端同步状态机（§4.1 验证顺序、§9 防重放与防回滚）。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::devicelog::{DeviceLog, LogHead};
use crate::envelope::{self, Envelope, EnvelopeKind, Header};
use crate::epoch::EpochKey;
use crate::identity::{DeviceId, DeviceIdentity};
use crate::payload::{ChainPos, Payload, VersionVector};
use crate::SyncError;

/// 每台设备最多缓存的乱序信封数，防止内存被耗尽。
const MAX_PENDING: usize = 10_000;

/// 封装给某台设备的纪元密钥。
pub type WrappedFor = (DeviceId, Vec<u8>);

/// 可持久化的同步进度（不含任何密钥）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplicaState {
    pub seen: VersionVector,
    pub log_head: Option<LogHead>,
    /// 已撤销设备 → 发现撤销时冻结的序号，之后的信封一律拒绝。
    pub frozen: BTreeMap<DeviceId, u64>,
}

/// 一条可应用的载荷。
#[derive(Clone, Debug, PartialEq)]
pub struct Received {
    pub from: DeviceId,
    pub seq: u64,
    pub payload: Payload,
}

/// 同步副本。
#[derive(Debug)]
pub struct Replica {
    me: DeviceIdentity,
    log: DeviceLog,
    epochs: BTreeMap<u32, EpochKey>,
    state: ReplicaState,
    pending: BTreeMap<DeviceId, BTreeMap<u64, Envelope>>,
    claimed: BTreeMap<DeviceId, ChainPos>,
}

impl Replica {
    pub fn new(me: DeviceIdentity, log: DeviceLog, state: ReplicaState) -> Result<Self, SyncError> {
        if log.device(&me.device_id()).is_none() {
            return Err(SyncError::UnknownDevice);
        }
        let mut r = Self {
            me,
            log: log.clone(),
            epochs: BTreeMap::new(),
            state,
            pending: BTreeMap::new(),
            claimed: BTreeMap::new(),
        };
        r.update_log(log)?;
        Ok(r)
    }

    pub fn device_id(&self) -> DeviceId {
        self.me.device_id()
    }

    pub fn log(&self) -> &DeviceLog {
        &self.log
    }

    pub fn state(&self) -> &ReplicaState {
        &self.state
    }

    pub fn add_epoch_key(&mut self, k: EpochKey) {
        self.epochs.insert(k.epoch, k);
    }

    pub fn current_epoch(&self) -> Option<u32> {
        self.epochs.keys().next_back().copied()
    }

    /// 是否已持有某纪元的密钥。
    pub fn has_epoch_key(&self, epoch: u32) -> bool {
        self.epochs.contains_key(&epoch)
    }

    /// 已持有的全部纪元密钥（配对时封装给新设备，或重新封装给恢复身份）。
    pub fn epoch_keys(&self) -> impl Iterator<Item = &EpochKey> {
        self.epochs.values()
    }

    /// 本设备身份（认证挑战与设备日志签名）。私钥不离开本进程。
    pub fn identity(&self) -> &DeviceIdentity {
        &self.me
    }

    /// 接受新的设备日志：必须延续已知链头；新撤销的设备被冻结在当前已见序号。
    pub fn update_log(&mut self, log: DeviceLog) -> Result<(), SyncError> {
        if log.account() != self.log.account() {
            return Err(SyncError::WrongAccount);
        }
        if let Some(h) = &self.state.log_head {
            log.check_extends(h)?;
        }
        for e in log.entries() {
            if let crate::devicelog::Action::Revoke { device } = &e.action {
                let at = self.state.seen.get(device).map_or(0, |p| p.seq);
                self.state.frozen.entry(*device).or_insert(at);
                self.pending.remove(device);
            }
        }
        self.state.log_head = Some(log.head());
        self.log = log;
        if self.log.device(&self.me.device_id()).is_none() {
            return Err(SyncError::UnknownDevice);
        }
        Ok(())
    }

    /// 轮换纪元：生成新纪元密钥，返回它以及封装给每台有效设备的结果。
    /// 调用方再用恢复密钥封装（若有）并上传。
    pub fn rotate(&mut self) -> Result<(EpochKey, Vec<WrappedFor>), SyncError> {
        let next = self.current_epoch().map_or(0, |e| e + 1);
        let k = EpochKey::generate(next)?;
        let wrapped = self
            .log
            .active()
            .map(|(id, p)| Ok((*id, k.wrap_for_device(self.log.account(), p)?)))
            .collect::<Result<Vec<_>, SyncError>>()?;
        self.epochs.insert(next, k.clone());
        Ok((k, wrapped))
    }

    /// 用当前纪元封装一条本设备的信封，推进本设备链头。
    pub fn seal(&mut self, payload: &Payload) -> Result<Vec<u8>, SyncError> {
        let epoch = self.current_epoch().ok_or(SyncError::MissingEpochKey(0))?;
        let me = self.me.device_id();
        let pos = self.state.seen.get(&me).copied();
        let kind = match payload {
            Payload::Delta { .. } => EnvelopeKind::Delta,
            Payload::Snapshot { .. } => EnvelopeKind::Snapshot,
            Payload::ChainHead { .. } => EnvelopeKind::ChainHead,
        };
        let header = Header {
            kind,
            account: self.log.account(),
            device: me,
            epoch,
            seq: pos.map_or(1, |p| p.seq + 1),
            prev_hash: pos.map_or([0; 32], |p| p.hash),
        };
        let bytes = envelope::seal(&header, &self.me, &self.epochs[&epoch], &payload.encode()?)?;
        self.state.seen.insert(
            me,
            ChainPos {
                seq: header.seq,
                hash: envelope::hash(&bytes),
            },
        );
        Ok(bytes)
    }

    /// 本设备当前链头的声明（类型 3）。
    pub fn chain_head(&mut self, now_ms: u64) -> Result<Option<Vec<u8>>, SyncError> {
        let Some(pos) = self.state.seen.get(&self.me.device_id()).copied() else {
            return Ok(None);
        };
        self.seal(&Payload::ChainHead { pos, at_ms: now_ms })
            .map(Some)
    }
}

impl Replica {
    /// 接收一个信封。按 §4.1 顺序验证；乱序信封验证签名后缓存，
    /// 缺口补齐后按序返回。重复信封幂等忽略；同一序号不同内容报错。
    pub fn receive(&mut self, bytes: Vec<u8>) -> Result<Vec<Received>, SyncError> {
        let env = Envelope::parse(bytes)?;
        let h = env.header.clone();
        if h.account != self.log.account() {
            return Err(SyncError::WrongAccount);
        }
        if let Some(&frozen) = self.state.frozen.get(&h.device) {
            if h.seq > frozen {
                return Err(SyncError::UnknownDevice);
            }
        }
        let sender = match self.log.device(&h.device) {
            Some(p) => *p,
            None if self.state.frozen.contains_key(&h.device) => {
                // 撤销前的旧信封：从日志条目中找回公钥。
                self.revoked_public(&h.device)
                    .ok_or(SyncError::UnknownDevice)?
            }
            None => return Err(SyncError::UnknownDevice),
        };
        env.verify(&sender)?;
        let pos = self.state.seen.get(&h.device).copied();
        let next = pos.map_or(1, |p| p.seq + 1);
        if h.seq < next {
            return match pos {
                Some(p) if h.seq == p.seq && env.hash() != p.hash => Err(SyncError::Equivocation),
                _ => Ok(Vec::new()),
            };
        }
        if h.seq > next {
            // 快照覆盖了之前的历史：新设备可以直接从任意序号的快照开始（§8）。
            if h.kind == EnvelopeKind::Snapshot {
                return self.bootstrap(&env);
            }
            let q = self.pending.entry(h.device).or_default();
            if let Some(old) = q.get(&h.seq) {
                if old.hash() != env.hash() {
                    return Err(SyncError::Equivocation);
                }
            } else if q.len() < MAX_PENDING {
                // 链头声明即使暂时无法按序应用，也已验证签名，可用于冻结检测。
                if h.kind == EnvelopeKind::ChainHead {
                    self.note_claim(&env);
                }
                self.pending.entry(h.device).or_default().insert(h.seq, env);
            }
            return Ok(Vec::new());
        }
        let first = match self.accept(&env, pos) {
            Ok(r) => r,
            Err(SyncError::MissingEpochKey(e)) => {
                // 保留信封，取得纪元密钥后用 resume() 继续。
                self.pending.entry(h.device).or_default().insert(h.seq, env);
                return Err(SyncError::MissingEpochKey(e));
            }
            Err(e) => return Err(e),
        };
        let mut out = vec![first];
        // 补齐后续缓存的信封；缺纪元密钥时保留队列，见 missing_epochs()。
        let _ = self.drain(&h.device, &mut out);
        Ok(out)
    }

    /// 取得新的纪元密钥后，继续应用之前因缺密钥而停住的缓存信封。
    pub fn resume(&mut self) -> Vec<Received> {
        let devs: Vec<DeviceId> = self.pending.keys().copied().collect();
        let mut out = Vec::new();
        for d in devs {
            let _ = self.drain(&d, &mut out);
        }
        out
    }

    /// 缓存队列中因缺少纪元密钥而无法继续的纪元号，调用方应取回对应封装密钥。
    pub fn missing_epochs(&self) -> BTreeSet<u32> {
        self.pending
            .iter()
            .filter_map(|(d, q)| {
                let next = self.state.seen.get(d).map_or(1, |p| p.seq + 1);
                q.get(&next).map(|e| e.header.epoch)
            })
            .filter(|e| !self.epochs.contains_key(e))
            .collect()
    }

    /// 按序应用某设备的缓存信封。缺纪元密钥时把信封放回队列并停止；
    /// 其他错误（链不连续、解密失败）说明该设备的缓存不可用，整体丢弃。
    fn drain(&mut self, dev: &DeviceId, out: &mut Vec<Received>) -> Result<(), SyncError> {
        while let Some(env) = self.take_pending(dev) {
            let pos = self.state.seen.get(dev).copied();
            match self.accept(&env, pos) {
                Ok(r) => out.push(r),
                Err(SyncError::MissingEpochKey(e)) => {
                    self.pending
                        .entry(*dev)
                        .or_default()
                        .insert(env.header.seq, env);
                    return Err(SyncError::MissingEpochKey(e));
                }
                Err(e) => {
                    self.pending.remove(dev);
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    /// 从一份序号领先于本地的快照开始：快照经发送设备签名，其覆盖的版本向量
    /// 成为本地各设备的链头，之后的增量按常规校验 prev_hash 接续。
    fn bootstrap(&mut self, env: &Envelope) -> Result<Vec<Received>, SyncError> {
        let h = &env.header;
        let key = self
            .epochs
            .get(&h.epoch)
            .ok_or(SyncError::MissingEpochKey(h.epoch))?;
        let plain = zeroize::Zeroizing::new(env.open(key)?);
        let payload = Payload::decode(&plain)?;
        let Payload::Snapshot { covers, .. } = &payload else {
            return Err(SyncError::Payload);
        };
        // 快照必须紧接在发送设备自己声明的上一位置之后。
        match covers.iter().find(|(d, _)| *d == h.device) {
            Some((_, p)) if p.seq + 1 == h.seq && p.hash == h.prev_hash => {}
            _ => return Err(SyncError::ChainMismatch),
        }
        for (dev, p) in covers {
            if *dev == h.device {
                continue;
            }
            let known = self.log.device(dev).is_some();
            match self.state.frozen.get(dev) {
                Some(&f) if p.seq > f => continue,
                None if !known => continue,
                _ => {}
            }
            if self.state.seen.get(dev).is_none_or(|cur| cur.seq < p.seq) {
                self.state.seen.insert(*dev, *p);
            }
        }
        let from = h.device;
        let seq = h.seq;
        self.state.seen.insert(
            from,
            ChainPos {
                seq,
                hash: env.hash(),
            },
        );
        let mut out = vec![Received { from, seq, payload }];
        let devs: Vec<DeviceId> = self.pending.keys().copied().collect();
        for d in devs {
            let _ = self.drain(&d, &mut out);
        }
        Ok(out)
    }

    fn take_pending(&mut self, dev: &DeviceId) -> Option<Envelope> {
        let next = self.state.seen.get(dev).map_or(1, |p| p.seq + 1);
        let q = self.pending.get_mut(dev)?;
        q.retain(|s, _| *s >= next);
        q.remove(&next)
    }

    fn accept(&mut self, env: &Envelope, pos: Option<ChainPos>) -> Result<Received, SyncError> {
        let h = &env.header;
        let prev = pos.map_or([0; 32], |p| p.hash);
        if h.prev_hash != prev {
            return Err(SyncError::ChainMismatch);
        }
        let key = self
            .epochs
            .get(&h.epoch)
            .ok_or(SyncError::MissingEpochKey(h.epoch))?;
        let plain = zeroize::Zeroizing::new(env.open(key)?);
        let payload = Payload::decode(&plain)?;
        self.state.seen.insert(
            h.device,
            ChainPos {
                seq: h.seq,
                hash: env.hash(),
            },
        );
        Ok(Received {
            from: h.device,
            seq: h.seq,
            payload,
        })
    }

    fn note_claim(&mut self, env: &Envelope) {
        let Some(key) = self.epochs.get(&env.header.epoch) else {
            return;
        };
        if let Ok(Payload::ChainHead { pos, .. }) = env.open(key).and_then(|p| Payload::decode(&p))
        {
            let e = self.claimed.entry(env.header.device).or_insert(pos);
            if pos.seq > e.seq {
                *e = pos;
            }
        }
    }

    fn revoked_public(&self, dev: &DeviceId) -> Option<crate::identity::DevicePublic> {
        self.log.entries().iter().find_map(|e| match &e.action {
            crate::devicelog::Action::Add { device, .. } if device.device_id() == *dev => {
                Some(*device)
            }
            _ => None,
        })
    }

    /// 尚有缓存信封未能应用的设备（缺中间序号或缺纪元密钥），调用方应重新拉取。
    pub fn gaps(&self) -> BTreeSet<DeviceId> {
        self.pending
            .iter()
            .filter(|(_, q)| !q.is_empty())
            .map(|(d, _)| *d)
            .collect()
    }

    /// 检查服务器报告的各设备最大序号：低于本地已见即判定为回滚（§9）。
    pub fn check_server_heads(&self, heads: &BTreeMap<DeviceId, u64>) -> Result<(), SyncError> {
        for (dev, pos) in &self.state.seen {
            if heads.get(dev).copied().unwrap_or(0) < pos.seq {
                return Err(SyncError::Rollback);
            }
        }
        Ok(())
    }

    /// 本设备未被服务器确认的信封序号范围起点（回滚后需要重新上传）。
    pub fn my_seq(&self) -> u64 {
        self.state
            .seen
            .get(&self.me.device_id())
            .map_or(0, |p| p.seq)
    }

    /// 冻结检测：其他设备声明的链头高于本地已取到的，说明服务器可能隐藏了数据。
    pub fn withheld(&self) -> Vec<DeviceId> {
        self.claimed
            .iter()
            .filter(|(d, c)| self.state.seen.get(d).map_or(0, |p| p.seq) < c.seq)
            .map(|(d, _)| *d)
            .collect()
    }
}
