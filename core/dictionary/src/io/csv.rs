//! RFC 4180 CSV 解析（无第三方依赖）。表头：`text,code,weight,category,kind`。

use super::{ImportIssue, RawRow};
use crate::EntryKind;

/// 把整个输入拆成记录；引号内允许逗号、换行和 `""` 转义。返回 `(起始行号, 字段)`。
pub(crate) fn records(input: &str) -> Result<Vec<(usize, Vec<String>)>, usize> {
    let mut out = Vec::new();
    let mut field = String::new();
    let mut row = Vec::new();
    let mut in_quotes = false;
    let mut line = 1;
    let mut row_start = 1;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match (in_quotes, c) {
            (true, '"') => {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            }
            // 引号内的 CRLF 规范化为 LF。
            (true, '\r') if chars.peek() == Some(&'\n') => {}
            (true, '\n') => {
                line += 1;
                field.push('\n');
            }
            (true, c) => field.push(c),
            (false, '"') if field.is_empty() => in_quotes = true,
            (false, ',') => row.push(std::mem::take(&mut field)),
            (false, '\r') => {}
            (false, '\n') => {
                row.push(std::mem::take(&mut field));
                out.push((row_start, std::mem::take(&mut row)));
                line += 1;
                row_start = line;
            }
            (false, c) => field.push(c),
        }
    }
    if in_quotes {
        return Err(row_start);
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        out.push((row_start, row));
    }
    Ok(out)
}

pub(crate) fn parse(input: &str, errors: &mut Vec<ImportIssue>) -> Vec<RawRow> {
    let recs = match records(input.trim_start_matches('\u{feff}')) {
        Ok(r) => r,
        Err(line) => {
            errors.push(ImportIssue {
                line,
                reason: "引号未闭合".into(),
            });
            return Vec::new();
        }
    };
    let mut iter = recs.into_iter();
    let Some((_, header)) = iter.next() else {
        return Vec::new();
    };
    let col = |name: &str| {
        header
            .iter()
            .position(|h| h.trim().eq_ignore_ascii_case(name))
    };
    let (Some(ti), Some(ci)) = (col("text"), col("code")) else {
        errors.push(ImportIssue {
            line: 1,
            reason: "表头必须包含 text 与 code 列".into(),
        });
        return Vec::new();
    };
    let (wi, gi, ki) = (col("weight"), col("category"), col("kind"));
    let mut rows = Vec::new();
    for (line, rec) in iter {
        if rec.iter().all(|f| f.trim().is_empty()) {
            continue;
        }
        let get = |i: Option<usize>| {
            i.and_then(|i| rec.get(i))
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
        };
        let weight = match get(wi).map(str::parse::<u32>) {
            None => None,
            Some(Ok(w)) => Some(w),
            Some(Err(_)) => {
                errors.push(ImportIssue {
                    line,
                    reason: "权重不是非负整数".into(),
                });
                continue;
            }
        };
        let kind = match get(ki) {
            None | Some("word") => EntryKind::Word,
            Some("phrase") => EntryKind::Phrase,
            Some(_) => {
                errors.push(ImportIssue {
                    line,
                    reason: "kind 只能是 word 或 phrase".into(),
                });
                continue;
            }
        };
        let (Some(text), Some(code)) = (rec.get(ti), rec.get(ci)) else {
            errors.push(ImportIssue {
                line,
                reason: "缺少 text 或 code".into(),
            });
            continue;
        };
        let mut row = RawRow::simple(line, kind, code.clone(), text.clone(), weight);
        row.category = get(gi).map(str::to_string);
        rows.push(row);
    }
    rows
}

/// CSV 字段转义。
pub(crate) fn escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}
