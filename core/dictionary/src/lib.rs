//! Lexora 个人词库的核心数据结构与合并规则。
//!
//! 设计见 `docs/dictionary-model.md` 与 ADR-0004：
//! - 词条身份由 `(kind, code, text)` 的哈希决定，两台设备分别添加同一词会自然合并；
//! - 可变字段是带 HLC 时间戳的 LWW 寄存器；
//! - 删除是 LWW 墓碑，普通字段修改不会让已删除词条复活；
//! - 词频是按设备的只增计数器（G-Counter），重复合并不会膨胀。
//!
//! 本 crate 只保存词条和计数，不保存句子、上下文原文或按键流。

mod category;
mod entry;
mod error;
mod hlc;
mod ids;
pub mod io;
mod lww;
mod merge;
mod normalize;
mod setting;
mod store;
mod user_dict;

pub use category::{Category, PresetCategory};
pub use entry::{Entry, EntryKind, EntrySource, FreqCounter};
pub use error::DictError;
pub use hlc::{Clock, Hlc, MAX_FUTURE_SKEW_MS};
pub use ids::{CategoryId, DeviceId, EntryId};
pub use lww::Lww;
pub use merge::Merge;
pub use normalize::{normalize_code, normalize_text, MAX_CODE_CHARS, MAX_TEXT_CHARS};
pub use setting::{Setting, SYNCABLE_SETTING_KEYS};
pub use store::{Batch, MemoryStore, Snapshot, Store};
pub use user_dict::UserDictionary;
