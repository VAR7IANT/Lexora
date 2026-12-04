//! LXS v1 HTTP 接口的类型化客户端（docs/sync-protocol.md §11）。
//!
//! 只发送设备日志（公开数据与签名）、封装后的纪元密钥与加密信封；从不发送明文词库。

use std::collections::BTreeMap;
use std::fmt;

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use lexora_sync::devicelog::{Issuer, LogEntry};
use lexora_sync::{auth, AccountId, DeviceId, DevicePublic};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::error::{AgentError, Result};
use crate::transport::{Request, Transport};

/// 单批上传信封的总字节上限（服务器普通请求体上限 4 MiB，Base64 膨胀 4/3）。
const BATCH_BYTES: usize = 2 << 20;

/// 已校验的服务器地址：`https://host[:port]`，或回环地址上的 `http://`。
/// 它同时是请求的基地址和写入认证签名消息的 `server_origin`（§6）。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Origin(String);

impl Origin {
    pub fn parse(s: &str) -> Result<Self> {
        let s = s.trim().trim_end_matches('/');
        let (scheme, rest) = s.split_once("://").ok_or(AgentError::BadOrigin)?;
        if rest.is_empty()
            || rest.contains(['/', '?', '#', '@', ' '])
            || !rest.is_ascii()
            || rest.starts_with(':')
        {
            return Err(AgentError::BadOrigin);
        }
        match scheme {
            "https" => {}
            "http" if is_loopback(rest) => {}
            "http" => return Err(AgentError::InsecureOrigin),
            _ => return Err(AgentError::BadOrigin),
        }
        Ok(Self(format!("{scheme}://{}", rest.to_ascii_lowercase())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn is_loopback(authority: &str) -> bool {
    let host = if let Some(r) = authority.strip_prefix('[') {
        r.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// `GET /v1/heads` 的结果：服务器保存的各设备最大序号、设备日志最大序号、最大纪元。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Heads {
    pub devices: BTreeMap<DeviceId, u64>,
    pub log_index: u64,
    pub epoch: Option<u32>,
}

/// 拉取到的一条信封。
#[derive(Clone, Debug)]
pub struct Stored {
    pub cursor: i64,
    pub data: Vec<u8>,
}

/// 一页增量拉取结果。
#[derive(Clone, Debug)]
pub struct Page {
    pub envelopes: Vec<Stored>,
    pub next: i64,
    pub more: bool,
}

/// 配对方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairMode {
    Qr,
    Sas,
}

/// 创建配对会话的结果。SAS 方式附带 8 位配对码。
#[derive(Clone, Debug)]
pub struct PairingCreated {
    pub pairing_id: [u8; 16],
    pub code: Option<String>,
}

/// 服务器转交的配对公开数据（§7.1）。这些数据**未经认证**，必须由客户端用 MAC 或 SAS 验证。
#[derive(Clone, Debug, Default, Deserialize)]
pub struct PairingData {
    #[serde(default)]
    pub b: Option<DevicePublic>,
    #[serde(default, with = "b64opt")]
    pub mac: Option<Vec<u8>>,
    #[serde(default, with = "b64opt")]
    pub commit_b: Option<Vec<u8>>,
    #[serde(default)]
    pub a: Option<DevicePublic>,
    #[serde(default, with = "b64opt")]
    pub n_a: Option<Vec<u8>>,
    #[serde(default, with = "hexopt")]
    pub g: Option<[u8; 32]>,
    #[serde(default, with = "b64opt")]
    pub n_b: Option<Vec<u8>>,
}

/// `GET /v1/pairing/{id}` 的结果。
#[derive(Clone, Debug, Deserialize)]
pub struct PairingView {
    pub mode: String,
    pub state: String,
    pub account_id: AccountId,
    pub data: PairingData,
}

/// 单条信封的上传结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upload {
    Stored,
    Duplicate,
}

/// LXS v1 客户端。持有当前访问令牌（内存中，离开作用域清零）。
pub struct ApiClient<T: Transport> {
    origin: Origin,
    transport: T,
    token: Option<Zeroizing<String>>,
}

impl<T: Transport> fmt::Debug for ApiClient<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiClient")
            .field("origin", &self.origin)
            .field("authenticated", &self.token.is_some())
            .finish()
    }
}

impl<T: Transport> ApiClient<T> {
    pub fn new(origin: Origin, transport: T) -> Self {
        Self {
            origin,
            transport,
            token: None,
        }
    }

    pub fn origin(&self) -> &Origin {
        &self.origin
    }

    pub fn is_authenticated(&self) -> bool {
        self.token.is_some()
    }

    /// 丢弃当前令牌（之后的请求需要重新认证）。
    pub fn logout(&mut self) {
        self.token = None;
    }

    fn call(
        &self,
        method: &'static str,
        path: &str,
        authed: bool,
        body: Option<Value>,
    ) -> Result<(u16, Vec<u8>)> {
        let bearer = if authed {
            Some(Zeroizing::new(
                self.token
                    .as_ref()
                    .ok_or(AgentError::Unauthorized)?
                    .as_str()
                    .to_owned(),
            ))
        } else {
            None
        };
        let body = body
            .map(|v| serde_json::to_vec(&v))
            .transpose()
            .map_err(|_| AgentError::BadResponse)?;
        let res = self.transport.send(Request {
            method,
            url: format!("{}{path}", self.origin),
            bearer,
            body,
        })?;
        Ok((res.status, res.body))
    }

    /// 发送请求并把非 2xx 状态映射为错误。
    fn expect<R: DeserializeOwned>(
        &self,
        method: &'static str,
        path: &str,
        authed: bool,
        body: Option<Value>,
    ) -> Result<R> {
        let (status, body) = self.call(method, path, authed, body)?;
        check(status, &body)?;
        parse(&body)
    }

    fn expect_empty(&self, method: &'static str, path: &str, body: Option<Value>) -> Result<()> {
        let (status, body) = self.call(method, path, true, body)?;
        check(status, &body)
    }

    pub fn health(&self) -> Result<()> {
        let v: Value = self.expect("GET", "/v1/health", false, None)?;
        if v.get("protocol").and_then(Value::as_str) == Some("lxs/1") {
            Ok(())
        } else {
            Err(AgentError::BadResponse)
        }
    }

    /// 创建账户：创世日志条目 + 发给首台设备与恢复身份的纪元密钥（§7.2）。
    pub fn create_account(
        &self,
        invite: &str,
        genesis: &LogEntry,
        epoch: u32,
        keys: &BTreeMap<String, Vec<u8>>,
    ) -> Result<()> {
        let _: Value = self.expect(
            "POST",
            "/v1/accounts",
            false,
            Some(json!({ "invite": invite, "genesis": genesis, "epoch": epoch, "keys": b64map(keys) })),
        )?;
        Ok(())
    }

    /// 挑战-签名认证（§6）。以恢复身份认证时得到 15 分钟的受限令牌。
    pub fn login(&mut self, account: AccountId, who: &Issuer<'_>) -> Result<()> {
        self.token = None;
        let device = match who {
            Issuer::Device(d) => d.device_id(),
            Issuer::Recovery(r) => r.recovery_id()?,
        };
        let ids = json!({ "account_id": account, "device_id": device });
        #[derive(Deserialize)]
        struct Ch {
            challenge: String,
        }
        let ch: Ch = self.expect("POST", "/v1/auth/challenge", false, Some(ids.clone()))?;
        let challenge: [u8; 32] = decode_b64(&ch.challenge)?
            .try_into()
            .map_err(|_| AgentError::BadResponse)?;
        let msg = auth::challenge_message(self.origin.as_str(), &challenge);
        let sig = match who {
            Issuer::Device(d) => d.sign(&msg),
            Issuer::Recovery(r) => r.sign(&msg)?,
        };
        let mut req = ids;
        req["challenge"] = json!(B64.encode(challenge));
        req["sig"] = json!(B64.encode(sig));
        #[derive(Deserialize)]
        struct Tok {
            token: String,
        }
        let t: Tok = self.expect("POST", "/v1/auth/token", false, Some(req))?;
        self.token = Some(Zeroizing::new(t.token));
        Ok(())
    }

    pub fn device_log(&self) -> Result<Vec<LogEntry>> {
        #[derive(Deserialize)]
        struct L {
            entries: Vec<LogEntry>,
        }
        let l: L = self.expect("GET", "/v1/device-log", true, None)?;
        Ok(l.entries)
    }

    pub fn append_log(&self, entry: &LogEntry) -> Result<()> {
        let _: Value = self.expect(
            "POST",
            "/v1/device-log",
            true,
            Some(json!({ "entry": entry })),
        )?;
        Ok(())
    }

    /// 读取发给本设备（或 `recovery = true` 时发给恢复身份）的封装密钥；不存在返回 `None`。
    pub fn get_key(&self, epoch: u32, recovery: bool) -> Result<Option<Vec<u8>>> {
        let q = if recovery { "?recipient=recovery" } else { "" };
        let (status, body) = self.call("GET", &format!("/v1/keys/{epoch}{q}"), true, None)?;
        if status == 404 {
            return Ok(None);
        }
        check(status, &body)?;
        #[derive(Deserialize)]
        struct K {
            wrapped: String,
        }
        let k: K = parse(&body)?;
        decode_b64(&k.wrapped).map(Some)
    }

    /// 上传某纪元的封装密钥；键为接收设备 ID（小写十六进制）或 `"recovery"`。
    pub fn put_keys(&self, epoch: u32, keys: &BTreeMap<String, Vec<u8>>) -> Result<()> {
        self.expect_empty(
            "PUT",
            &format!("/v1/keys/{epoch}"),
            Some(json!({ "keys": b64map(keys) })),
        )
    }

    /// 按顺序上传信封（自动分批）。服务器检查 `seq` 连续与签名；遇错停止。
    pub fn post_envelopes(&self, envelopes: &[&[u8]]) -> Result<Vec<Upload>> {
        let mut out = Vec::with_capacity(envelopes.len());
        let mut i = 0;
        while i < envelopes.len() {
            let mut j = i;
            let mut size = 0;
            while j < envelopes.len() && (j == i || size + envelopes[j].len() <= BATCH_BYTES) {
                size += envelopes[j].len();
                j += 1;
            }
            let batch: Vec<String> = envelopes[i..j].iter().map(|e| B64.encode(e)).collect();
            let (status, body) = self.call(
                "POST",
                "/v1/envelopes",
                true,
                Some(json!({ "envelopes": batch })),
            )?;
            if status == 409 {
                return Err(AgentError::Conflict);
            }
            check(status, &body)?;
            #[derive(Deserialize)]
            struct R {
                status: String,
            }
            #[derive(Deserialize)]
            struct Rs {
                results: Vec<R>,
            }
            let rs: Rs = parse(&body)?;
            if rs.results.len() != j - i {
                return Err(AgentError::BadResponse);
            }
            for r in rs.results {
                out.push(match r.status.as_str() {
                    "stored" => Upload::Stored,
                    "duplicate" => Upload::Duplicate,
                    _ => return Err(AgentError::BadResponse),
                });
            }
            i = j;
        }
        Ok(out)
    }

    pub fn list_envelopes(&self, after: i64, limit: u32) -> Result<Page> {
        #[derive(Deserialize)]
        struct S {
            cursor: i64,
            data: String,
        }
        #[derive(Deserialize)]
        struct P {
            envelopes: Vec<S>,
            next: i64,
            more: bool,
        }
        let p: P = self.expect(
            "GET",
            &format!("/v1/envelopes?after={after}&limit={limit}"),
            true,
            None,
        )?;
        let envelopes = p
            .envelopes
            .into_iter()
            .map(|s| {
                Ok(Stored {
                    cursor: s.cursor,
                    data: decode_b64(&s.data)?,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Page {
            envelopes,
            next: p.next,
            more: p.more,
        })
    }

    pub fn latest_snapshot(&self) -> Result<Option<Stored>> {
        let (status, body) = self.call("GET", "/v1/snapshots/latest", true, None)?;
        if status == 404 {
            return Ok(None);
        }
        check(status, &body)?;
        #[derive(Deserialize)]
        struct S {
            cursor: i64,
            data: String,
        }
        let s: S = parse(&body)?;
        Ok(Some(Stored {
            cursor: s.cursor,
            data: decode_b64(&s.data)?,
        }))
    }

    pub fn heads(&self) -> Result<Heads> {
        #[derive(Deserialize)]
        struct H {
            devices: BTreeMap<String, u64>,
            log_index: u64,
            epoch: Option<u32>,
        }
        let h: H = self.expect("GET", "/v1/heads", true, None)?;
        let devices = h
            .devices
            .into_iter()
            .map(|(k, v)| Ok((DeviceId(decode_hex::<16>(&k)?), v)))
            .collect::<Result<_>>()?;
        Ok(Heads {
            devices,
            log_index: h.log_index,
            epoch: h.epoch,
        })
    }

    // ---- 配对（§7.1）----

    pub fn create_pairing(&self, mode: PairMode) -> Result<PairingCreated> {
        let mode = match mode {
            PairMode::Qr => "qr",
            PairMode::Sas => "sas",
        };
        #[derive(Deserialize)]
        struct C {
            #[serde(with = "hex16")]
            pairing_id: [u8; 16],
            #[serde(default)]
            code: Option<String>,
        }
        let c: C = self.expect("POST", "/v1/pairing", true, Some(json!({ "mode": mode })))?;
        Ok(PairingCreated {
            pairing_id: c.pairing_id,
            code: c.code,
        })
    }

    /// 二维码方式：新设备提交公钥与 MAC。
    pub fn join_qr(
        &self,
        pairing_id: &[u8; 16],
        device: &DevicePublic,
        mac: &[u8; 32],
    ) -> Result<()> {
        let _: Value = self.expect(
            "POST",
            "/v1/pairing/join",
            false,
            Some(json!({ "pairing_id": hex::encode(pairing_id), "device": device, "mac": B64.encode(mac) })),
        )?;
        Ok(())
    }

    /// SAS 方式：用配对码换取配对会话 ID。
    pub fn join_code(&self, code: &str) -> Result<[u8; 16]> {
        #[derive(Deserialize)]
        struct J {
            #[serde(with = "hex16")]
            pairing_id: [u8; 16],
        }
        let j: J = self.expect(
            "POST",
            "/v1/pairing/join",
            false,
            Some(json!({ "code": code })),
        )?;
        Ok(j.pairing_id)
    }

    pub fn get_pairing(&self, pairing_id: &[u8; 16]) -> Result<PairingView> {
        self.expect(
            "GET",
            &format!("/v1/pairing/{}", hex::encode(pairing_id)),
            false,
            None,
        )
    }

    pub fn commit_pairing(&self, pairing_id: &[u8; 16], commit: &[u8; 32]) -> Result<()> {
        let _: Value = self.expect(
            "POST",
            &format!("/v1/pairing/{}/commit", hex::encode(pairing_id)),
            false,
            Some(json!({ "commit": B64.encode(commit) })),
        )?;
        Ok(())
    }

    /// SAS 第 3 步（旧设备，带令牌与日志头）或第 4 步（新设备，`head = None`）。
    pub fn reveal_pairing(
        &self,
        pairing_id: &[u8; 16],
        device: &DevicePublic,
        nonce: &[u8; 32],
        head: Option<&[u8; 32]>,
    ) -> Result<()> {
        let mut body = json!({ "device": device, "nonce": B64.encode(nonce) });
        if let Some(h) = head {
            body["head"] = json!(hex::encode(h));
        }
        let _: Value = self.expect(
            "POST",
            &format!("/v1/pairing/{}/reveal", hex::encode(pairing_id)),
            head.is_some(),
            Some(body),
        )?;
        Ok(())
    }

    pub fn approve_pairing(&self, pairing_id: &[u8; 16]) -> Result<()> {
        let _: Value = self.expect(
            "POST",
            &format!("/v1/pairing/{}/approve", hex::encode(pairing_id)),
            true,
            Some(json!({})),
        )?;
        Ok(())
    }
}

fn check(status: u16, body: &[u8]) -> Result<()> {
    match status {
        200..=299 => Ok(()),
        401 => Err(AgentError::Unauthorized),
        409 => Err(AgentError::Conflict),
        429 => Err(AgentError::RateLimited),
        _ => {
            // 服务器错误信息只取固定长度的文本字段，避免把任意响应带进日志。
            let message = serde_json::from_slice::<Value>(body)
                .ok()
                .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_default()
                .chars()
                .take(80)
                .collect();
            Err(AgentError::Http { status, message })
        }
    }
}

fn parse<R: DeserializeOwned>(body: &[u8]) -> Result<R> {
    serde_json::from_slice(body).map_err(|_| AgentError::BadResponse)
}

fn b64map(keys: &BTreeMap<String, Vec<u8>>) -> BTreeMap<&str, String> {
    keys.iter()
        .map(|(k, v)| (k.as_str(), B64.encode(v)))
        .collect()
}

fn decode_b64(s: &str) -> Result<Vec<u8>> {
    B64.decode(s).map_err(|_| AgentError::BadResponse)
}

pub(crate) fn decode_hex<const N: usize>(s: &str) -> Result<[u8; N]> {
    if s.len() != N * 2 || s.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err(AgentError::BadResponse);
    }
    let mut out = [0u8; N];
    hex::decode_to_slice(s, &mut out).map_err(|_| AgentError::BadResponse)?;
    Ok(out)
}

mod b64opt {
    use super::{Engine, B64};
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<u8>>, D::Error> {
        Option::<String>::deserialize(d)?
            .map(|s| B64.decode(s).map_err(serde::de::Error::custom))
            .transpose()
    }
}

mod hexopt {
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<[u8; 32]>, D::Error> {
        Option::<String>::deserialize(d)?
            .map(|s| super::decode_hex::<32>(&s).map_err(|_| serde::de::Error::custom("hex")))
            .transpose()
    }
}

mod hex16 {
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 16], D::Error> {
        let s = String::deserialize(d)?;
        super::decode_hex::<16>(&s).map_err(|_| serde::de::Error::custom("hex"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_requires_https_except_loopback() {
        assert_eq!(
            Origin::parse("https://Sync.Example.org/").unwrap().as_str(),
            "https://sync.example.org"
        );
        assert!(Origin::parse("http://127.0.0.1:8080").is_ok());
        assert!(Origin::parse("http://localhost:1").is_ok());
        assert!(Origin::parse("http://[::1]:9").is_ok());
        assert!(matches!(
            Origin::parse("http://sync.example.org"),
            Err(AgentError::InsecureOrigin)
        ));
        assert!(matches!(
            Origin::parse("http://127.0.0.1.evil.example"),
            Err(AgentError::InsecureOrigin)
        ));
        for bad in [
            "sync.example.org",
            "ftp://x",
            "https://",
            "https://a/b",
            "https://u@a",
            "https://a?x",
        ] {
            assert!(
                matches!(Origin::parse(bad), Err(AgentError::BadOrigin)),
                "{bad}"
            );
        }
    }
}
