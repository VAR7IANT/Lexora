use lexora_sync::SyncError;

/// 同步代理错误。错误信息不包含任何词库内容、密钥或令牌。
#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("同步协议错误：{0}")]
    Sync(#[from] SyncError),
    #[error("密码学错误：{0}")]
    Crypto(#[from] lexora_crypto::CryptoError),
    #[error("服务器地址必须使用 HTTPS（仅回环地址允许 HTTP）")]
    InsecureOrigin,
    #[error("服务器地址格式错误")]
    BadOrigin,
    #[error("网络错误：{0}")]
    Transport(String),
    #[error("认证失败")]
    Unauthorized,
    #[error("请求过于频繁，请稍后重试")]
    RateLimited,
    #[error("服务器拒绝请求（HTTP {status}）：{message}")]
    Http { status: u16, message: String },
    #[error("服务器上的数据与本地冲突（同一序号内容不同）")]
    Conflict,
    #[error("服务器响应格式错误")]
    BadResponse,
    #[error("本设备已被撤销")]
    Revoked,
    #[error("配对尚未完成，请稍后重试")]
    NotReady,
    #[error("配对邀请格式错误")]
    BadInvite,
    #[error("纪元密钥尚未发布到服务器，暂停上传")]
    KeysUnpublished,
}

impl AgentError {
    /// 服务器或网络的暂时性错误，调用方可以按指数退避重试。
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Transport(_) | Self::RateLimited | Self::NotReady | Self::KeysUnpublished => true,
            Self::Http { status, .. } => *status >= 500,
            _ => false,
        }
    }
}

pub type Result<T> = std::result::Result<T, AgentError>;
