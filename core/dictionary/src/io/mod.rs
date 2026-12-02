//! 词库导入导出（`docs/dictionary-model.md` §5）。
//!
//! 导入分两步：[`parse`] 生成预览（解析结果、文件内重复、与现有词库重复、错误条目），
//! 用户确认后由 [`apply`] 写入。解析是纯函数，可在后台线程分批执行，不阻塞输入。

mod csv;
mod export;
mod rime;

use serde::{Deserialize, Serialize};

use crate::{
    normalize_code, normalize_text, Entry, EntryId, EntryKind, EntrySource, UserDictionary,
};

pub use export::{export_csv, export_json, export_rime, export_txt};

/// 单次导入文件大小上限（字节）。
pub const MAX_IMPORT_BYTES: usize = 64 * 1024 * 1024;
/// 单次导入条目上限。
pub const MAX_IMPORT_ENTRIES: usize = 2_000_000;

/// 支持的格式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// 每行 `词<TAB>拼音<TAB>权重(可选)`，`#` 开头为注释。
    Txt,
    /// RFC 4180，表头 `text,code,weight,category,kind`。
    Csv,
    /// Lexora 原生 JSON。
    Json,
    /// Rime `*.dict.yaml`。
    Rime,
}

/// 预览中的一条有效记录。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportItem {
    pub line: usize,
    pub kind: EntryKind,
    pub code: String,
    pub text: String,
    pub weight: Option<u32>,
    pub category: Option<String>,
    #[serde(default)]
    pub pinned: Option<u16>,
    #[serde(default)]
    pub weight_adjust: Option<i32>,
    #[serde(default)]
    pub blocked: bool,
    #[serde(default)]
    pub note: Option<String>,
}

impl ImportItem {
    pub fn id(&self) -> EntryId {
        Entry::compute_id(self.kind, &self.code, &self.text)
    }
}

/// 错误条目：行号 + 原因（不回显内容，便于安全地记录诊断）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportIssue {
    pub line: usize,
    pub reason: String,
}

/// 导入预览。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPreview {
    /// 将要新增的记录。
    pub items: Vec<ImportItem>,
    /// 与文件中更早的行重复：`(当前行, 首次出现的行)`。
    pub duplicates_in_file: Vec<(usize, usize)>,
    /// 与现有词库（未删除词条）重复的行号。
    pub existing: Vec<usize>,
    pub errors: Vec<ImportIssue>,
}

/// 原始解析结果（格式相关），再统一规范化。
pub(crate) struct RawRow {
    pub line: usize,
    pub kind: EntryKind,
    pub code: String,
    pub text: String,
    pub weight: Option<u32>,
    pub category: Option<String>,
    pub pinned: Option<u16>,
    pub weight_adjust: Option<i32>,
    pub blocked: bool,
    pub note: Option<String>,
}

impl RawRow {
    pub fn simple(
        line: usize,
        kind: EntryKind,
        code: String,
        text: String,
        weight: Option<u32>,
    ) -> Self {
        Self {
            line,
            kind,
            code,
            text,
            weight,
            category: None,
            pinned: None,
            weight_adjust: None,
            blocked: false,
            note: None,
        }
    }
}

/// 导入时把文件中的权重换算为本设备的初始词频，上限避免压过用户真实使用习惯。
pub const MAX_IMPORTED_FREQ: u32 = 10_000;

/// 解析文件，生成预览。`existing` 用于标记与现有词库重复的条目。
pub fn parse(
    format: Format,
    input: &str,
    existing: Option<&UserDictionary>,
) -> Result<ImportPreview, crate::DictError> {
    if input.len() > MAX_IMPORT_BYTES {
        return Err(crate::DictError::ImportTooLarge);
    }
    let mut preview = ImportPreview::default();
    let rows = match format {
        Format::Txt => parse_txt(input, &mut preview.errors),
        Format::Csv => csv::parse(input, &mut preview.errors),
        Format::Json => parse_json(input, &mut preview.errors),
        Format::Rime => rime::parse(input, &mut preview.errors),
    };
    let mut seen: std::collections::HashMap<EntryId, usize> = std::collections::HashMap::new();
    for row in rows {
        if preview.items.len() >= MAX_IMPORT_ENTRIES {
            preview.errors.push(ImportIssue {
                line: row.line,
                reason: "超过单次导入条目上限".into(),
            });
            continue;
        }
        let code = match normalize_code(row.kind, &row.code) {
            Ok(c) => c,
            Err(e) => {
                preview.errors.push(ImportIssue {
                    line: row.line,
                    reason: format!("编码无效：{e}"),
                });
                continue;
            }
        };
        let text = match normalize_text(&row.text) {
            Ok(t) => t,
            Err(e) => {
                preview.errors.push(ImportIssue {
                    line: row.line,
                    reason: format!("文本无效：{e}"),
                });
                continue;
            }
        };
        if row.kind == EntryKind::Word && text.contains(['\n', '\t']) {
            preview.errors.push(ImportIssue {
                line: row.line,
                reason: "普通词不能包含换行或制表符".into(),
            });
            continue;
        }
        let item = ImportItem {
            line: row.line,
            kind: row.kind,
            code,
            text,
            weight: row.weight,
            category: row.category,
            pinned: row.pinned,
            weight_adjust: row.weight_adjust,
            blocked: row.blocked,
            note: row.note,
        };
        let id = item.id();
        if let Some(first) = seen.get(&id) {
            preview.duplicates_in_file.push((item.line, *first));
            continue;
        }
        seen.insert(id, item.line);
        if existing
            .and_then(|d| d.get(&id))
            .is_some_and(|e| e.is_live())
        {
            preview.existing.push(item.line);
            continue;
        }
        preview.items.push(item);
    }
    Ok(preview)
}

/// 把预览中的条目写入词库。分类按名称匹配，不存在则新建。返回新增数量。
pub fn apply(
    preview: &ImportPreview,
    dict: &mut UserDictionary,
    wall_ms: u64,
) -> Result<usize, crate::DictError> {
    let mut added = 0;
    let mut cats: std::collections::HashMap<String, crate::CategoryId> = dict
        .categories()
        .filter(|c| !*c.deleted.get())
        .map(|c| (c.name.get().clone(), c.id))
        .collect();
    for item in &preview.items {
        let id = dict.add(
            item.kind,
            &item.code,
            &item.text,
            EntrySource::Import,
            wall_ms,
        )?;
        if let Some(name) = item
            .category
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
        {
            let cat = match cats.get(name) {
                Some(c) => *c,
                None => {
                    let c = dict.upsert_category(
                        crate::CategoryId::from_bytes(new_category_id(
                            dict.device(),
                            name,
                            wall_ms,
                        )),
                        name,
                        wall_ms,
                    );
                    cats.insert(name.to_string(), c);
                    c
                }
            };
            dict.set_category(&id, Some(cat), wall_ms)?;
        }
        if let Some(p) = item.pinned {
            dict.set_pinned(&id, Some(p), wall_ms)?;
        }
        if let Some(w) = item.weight_adjust {
            dict.set_weight_adjust(&id, w, wall_ms)?;
        }
        if item.blocked {
            dict.set_blocked(&id, true, wall_ms)?;
        }
        if let Some(n) = &item.note {
            dict.set_note(&id, n, wall_ms)?;
        }
        if let Some(w) = item.weight {
            dict.add_imported_freq(&id, u64::from(w.min(MAX_IMPORTED_FREQ)))?;
        }
        added += 1;
    }
    Ok(added)
}

/// 新分类 ID：对 (设备, 名称, 时间) 求哈希。分类 ID 只需全局唯一，不需要保密。
fn new_category_id(device: crate::DeviceId, name: &str, wall_ms: u64) -> [u8; 16] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"lexora/category-new/v1");
    h.update(device.as_bytes());
    h.update([0u8]);
    h.update(name.as_bytes());
    h.update(wall_ms.to_be_bytes());
    let d = h.finalize();
    let mut id = [0u8; 16];
    id.copy_from_slice(&d[..16]);
    id
}

fn parse_txt(input: &str, errors: &mut Vec<ImportIssue>) -> Vec<RawRow> {
    let mut rows = Vec::new();
    for (i, line) in input.lines().enumerate() {
        let n = i + 1;
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 2 {
            errors.push(ImportIssue {
                line: n,
                reason: "缺少拼音列（应以 TAB 分隔）".into(),
            });
            continue;
        }
        let weight = match cols.get(2).map(|w| w.trim()).filter(|w| !w.is_empty()) {
            None => None,
            Some(w) => match w.parse::<u32>() {
                Ok(v) => Some(v),
                Err(_) => {
                    errors.push(ImportIssue {
                        line: n,
                        reason: "权重不是非负整数".into(),
                    });
                    continue;
                }
            },
        };
        rows.push(RawRow::simple(
            n,
            EntryKind::Word,
            cols[1].to_string(),
            cols[0].to_string(),
            weight,
        ));
    }
    rows
}

#[derive(Deserialize)]
struct JsonFile {
    format: String,
    version: u32,
    entries: Vec<JsonEntry>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct JsonEntry {
    pub text: String,
    pub code: String,
    #[serde(default = "default_kind")]
    pub kind: EntryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight_adjust: Option<i32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn default_kind() -> EntryKind {
    EntryKind::Word
}

fn parse_json(input: &str, errors: &mut Vec<ImportIssue>) -> Vec<RawRow> {
    let file: JsonFile = match serde_json::from_str(input) {
        Ok(f) => f,
        Err(e) => {
            errors.push(ImportIssue {
                line: e.line(),
                reason: "JSON 格式错误".into(),
            });
            return Vec::new();
        }
    };
    if file.format != "lexora-dict" || file.version != 1 {
        errors.push(ImportIssue {
            line: 0,
            reason: "不是受支持的 Lexora 词库文件（format/version）".into(),
        });
        return Vec::new();
    }
    file.entries
        .into_iter()
        .enumerate()
        .map(|(i, e)| RawRow {
            line: i + 1,
            kind: e.kind,
            code: e.code,
            text: e.text,
            weight: e.weight,
            category: e.category,
            pinned: e.pinned,
            weight_adjust: e.weight_adjust,
            blocked: e.blocked,
            note: e.note.filter(|n| !n.is_empty()),
        })
        .collect()
}
