use lexora_dictionary::*;

fn dev(b: u8) -> DeviceId {
    DeviceId::from_bytes([b; 16])
}

#[test]
fn lookup_orders_by_pin_weight_then_frequency() {
    let mut d = UserDictionary::new(dev(1));
    let a = d
        .add(EntryKind::Word, "shi", "是", EntrySource::User, 1)
        .unwrap();
    let b = d
        .add(EntryKind::Word, "shi", "时", EntrySource::User, 2)
        .unwrap();
    let c = d
        .add(EntryKind::Word, "shi", "事", EntrySource::User, 3)
        .unwrap();
    d.record_use(&b).unwrap();
    d.record_use(&b).unwrap();
    d.record_use(&a).unwrap();
    let texts = |d: &UserDictionary| {
        d.lookup(EntryKind::Word, "shi")
            .iter()
            .map(|e| e.text.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(texts(&d), ["时", "是", "事"]);
    d.set_weight_adjust(&c, 10, 4).unwrap();
    assert_eq!(texts(&d), ["事", "时", "是"]);
    d.set_pinned(&a, Some(0), 5).unwrap();
    assert_eq!(texts(&d), ["是", "事", "时"]);
    d.set_blocked(&b, true, 6).unwrap();
    assert_eq!(texts(&d), ["是", "事"]);
    assert_eq!(d.blocked_texts(EntryKind::Word, "shi"), ["时"]);
}

#[test]
fn re_adding_deleted_entry_restores_it() {
    let mut d = UserDictionary::new(dev(1));
    let id = d
        .add(EntryKind::Word, "ce shi", "测试", EntrySource::User, 1)
        .unwrap();
    d.delete(&id, 2).unwrap();
    assert!(d.lookup(EntryKind::Word, "ce shi").is_empty());
    assert_eq!(
        d.add(EntryKind::Word, "ce shi", "测试", EntrySource::User, 3)
            .unwrap(),
        id
    );
    assert_eq!(d.lookup(EntryKind::Word, "ce shi").len(), 1);
}

#[test]
fn disabled_category_hides_entries_deleted_category_does_not() {
    let mut d = UserDictionary::new(dev(1));
    let cat = d.upsert_category(PresetCategory::Medicine.id(), "医学", 1);
    let id = d
        .add(EntryKind::Word, "zhen duan", "诊断", EntrySource::User, 2)
        .unwrap();
    d.set_category(&id, Some(cat), 3).unwrap();
    let mut remote = d.categories().next().unwrap().clone();
    remote.enabled.set(false, Hlc::new(10, 0, dev(2)));
    d.merge_category(&remote, 10).unwrap();
    assert!(d.lookup(EntryKind::Word, "zhen duan").is_empty());
    d.delete_category(&cat, 20).unwrap();
    assert_eq!(d.lookup(EntryKind::Word, "zhen duan").len(), 1);
}

#[test]
fn remote_merge_and_tampered_id() {
    let mut a = UserDictionary::new(dev(1));
    let mut b = UserDictionary::new(dev(2));
    let id = a
        .add(EntryKind::Word, "ce shi", "测试", EntrySource::User, 1)
        .unwrap();
    a.record_use(&id).unwrap();
    let ea = a.get(&id).unwrap().clone();
    b.merge_entry(&ea, 5).unwrap();
    b.record_use(&id).unwrap();
    let eb = b.get(&id).unwrap().clone();
    a.merge_entry(&eb, 6).unwrap();
    a.merge_entry(&eb, 6).unwrap();
    assert_eq!(a.get(&id).unwrap().total_freq(), 2);

    let mut forged = ea.clone();
    forged.text = "侧视".into();
    assert_eq!(a.merge_entry(&forged, 7), Err(DictError::IdMismatch));
}

#[test]
fn far_future_remote_is_rejected() {
    let mut a = UserDictionary::new(dev(1));
    let e = Entry::new(
        EntryKind::Word,
        "wei lai",
        "未来",
        EntrySource::User,
        Hlc::new(MAX_FUTURE_SKEW_MS * 3, 0, dev(2)),
    )
    .unwrap();
    assert_eq!(a.merge_entry(&e, 1_000), Err(DictError::FutureTimestamp));
    assert!(a.is_empty());
}

#[test]
fn non_syncable_settings_are_ignored_on_merge() {
    let mut a = UserDictionary::new(dev(1));
    let s = Setting::new(
        "window.position",
        &serde_json::json!([10, 20]),
        Hlc::new(5, 0, dev(2)),
    );
    a.merge_setting(&s, 10).unwrap();
    assert!(a.setting("window.position").is_none());
}

#[test]
fn take_batch_and_requeue() {
    let mut d = UserDictionary::new(dev(1));
    d.add(EntryKind::Word, "ce shi", "测试", EntrySource::User, 1)
        .unwrap();
    let b = d.take_batch();
    assert_eq!(b.entries.len(), 1);
    assert!(b.last_hlc.is_some());
    assert!(!d.has_pending());
    d.requeue(&b);
    assert_eq!(d.take_batch().entries.len(), 1);
}

#[test]
fn outbound_tracks_local_edits_only_not_remote_merges() {
    let mut a = UserDictionary::new(dev(1));
    let mut b = UserDictionary::new(dev(2));
    let id = a
        .add(EntryKind::Word, "ce shi", "测试", EntrySource::User, 1)
        .unwrap();
    a.set_setting("theme", &serde_json::json!("dark"), 2);
    let cat = a.upsert_category(CategoryId::from_bytes([3; 16]), "分类", 3);
    assert!(a.has_outbound());
    let out = a.take_outbound();
    assert_eq!(
        (out.entries.len(), out.categories.len(), out.settings.len()),
        (1, 1, 1)
    );
    assert!(out.last_hlc.is_none());
    assert!(!a.has_outbound());
    assert!(a.has_pending(), "同步标记与写盘标记相互独立");

    // 远端合并要写盘，但不能再次进入同步队列（否则设备间往复广播）。
    for e in &out.entries {
        b.merge_entry(e, 10).unwrap();
    }
    b.merge_category(a.categories().find(|c| c.id == cat).unwrap(), 10)
        .unwrap();
    b.merge_setting(a.setting("theme").unwrap(), 10).unwrap();
    assert!(b.has_pending());
    assert!(!b.has_outbound());

    // 本地使用与编辑重新进入同步队列；失败后可交回。
    b.record_use(&id).unwrap();
    let out = b.take_outbound();
    assert_eq!(out.entries.len(), 1);
    b.requeue_outbound(&out);
    assert_eq!(b.take_outbound().entries.len(), 1);
}

#[test]
fn search_prefix_and_duplicates() {
    let mut d = UserDictionary::new(dev(1));
    d.add(EntryKind::Word, "zhong guo", "中国", EntrySource::User, 1)
        .unwrap();
    d.add(EntryKind::Word, "zhong wen", "中文", EntrySource::User, 2)
        .unwrap();
    d.add(EntryKind::Word, "zhong wen", "中闻", EntrySource::User, 3)
        .unwrap();
    d.add(EntryKind::Word, "zhongwen", "中文", EntrySource::User, 4)
        .unwrap();
    assert_eq!(d.lookup_prefix(EntryKind::Word, "zhong w", 10).len(), 2);
    assert_eq!(d.search("中文", 10).len(), 2);
    assert_eq!(d.search("guo", 10).len(), 1);
    let dups = d.duplicate_texts();
    assert_eq!(dups.len(), 1);
    assert_eq!(dups[0].len(), 2);
}
