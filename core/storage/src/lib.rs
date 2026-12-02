//! Lexora 本地个人数据持久化（ADR-0006）。
//!
//! - 存储引擎：SQLite（bundled 编译，WAL 模式，`secure_delete` 开启）。
//! - 每条记录以 `(kind, id, nonce, body, updated_ms)` 保存，`body` 由 [`RecordCodec`] 编码。
//!   正式客户端使用 [`XChaChaCodec`]（XChaCha20-Poly1305），密钥由 `lexora-crypto` 的
//!   `KeyStore` 提供；[`PlainCodec`] 只用于测试与开发。
//! - 写入整批事务提交；读取在启动时一次性载入并由 `UserDictionary` 建立内存索引。

mod codec;
mod error;
mod sqlite;

pub use codec::{PlainCodec, RecordCodec, RecordKind, XChaChaCodec};
pub use error::StorageError;
pub use sqlite::{SqliteStore, SCHEMA_VERSION};
