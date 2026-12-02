//! Rime `*.dict.yaml`：YAML 头（`---` 至 `...`）+ `词<TAB>编码<TAB>权重`。
//! 只解析头部中的 `columns` 声明，其余头部字段忽略。

use super::{ImportIssue, RawRow};
use crate::EntryKind;

pub(crate) fn parse(input: &str, errors: &mut Vec<ImportIssue>) -> Vec<RawRow> {
    let lines: Vec<&str> = input.lines().collect();
    let mut columns = vec!["text".to_string(), "code".to_string(), "weight".to_string()];
    let mut body_start = 0;
    // YAML 头之前允许注释和空行。
    let header_at = lines.iter().position(|l| {
        let t = l.trim();
        !(t.is_empty() || t.starts_with('#'))
    });
    if let Some(h) = header_at.filter(|h| lines[*h].trim() == "---") {
        let mut in_columns = false;
        let mut declared = Vec::new();
        let mut end = None;
        for (i, l) in lines.iter().enumerate().skip(h + 1) {
            let t = l.trim();
            if t == "..." {
                end = Some(i);
                break;
            }
            if t.starts_with("columns:") {
                in_columns = true;
                continue;
            }
            if in_columns {
                if let Some(c) = t.strip_prefix("- ") {
                    declared.push(c.trim().to_string());
                    continue;
                }
                in_columns = false;
            }
        }
        match end {
            Some(e) => body_start = e + 1,
            None => {
                errors.push(ImportIssue {
                    line: 1,
                    reason: "YAML 头缺少结束标记 ...".into(),
                });
                return Vec::new();
            }
        }
        if !declared.is_empty() {
            columns = declared;
        }
    }
    let idx = |name: &str| columns.iter().position(|c| c == name);
    let (Some(ti), Some(ci)) = (idx("text"), idx("code")) else {
        errors.push(ImportIssue {
            line: 1,
            reason: "columns 必须包含 text 与 code".into(),
        });
        return Vec::new();
    };
    let wi = idx("weight");
    let mut rows = Vec::new();
    for (i, line) in lines.iter().enumerate().skip(body_start) {
        let n = i + 1;
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let (Some(text), Some(code)) = (cols.get(ti), cols.get(ci)) else {
            // Rime 允许只有文本的行（由其他规则生成编码）；Lexora 需要明确编码。
            errors.push(ImportIssue {
                line: n,
                reason: "缺少编码列".into(),
            });
            continue;
        };
        let weight = match wi
            .and_then(|w| cols.get(w))
            .map(|w| w.trim())
            .filter(|w| !w.is_empty())
        {
            None => None,
            // Rime 权重可以是百分比（如 `10%`），这里只接受整数，其余忽略。
            Some(w) => w.parse::<u32>().ok(),
        };
        rows.push(RawRow::simple(
            n,
            EntryKind::Word,
            code.to_string(),
            text.to_string(),
            weight,
        ));
    }
    rows
}
