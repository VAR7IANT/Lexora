//! 同步流程：账户创建、认证、拉取 / 推送、回滚与冻结检测、恢复、撤销与纪元轮换。
//!
//! 代理只处理加密信封：明文只在本进程内存中由 [`Replica`] 解密后合并进调用方的词库。
//! 可持久化的 [`AgentState`] 只含公开元数据与本设备已签名的密文信封，不含任何密钥。

use std::collections::{BTreeMap, BTreeSet};

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use lexora_dictionary::UserDictionary;
use lexora_sync::devicelog::{Action, DeviceLog, Issuer};
use lexora_sync::epoch::EpochKey;
use lexora_sync::payload::Payload;
use lexora_sync::recovery::RecoveryKey;
use lexora_sync::replica::{Replica, ReplicaState};
use lexora_sync::{AccountId, DeviceId, DeviceIdentity, DevicePublic, SyncError};
use serde::{Deserialize, Serialize};

use crate::api::{ApiClient, Heads, Upload};
use crate::error::{AgentError, Result};
use crate::transport::Transport;

/// 每页拉取的信封数。
const PAGE: u32 = 500;
/// 信封被拒绝或出现缺口后，从较早游标重新拉取的最多轮数。
const MAX_RETRY: u32 = 3;

/// 重新拉取的起点。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retry {
    pub from: i64,
    pub attempts: u32,
}

/// 可持久化的代理状态。只含公开元数据与密文，调用方仍应把它存入本地加密存储。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentState {
    pub account: Option<AccountId>,
    /// 已验证的版本向量、设备日志头与冻结表（§9）。
    pub replica: ReplicaState,
    /// 服务器游标：已拉取并处理到的位置。
    pub cursor: i64,
    /// 服务器已确认的本设备最大序号。
    pub acked: u64,
    /// 本设备签发的全部信封（密文）。服务器回滚丢失时据此按原样重新上传，
    /// 不能重新生成——同一序号的不同内容会被其他设备视为分叉。
    #[serde(with = "seqmap")]
    pub retained: BTreeMap<u64, Vec<u8>>,
    /// 已生成但尚未成功上传的纪元密钥封装（密文）。未发布前暂停上传信封，
    /// 否则其他设备无法解密用新纪元加密的数据。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpublished_keys: Option<PendingKeys>,
    /// 上一轮拉取有信封被拒绝或留下缺口时，下一轮从这里重新拉取。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<Retry>,
}

/// 待发布的某纪元封装密钥：接收者（设备 ID 十六进制或 `"recovery"`）→ 封装结果。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingKeys {
    pub epoch: u32,
    #[serde(with = "strmap")]
    pub keys: BTreeMap<String, Vec<u8>>,
}

/// 一次同步的结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// 合并进词库的载荷数。
    pub applied: usize,
    /// 本次上传（含重新上传）的信封数。
    pub uploaded: usize,
    /// 已撤销或未知设备的信封，按协议忽略。
    pub ignored: usize,
    /// 签名、格式或哈希链校验失败而拒绝的信封（服务器无法伪造设备签名）。
    pub rejected: usize,
    /// 服务器丢失了本设备已确认的信封（恢复了旧备份），已重新上传。
    pub server_rolled_back: bool,
    /// 服务器保存的序号低于本地已见的其他设备（服务器回滚，等待该设备重新上传）。
    pub server_behind: Vec<DeviceId>,
    /// 其他设备声明了更新的链头却取不到对应信封：服务器可能隐藏了数据（§9 冻结）。
    pub withheld: Vec<DeviceId>,
    /// 仍有缓存信封无法按序应用的设备（缺中间序号或缺纪元密钥）。
    pub gaps: Vec<DeviceId>,
}

/// 同步代理：一台设备、一个账户。
#[derive(Debug)]
pub struct SyncAgent<T: Transport> {
    api: ApiClient<T>,
    replica: Replica,
    state: AgentState,
}

fn hexid(d: &DeviceId) -> String {
    hex::encode(d.0)
}

impl<T: Transport> SyncAgent<T> {
    /// 首台设备创建账户。返回代理与恢复密钥——恢复密钥只向用户展示一次，不要持久化。
    pub fn create_account(
        mut api: ApiClient<T>,
        invite: &str,
        me: DeviceIdentity,
        now_ms: u64,
    ) -> Result<(Self, RecoveryKey)> {
        let account = AccountId::generate()?;
        let rk = RecoveryKey::generate()?;
        let log = DeviceLog::genesis(account, &me, &rk, now_ms)?;
        let ek = EpochKey::generate(0)?;
        let keys = BTreeMap::from([
            (
                hexid(&me.device_id()),
                ek.wrap_for_device(account, &me.public())?,
            ),
            (
                "recovery".to_owned(),
                ek.wrap_for_recovery(account, &rk.wrap_key()?)?,
            ),
        ]);
        api.create_account(invite, &log.entries()[0], 0, &keys)?;
        api.login(account, &Issuer::Device(&me))?;
        let mut replica = Replica::new(me, log, ReplicaState::default())?;
        replica.add_epoch_key(ek);
        let state = AgentState {
            account: Some(account),
            replica: replica.state().clone(),
            ..AgentState::default()
        };
        Ok((
            Self {
                api,
                replica,
                state,
            },
            rk,
        ))
    }

    /// 用已保存的状态重新打开：认证、取回并验证设备日志（必须延续已保存的链头），
    /// 再取回本设备可用的纪元密钥。
    pub fn open(
        mut api: ApiClient<T>,
        account: AccountId,
        me: DeviceIdentity,
        state: AgentState,
    ) -> Result<Self> {
        if state.account.is_some_and(|a| a != account) {
            return Err(SyncError::WrongAccount.into());
        }
        login_device(&mut api, account, &me)?;
        let log = DeviceLog::verify(account, api.device_log()?)?;
        let replica = Replica::new(me, log, state.replica.clone()).map_err(revoked)?;
        let mut agent = Self {
            api,
            replica,
            state: AgentState {
                account: Some(account),
                ..state
            },
        };
        let heads = agent.api.heads()?;
        agent.fetch_epoch_keys(&heads)?;
        agent.sync_state();
        Ok(agent)
    }

    /// 所有设备丢失时用恢复密钥加入（§7.2）：恢复身份认证 → 解开恢复封装的纪元密钥 →
    /// 追加由恢复身份签名的 `add` 条目 → 以新设备身份认证并为自己封装纪元密钥。
    pub fn recover(
        mut api: ApiClient<T>,
        account: AccountId,
        rk: &RecoveryKey,
        me: DeviceIdentity,
        now_ms: u64,
    ) -> Result<Self> {
        api.login(account, &Issuer::Recovery(rk))?;
        let mut log = DeviceLog::verify(account, api.device_log()?)?;
        if log.recovery_pk() != rk.public()? {
            return Err(SyncError::BadRecoveryKey.into());
        }
        // 受限令牌在追加日志后立即作废，先取回全部恢复封装的纪元密钥。
        let heads = api.heads()?;
        let rwk = rk.wrap_key()?;
        let mut keys = Vec::new();
        for e in 0..=heads.epoch.unwrap_or(0) {
            if let Some(blob) = api.get_key(e, true)? {
                keys.push(EpochKey::unwrap_for_recovery(account, e, &rwk, &blob)?);
            }
        }
        let entry = log
            .append(
                Action::Add {
                    device: me.public(),
                    recovery_pk: None,
                },
                Issuer::Recovery(rk),
                now_ms,
            )?
            .clone();
        api.append_log(&entry)?;
        login_device(&mut api, account, &me)?;
        // 重新取回日志：以服务器上的结果为准，并核对包含刚追加的条目。
        let log = DeviceLog::verify(account, api.device_log()?)?;
        if !log.entries().iter().any(|e| e == &entry) {
            return Err(SyncError::BadLog("恢复条目未写入设备日志").into());
        }
        let mut replica = Replica::new(me, log, ReplicaState::default())?;
        let me_pub = replica.identity().public();
        for k in keys {
            let blob = k.wrap_for_device(account, &me_pub)?;
            api.put_keys(
                k.epoch,
                &BTreeMap::from([(hexid(&me_pub.device_id()), blob)]),
            )?;
            replica.add_epoch_key(k);
        }
        let state = AgentState {
            account: Some(account),
            replica: replica.state().clone(),
            ..AgentState::default()
        };
        Ok(Self {
            api,
            replica,
            state,
        })
    }

    /// 由配对流程构造（见 `pairing` 模块）。
    pub(crate) fn from_parts(api: ApiClient<T>, replica: Replica, account: AccountId) -> Self {
        let state = AgentState {
            account: Some(account),
            replica: replica.state().clone(),
            ..AgentState::default()
        };
        Self {
            api,
            replica,
            state,
        }
    }

    pub fn account(&self) -> AccountId {
        self.replica.log().account()
    }

    pub fn device_id(&self) -> DeviceId {
        self.replica.device_id()
    }

    pub fn public(&self) -> DevicePublic {
        self.replica.identity().public()
    }

    pub fn log(&self) -> &DeviceLog {
        self.replica.log()
    }

    /// 当前可持久化状态（不含密钥）。每次同步后保存。
    pub fn state(&self) -> &AgentState {
        &self.state
    }

    pub(crate) fn api(&self) -> &ApiClient<T> {
        &self.api
    }

    fn sync_state(&mut self) {
        self.state.replica = self.replica.state().clone();
    }

    /// 执行带一次自动重新认证的请求（令牌过期或服务器重启后）。
    fn with_auth<R>(&mut self, f: impl Fn(&ApiClient<T>) -> Result<R>) -> Result<R> {
        match f(&self.api) {
            Err(AgentError::Unauthorized) => {
                let acc = self.account();
                login_device(&mut self.api, acc, self.replica.identity())?;
                f(&self.api)
            }
            r => r,
        }
    }

    /// 从服务器取回设备日志并验证：必须延续本地已验证的链头，否则判定为回滚或分叉。
    pub fn refresh_log(&mut self) -> Result<()> {
        let acc = self.account();
        let entries = self.with_auth(|a| a.device_log())?;
        let log = DeviceLog::verify(acc, entries)?;
        self.replica.update_log(log).map_err(revoked)?;
        self.sync_state();
        Ok(())
    }

    fn fetch_epoch_keys(&mut self, heads: &Heads) -> Result<()> {
        let Some(max) = heads.epoch else {
            return Ok(());
        };
        let want: Vec<u32> = (0..=max)
            .chain(self.replica.missing_epochs())
            .filter(|e| !self.replica.has_epoch_key(*e))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        self.fetch_keys(&want)
    }

    fn fetch_keys(&mut self, epochs: &[u32]) -> Result<()> {
        let acc = self.account();
        for &e in epochs {
            if let Some(blob) = self.with_auth(|a| a.get_key(e, false))? {
                let k = EpochKey::unwrap_for_device(acc, e, self.replica.identity(), &blob)?;
                self.replica.add_epoch_key(k);
            }
        }
        Ok(())
    }

    /// 一轮完整同步：验证设备日志 → 回滚检测 → 取回纪元密钥 → 拉取并合并 →
    /// 推送本地改动（含链头声明）→ 冻结检测。`wall_ms` 为当前墙钟毫秒。
    pub fn sync(&mut self, dict: &mut UserDictionary, wall_ms: u64) -> Result<SyncReport> {
        let mut report = SyncReport::default();
        self.refresh_log()?;
        let heads = self.with_auth(|a| a.heads())?;
        if heads.log_index < self.log().head().index {
            return Err(SyncError::Rollback.into());
        }
        let me = self.device_id();
        for (dev, pos) in &self.state.replica.seen {
            if *dev != me && heads.devices.get(dev).copied().unwrap_or(0) < pos.seq {
                report.server_behind.push(*dev);
            }
        }
        self.fetch_epoch_keys(&heads)?;
        self.publish_pending_keys()?;
        self.pull(dict, wall_ms, &mut report)?;

        // 推送：先封装本地新改动，再上传服务器尚未保存的全部本设备信封。
        if dict.has_outbound() {
            let batch = dict.take_outbound();
            match self.seal(&Payload::delta(&batch)) {
                Ok(()) => {
                    if let Some(env) = self.replica.chain_head(wall_ms)? {
                        self.retain(env);
                    }
                }
                Err(e) => {
                    dict.requeue_outbound(&batch);
                    return Err(e);
                }
            }
        }
        let server_me = heads.devices.get(&me).copied().unwrap_or(0);
        if server_me < self.state.acked {
            report.server_rolled_back = true;
        }
        report.uploaded = self.upload(server_me)?;
        report.withheld = self.replica.withheld();
        report.gaps = self.replica.gaps().into_iter().collect();
        self.sync_state();
        Ok(report)
    }

    fn pull(
        &mut self,
        dict: &mut UserDictionary,
        wall_ms: u64,
        report: &mut SyncReport,
    ) -> Result<()> {
        // 上一轮有信封被拒绝或留下缺口时，从当时的起点重新拉取（重复信封幂等忽略）。
        let start = match self.state.retry {
            Some(r) => r.from.min(self.state.cursor),
            None => self.state.cursor,
        };
        let mut after = start;
        loop {
            let page = self.with_auth(|a| a.list_envelopes(after, PAGE))?;
            for s in page.envelopes {
                match self.replica.receive(s.data) {
                    Ok(got) => report.applied += apply(&got, dict, wall_ms)?,
                    Err(SyncError::MissingEpochKey(e)) => {
                        // 信封已缓存；取回密钥后继续。
                        self.fetch_keys(&[e])?;
                        let got = self.replica.resume();
                        report.applied += apply(&got, dict, wall_ms)?;
                    }
                    Err(SyncError::UnknownDevice) => report.ignored += 1,
                    // 同一设备同一序号出现两份不同的签名信封：设备私钥可能泄露，立即停止。
                    Err(SyncError::Equivocation) => return Err(SyncError::Equivocation.into()),
                    // 签名、格式、哈希链或解密失败：服务器无法伪造设备签名，拒绝并继续。
                    Err(_) => report.rejected += 1,
                }
                after = after.max(s.cursor);
            }
            after = after.max(page.next);
            if !page.more {
                break;
            }
        }
        self.state.cursor = self.state.cursor.max(after);
        let missing: Vec<u32> = self.replica.missing_epochs().into_iter().collect();
        if !missing.is_empty() {
            self.fetch_keys(&missing)?;
            let got = self.replica.resume();
            report.applied += apply(&got, dict, wall_ms)?;
        }
        if !self.replica.gaps().is_empty() {
            // 缺口可能被快照覆盖（例如已撤销设备的历史）：尝试最新快照。
            if let Some(snap) = self.with_auth(|a| a.latest_snapshot())? {
                if let Ok(got) = self.replica.receive(snap.data) {
                    report.applied += apply(&got, dict, wall_ms)?;
                }
            }
        }
        let troubled = report.rejected > 0 || !self.replica.gaps().is_empty();
        self.state.retry = match (troubled, self.state.retry) {
            (false, _) => None,
            (true, None) => Some(Retry {
                from: start,
                attempts: 1,
            }),
            // 多次重试仍失败：放弃回退，避免每轮都重新下载；缺口仍在报告中。
            (true, Some(r)) if r.attempts >= MAX_RETRY => None,
            (true, Some(r)) => Some(Retry {
                from: r.from.min(start),
                attempts: r.attempts + 1,
            }),
        };
        Ok(())
    }

    fn seal(&mut self, payload: &Payload) -> Result<()> {
        if self.state.unpublished_keys.is_some() {
            return Err(AgentError::KeysUnpublished);
        }
        let env = self.replica.seal(payload)?;
        self.retain(env);
        Ok(())
    }

    fn retain(&mut self, env: Vec<u8>) {
        let seq = self.replica.my_seq();
        self.state.retained.insert(seq, env);
        self.sync_state();
    }

    /// 上传服务器尚未保存的本设备信封（序号大于服务器记录）。
    fn upload(&mut self, server_me: u64) -> Result<usize> {
        if self.state.unpublished_keys.is_some() {
            return Err(AgentError::KeysUnpublished);
        }
        let todo: Vec<(u64, Vec<u8>)> = self
            .state
            .retained
            .range(server_me + 1..)
            .map(|(s, e)| (*s, e.clone()))
            .collect();
        if todo.is_empty() {
            self.state.acked = server_me;
            return Ok(0);
        }
        if todo[0].0 != server_me + 1 {
            // 服务器缺少的信封本地也没有：无法补齐（本地状态可能来自旧备份）。
            return Err(AgentError::Conflict);
        }
        let refs: Vec<&[u8]> = todo.iter().map(|(_, e)| e.as_slice()).collect();
        let res = self.with_auth(|a| a.post_envelopes(&refs))?;
        let n = res.iter().filter(|r| **r == Upload::Stored).count();
        self.state.acked = todo.last().map_or(server_me, |(s, _)| *s);
        Ok(n)
    }

    /// 上传当前词库的快照（类型 2）。新设备与刚得知撤销的设备据此收敛（§5、§8）。
    pub fn push_snapshot(&mut self, dict: &UserDictionary) -> Result<()> {
        let covers = self.replica.state().seen.clone();
        self.seal(&Payload::snapshot(dict, &covers))?;
        let heads = self.with_auth(|a| a.heads())?;
        let server_me = heads.devices.get(&self.device_id()).copied().unwrap_or(0);
        self.upload(server_me)?;
        self.sync_state();
        Ok(())
    }

    fn publish_pending_keys(&mut self) -> Result<()> {
        if let Some(p) = self.state.unpublished_keys.clone() {
            self.with_auth(|a| a.put_keys(p.epoch, &p.keys))?;
            self.state.unpublished_keys = None;
        }
        Ok(())
    }

    /// 轮换纪元（§10）：新密钥封装给所有有效设备；提供恢复密钥时同时封装给恢复身份。
    ///
    /// 设备上不保存恢复密钥。不提供时，恢复身份只能解开轮换前的纪元——恢复后只能
    /// 取回旧数据，因此撤销设备时应提供恢复密钥或改用 [`Self::rotate_recovery`]。
    pub fn rotate_epoch(&mut self, recovery: Option<&RecoveryKey>) -> Result<u32> {
        self.publish_pending_keys()?;
        if let Some(rk) = recovery {
            if rk.public()? != self.log().recovery_pk() {
                return Err(SyncError::BadRecoveryKey.into());
            }
        }
        let acc = self.account();
        let (k, wrapped) = self.replica.rotate()?;
        let mut keys: BTreeMap<String, Vec<u8>> =
            wrapped.into_iter().map(|(d, b)| (hexid(&d), b)).collect();
        if let Some(rk) = recovery {
            keys.insert(
                "recovery".into(),
                k.wrap_for_recovery(acc, &rk.wrap_key()?)?,
            );
        }
        self.state.unpublished_keys = Some(PendingKeys {
            epoch: k.epoch,
            keys,
        });
        self.publish_pending_keys()?;
        Ok(k.epoch)
    }

    /// 撤销设备（§10）：追加 `revoke` 日志 → 轮换纪元（新密钥不发给被撤销设备）→
    /// 上传快照，让其他设备在不同时间得知撤销后仍能收敛。
    pub fn revoke(
        &mut self,
        device: DeviceId,
        dict: &mut UserDictionary,
        recovery: Option<&RecoveryKey>,
        wall_ms: u64,
    ) -> Result<()> {
        self.refresh_log()?;
        self.append_log(Action::Revoke { device }, wall_ms)?;
        self.rotate_epoch(recovery)?;
        // 快照前先把本地待推送的改动封装为增量，保持本设备链的顺序。
        self.sync(dict, wall_ms)?;
        self.push_snapshot(dict)
    }

    /// 更换恢复密钥（§7.2）：追加 `recovery-rotate` 日志，用新恢复封装密钥重新封装
    /// 本设备持有的全部纪元密钥。返回新恢复密钥——只向用户展示一次。
    pub fn rotate_recovery(&mut self, wall_ms: u64) -> Result<RecoveryKey> {
        self.refresh_log()?;
        let rk = RecoveryKey::generate()?;
        self.append_log(
            Action::RecoveryRotate {
                recovery_pk: rk.public()?,
            },
            wall_ms,
        )?;
        let acc = self.account();
        let rwk = rk.wrap_key()?;
        let wrapped: Vec<(u32, Vec<u8>)> = self
            .replica
            .epoch_keys()
            .map(|k| Ok((k.epoch, k.wrap_for_recovery(acc, &rwk)?)))
            .collect::<std::result::Result<_, SyncError>>()?;
        for (e, blob) in wrapped {
            let keys = BTreeMap::from([("recovery".to_owned(), blob)]);
            self.with_auth(|a| a.put_keys(e, &keys))?;
        }
        Ok(rk)
    }

    /// 由本设备签发一条日志并提交，成功后更新本地已验证的日志。
    pub(crate) fn append_log(&mut self, action: Action, wall_ms: u64) -> Result<()> {
        let mut log = self.replica.log().clone();
        let entry = log
            .append(action, Issuer::Device(self.replica.identity()), wall_ms)?
            .clone();
        self.with_auth(|a| a.append_log(&entry))?;
        self.replica.update_log(log).map_err(revoked)?;
        self.sync_state();
        Ok(())
    }

    /// 把本设备持有的全部纪元密钥封装给新设备（配对后新设备可读取全部历史）。
    pub(crate) fn wrap_all_for(&mut self, to: &DevicePublic) -> Result<()> {
        let acc = self.account();
        let wrapped: Vec<(u32, Vec<u8>)> = self
            .replica
            .epoch_keys()
            .map(|k| Ok((k.epoch, k.wrap_for_device(acc, to)?)))
            .collect::<std::result::Result<_, SyncError>>()?;
        let id = hexid(&to.device_id());
        for (e, blob) in wrapped {
            let keys = BTreeMap::from([(id.clone(), blob)]);
            self.with_auth(|a| a.put_keys(e, &keys))?;
        }
        Ok(())
    }
}

/// 设备认证。本设备不在设备日志中时服务器返回 401：区分为“已撤销 / 尚未加入”由调用方判断。
pub(crate) fn login_device<T: Transport>(
    api: &mut ApiClient<T>,
    account: AccountId,
    me: &DeviceIdentity,
) -> Result<()> {
    api.login(account, &Issuer::Device(me))
}

fn revoked(e: SyncError) -> AgentError {
    match e {
        SyncError::UnknownDevice => AgentError::Revoked,
        e => e.into(),
    }
}

fn apply(
    got: &[lexora_sync::replica::Received],
    dict: &mut UserDictionary,
    wall_ms: u64,
) -> Result<usize> {
    for r in got {
        r.payload.apply(dict, wall_ms)?;
    }
    Ok(got.len())
}

mod seqmap {
    use std::collections::BTreeMap;

    use super::{Engine, B64};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(m: &BTreeMap<u64, Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        m.iter()
            .map(|(k, v)| (k.to_string(), B64.encode(v)))
            .collect::<BTreeMap<_, _>>()
            .serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeMap<u64, Vec<u8>>, D::Error> {
        BTreeMap::<String, String>::deserialize(d)?
            .into_iter()
            .map(|(k, v)| {
                Ok((
                    k.parse().map_err(serde::de::Error::custom)?,
                    B64.decode(v).map_err(serde::de::Error::custom)?,
                ))
            })
            .collect()
    }
}

mod strmap {
    use std::collections::BTreeMap;

    use super::{Engine, B64};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(
        m: &BTreeMap<String, Vec<u8>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        m.iter()
            .map(|(k, v)| (k.as_str(), B64.encode(v)))
            .collect::<BTreeMap<_, _>>()
            .serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeMap<String, Vec<u8>>, D::Error> {
        BTreeMap::<String, String>::deserialize(d)?
            .into_iter()
            .map(|(k, v)| Ok((k, B64.decode(v).map_err(serde::de::Error::custom)?)))
            .collect()
    }
}
