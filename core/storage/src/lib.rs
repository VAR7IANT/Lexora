//! Lexora 本地个人数据持久化（ADR-0006）。
//!
//! - 存储引擎：SQLite（bundled 编译，WAL 模式，`secure_delete` 开启）。
//! - 每条记录以 `(kind, id, nonce, body, updated_ms)` 保存，`body` 由 [`RecordCodec`] 编码。
//!   模块 5 将提供 XChaCha20-Poly1305 编解码器，密钥由系统安全存储保护；
//!   本模块只提供用于测试和开发的 [`PlainCodec`]。
//! - 写入整批事务提交；读取在启动时一次性载入并由 `UserDictionary` 建立内存索引。

mod codec;
mod error;
mod sqlite;

pub use codec::{PlainCodec, RecordCodec, RecordKind};
pub use error::StorageError;
pub use sqlite::{SqliteStore, SCHEMA_VERSION};
