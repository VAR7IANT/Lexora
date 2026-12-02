use thiserror::Error;

/// 存储错误。错误信息不包含记录内容。
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("数据库操作失败（SQLite 状态码 {0:?}）")]
    Sqlite(Option<rusqlite::ErrorCode>),
    #[error("记录解码失败（{kind}）：数据损坏或密钥不匹配")]
    Corrupt { kind: &'static str },
    #[error("数据库架构版本 {found} 高于本程序支持的 {supported}，请升级 Lexora")]
    FutureSchema { found: i64, supported: i64 },
    #[error("本地数据密钥不正确，无法打开数据库")]
    WrongKey,
    #[error("数据库密钥已被其他连接轮换，请重新打开")]
    StaleKey,
    #[error("清理未完成：仍有其他连接在读取数据库，旧数据可能残留，请关闭其他连接后重试")]
    CompactIncomplete,
    #[error("记录编解码失败")]
    Codec,
    #[error("数据库编解码器与当前配置 {expected} 不一致")]
    CodecMismatch { expected: &'static str },
}

impl From<rusqlite::Error> for StorageError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error.sqlite_error_code())
    }
}
