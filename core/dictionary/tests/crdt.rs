//! 同步合并语义测试（同步协议 §12 中与数据模型相关的场景）。
//! 所有数据都是程序内构造的虚构词条。

use lexora_dictionary::*;

fn dev(b: u8) -> DeviceId {
    DeviceId::from_bytes([b; 16])
}

fn base(ts: Hlc) -> Entry {
    Entry::new(EntryKind::Word, "ce shi", "测试", EntrySource::User, ts).unwrap()
}

fn merged(a: &Entry, b: &Entry) -> Entry {
    let mut x = a.clone();
    x.merge(b).unwrap();
    x
}

#[test]
fn same_word_added_on_two_devices_gets_same_id() {
    let a = Entry::new(
        EntryKind::Word,
        "Ce'Shi",
        "测试",
        EntrySource::User,
        Hlc::new(1, 0, dev(1)),
    )
    .unwrap();
    let b = Entry::new(
        EntryKind::Word,
        "ce shi",
        "测试",
        EntrySource::Import,
        Hlc::new(2, 0, dev(2)),
    )
    .unwrap();
    assert_eq!(a.id, b.id);
    let m = merged(&a, &b);
    assert_eq!(m.source, EntrySource::User, "首次写入字段取较早创建者");
    assert_eq!(m, merged(&b, &a));
}

#[test]
fn concurrent_edits_to_different_fields_both_survive() {
    let mut a = base(Hlc::new(1, 0, dev(1)));
    let mut b = a.clone();
    a.pinned.set(Some(0), Hlc::new(10, 0, dev(1)));
    b.note.set("备注".into(), Hlc::new(11, 0, dev(2)));
    let m = merged(&a, &b);
    assert_eq!(*m.pinned.get(), Some(0));
    assert_eq!(m.note.get(), "备注");
    assert_eq!(m, merged(&b, &a));
}

#[test]
fn concurrent_edits_to_same_field_converge() {
    let mut a = base(Hlc::new(1, 0, dev(1)));
    let mut b = a.clone();
    a.weight_adjust.set(5, Hlc::new(10, 0, dev(1)));
    b.weight_adjust.set(-3, Hlc::new(10, 0, dev(2)));
    let ab = merged(&a, &b);
    assert_eq!(ab, merged(&b, &a));
    assert_eq!(*ab.weight_adjust.get(), -3, "同一毫秒由设备 ID 决胜");
}

#[test]
fn concurrent_frequency_increments_add_up_without_inflation() {
    let mut a = base(Hlc::new(1, 0, dev(1)));
    let mut b = a.clone();
    for _ in 0..3 {
        a.record_use(dev(1));
    }
    for _ in 0..4 {
        b.record_use(dev(2));
    }
    let mut m = merged(&a, &b);
    assert_eq!(m.total_freq(), 7);
    // 重复投递同一状态多次，词频不变。
    for _ in 0..5 {
        m.merge(&a).unwrap();
        m.merge(&b).unwrap();
    }
    assert_eq!(m.total_freq(), 7);
}

#[test]
fn delete_on_one_device_edit_on_other_does_not_resurrect() {
    let a0 = base(Hlc::new(1, 0, dev(1)));
    let mut a = a0.clone();
    let mut b = a0.clone();
    // 设备 B 在删除之后才修改分类（时间戳更新），仍然不会清除墓碑。
    a.delete(Hlc::new(10, 0, dev(1)));
    b.category
        .set(Some(PresetCategory::Linux.id()), Hlc::new(20, 0, dev(2)));
    let m = merged(&a, &b);
    assert!(!m.is_live());
    assert_eq!(*m.category.get(), Some(PresetCategory::Linux.id()));
}

#[test]
fn old_offline_device_cannot_undo_delete() {
    let old = base(Hlc::new(1, 0, dev(2)));
    let mut current = old.clone();
    current.delete(Hlc::new(50, 0, dev(1)));
    let mut stale = old.clone();
    stale
        .note
        .set("离线期间的修改".into(), Hlc::new(30, 0, dev(2)));
    let m = merged(&current, &stale);
    assert!(!m.is_live());
}

#[test]
fn explicit_restore_after_delete_wins() {
    let mut e = base(Hlc::new(1, 0, dev(1)));
    e.delete(Hlc::new(10, 0, dev(1)));
    let mut other = e.clone();
    other.restore(Hlc::new(20, 0, dev(2)));
    assert!(merged(&e, &other).is_live());
}

#[test]
fn merge_is_associative() {
    let e = base(Hlc::new(1, 0, dev(1)));
    let mut a = e.clone();
    let mut b = e.clone();
    let mut c = e.clone();
    a.blocked.set(true, Hlc::new(5, 0, dev(1)));
    b.record_use(dev(2));
    c.delete(Hlc::new(7, 0, dev(3)));
    c.record_use(dev(3));
    let left = merged(&merged(&a, &b), &c);
    let right = merged(&a, &merged(&b, &c));
    assert_eq!(left, right);
}

#[test]
fn merging_different_entries_is_rejected() {
    let a = base(Hlc::new(1, 0, dev(1)));
    let b = Entry::new(
        EntryKind::Word,
        "ce shi",
        "侧视",
        EntrySource::User,
        Hlc::new(1, 0, dev(1)),
    )
    .unwrap();
    let mut x = a.clone();
    assert_eq!(x.merge(&b), Err(DictError::IdMismatch));
    assert_eq!(x, a);
}

#[test]
fn memory_store_round_trip() {
    let mut s = MemoryStore::default();
    let e = base(Hlc::new(1, 0, dev(1)));
    let cat = Category::preset(PresetCategory::Programming, Hlc::new(1, 0, dev(1)));
    s.write(&Batch {
        entries: vec![e.clone()],
        categories: vec![cat.clone()],
        settings: vec![],
        last_hlc: Some(e.created),
    })
    .unwrap();
    let snap = s.load().unwrap();
    assert_eq!(snap.entries, vec![e]);
    assert_eq!(snap.categories, vec![cat]);
}

#[test]
fn entry_serde_round_trip() {
    let mut e = base(Hlc::new(1, 0, dev(1)));
    e.record_use(dev(1));
    let json = serde_json::to_string(&e).unwrap();
    assert_eq!(serde_json::from_str::<Entry>(&json).unwrap(), e);
}

#[test]
fn independent_creation_does_not_reset_explicit_edits() {
    // 设备 A 创建并拉黑、置顶、加备注；离线的设备 B 之后独立创建同一词条。
    let mut a = base(Hlc::new(1, 0, dev(1)));
    a.blocked.set(true, Hlc::new(2, 0, dev(1)));
    a.pinned.set(Some(0), Hlc::new(2, 1, dev(1)));
    a.note.set("备注".into(), Hlc::new(2, 2, dev(1)));
    a.category
        .set(Some(PresetCategory::Law.id()), Hlc::new(2, 3, dev(1)));
    let b = base(Hlc::new(3, 0, dev(2)));
    for m in [merged(&a, &b), merged(&b, &a)] {
        assert!(*m.blocked.get());
        assert_eq!(*m.pinned.get(), Some(0));
        assert_eq!(m.note.get(), "备注");
        assert_eq!(*m.category.get(), Some(PresetCategory::Law.id()));
        assert_eq!(m.created, Hlc::new(1, 0, dev(1)));
    }
}

#[test]
fn independent_preset_category_creation_keeps_edits() {
    let mut a = Category::preset(PresetCategory::Gaming, Hlc::new(1, 0, dev(1)));
    a.enabled.set(false, Hlc::new(2, 0, dev(1)));
    a.priority.set(5, Hlc::new(2, 1, dev(1)));
    let b = Category::preset(PresetCategory::Gaming, Hlc::new(9, 0, dev(2)));
    let mut m = b.clone();
    m.merge(&a).unwrap();
    assert!(!*m.enabled.get());
    assert_eq!(*m.priority.get(), 5);
}
