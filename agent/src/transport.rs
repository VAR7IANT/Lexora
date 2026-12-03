//! HTTP 传输层。抽象成 trait，测试可以注入“恶意服务器”中间层。

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use zeroize::Zeroizing;

use crate::error::{AgentError, Result};

/// 一次 HTTP 请求。`body` 为 JSON。
#[derive(Clone)]
pub struct Request {
    pub method: &'static str,
    /// 完整 URL（`origin` + 路径）。
    pub url: String,
    /// Bearer 令牌：`Debug` 不输出，离开作用域清零。
    pub bearer: Option<Zeroizing<String>>,
    pub body: Option<Vec<u8>>,
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("authenticated", &self.bearer.is_some())
            .field("body_len", &self.body.as_ref().map(Vec::len))
            .finish()
    }
}

/// HTTP 响应：状态码与响应体（可能含令牌，`Debug` 只输出长度）。
#[derive(Clone)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.status)
            .field("body_len", &self.body.len())
            .finish()
    }
}

/// 发送 HTTP 请求的能力。实现必须不跟随重定向（避免令牌被转发到其他主机）。
pub trait Transport {
    fn send(&self, req: Request) -> Result<Response>;
}

impl<T: Transport + ?Sized> Transport for &T {
    fn send(&self, req: Request) -> Result<Response> {
        (**self).send(req)
    }
}

/// 响应体上限：快照 64 MiB 经 Base64 与 JSON 包装后的大小。
const MAX_RESPONSE: u64 = 96 << 20;

/// 基于 `ureq` + `rustls`（ring）的阻塞式 HTTPS 传输，信任操作系统证书库。
#[derive(Debug, Clone)]
pub struct HttpTransport {
    agent: ureq::Agent,
}

impl HttpTransport {
    pub fn new() -> Self {
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .https_only(false)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_global(Some(Duration::from_secs(300)))
            .user_agent("lexora-sync-agent")
            .build()
            .new_agent();
        Self { agent }
    }
}

impl Default for HttpTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl Transport for HttpTransport {
    fn send(&self, req: Request) -> Result<Response> {
        let mut b = ureq::http::Request::builder()
            .method(req.method)
            .uri(&req.url)
            .header("Accept", "application/json");
        if let Some(t) = &req.bearer {
            b = b.header("Authorization", format!("Bearer {}", t.as_str()));
        }
        let res = match req.body {
            Some(body) => {
                let r = b
                    .header("Content-Type", "application/json")
                    .body(body)
                    .map_err(|_| AgentError::BadOrigin)?;
                self.agent.run(r)
            }
            None => {
                let r = b.body(()).map_err(|_| AgentError::BadOrigin)?;
                self.agent.run(r)
            }
        };
        let mut res = res.map_err(|e| AgentError::Transport(transport_reason(&e)))?;
        let status = res.status().as_u16();
        let body = res
            .body_mut()
            .with_config()
            .limit(MAX_RESPONSE)
            .read_to_vec()
            .map_err(|e| AgentError::Transport(transport_reason(&e)))?;
        Ok(Response { status, body })
    }
}

/// 只保留错误类别，不回显 URL 或响应内容。
fn transport_reason(e: &ureq::Error) -> String {
    match e {
        ureq::Error::Timeout(_) => "超时".into(),
        ureq::Error::Io(_) => "连接中断".into(),
        ureq::Error::HostNotFound => "无法解析主机".into(),
        ureq::Error::ConnectionFailed => "无法连接".into(),
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => "TLS 握手或证书验证失败".into(),
        ureq::Error::BodyExceedsLimit(_) => "响应过大".into(),
        _ => "请求失败".into(),
    }
}
