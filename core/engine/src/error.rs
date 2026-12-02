use thiserror::Error;

/// 引擎错误。错误信息中不包含用户输入内容。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum EngineError {
    #[error("引擎未初始化或资源缺失：{0}")]
    NotReady(&'static str),
    #[error("输入编码无效")]
    BadInput,
    #[error("候选索引越界")]
    NoSuchCandidate,
    #[error("后端错误：{0}")]
    Backend(&'static str),
}
