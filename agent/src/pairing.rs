//! 设备配对流程（§7.1）。服务器只按顺序转交公开数据；新设备的签名公钥与密钥协商公钥
//! 由二维码中的配对秘密（MAC）或带承诺的 SAS 认证，恶意服务器无法替换。
//!
//! 每一步都是一次非阻塞调用：对方尚未完成上一步时返回 [`AgentError::NotReady`]，
//! 由界面层按需重试（例如每 2 秒一次，配对会话 10 分钟过期）。

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use lexora_crypto::SecretKey;
use lexora_sync::devicelog::{Action, DeviceLog, LogHead};
use lexora_sync::pairing;
use lexora_sync::replica::{Replica, ReplicaState};
use lexora_sync::{AccountId, DeviceIdentity, DevicePublic, SyncError};
use zeroize::Zeroizing;

use crate::agent::{login_device, SyncAgent};
use crate::api::{decode_hex, ApiClient, Origin, PairMode, PairingView};
use crate::error::{AgentError, Result};
use crate::transport::Transport;

/// 二维码内容（§7.1 方式 A）。`ps` 是配对秘密，只出现在二维码里，从不发给服务器。
#[derive(Clone)]
pub struct QrInvite {
    pub server: Origin,
    pub pairing_id: [u8; 16],
    pub ps: [u8; 32],
    pub account: AccountId,
    /// 旧设备生成二维码时的设备日志头哈希。
    pub head: [u8; 32],
    pub a: DevicePublic,
}

impl std::fmt::Debug for QrInvite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QrInvite")
            .field("server", &self.server)
            .field("account", &self.account)
            .finish_non_exhaustive()
    }
}

impl Drop for QrInvite {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.ps);
    }
}

impl QrInvite {
    /// `lexora://pair?s=…&p=…&k=…&a=…&g=…&sa=…&xa=…`
    pub fn to_uri(&self) -> Zeroizing<String> {
        Zeroizing::new(format!(
            "lexora://pair?s={}&p={}&k={}&a={}&g={}&sa={}&xa={}",
            pct(self.server.as_str()),
            hex::encode(self.pairing_id),
            B64.encode(self.ps),
            hex::encode(self.account.0),
            hex::encode(self.head),
            hex::encode(self.a.sign_pk),
            hex::encode(self.a.kx_pk),
        ))
    }

    pub fn parse(uri: &str) -> Result<Self> {
        let q = uri
            .strip_prefix("lexora://pair?")
            .ok_or(AgentError::BadInvite)?;
        let get = |k: &str| -> Result<String> {
            let mut found = None;
            for part in q.split('&') {
                if let Some(v) = part.strip_prefix(k).and_then(|r| r.strip_prefix('=')) {
                    if found.replace(v.to_owned()).is_some() {
                        return Err(AgentError::BadInvite);
                    }
                }
            }
            found.ok_or(AgentError::BadInvite)
        };
        let bad = |_| AgentError::BadInvite;
        let ps: [u8; 32] =
            Zeroizing::new(B64.decode(get("k")?).map_err(|_| AgentError::BadInvite)?)
                .as_slice()
                .try_into()
                .map_err(|_| AgentError::BadInvite)?;
        Ok(Self {
            server: Origin::parse(&unpct(&get("s")?).ok_or(AgentError::BadInvite)?)?,
            pairing_id: decode_hex(&get("p")?).map_err(bad)?,
            ps,
            account: AccountId(decode_hex(&get("a")?).map_err(bad)?),
            head: decode_hex(&get("g")?).map_err(bad)?,
            a: DevicePublic {
                sign_pk: decode_hex(&get("sa")?).map_err(bad)?,
                kx_pk: decode_hex(&get("xa")?).map_err(bad)?,
            },
        })
    }
}

fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn unpct(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn head_of(hash: [u8; 32]) -> LogHead {
    // 配对记录只用到日志头哈希（MAC 与 SAS 的转写都不含序号）。
    LogHead { index: 0, hash }
}

/// 旧设备持有的二维码配对会话。
pub struct QrHost {
    invite: QrInvite,
}

impl std::fmt::Debug for QrHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("QrHost(..)")
    }
}

impl QrHost {
    /// 二维码内容，交给界面渲染。
    pub fn invite(&self) -> &QrInvite {
        &self.invite
    }
}

/// 旧设备持有的 SAS 配对会话。
pub struct SasHost {
    pairing_id: [u8; 16],
    code: String,
    n_a: Zeroizing<[u8; 32]>,
    head: [u8; 32],
    b: Option<DevicePublic>,
}

impl std::fmt::Debug for SasHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SasHost(..)")
    }
}

impl SasHost {
    /// 8 位配对码：只用于定位会话，不是认证秘密。
    pub fn code(&self) -> &str {
        &self.code
    }
}

impl<T: Transport> SyncAgent<T> {
    /// 方式 A 第 1 步：创建配对会话，生成配对秘密与二维码。
    pub fn pair_qr_begin(&mut self) -> Result<QrHost> {
        self.refresh_log()?;
        let created = self.api().create_pairing(PairMode::Qr)?;
        Ok(QrHost {
            invite: QrInvite {
                server: self.api().origin().clone(),
                pairing_id: created.pairing_id,
                ps: lexora_crypto::random_bytes()?,
                account: self.account(),
                head: self.log().head().hash,
                a: self.public(),
            },
        })
    }

    /// 方式 A 第 3–4 步：验证新设备的 MAC，追加 `add` 日志条目，封装纪元密钥并确认。
    /// MAC 验证失败返回 [`SyncError::PairingFailed`]，该会话必须放弃。
    pub fn pair_qr_finish(&mut self, host: &QrHost, wall_ms: u64) -> Result<DevicePublic> {
        let inv = &host.invite;
        let view = self.api().get_pairing(&inv.pairing_id)?;
        check_view(&view, "qr", self.account())?;
        if view.state != "joined" {
            return Err(AgentError::NotReady);
        }
        let b = view.data.b.ok_or(AgentError::BadResponse)?;
        let mac: [u8; 32] = view
            .data
            .mac
            .as_deref()
            .and_then(|m| m.try_into().ok())
            .ok_or(AgentError::BadResponse)?;
        let ps = SecretKey::from_bytes(inv.ps);
        pairing::qr_verify(&ps, &inv.pairing_id, &head_of(inv.head), &inv.a, &b, &mac)?;
        self.admit(&b, &inv.pairing_id, wall_ms)?;
        Ok(b)
    }

    /// 方式 B 第 1 步：创建会话并得到配对码。
    pub fn pair_sas_begin(&mut self) -> Result<SasHost> {
        self.refresh_log()?;
        let created = self.api().create_pairing(PairMode::Sas)?;
        Ok(SasHost {
            pairing_id: created.pairing_id,
            code: created.code.ok_or(AgentError::BadResponse)?,
            n_a: Zeroizing::new(lexora_crypto::random_bytes()?),
            head: self.log().head().hash,
            b: None,
        })
    }

    /// 方式 B 第 3 步：新设备提交承诺后，公开 `n_A`、本设备公钥与日志头。
    pub fn pair_sas_reveal(&mut self, host: &SasHost) -> Result<()> {
        let view = self.api().get_pairing(&host.pairing_id)?;
        check_view(&view, "sas", self.account())?;
        match view.state.as_str() {
            "open" => return Err(AgentError::NotReady),
            "committed" => {}
            _ => return Err(SyncError::PairingFailed.into()),
        }
        let me = self.public();
        self.api()
            .reveal_pairing(&host.pairing_id, &me, &host.n_a, Some(&host.head))
    }

    /// 方式 B 第 5 步：新设备公开后，本地核对承诺并计算 6 位 SAS，交给用户比对。
    pub fn pair_sas_code(&mut self, host: &mut SasHost) -> Result<String> {
        let view = self.api().get_pairing(&host.pairing_id)?;
        check_view(&view, "sas", self.account())?;
        if view.state != "b_revealed" {
            return Err(AgentError::NotReady);
        }
        let d = view.data;
        let b = d.b.ok_or(AgentError::BadResponse)?;
        let n_b = arr32(d.n_b.as_deref())?;
        let commit = arr32(d.commit_b.as_deref())?;
        // 不依赖服务器的核对结果。
        pairing::sas_check_commit(&commit, &b, &n_b)?;
        let a = self.public();
        if d.a != Some(a) || d.g != Some(host.head) || d.n_a.as_deref() != Some(&host.n_a[..]) {
            return Err(SyncError::PairingFailed.into());
        }
        host.b = Some(b);
        Ok(pairing::sas_code(
            &head_of(host.head),
            &a,
            &b,
            &host.n_a,
            &n_b,
        ))
    }

    /// 方式 B 第 5 步（续）：用户确认双方 SAS 一致后，追加日志、封装密钥并确认。
    pub fn pair_sas_confirm(&mut self, host: &SasHost, wall_ms: u64) -> Result<DevicePublic> {
        let b = host.b.ok_or(AgentError::NotReady)?;
        self.admit(&b, &host.pairing_id, wall_ms)?;
        Ok(b)
    }

    fn admit(&mut self, b: &DevicePublic, pairing_id: &[u8; 16], wall_ms: u64) -> Result<()> {
        self.refresh_log()?;
        if self.log().device(&b.device_id()).is_none() {
            self.append_log(
                Action::Add {
                    device: *b,
                    recovery_pk: None,
                },
                wall_ms,
            )?;
        }
        self.wrap_all_for(b)?;
        self.api().approve_pairing(pairing_id)
    }
}

fn check_view(view: &PairingView, mode: &str, account: AccountId) -> Result<()> {
    if view.mode != mode || view.account_id != account {
        return Err(SyncError::PairingFailed.into());
    }
    Ok(())
}

fn arr32(v: Option<&[u8]>) -> Result<[u8; 32]> {
    v.and_then(|b| b.try_into().ok())
        .ok_or(AgentError::BadResponse)
}

/// 新设备一侧：已提交公钥，等待旧设备把自己写入设备日志。
#[derive(Debug)]
pub struct PendingJoin {
    account: AccountId,
    /// 经二维码或 SAS 认证的旧设备公钥与日志头。
    a: DevicePublic,
    anchor: [u8; 32],
}

impl PendingJoin {
    /// 方式 A：扫码后提交本设备公钥与 MAC。
    pub fn join_qr<T: Transport>(
        api: &ApiClient<T>,
        invite: &QrInvite,
        me: &DeviceIdentity,
    ) -> Result<Self> {
        if api.origin() != &invite.server {
            return Err(AgentError::BadInvite);
        }
        let ps = SecretKey::from_bytes(invite.ps);
        let b = me.public();
        let mac = pairing::qr_mac(
            &ps,
            &invite.pairing_id,
            &head_of(invite.head),
            &invite.a,
            &b,
        )?;
        api.join_qr(&invite.pairing_id, &b, &mac)?;
        Ok(Self {
            account: invite.account,
            a: invite.a,
            anchor: invite.head,
        })
    }

    /// 等待旧设备批准后完成加入：以本设备身份认证，验证设备日志从二维码或 SAS 认证过的
    /// 日志头延续，并且本设备由该旧设备添加；再取回纪元密钥。
    pub fn complete<T: Transport>(
        &self,
        mut api: ApiClient<T>,
        me: DeviceIdentity,
    ) -> Result<SyncAgent<T>> {
        match login_device(&mut api, self.account, &me) {
            Err(AgentError::Unauthorized) => return Err(AgentError::NotReady),
            r => r?,
        }
        let log = DeviceLog::verify(self.account, api.device_log()?)?;
        verify_join(&log, &self.a, &self.anchor, &me.public())?;
        let replica = Replica::new(me, log, ReplicaState::default())?;
        let mut agent = SyncAgent::from_parts(api, replica, self.account);
        agent.refresh_log()?;
        Ok(agent)
    }
}

/// 核对新加入设备看到的设备日志：
/// - 链中存在哈希等于认证锚点的条目（防止服务器另起一条日志）；
/// - 锚点之后有一条由已认证旧设备签发的 `add`，添加的正是本设备公钥。
fn verify_join(
    log: &DeviceLog,
    a: &DevicePublic,
    anchor: &[u8; 32],
    me: &DevicePublic,
) -> Result<()> {
    let entries = log.entries();
    let at = entries
        .iter()
        .position(|e| e.hash() == *anchor)
        .ok_or(SyncError::PairingFailed)?;
    let a_added = entries[..=at]
        .iter()
        .any(|e| matches!(&e.action, Action::Add { device, .. } if device == a));
    let me_added_by_a = entries[at + 1..].iter().any(|e| {
        e.issuer == a.device_id() && matches!(&e.action, Action::Add { device, .. } if device == me)
    });
    if a_added && me_added_by_a {
        Ok(())
    } else {
        Err(SyncError::PairingFailed.into())
    }
}

/// 新设备一侧的 SAS 配对。
pub struct SasJoin {
    pairing_id: [u8; 16],
    account: AccountId,
    n_b: Zeroizing<[u8; 32]>,
    a: Option<(DevicePublic, [u8; 32], [u8; 32])>,
}

impl std::fmt::Debug for SasJoin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SasJoin(..)")
    }
}

impl SasJoin {
    /// 第 2 步：用配对码定位会话，提交承诺 `C_B`。
    pub fn start<T: Transport>(
        api: &ApiClient<T>,
        code: &str,
        me: &DeviceIdentity,
    ) -> Result<Self> {
        let pairing_id = api.join_code(code.trim())?;
        let view = api.get_pairing(&pairing_id)?;
        if view.mode != "sas" {
            return Err(SyncError::PairingFailed.into());
        }
        let n_b = Zeroizing::new(lexora_crypto::random_bytes()?);
        api.commit_pairing(&pairing_id, &pairing::sas_commit(&me.public(), &n_b))?;
        Ok(Self {
            pairing_id,
            account: view.account_id,
            n_b,
            a: None,
        })
    }

    /// 第 4 步：旧设备公开后再公开本设备公钥与 `n_B`，返回本地计算的 6 位 SAS。
    pub fn reveal<T: Transport>(
        &mut self,
        api: &ApiClient<T>,
        me: &DeviceIdentity,
    ) -> Result<String> {
        let view = api.get_pairing(&self.pairing_id)?;
        if view.mode != "sas" || view.account_id != self.account {
            return Err(SyncError::PairingFailed.into());
        }
        match view.state.as_str() {
            "committed" => return Err(AgentError::NotReady),
            "a_revealed" => {}
            _ => return Err(SyncError::PairingFailed.into()),
        }
        let d = view.data;
        let a = d.a.ok_or(AgentError::BadResponse)?;
        let n_a = arr32(d.n_a.as_deref())?;
        let g = d.g.ok_or(AgentError::BadResponse)?;
        let b = me.public();
        api.reveal_pairing(&self.pairing_id, &b, &self.n_b, None)?;
        self.a = Some((a, g, n_a));
        Ok(pairing::sas_code(&head_of(g), &a, &b, &n_a, &self.n_b))
    }

    /// 用户确认 SAS 一致后进入等待批准。
    pub fn confirmed(self) -> Result<PendingJoin> {
        let (a, anchor, _) = self.a.ok_or(AgentError::NotReady)?;
        Ok(PendingJoin {
            account: self.account,
            a,
            anchor,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_uri_round_trip_and_rejects_tampering() {
        let a = DeviceIdentity::generate();
        let inv = QrInvite {
            server: Origin::parse("https://sync.example.org:8443").unwrap(),
            pairing_id: [7; 16],
            ps: [9; 32],
            account: AccountId([3; 16]),
            head: [5; 32],
            a: a.public(),
        };
        let uri = inv.to_uri();
        let back = QrInvite::parse(&uri).unwrap();
        assert_eq!(back.server, inv.server);
        assert_eq!(back.pairing_id, inv.pairing_id);
        assert_eq!(back.ps, inv.ps);
        assert_eq!(back.account, inv.account);
        assert_eq!(back.head, inv.head);
        assert_eq!(back.a, inv.a);
        assert!(QrInvite::parse(&uri.replace("lexora://", "https://")).is_err());
        assert!(
            QrInvite::parse(&format!("{}&p=00", uri.as_str())).is_err(),
            "重复参数"
        );
        let http = uri.replace("https%3A", "http%3A");
        assert!(matches!(
            QrInvite::parse(&http),
            Err(AgentError::InsecureOrigin)
        ));
    }
}
