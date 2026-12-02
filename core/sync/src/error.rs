use thiserror::Error;

/// 同步协议错误。不包含任何密钥或明文内容。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum SyncError {
    #[error("信封格式错误：{0}")]
    Malformed(&'static str),
    #[error("不支持的协议版本 {0}")]
    Version(u8),
    #[error("账户不匹配")]
    WrongAccount,
    #[error("发送设备无效或已撤销")]
    UnknownDevice,
    #[error("签名验证失败")]
    BadSignature,
    #[error("序号不连续：期望 {expected}，收到 {got}")]
    SeqGap { expected: u64, got: u64 },
    #[error("哈希链不匹配")]
    ChainMismatch,
    #[error("同一序号出现不同内容")]
    Equivocation,
    #[error("服务器返回的数据比本地已知的旧，可能被回滚")]
    Rollback,
    #[error("缺少纪元 {0} 的密钥")]
    MissingEpochKey(u32),
    #[error("设备日志无效：{0}")]
    BadLog(&'static str),
    #[error("配对验证失败")]
    PairingFailed,
    #[error("恢复密钥格式错误")]
    BadRecoveryKey,
    #[error("载荷错误")]
    Payload,
    #[error(transparent)]
    Crypto(#[from] lexora_crypto::CryptoError),
}
