use std::path::Path;

use lexora_dictionary::{Batch, Category, Entry, Hlc, Setting, Snapshot, Store};
use rusqlite::{params, Connection, OptionalExtension};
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
        conn: Connection,
        codec: Box<dyn RecordCodec>,
        wal: bool,
    ) -> Result<Self, StorageError> {
        if wal {
            conn.pragma_update(None, "journal_mode", "WAL")?;
        }
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // 删除的内容用零覆盖，减少残留在空闲页中的旧数据。
        conn.pragma_update(None, "secure_delete", "ON")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let store = Self { conn, codec };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<(), StorageError> {
        let version: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(StorageError::FutureSchema {
                found: version,
                supported: SCHEMA_VERSION,
            });
        }
        if version == 0 {
            self.conn.execute_batch(
                "BEGIN;
                 CREATE TABLE records (
                     kind TEXT NOT NULL,
                     id BLOB NOT NULL,
                     nonce BLOB NOT NULL,
                     body BLOB NOT NULL,
                     updated_ms INTEGER NOT NULL,
                     PRIMARY KEY (kind, id)
                 ) WITHOUT ROWID;
                 CREATE TABLE info (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 PRAGMA user_version = 1;
                 COMMIT;",
            )?;
            self.conn.execute(
                "INSERT INTO info (key, value) VALUES ('codec', ?1)",
                params![self.codec.id()],
            )?;
        }
        let found: Option<String> = self
            .conn
            .query_row("SELECT value FROM info WHERE key = 'codec'", [], |r| {
                r.get(0)
            })
            .optional()?;
        match found {
            Some(f) if f == self.codec.id() => Ok(()),
            Some(f) => Err(StorageError::CodecMismatch {
                found: f,
                expected: self.codec.id(),
            }),
            None => Err(StorageError::Corrupt { kind: "info" }),
        }
    }

    fn load_kind<T: DeserializeOwned>(&self, kind: RecordKind) -> Result<Vec<T>, StorageError> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id, nonce, body FROM records WHERE kind = ?1 ORDER BY id")?;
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
            out.push(
                serde_json::from_slice(&plain).map_err(|_| StorageError::Corrupt {
                    kind: kind.as_str(),
                })?,
            );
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
        let entries: Vec<Entry> = self.load_kind(RecordKind::Entry)?;
        // 拒绝 ID 与内容不一致的记录（数据损坏或被篡改）。
        if entries
            .iter()
            .any(|e| Entry::compute_id(e.kind, &e.code, &e.text) != e.id)
        {
            return Err(StorageError::Corrupt { kind: "entry" });
        }
        let categories: Vec<Category> = self.load_kind(RecordKind::Category)?;
        let settings: Vec<Setting> = self.load_kind(RecordKind::Setting)?;
        let mut last_hlc = None;
        let mut stmt = self
            .conn
            .prepare_cached("SELECT nonce, body FROM records WHERE kind = ?1 AND id = ?2")?;
        let row = stmt
            .query_row(params![RecordKind::Meta.as_str(), LAST_HLC_ID], |r| {
                Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .optional()?;
        if let Some((nonce, body)) = row {
            let plain = self
                .codec
                .open(RecordKind::Meta, LAST_HLC_ID, &nonce, &body)?;
            last_hlc = Some(
                serde_json::from_slice::<Hlc>(&plain)
                    .map_err(|_| StorageError::Corrupt { kind: "meta" })?,
            );
        }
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
