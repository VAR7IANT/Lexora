//! 导入导出测试。所有词条为程序构造的虚构数据。

use lexora_dictionary::io::{self, Format};
use lexora_dictionary::*;

fn dict() -> UserDictionary {
    UserDictionary::new(DeviceId::from_bytes([3; 16]))
}

#[test]
fn txt_preview_reports_errors_and_duplicates() {
    let input = "# 注释\n输入法\tshu'ru'fa\t50\n输入法\tshu ru fa\n坏行没有拼音\n权重\tquan zhong\tabc\n数字\tshu3 zi\n\n测试\tce shi\n";
    let mut d = dict();
    d.add(EntryKind::Word, "ce shi", "测试", EntrySource::User, 1)
        .unwrap();
    let p = io::parse(Format::Txt, input, Some(&d)).unwrap();
    assert_eq!(p.items.len(), 1);
    assert_eq!(p.items[0].code, "shu ru fa");
    assert_eq!(p.items[0].weight, Some(50));
    assert_eq!(p.duplicates_in_file, vec![(3, 2)]);
    assert_eq!(p.existing, vec![8]);
    let lines: Vec<usize> = p.errors.iter().map(|e| e.line).collect();
    assert_eq!(lines, vec![4, 5, 6]);
}

#[test]
fn apply_adds_entries_with_categories_and_capped_weight() {
    let input = "text,code,weight,category,kind\n\"逗号,文本\",dou hao,99999,自定义,word\n周报模板,zb,,,phrase\n";
    let mut d = dict();
    let p = io::parse(Format::Csv, input, Some(&d)).unwrap();
    assert!(p.errors.is_empty(), "{:?}", p.errors);
    assert_eq!(io::apply(&p, &mut d, 100).unwrap(), 2);
    let e = d.lookup(EntryKind::Word, "dou hao")[0];
    assert_eq!(e.text, "逗号,文本");
    assert_eq!(e.source, EntrySource::Import);
    assert_eq!(e.total_freq(), u64::from(io::MAX_IMPORTED_FREQ));
    assert!(e.category.get().is_some());
    assert_eq!(d.lookup(EntryKind::Phrase, "zb")[0].text, "周报模板");
}

#[test]
fn applying_a_preview_twice_preserves_frequency_and_local_edits() {
    let mut d = dict();
    let p = io::parse(Format::Txt, "测试\tce shi\t30\n", None).unwrap();
    let id = p.items[0].id();
    assert_eq!(io::apply(&p, &mut d, 1).unwrap(), 1);
    d.set_weight_adjust(&id, -5, 2).unwrap();
    d.take_batch();

    assert_eq!(io::apply(&p, &mut d, 3).unwrap(), 0);
    let entry = d.get(&id).unwrap();
    assert_eq!(entry.total_freq(), 30);
    assert_eq!(*entry.weight_adjust.get(), -5);
    assert!(!d.has_pending());
}

#[test]
fn csv_quotes_and_errors() {
    let p = io::parse(Format::Csv, "code,text\n\"a\"\"b\",x\n", None).unwrap();
    assert_eq!(p.errors.len(), 1, "编码含引号应报错");
    let p = io::parse(Format::Csv, "text,code\n\"未闭合,abc\n", None).unwrap();
    assert_eq!(p.errors[0].reason, "引号未闭合");
    let p = io::parse(Format::Csv, "foo,bar\n", None).unwrap();
    assert_eq!(p.errors[0].line, 1);
    let p = io::parse(
        Format::Csv,
        "text,code,kind\n\"多行\n文本\",dh,phrase\n",
        None,
    )
    .unwrap();
    assert_eq!(p.items[0].text, "多行\n文本");
}

#[test]
fn rime_with_header_and_columns() {
    let input = "# 说明\n---\nname: test\nversion: \"1\"\ncolumns:\n  - code\n  - text\n...\nni hao\t你好\nxie xie\t谢谢\n";
    let p = io::parse(Format::Rime, input, None).unwrap();
    assert!(p.errors.is_empty());
    assert_eq!(
        p.items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(),
        ["你好", "谢谢"]
    );
    let bad = io::parse(Format::Rime, "---\nname: x\nni\t你\n", None).unwrap();
    assert_eq!(bad.items.len(), 0);
    assert_eq!(bad.errors.len(), 1);
}

#[test]
fn json_round_trip_preserves_fields() {
    let mut d = dict();
    let id = d
        .add(EntryKind::Word, "lin shi", "临时", EntrySource::User, 1)
        .unwrap();
    d.set_pinned(&id, Some(1), 2).unwrap();
    d.set_note(&id, "备注", 3).unwrap();
    d.set_weight_adjust(&id, -4, 3).unwrap();
    let cat = d.upsert_category(PresetCategory::Linux.id(), "Linux", 4);
    d.set_category(&id, Some(cat), 5).unwrap();
    let hidden = d
        .add(EntryKind::Word, "lin shi", "淋湿", EntrySource::User, 6)
        .unwrap();
    d.set_blocked(&hidden, true, 7).unwrap();
    let gone = d
        .add(EntryKind::Word, "shan chu", "删除", EntrySource::User, 8)
        .unwrap();
    d.delete(&gone, 9).unwrap();
    for _ in 0..3 {
        d.record_use(&id).unwrap();
    }

    let json = io::export_json(&d);
    assert!(!json.contains("删除"), "墓碑不导出");
    let mut d2 = dict();
    d2.upsert_category(PresetCategory::Linux.id(), "Linux", 1);
    let p = io::parse(Format::Json, &json, Some(&d2)).unwrap();
    assert!(p.errors.is_empty());
    io::apply(&p, &mut d2, 50).unwrap();
    let e = d2.get(&id).unwrap();
    assert_eq!(*e.pinned.get(), Some(1));
    assert_eq!(e.note.get(), "备注");
    assert_eq!(*e.weight_adjust.get(), -4);
    assert_eq!(*e.category.get(), Some(PresetCategory::Linux.id()));
    assert_eq!(e.total_freq(), 3);
    assert!(*d2.get(&hidden).unwrap().blocked.get());
}

#[test]
fn txt_csv_rime_exports_reimport() {
    let mut d = dict();
    d.add(EntryKind::Word, "zhong wen", "中文", EntrySource::User, 1)
        .unwrap();
    d.add(EntryKind::Word, "pin yin", "拼音", EntrySource::User, 2)
        .unwrap();
    d.add(
        EntryKind::Phrase,
        "dz",
        "多行\n地址模板",
        EntrySource::User,
        3,
    )
    .unwrap();
    for (fmt, text) in [
        (Format::Txt, io::export_txt(&d)),
        (Format::Csv, io::export_csv(&d)),
        (Format::Rime, io::export_rime(&d, "lexora_user")),
    ] {
        let p = io::parse(fmt, &text, None).unwrap();
        assert!(p.errors.is_empty(), "{fmt:?}: {:?}", p.errors);
        let expected = if fmt == Format::Csv { 3 } else { 2 };
        assert_eq!(p.items.len(), expected, "{fmt:?}");
    }
}

#[test]
fn rejects_wrong_json_format() {
    let p = io::parse(
        Format::Json,
        r#"{"format":"other","version":1,"entries":[]}"#,
        None,
    )
    .unwrap();
    assert_eq!(p.errors.len(), 1);
    let p = io::parse(Format::Json, "{oops", None).unwrap();
    assert_eq!(p.errors.len(), 1);
}

#[test]
fn word_with_tab_rejected() {
    let p = io::parse(Format::Csv, "text,code\n\"a\tb\",ab\n", None).unwrap();
    assert_eq!(p.errors.len(), 1);
}

#[test]
fn quoted_crlf_is_normalized() {
    let input = "text,code,kind\r\n\"两行\r\n文本\",lh,phrase\r\n";
    let p = io::parse(Format::Csv, input, None).unwrap();
    assert!(p.errors.is_empty(), "{:?}", p.errors);
    assert_eq!(p.items[0].text, "两行\n文本");
}

#[test]
fn hash_prefixed_words_skip_tab_formats_but_survive_json() {
    let mut d = dict();
    d.add(EntryKind::Word, "jing hao", "#井号", EntrySource::User, 1)
        .unwrap();
    assert!(!io::export_txt(&d).contains("井号"));
    assert!(!io::export_rime(&d, "x").contains("井号"));
    let p = io::parse(Format::Json, &io::export_json(&d), None).unwrap();
    assert_eq!(p.items[0].text, "#井号");
}
