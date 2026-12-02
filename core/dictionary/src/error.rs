use thiserror::Error;

/// 词库错误。错误信息中不包含词条文本，避免用户内容进入日志。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum DictError {
    #[error("词条文本为空")]
    EmptyText,
    #[error("词条文本超过 {0} 个字符")]
    TextTooLong(usize),
    #[error("普通词不能包含换行或制表符")]
    BadText,
    #[error("编码为空")]
    EmptyCode,
    #[error("编码超过 {0} 个字符")]
    CodeTooLong(usize),
    #[error("编码包含不允许的字符")]
    BadCode,
    #[error("合并的两条记录 ID 不一致")]
    IdMismatch,
    #[error("远端时间戳超前本地时间过多，已拒绝")]
    FutureTimestamp,
    #[error("ID 格式无效")]
    BadId,
    #[error("词条或分类不存在")]
    NotFound,
    #[error("导入文件过大")]
    ImportTooLarge,
}
