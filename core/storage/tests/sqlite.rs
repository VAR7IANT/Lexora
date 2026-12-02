//! SQLite 持久化测试。所有词条都是程序构造的虚构数据。

use lexora_dictionary::*;
use lexora_storage::*;

fn dev() -> DeviceId {
    DeviceId::from_bytes([7; 16])
}

fn open(path: &std::path::Path) -> SqliteStore {
    SqliteStore::open(path, Box::new(PlainCodec)).unwrap()
}

#[test]
fn dictionary_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lexora.db");
    let (id, last);
    {
        let mut store = open(&path);
        let mut d = UserDictionary::new(dev());
        id = d
            .add(
                EntryKind::Word,
                "shu ru fa",
                "输入法",
                EntrySource::User,
                1_000,
            )
            .unwrap();
        d.add(
            EntryKind::Phrase,
            "qbz",
            "{date} 周报",
            EntrySource::User,
            1_001,
        )
        .unwrap();
        d.record_use(&id).unwrap();
        d.set_pinned(&id, Some(0), 1_002).unwrap();
        let cat = d.upsert_category(PresetCategory::Computing.id(), "计算机", 1_003);
        d.set_category(&id, Some(cat), 1_004).unwrap();
        d.set_setting("input.candidate_count", &serde_json::json!(7), 1_005);
        let b = d.take_batch();
        store.write(&b).unwrap();
        assert!(!d.has_pending());
        last = b.last_hlc.unwrap();
    }
    let store = open(&path);
    let snap = store.load().unwrap();
    assert_eq!(snap.last_hlc, Some(last));
    let mut d = UserDictionary::from_snapshot(dev(), snap);
    assert_eq!(d.len(), 2);
    let e = d.get(&id).unwrap();
    assert_eq!(e.total_freq(), 1);
    assert_eq!(*e.pinned.get(), Some(0));
    assert_eq!(d.lookup(EntryKind::Phrase, "qbz")[0].text, "{date} 周报");
    assert_eq!(
        d.setting("input.candidate_count").unwrap().json(),
        Some(serde_json::json!(7))
    );
    // 重启后即使墙钟回拨，时间戳仍然单调。
    d.delete(&id, 1).unwrap();
    let b = d.take_batch();
    assert!(b.last_hlc.unwrap() > last);
}

#[test]
fn deleted_entries_persist_as_tombstones() {
    let mut store = SqliteStore::open_in_memory(Box::new(PlainCodec)).unwrap();
    let mut d = UserDictionary::new(dev());
    let id = d
        .add(EntryKind::Word, "ce shi", "测试", EntrySource::User, 10)
        .unwrap();
    d.delete(&id, 20).unwrap();
    store.write(&d.take_batch()).unwrap();
    let d2 = UserDictionary::from_snapshot(dev(), store.load().unwrap());
    assert!(!d2.get(&id).unwrap().is_live());
    assert!(d2.lookup(EntryKind::Word, "ce shi").is_empty());
    assert_eq!(store.count(RecordKind::Entry).unwrap(), 1);
}

#[test]
fn rewrite_overwrites_instead_of_duplicating() {
    let mut store = SqliteStore::open_in_memory(Box::new(PlainCodec)).unwrap();
    let mut d = UserDictionary::new(dev());
    let id = d
        .add(EntryKind::Word, "ce shi", "测试", EntrySource::User, 10)
        .unwrap();
    for _ in 0..5 {
        d.record_use(&id).unwrap();
        store.write(&d.take_batch()).unwrap();
    }
    assert_eq!(store.count(RecordKind::Entry).unwrap(), 1);
    assert_eq!(store.load().unwrap().entries[0].total_freq(), 5);
}

#[test]
fn many_entries_round_trip() {
    let mut store = SqliteStore::open_in_memory(Box::new(PlainCodec)).unwrap();
    let mut d = UserDictionary::new(dev());
    let syllables = ["ba", "ma", "ta", "la", "ka", "ha", "sa", "na"];
    let mut n = 0;
    for a in syllables {
        for b in syllables {
            for c in syllables {
                let code = format!("{a} {b} {c}");
                d.add(
                    EntryKind::Word,
                    &code,
                    &format!("词{n}"),
                    EntrySource::Import,
                    100 + n,
                )
                .unwrap();
                n += 1;
            }
        }
    }
    store.write(&d.take_batch()).unwrap();
    let back = UserDictionary::from_snapshot(dev(), store.load().unwrap());
    assert_eq!(back.len(), 512);
    assert_eq!(back.lookup_prefix(EntryKind::Word, "ba ma", 100).len(), 8);
}

#[test]
fn codec_mismatch_is_rejected() {
    #[derive(Debug)]
    struct Other;
    impl RecordCodec for Other {
        fn id(&self) -> &'static str {
            "other"
        }
        fn seal(
            &self,
            _: RecordKind,
            _: &[u8],
            p: &[u8],
        ) -> Result<(Vec<u8>, Vec<u8>), StorageError> {
            Ok((vec![], p.to_vec()))
        }
        fn open(
            &self,
            _: RecordKind,
            _: &[u8],
            _: &[u8],
            b: &[u8],
        ) -> Result<Vec<u8>, StorageError> {
            Ok(b.to_vec())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.db");
    drop(open(&path));
    let err = SqliteStore::open(&path, Box::new(Other)).unwrap_err();
    assert!(matches!(err, StorageError::CodecMismatch { .. }));
}

#[test]
fn future_schema_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.db");
    drop(open(&path));
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.pragma_update(None, "user_version", 99).unwrap();
    }
    let err = SqliteStore::open(&path, Box::new(PlainCodec)).unwrap_err();
    assert!(matches!(err, StorageError::FutureSchema { found: 99, .. }));
}

#[test]
fn corrupted_record_is_reported_without_content() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.db");
    {
        let mut s = open(&path);
        let mut d = UserDictionary::new(dev());
        d.add(EntryKind::Word, "ce shi", "测试", EntrySource::User, 1)
            .unwrap();
        s.write(&d.take_batch()).unwrap();
    }
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute("UPDATE records SET body = x'00ff' WHERE kind = 'entry'", [])
            .unwrap();
    }
    let err = open(&path).load().unwrap_err();
    assert!(matches!(err, StorageError::Corrupt { kind: "entry" }));
    assert!(!err.to_string().contains("测试"));
}

#[test]
fn tampered_entry_id_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.db");
    {
        let mut s = open(&path);
        let mut d = UserDictionary::new(dev());
        d.add(EntryKind::Word, "ce shi", "测试", EntrySource::User, 1)
            .unwrap();
        s.write(&d.take_batch()).unwrap();
    }
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        let body: Vec<u8> = c
            .query_row("SELECT body FROM records WHERE kind='entry'", [], |r| {
                r.get(0)
            })
            .unwrap();
        let swapped = String::from_utf8(body).unwrap().replace("测试", "侧视");
        c.execute(
            "UPDATE records SET body = ?1 WHERE kind = 'entry'",
            [swapped.into_bytes()],
        )
        .unwrap();
    }
    assert!(matches!(
        open(&path).load().unwrap_err(),
        StorageError::Corrupt { kind: "entry" }
    ));
}

#[test]
fn storage_keys_must_agree_with_record_payloads() {
    let dir = tempfile::tempdir().unwrap();
    for kind in ["entry", "category", "setting"] {
        let path = dir.path().join(kind);
        let mut store = open(&path);
        let mut d = UserDictionary::new(dev());
        d.add(EntryKind::Word, "ce shi", "测试", EntrySource::User, 1)
            .unwrap();
        d.upsert_category(PresetCategory::Computing.id(), "计算机", 2);
        d.set_setting("input.candidate_count", &serde_json::json!(7), 3);
        store.write(&d.take_batch()).unwrap();

        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute("UPDATE records SET id = x'ff' WHERE kind = ?1", [kind])
            .unwrap();
        assert!(matches!(
            store.load(),
            Err(StorageError::Corrupt { kind: found }) if found == kind
        ));
    }
}

#[test]
fn codec_id_from_disk_is_never_echoed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lexora.db");
    drop(open(&path));
    let conn = rusqlite::Connection::open(&path).unwrap();
    let data = "用于模拟敏感信息的文本";
    conn.execute("UPDATE info SET value = ?1 WHERE key = 'codec'", [data])
        .unwrap();
    let error = SqliteStore::open(&path, Box::new(PlainCodec)).unwrap_err();
    assert!(matches!(error, StorageError::CodecMismatch { .. }));
    assert!(!format!("{error} {error:?}").contains(data));
}
