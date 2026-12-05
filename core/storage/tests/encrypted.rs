//! 加密存储测试。密钥在运行时随机生成，词条为虚构数据。

use lexora_crypto::keystore::{self, KeyStore};
use lexora_crypto::{MemoryKeyStore, SecretKey};
use lexora_dictionary::*;
use lexora_storage::*;

fn dev() -> DeviceId {
    DeviceId::from_bytes([9; 16])
}

fn codec(k: &SecretKey) -> Box<dyn RecordCodec> {
    Box::new(XChaChaCodec::new(k.clone()))
}

fn sample(store: &mut SqliteStore) -> EntryId {
    let mut d = UserDictionary::new(dev());
    let id = d
        .add(
            EntryKind::Word,
            "ce shi ci",
            "测试词甲",
            EntrySource::User,
            1_000,
        )
        .unwrap();
    store.write(&d.take_batch()).unwrap();
    id
}

fn file_contains(path: &std::path::Path, needle: &str) -> bool {
    let mut bytes = std::fs::read(path).unwrap();
    for ext in ["db-wal", "db-shm"] {
        if let Ok(b) = std::fs::read(path.with_extension(ext)) {
            bytes.extend(b);
        }
    }
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

#[test]
fn encrypted_store_round_trips_and_hides_plaintext() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lexora.db");
    let ks = MemoryKeyStore::new();
    let key = keystore::records_key(&keystore::load_or_create_local_root(&ks).unwrap()).unwrap();
    let id = {
        let mut s = SqliteStore::open(&path, codec(&key)).unwrap();
        sample(&mut s)
    };
    assert!(!file_contains(&path, "测试词甲"));
    assert!(!file_contains(&path, "ce shi ci"));
    let s = SqliteStore::open(&path, codec(&key)).unwrap();
    let d = UserDictionary::from_snapshot(dev(), s.load().unwrap());
    assert_eq!(d.get(&id).unwrap().text, "测试词甲");
}

#[test]
fn wrong_key_or_codec_is_rejected_at_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lexora.db");
    let key = SecretKey::generate().unwrap();
    {
        let mut s = SqliteStore::open(&path, codec(&key)).unwrap();
        sample(&mut s);
    }
    let other = SecretKey::generate().unwrap();
    assert!(matches!(
        SqliteStore::open(&path, codec(&other)),
        Err(StorageError::WrongKey)
    ));
    assert!(matches!(
        SqliteStore::open(&path, Box::new(PlainCodec)),
        Err(StorageError::CodecMismatch { .. })
    ));
}

#[test]
fn missing_key_check_does_not_reinitialize_an_encrypted_store() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lexora.db");
    let key = SecretKey::generate().unwrap();
    let mut store = SqliteStore::open(&path, codec(&key)).unwrap();
    sample(&mut store);

    let database = rusqlite::Connection::open(&path).unwrap();
    database
        .execute(
            "DELETE FROM records WHERE kind = 'meta' AND id = ?1",
            [b"key_check"],
        )
        .unwrap();
    assert!(matches!(
        store.load(),
        Err(StorageError::Corrupt { kind: "meta" })
    ));
    for candidate in [&key, &SecretKey::generate().unwrap()] {
        assert!(matches!(
            SqliteStore::open(&path, codec(candidate)),
            Err(StorageError::Corrupt { kind: "meta" })
        ));
    }
}

#[test]
fn swapped_records_fail_authentication() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lexora.db");
    let key = SecretKey::generate().unwrap();
    {
        let mut s = SqliteStore::open(&path, codec(&key)).unwrap();
        let mut d = UserDictionary::new(dev());
        d.add(EntryKind::Word, "a", "测试词甲", EntrySource::User, 1)
            .unwrap();
        d.add(EntryKind::Word, "b", "测试词乙", EntrySource::User, 2)
            .unwrap();
        s.write(&d.take_batch()).unwrap();
    }
    // 绕过本程序直接把一条记录的密文换成另一条的：AAD 绑定 ID，读取失败。
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "UPDATE records SET (nonce, body) = (
                 SELECT nonce, body FROM records r2 WHERE r2.kind = 'entry' AND r2.id <> records.id LIMIT 1)
             WHERE kind = 'entry' AND id = (SELECT MIN(id) FROM records WHERE kind = 'entry');",
        )
        .unwrap();
    }
    let s = SqliteStore::open(&path, codec(&key)).unwrap();
    assert!(matches!(
        s.load(),
        Err(StorageError::Corrupt { kind: "entry" })
    ));
}

#[test]
fn rekey_rotates_and_migrates_plain_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lexora.db");
    let id = {
        let mut s = SqliteStore::open(&path, Box::new(PlainCodec)).unwrap();
        sample(&mut s)
    };
    // 明文库确实包含词条，用来证明下面的检查有效。
    assert!(file_contains(&path, "测试词甲"));
    let k1 = SecretKey::generate().unwrap();
    {
        let mut s = SqliteStore::open(&path, Box::new(PlainCodec)).unwrap();
        s.rekey(codec(&k1)).unwrap();
    }
    assert!(!file_contains(&path, "测试词甲"));
    let k2 = SecretKey::generate().unwrap();
    {
        let mut s = SqliteStore::open(&path, codec(&k1)).unwrap();
        s.rekey(codec(&k2)).unwrap();
    }
    assert!(matches!(
        SqliteStore::open(&path, codec(&k1)),
        Err(StorageError::WrongKey)
    ));
    let s = SqliteStore::open(&path, codec(&k2)).unwrap();
    let d = UserDictionary::from_snapshot(dev(), s.load().unwrap());
    assert_eq!(d.get(&id).unwrap().text, "测试词甲");
}

#[test]
fn key_store_drives_codec_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lexora.db");
    let ks = MemoryKeyStore::new();
    let open = |ks: &dyn KeyStore| {
        let root = keystore::load_or_create_local_root(ks).unwrap();
        SqliteStore::open(&path, codec(&keystore::records_key(&root).unwrap())).unwrap()
    };
    let id = sample(&mut open(&ks));
    let s = open(&ks);
    assert!(UserDictionary::from_snapshot(dev(), s.load().unwrap())
        .get(&id)
        .is_some());
}

#[test]
fn stale_connection_cannot_write_after_rekey() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lexora.db");
    let k1 = SecretKey::generate().unwrap();
    let mut first = SqliteStore::open(&path, codec(&k1)).unwrap();
    let mut second = SqliteStore::open(&path, codec(&k1)).unwrap();
    let id = sample(&mut first);
    first.rekey(codec(&SecretKey::generate().unwrap())).unwrap();
    let mut d = UserDictionary::new(dev());
    d.add(EntryKind::Word, "x", "测试词乙", EntrySource::User, 2)
        .unwrap();
    assert!(matches!(
        second.write(&d.take_batch()),
        Err(StorageError::StaleKey)
    ));
    assert!(matches!(
        second.rekey(codec(&k1)),
        Err(StorageError::StaleKey)
    ));
    assert!(matches!(second.load(), Err(StorageError::StaleKey)));
    assert!(matches!(
        second.purge(RecordKind::Entry, &[id.as_bytes()]),
        Err(StorageError::StaleKey)
    ));
}

#[test]
fn compact_reports_when_a_reader_blocks_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lexora.db");
    let mut s = SqliteStore::open(&path, Box::new(PlainCodec)).unwrap();
    sample(&mut s);
    // 另一个连接持有读事务，WAL 无法截断。
    let reader = rusqlite::Connection::open(&path).unwrap();
    reader
        .execute_batch("BEGIN; SELECT COUNT(*) FROM records;")
        .unwrap();
    let k = SecretKey::generate().unwrap();
    assert!(matches!(
        s.rekey(codec(&k)),
        Err(StorageError::CompactIncomplete)
    ));
    reader.execute_batch("COMMIT;").unwrap();
    drop(reader);
    s.compact().unwrap();
    drop(s);
    assert!(!file_contains(&path, "测试词甲"));
    SqliteStore::open(&path, codec(&k)).unwrap();
}

#[test]
fn concurrent_encrypted_writers_preserve_learned_entries() {
    use std::sync::Arc;
    use std::thread;

    let dir = tempfile::tempdir().unwrap();
    let path = Arc::new(dir.path().join("concurrent.db"));
    let key = Arc::new(SecretKey::generate().unwrap());
    // Initialize schema once so all threads share the same encrypted key_check.
    drop(SqliteStore::open(path.as_path(), codec(&key)).unwrap());

    let handles: Vec<_> = (0..4u8)
        .map(|tid| {
            let path = Arc::clone(&path);
            let key = Arc::clone(&key);
            thread::spawn(move || {
                let mut store = SqliteStore::open(path.as_path(), codec(&key)).unwrap();
                let mut d = UserDictionary::new(DeviceId::from_bytes([tid + 1; 16]));
                let t_ch = (b'a' + tid) as char;
                for i in 0..10u8 {
                    let i_ch = (b'a' + i) as char;
                    let code = format!("ce shi {t_ch}{i_ch}");
                    let text = format!("并发词{t_ch}{i_ch}");
                    let id = d
                        .add(
                            EntryKind::Word,
                            &code,
                            &text,
                            EntrySource::Learned,
                            100 + u64::from(i),
                        )
                        .unwrap();
                    let _ = d.record_use(&id);
                }
                let batch = d.take_batch();
                // Retry briefly if SQLite WAL write lock is contended across threads.
                let mut ok = false;
                for _ in 0..20 {
                    match store.write(&batch) {
                        Ok(()) => {
                            ok = true;
                            break;
                        }
                        Err(StorageError::Sqlite(_)) => {
                            thread::sleep(std::time::Duration::from_millis(15));
                        }
                        Err(other) => panic!("unexpected storage error: {other}"),
                    }
                }
                assert!(ok, "concurrent writer {tid} failed after retries");
            })
        })
        .collect();

    for h in handles {
        h.join().unwrap();
    }

    assert!(!file_contains(&path, "并发词"));
    let store = SqliteStore::open(path.as_path(), codec(&key)).unwrap();
    let snap = store.load().unwrap();
    assert_eq!(snap.entries.len(), 40);
}

#[test]
fn corrupted_encrypted_db_is_detected_without_overwriting() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("corrupt.db");
    let key = SecretKey::generate().unwrap();
    {
        let mut s = SqliteStore::open(&path, codec(&key)).unwrap();
        sample(&mut s);
    }
    // Corrupt raw file bytes on disk to simulate power loss / tampering.
    let mut raw = std::fs::read(&path).unwrap();
    assert!(raw.len() > 64);
    for b in &mut raw[0..32] {
        *b ^= 0xA5;
    }
    std::fs::write(&path, &raw).unwrap();

    let err = SqliteStore::open(&path, codec(&key)).unwrap_err();
    assert!(matches!(
        err,
        StorageError::Sqlite(_) | StorageError::Corrupt { .. }
    ));
    // Store must NEVER silently truncate or overwrite a corrupted DB file.
    assert_eq!(std::fs::read(&path).unwrap(), raw);
}

#[test]
fn clear_learned_entries_persists_tombstones_and_keeps_manual_words() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clear_learned.db");
    let key = SecretKey::generate().unwrap();
    let (manual_id, learned_id);
    {
        let mut s = SqliteStore::open(&path, codec(&key)).unwrap();
        let mut d = UserDictionary::new(dev());
        manual_id = d
            .add(
                EntryKind::Word,
                "zi ding yi",
                "自定义词",
                EntrySource::User,
                10,
            )
            .unwrap();
        learned_id = d
            .add(
                EntryKind::Word,
                "xue xi",
                "学习词",
                EntrySource::Learned,
                11,
            )
            .unwrap();
        d.record_use(&learned_id).unwrap();
        s.write(&d.take_batch()).unwrap();

        // Clear learned entry and persist tombstone.
        d.delete(&learned_id, 20).unwrap();
        s.write(&d.take_batch()).unwrap();
    }
    assert!(!file_contains(&path, "学习词"));
    assert!(!file_contains(&path, "自定义词"));

    let s = SqliteStore::open(&path, codec(&key)).unwrap();
    let d = UserDictionary::from_snapshot(dev(), s.load().unwrap());
    assert!(d.get(&manual_id).unwrap().is_live());
    assert!(!d.get(&learned_id).unwrap().is_live());
    assert!(d.lookup(EntryKind::Word, "xue xi").is_empty());
}
