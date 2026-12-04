//! Lexora 输入引擎抽象层（ADR-0002）。
//!
//! - [`Engine`]：基础引擎接口。librime 后端位于 `lexora-rime`。
//! - [`InputContext`]：当前输入框的性质与隐私状态。敏感输入框和隐私模式下禁止学习、
//!   禁止持久化、禁止跨会话保留上下文。
//!
//! 引擎只处理用户通过 Lexora 主动输入的编码和提交的文本，不监听全局键盘。

mod candidate;
mod context;
mod engine;
mod error;

pub use candidate::{Candidate, CandidateSource, Commit};
pub use context::{FieldKind, InputContext, LearningDecision};
pub use engine::{Engine, EngineInfo, Query};
pub use error::EngineError;

/// Versioned, optional offline model integration boundary.
pub mod algorithm;

/// Framework-neutral model manifest validation (not signature authentication).
pub mod model;
