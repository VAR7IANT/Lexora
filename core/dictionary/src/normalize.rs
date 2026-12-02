use unicode_normalization::UnicodeNormalization;

use crate::{DictError, EntryKind};

/// 单条文本上限（字符数），见 `docs/dictionary-model.md` §5。
pub const MAX_TEXT_CHARS: usize = 256;
/// 单条编码上限（字符数）。
pub const MAX_CODE_CHARS: usize = 128;

/// 词条文本规范化：Unicode NFC，去掉首尾空白。
pub fn normalize_text(text: &str) -> Result<String, DictError> {
    let t: String = text.trim().nfc().collect();
    if t.is_empty() {
        return Err(DictError::EmptyText);
    }
    if t.chars().count() > MAX_TEXT_CHARS {
        return Err(DictError::TextTooLong(MAX_TEXT_CHARS));
    }
    if t.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
        return Err(DictError::BadCode);
    }
    Ok(t)
}

/// 编码规范化。
///
/// - `Word`：拼音音节小写、`ü`/`u:` 写作 `v`，音节之间用单个空格分隔（输入可用空格或 `'`）。
/// - `Phrase`：小写 ASCII 字母与数字，如 `qbz`。
pub fn normalize_code(kind: EntryKind, code: &str) -> Result<String, DictError> {
    let lower = code.trim().to_lowercase();
    let out = match kind {
        EntryKind::Word => {
            let replaced = lower.replace("u:", "v").replace('ü', "v");
            let mut syllables = Vec::new();
            for part in replaced.split(|c: char| c.is_whitespace() || c == '\'') {
                if part.is_empty() {
                    continue;
                }
                if !part.bytes().all(|b| b.is_ascii_lowercase()) {
                    return Err(DictError::BadCode);
                }
                syllables.push(part);
            }
            syllables.join(" ")
        }
        EntryKind::Phrase => {
            if !lower
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            {
                return Err(DictError::BadCode);
            }
            lower
        }
    };
    if out.is_empty() {
        return Err(DictError::EmptyCode);
    }
    if out.chars().count() > MAX_CODE_CHARS {
        return Err(DictError::CodeTooLong(MAX_CODE_CHARS));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_codes() {
        assert_eq!(
            normalize_code(EntryKind::Word, " Ni'Hao ").unwrap(),
            "ni hao"
        );
        assert_eq!(normalize_code(EntryKind::Word, "lü  se").unwrap(), "lv se");
        assert_eq!(normalize_code(EntryKind::Word, "nu:").unwrap(), "nv");
        assert_eq!(
            normalize_code(EntryKind::Word, "ni3"),
            Err(DictError::BadCode)
        );
        assert_eq!(
            normalize_code(EntryKind::Word, " ' "),
            Err(DictError::EmptyCode)
        );
    }

    #[test]
    fn phrase_codes() {
        assert_eq!(normalize_code(EntryKind::Phrase, "QBZ").unwrap(), "qbz");
        assert_eq!(
            normalize_code(EntryKind::Phrase, "q bz"),
            Err(DictError::BadCode)
        );
    }

    #[test]
    fn text_nfc_and_limits() {
        // "e" + 组合重音符 → 预组合字符
        assert_eq!(normalize_text("e\u{301}").unwrap(), "\u{e9}");
        assert_eq!(normalize_text("   "), Err(DictError::EmptyText));
        let long: String = "字".repeat(MAX_TEXT_CHARS + 1);
        assert_eq!(
            normalize_text(&long),
            Err(DictError::TextTooLong(MAX_TEXT_CHARS))
        );
    }
}
