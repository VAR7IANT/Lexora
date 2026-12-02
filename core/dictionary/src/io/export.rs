//! 导出。只导出未删除词条；黑名单只出现在 JSON 中。
//! JSON 只导出总词频，不导出按设备的词频明细。

use super::csv::escape;
use super::JsonEntry;
use crate::{Entry, EntryKind, UserDictionary};

/// TXT 与 Rime 中以 `#` 开头的行是注释，这类词条只能通过 CSV / JSON 导出。
fn live_words(dict: &UserDictionary) -> impl Iterator<Item = &Entry> {
    dict.entries()
        .filter(|e| e.is_candidate() && e.kind == EntryKind::Word && !e.text.starts_with('#'))
}

fn freq_u32(e: &Entry) -> u32 {
    u32::try_from(e.total_freq()).unwrap_or(u32::MAX)
}

/// TXT：`词<TAB>拼音<TAB>词频`（只含普通词）。
pub fn export_txt(dict: &UserDictionary) -> String {
    let mut s = String::from("# Lexora 个人词库导出（TXT）\n");
    for e in live_words(dict) {
        s.push_str(&format!("{}\t{}\t{}\n", e.text, e.code, freq_u32(e)));
    }
    s
}

/// CSV：`text,code,weight,category,kind`。
pub fn export_csv(dict: &UserDictionary) -> String {
    let mut s = String::from("text,code,weight,category,kind\r\n");
    for e in dict.entries().filter(|e| e.is_candidate()) {
        let cat = category_name(dict, e).unwrap_or_default();
        s.push_str(&format!(
            "{},{},{},{},{}\r\n",
            escape(&e.text),
            escape(&e.code),
            freq_u32(e),
            escape(&cat),
            e.kind.as_str()
        ));
    }
    s
}

/// Lexora 原生 JSON。
pub fn export_json(dict: &UserDictionary) -> String {
    let entries: Vec<JsonEntry> = dict
        .entries()
        .filter(|e| e.is_live())
        .map(|e| JsonEntry {
            text: e.text.clone(),
            code: e.code.clone(),
            kind: e.kind,
            weight: Some(freq_u32(e)).filter(|w| *w > 0),
            category: category_name(dict, e),
            pinned: *e.pinned.get(),
            weight_adjust: Some(*e.weight_adjust.get()).filter(|w| *w != 0),
            blocked: *e.blocked.get(),
            note: Some(e.note.get().clone()).filter(|n| !n.is_empty()),
        })
        .collect();
    let v = serde_json::json!({ "format": "lexora-dict", "version": 1, "entries": entries });
    serde_json::to_string_pretty(&v).expect("JSON 序列化不会失败")
}

/// Rime `*.dict.yaml`（只含普通词）。`name` 应与文件名 `<name>.dict.yaml` 一致。
pub fn export_rime(dict: &UserDictionary, name: &str) -> String {
    let safe: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    let mut s = format!(
        "# Rime dictionary\n# encoding: utf-8\n# 由 Lexora 导出\n---\nname: {}\nversion: \"1\"\nsort: by_weight\ncolumns:\n  - text\n  - code\n  - weight\n...\n",
        if safe.is_empty() { "lexora_user" } else { &safe }
    );
    for e in live_words(dict) {
        s.push_str(&format!("{}\t{}\t{}\n", e.text, e.code, freq_u32(e)));
    }
    s
}

fn category_name(dict: &UserDictionary, e: &Entry) -> Option<String> {
    let id = (*e.category.get())?;
    dict.categories()
        .find(|c| c.id == id && !*c.deleted.get())
        .map(|c| c.name.get().clone())
}
