use std::path::Path;

use lexora_dictionary::{Batch, Category, Entry, Hlc, Setting, Snapshot, Store};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{de::DeserializeOwned, Serialize};

use crate::{RecordCodec, RecordKind, StorageError};

/// 当前数据库架构版本（`PRAGMA user_version`）。
pub const SCHEMA_VERSION: i64 = 1;

const LAST_HLC_ID: &[u8] = b"last_hlc";

/// SQLite 实现的 [`Store`]。
pub struct SqliteStore {
    conn: Connection,
    codec: Box<dyn RecordCodec>,
}

impl core::fmt::Debug for SqliteStore {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SqliteStore")
            .field("codec", &self.codec.id())
            .finish_non_exhaustive()
    }
}

impl SqliteStore {
    /// 打开（或新建）数据库文件。
    pub fn open(path: impl AsRef<Path>, codec: Box<dyn RecordCodec>) -> Result<Self, StorageError> {
        Self::init(Connection::open(path)?, codec, true)
    }

    /// 仅内存数据库（隐私模式临时会话、测试）。
    pub fn open_in_memory(codec: Box<dyn RecordCodec>) -> Result<Self, StorageError> {
        Self::init(Connection::open_in_memory()?, codec, false)
    }

    fn init(
        mut conn: Connection,
        codec: Box<dyn RecordCodec>,
        wal: bool,
    ) -> Result<Self, StorageError> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "trusted_schema", "OFF")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // 删除的内容用零覆盖，减少残留在空闲页中的旧数据。
        conn.pragma_update(None, "secure_delete", "ON")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        Self::migrate(&mut conn, codec.id())?;
        if wal {
            conn.pragma_update(None, "journal_mode", "WAL")?;
        }
        Ok(Self { conn, codec })
    }

    fn migrate(conn: &mut Connection, codec: &'static str) -> Result<(), StorageError> {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(StorageError::FutureSchema {
                found: version,
                supported: SCHEMA_VERSION,
            });
        }
        if version == 0 {
            tx.execute_batch(
                "CREATE TABLE records (
                     kind TEXT NOT NULL,
                     id BLOB NOT NULL,
                     nonce BLOB NOT NULL,
                     body BLOB NOT NULL,
                     updated_ms INTEGER NOT NULL,
                     PRIMARY KEY (kind, id)
                 ) WITHOUT ROWID;
                 CREATE TABLE info (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
            )?;
            tx.execute(
                "INSERT INTO info (key, value) VALUES ('codec', ?1)",
                params![codec],
            )?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        let matches: Option<bool> = tx
            .query_row(
                "SELECT value = ?1 FROM info WHERE key = 'codec'",
                params![codec],
                |r| r.get(0),
            )
            .optional()?;
        match matches {
            Some(true) => Ok(tx.commit()?),
            Some(false) => Err(StorageError::CodecMismatch { expected: codec }),
            None => Err(StorageError::Corrupt { kind: "info" }),
        }
    }

    fn load_kind<T: DeserializeOwned>(
        &self,
        tx: &Transaction<'_>,
        kind: RecordKind,
        valid: impl Fn(&[u8], &T) -> bool,
    ) -> Result<Vec<T>, StorageError> {
        let mut stmt =
            tx.prepare_cached("SELECT id, nonce, body FROM records WHERE kind = ?1 ORDER BY id")?;
        let rows = stmt.query_map(params![kind.as_str()], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, Vec<u8>>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, nonce, body) = row?;
            let plain = self.codec.open(kind, &id, &nonce, &body)?;
            let corrupt = || StorageError::Corrupt {
                kind: kind.as_str(),
            };
            let record = serde_json::from_slice(&plain).map_err(|_| corrupt())?;
            if !valid(&id, &record) {
                return Err(corrupt());
            }
            out.push(record);
        }
        Ok(out)
    }

    fn put<T: Serialize>(
        &self,
        tx: &rusqlite::Transaction<'_>,
        kind: RecordKind,
        id: &[u8],
        value: &T,
        updated_ms: u64,
    ) -> Result<(), StorageError> {
        let plain = serde_json::to_vec(value).map_err(|_| StorageError::Codec)?;
        let (nonce, body) = self.codec.seal(kind, id, &plain)?;
        tx.prepare_cached(
            "INSERT INTO records (kind, id, nonce, body, updated_ms) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (kind, id) DO UPDATE SET nonce = excluded.nonce, body = excluded.body,
             updated_ms = excluded.updated_ms",
        )?
        .execute(params![kind.as_str(), id, nonce, body, updated_ms as i64])?;
        Ok(())
    }

    /// 记录数量（按类型），用于诊断页面；不返回内容。
    pub fn count(&self, kind: RecordKind) -> Result<u64, StorageError> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM records WHERE kind = ?1",
            params![kind.as_str()],
            |r| r.get(0),
        )?;
        Ok(n as u64)
    }

    /// 物理删除记录（墓碑回收后使用）。
    pub fn purge(&mut self, kind: RecordKind, ids: &[&[u8]]) -> Result<(), StorageError> {
        let tx = self.conn.transaction()?;
        for id in ids {
            tx.execute(
                "DELETE FROM records WHERE kind = ?1 AND id = ?2",
                params![kind.as_str(), id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

fn entry_updated(e: &Entry) -> u64 {
    [
        e.created,
        e.category.ts,
        e.pinned.ts,
        e.blocked.ts,
        e.weight_adjust.ts,
        e.note.ts,
        e.deleted.ts,
    ]
    .iter()
    .map(|h| h.wall_ms)
    .max()
    .unwrap_or(0)
}

fn category_updated(c: &Category) -> u64 {
    [c.name.ts, c.enabled.ts, c.priority.ts, c.deleted.ts]
        .iter()
        .map(|h| h.wall_ms)
        .max()
        .unwrap_or(0)
}

impl Store for SqliteStore {
    type Error = StorageError;

    fn load(&self) -> Result<Snapshot, StorageError> {
        let tx = self.conn.unchecked_transaction()?;
        let entries = self.load_kind(&tx, RecordKind::Entry, |id, entry: &Entry| {
            id == entry.id.as_bytes() && entry.validate_identity().is_ok()
        })?;
        let categories = self.load_kind(&tx, RecordKind::Category, |id, category: &Category| {
            id == category.id.as_bytes()
        })?;
        let settings = self.load_kind(&tx, RecordKind::Setting, |id, setting: &Setting| {
            id == setting.key.as_bytes()
        })?;
        let row = tx
            .query_row(
                "SELECT nonce, body FROM records WHERE kind = ?1 AND id = ?2",
                params![RecordKind::Meta.as_str(), LAST_HLC_ID],
                |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
            .optional()?;
        let last_hlc = row
            .map(|(nonce, body)| {
                let plain = self
                    .codec
                    .open(RecordKind::Meta, LAST_HLC_ID, &nonce, &body)?;
                serde_json::from_slice::<Hlc>(&plain)
                    .map_err(|_| StorageError::Corrupt { kind: "meta" })
            })
            .transpose()?;
        tx.commit()?;
        Ok(Snapshot {
            entries,
            categories,
            settings,
            last_hlc,
        })
    }

    fn write(&mut self, batch: &Batch) -> Result<(), StorageError> {
        if batch.is_empty() {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        for e in &batch.entries {
            self.put(&tx, RecordKind::Entry, e.id.as_bytes(), e, entry_updated(e))?;
        }
        for c in &batch.categories {
            self.put(
                &tx,
                RecordKind::Category,
                c.id.as_bytes(),
                c,
                category_updated(c),
            )?;
        }
        for s in &batch.settings {
            self.put(
                &tx,
                RecordKind::Setting,
                s.key.as_bytes(),
                s,
                s.value.ts.wall_ms,
            )?;
        }
        if let Some(h) = batch.last_hlc {
            self.put(&tx, RecordKind::Meta, LAST_HLC_ID, &h, h.wall_ms)?;
        }
        tx.commit()?;
        Ok(())
    }
}
