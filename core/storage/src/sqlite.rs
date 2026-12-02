use std::path::Path;

use lexora_dictionary::{Batch, Category, Entry, Hlc, Setting, Snapshot, Store};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{de::DeserializeOwned, Serialize};

use crate::{RecordCodec, RecordKind, StorageError, XChaChaCodec};

/// 当前数据库架构版本（`PRAGMA user_version`）。
pub const SCHEMA_VERSION: i64 = 1;

const LAST_HLC_ID: &[u8] = b"last_hlc";
/// 原始记录行：`(kind, id, nonce, body)`。
type RawRecord = (String, Vec<u8>, Vec<u8>, Vec<u8>);

const KEY_CHECK_ID: &[u8] = b"key_check";
const KEY_CHECK_PLAIN: &[u8] = b"lexora/key-check/v1";

/// SQLite 实现的 [`Store`]。
pub struct SqliteStore {
    conn: Connection,
    codec: Box<dyn RecordCodec>,
    /// 打开时读到的密钥代数；`rekey` 每次加一。写入时比对，阻止持有旧密钥的连接继续写入。
    key_gen: i64,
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
        let key_gen = Self::migrate(&mut conn, codec.as_ref())?;
        if wal {
            conn.pragma_update(None, "journal_mode", "WAL")?;
        }
        Ok(Self {
            conn,
            codec,
            key_gen,
        })
    }

    /// 在一个 IMMEDIATE 事务中建表、校验编解码器与密钥，并返回当前密钥代数。
    fn migrate(conn: &mut Connection, codec: &dyn RecordCodec) -> Result<i64, StorageError> {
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
                params![codec.id()],
            )?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        let matches: Option<bool> = tx
            .query_row(
                "SELECT value = ?1 FROM info WHERE key = 'codec'",
                params![codec.id()],
                |r| r.get(0),
            )
            .optional()?;
        match matches {
            Some(true) => {
                let generation = Self::read_key_gen(&tx)?;
                // Older development databases predate the key check. Existing
                // XChaCha databases always require their authenticated marker.
                let initialize_check =
                    version == 0 || (generation.is_none() && codec.id() != XChaChaCodec::ID);
                Self::verify_key(&tx, codec, initialize_check)?;
                let key_gen = match generation {
                    Some(found) => found,
                    None => {
                        tx.execute("INSERT INTO info (key, value) VALUES ('key_gen', '0')", [])?;
                        0
                    }
                };
                tx.commit()?;
                Ok(key_gen)
            }
            Some(false) => Err(StorageError::CodecMismatch {
                expected: codec.id(),
            }),
            None => Err(StorageError::Corrupt { kind: "info" }),
        }
    }

    /// 校验密钥：数据库中保存一条用当前编解码器加密的固定标记，
    /// 密钥不对时在打开阶段就明确报错，而不是在读取记录时才失败。
    fn verify_key(
        tx: &Transaction<'_>,
        codec: &dyn RecordCodec,
        initialize: bool,
    ) -> Result<(), StorageError> {
        let row = tx
            .query_row(
                "SELECT nonce, body FROM records WHERE kind = ?1 AND id = ?2",
                params![RecordKind::Meta.as_str(), KEY_CHECK_ID],
                |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
            .optional()?;
        match row {
            Some((nonce, body)) => {
                match codec.open(RecordKind::Meta, KEY_CHECK_ID, &nonce, &body) {
                    Ok(p) if p == KEY_CHECK_PLAIN => Ok(()),
                    _ => Err(StorageError::WrongKey),
                }
            }
            None if initialize => Self::put_key_check(tx, codec),
            None => Err(StorageError::Corrupt { kind: "meta" }),
        }
    }

    fn read_key_gen(tx: &Transaction<'_>) -> Result<Option<i64>, StorageError> {
        let value: Option<String> = tx
            .query_row("SELECT value FROM info WHERE key = 'key_gen'", [], |r| {
                r.get(0)
            })
            .optional()?;
        value
            .map(|value| {
                value
                    .parse::<i64>()
                    .ok()
                    .filter(|generation| *generation >= 0)
                    .ok_or(StorageError::Corrupt { kind: "info" })
            })
            .transpose()
    }

    /// 在事务内确认本连接的密钥仍是当前密钥。
    fn ensure_current_key(
        tx: &Transaction<'_>,
        key_gen: i64,
        codec: &dyn RecordCodec,
    ) -> Result<(), StorageError> {
        if Self::read_key_gen(tx)? != Some(key_gen) {
            return Err(StorageError::StaleKey);
        }
        Self::verify_key(tx, codec, false)
    }

    fn put_key_check(tx: &Transaction<'_>, codec: &dyn RecordCodec) -> Result<(), StorageError> {
        let (nonce, body) = codec.seal(RecordKind::Meta, KEY_CHECK_ID, KEY_CHECK_PLAIN)?;
        tx.execute(
            "INSERT INTO records (kind, id, nonce, body, updated_ms) VALUES (?1, ?2, ?3, ?4, 0)
             ON CONFLICT (kind, id) DO UPDATE SET nonce = excluded.nonce, body = excluded.body",
            params![RecordKind::Meta.as_str(), KEY_CHECK_ID, nonce, body],
        )?;
        Ok(())
    }

    /// 更换编解码器或密钥：在一个事务中解密全部记录并用新编解码器重新加密，
    /// 同时更新编解码器标识与密钥校验标记。用于密钥轮换，以及把开发期的明文库
    /// 迁移为加密库。任一记录解密失败则整体回滚，旧数据不变。
    /// 提交后执行 [`Self::compact`]；如果清理失败，返回
    /// [`StorageError::CompactIncomplete`]——此时密钥已切换成功，关闭其他连接后再调用
    /// `compact` 即可完成清理。其他仍持有旧密钥的连接之后写入会得到 [`StorageError::StaleKey`]。
    pub fn rekey(&mut self, new: Box<dyn RecordCodec>) -> Result<(), StorageError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::ensure_current_key(&tx, self.key_gen, self.codec.as_ref())?;
        let next = self
            .key_gen
            .checked_add(1)
            .ok_or(StorageError::Corrupt { kind: "info" })?;
        let rows: Vec<RawRecord> = {
            let mut stmt = tx.prepare("SELECT kind, id, nonce, body FROM records")?;
            let it = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            it.collect::<Result<_, _>>()?
        };
        for (kind_s, id, nonce, body) in rows {
            if id == KEY_CHECK_ID && kind_s == RecordKind::Meta.as_str() {
                continue;
            }
            let kind =
                RecordKind::parse(&kind_s).ok_or(StorageError::Corrupt { kind: "records" })?;
            let plain = self.codec.open(kind, &id, &nonce, &body)?;
            let (n2, b2) = new.seal(kind, &id, &plain)?;
            tx.execute(
                "UPDATE records SET nonce = ?1, body = ?2 WHERE kind = ?3 AND id = ?4",
                params![n2, b2, kind_s, id],
            )?;
        }
        Self::put_key_check(&tx, new.as_ref())?;
        tx.execute(
            "UPDATE info SET value = ?1 WHERE key = 'codec'",
            params![new.id()],
        )?;
        tx.execute(
            "UPDATE info SET value = ?1 WHERE key = 'key_gen'",
            params![next.to_string()],
        )?;
        tx.commit()?;
        self.codec = new;
        self.key_gen = next;
        self.compact().map_err(|_| StorageError::CompactIncomplete)
    }

    /// 合并 WAL 并重建数据库文件，清除旧密文或旧明文在空闲页中的残留。
    pub fn compact(&self) -> Result<(), StorageError> {
        self.checkpoint()?;
        self.conn.execute_batch("VACUUM;")?;
        self.checkpoint()
    }

    /// `wal_checkpoint(TRUNCATE)` 在有其他读者时不会报 SQL 错误，而是返回 busy = 1，
    /// 必须检查返回行，否则旧内容可能仍留在 WAL 或主文件中。
    fn checkpoint(&self) -> Result<(), StorageError> {
        let (busy, log, done): (i64, i64, i64) =
            self.conn
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?;
        // 内存数据库没有 WAL，返回 (0, -1, -1)。
        if busy != 0 || (log >= 0 && done != log) {
            return Err(StorageError::CompactIncomplete);
        }
        Ok(())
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
        tx: &Transaction<'_>,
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
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::ensure_current_key(&tx, self.key_gen, self.codec.as_ref())?;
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
        Self::ensure_current_key(&tx, self.key_gen, self.codec.as_ref())?;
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
        Self::ensure_current_key(&tx, self.key_gen, self.codec.as_ref())?;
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
