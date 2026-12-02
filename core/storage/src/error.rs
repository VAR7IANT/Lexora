use thiserror::Error;

/// 存储错误。错误信息不包含记录内容。
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("数据库错误：{0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("记录解码失败（{kind}）：数据损坏或密钥不匹配")]
    Corrupt { kind: &'static str },
    #[error("数据库架构版本 {found} 高于本程序支持的 {supported}，请升级 Lexora")]
    FutureSchema { found: i64, supported: i64 },
    #[error("本地数据密钥不正确，无法打开数据库")]
    WrongKey,
    #[error("记录编解码失败")]
    Codec,
    #[error("数据库使用编解码器 {found}，与当前配置 {expected} 不一致")]
    CodecMismatch {
        found: String,
        expected: &'static str,
    },
}
