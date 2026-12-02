use thiserror::Error;

/// 加密层错误。错误信息不包含任何密钥或明文内容。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum CryptoError {
    #[error("解密失败：密钥错误或数据被篡改")]
    Decrypt,
    #[error("加密失败")]
    Encrypt,
    #[error("系统随机数源不可用")]
    Rng,
    #[error("长度不正确：{what}")]
    BadLength { what: &'static str },
    #[error("口令派生参数不合法")]
    BadParams,
    #[error("口令派生失败")]
    Kdf,
    #[error("不支持的格式版本 {0}")]
    UnsupportedVersion(u32),
    #[error("封装数据格式错误")]
    Malformed,
    #[error("密钥存储错误：{0}")]
    KeyStore(String),
}
