use std::fmt;

use serde::{Deserialize, Serialize};

use lexora_dictionary::EntryId;

/// 候选词来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateSource {
    /// 基础引擎（librime / LiteEngine）的系统词库或整句解码。
    Engine,
    /// 用户个人词库。
    UserDictionary,
    /// 快捷短语。
    Phrase,
    /// 专业词库。
    Preset,
    /// 本地计算（日期、时间、数学表达式、Unicode 等）。
    Computed,
}

/// 一个候选词。
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    /// 上屏文本。
    pub text: String,
    /// 该候选消耗的输入长度（字节），用于部分上屏后继续组字。
    /// `0` 表示后端通过原生会话管理选词，调用方应使用其选择接口。
    pub consumed: usize,
    /// 排序分数，越大越靠前；只在同一次查询内可比。
    pub score: f64,
    pub source: CandidateSource,
    /// 对应的个人词库词条（若有），用于删除、降权、置顶操作。
    pub entry: Option<EntryId>,
    /// 候选窗口中的附注（如拼音、Unicode 码位）。
    pub comment: Option<String>,
}

impl fmt::Debug for Candidate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Candidate")
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl Candidate {
    pub fn new(
        text: impl Into<String>,
        consumed: usize,
        score: f64,
        source: CandidateSource,
    ) -> Self {
        Self {
            text: text.into(),
            consumed,
            score,
            source,
            entry: None,
            comment: None,
        }
    }
}

/// 一次上屏。只在内存中传递给个性化层，是否学习由 [`crate::InputContext`] 决定。
#[derive(Clone, PartialEq)]
pub struct Commit {
    /// 被消耗的编码（规范化拼音或短语编码）。
    pub code: String,
    pub candidate: Candidate,
}

impl fmt::Debug for Commit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Commit").finish_non_exhaustive()
    }
}
