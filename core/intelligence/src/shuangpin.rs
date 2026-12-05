//! Pure-Rust double-pinyin (双拼) decoder supporting:
//! - Xiaohe Shuangpin (小鹤双拼)
//! - Microsoft Pinyin Shuangpin (微软双拼)
//!
//! Converts 2-keystroke Shuangpin syllable pairs cleanly into standard full pinyin
//! so the entire downstream Rime engine, domain lexicon, neural Context LM, and
//! personalized learner work identically without maintaining separate dictionaries.

use crate::pinyin::is_syllable;

/// Supported Shuangpin keyboard layout schemes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShuangpinScheme {
    #[default]
    FullPinyin,
    Xiaohe,
    Microsoft,
}

/// Converts a lowercase ASCII Shuangpin sequence into full pinyin when `scheme != FullPinyin`.
/// Unmatched trailing single initial (user mid-syllable) is preserved so partial composition
/// remains responsive; non-alpha characters are passed through untouched.
pub fn expand_shuangpin(input: &str, scheme: ShuangpinScheme) -> String {
    if scheme == ShuangpinScheme::FullPinyin || input.is_empty() {
        return input.to_owned();
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len() * 2);
    let mut i = 0usize;
    while i < bytes.len() {
        let b0 = bytes[i];
        if !b0.is_ascii_lowercase() {
            out.push(b0 as char);
            i += 1;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i + 1].is_ascii_lowercase() {
            let b1 = bytes[i + 1];
            if let Some(full) = decode_pair(b0, b1, scheme) {
                out.push_str(full);
                i += 2;
                continue;
            }
        }
        // Trailing single keystroke (mid-syllable) or unmapped character
        out.push(b0 as char);
        i += 1;
    }
    out
}

fn decode_pair(c0: u8, c1: u8, scheme: ShuangpinScheme) -> Option<&'static str> {
    // Zero-initial syllables (a, e, o, ai, an, ang, ao, ei, en, eng, er, ou)
    if let Some(z) = decode_zero_initial(c0, c1, scheme) {
        return Some(z);
    }

    let initial: &str = match scheme {
        ShuangpinScheme::Xiaohe => match c0 {
            b'u' => "sh",
            b'i' => "ch",
            b'v' => "zh",
            b'a' | b'e' | b'o' => return None,
            _ => std::str::from_utf8(std::slice::from_ref(&c0)).ok()?,
        },
        ShuangpinScheme::Microsoft => match c0 {
            b'u' => "sh",
            b'i' => "ch",
            b'v' => "zh",
            b'a' | b'e' | b'o' => return None,
            _ => std::str::from_utf8(std::slice::from_ref(&c0)).ok()?,
        },
        ShuangpinScheme::FullPinyin => return None,
    };

    let finals: &[&str] = match scheme {
        ShuangpinScheme::Xiaohe => xiaohe_finals(c1),
        ShuangpinScheme::Microsoft => microsoft_finals(c1),
        ShuangpinScheme::FullPinyin => &[],
    };

    for &fin in finals {
        let candidate = match (initial, fin) {
            // Special spelling adjustments (j/q/x/y + v -> u)
            ("j", "v") => "ju",
            ("q", "v") => "qu",
            ("x", "v") => "xu",
            ("y", "v") => "yu",
            ("j", "ve") => "jue",
            ("q", "ve") => "que",
            ("x", "ve") => "xue",
            ("y", "ve") => "yue",
            _ => "",
        };
        if !candidate.is_empty() {
            return Some(candidate);
        }
        if let Some(syl) = match_static_syllable(initial, fin) {
            return Some(syl);
        }
    }
    None
}

fn decode_zero_initial(c0: u8, c1: u8, scheme: ShuangpinScheme) -> Option<&'static str> {
    match scheme {
        ShuangpinScheme::Xiaohe => match (c0, c1) {
            (b'a', b'a') => Some("a"),
            (b'a', b'i') => Some("ai"),
            (b'a', b'n') => Some("an"),
            (b'a', b'h') => Some("ang"),
            (b'a', b'o') => Some("ao"),
            (b'e', b'e') => Some("e"),
            (b'e', b'i') => Some("ei"),
            (b'e', b'n') => Some("en"),
            (b'e', b'g') => Some("eng"),
            (b'e', b'r') => Some("er"),
            (b'o', b'o') => Some("o"),
            (b'o', b'u') => Some("ou"),
            _ => None,
        },
        ShuangpinScheme::Microsoft => match (c0, c1) {
            (b'o', b'a') => Some("a"),
            (b'o', b'l') => Some("ai"),
            (b'o', b'j') => Some("an"),
            (b'o', b'h') => Some("ang"),
            (b'o', b'k') => Some("ao"),
            (b'o', b'e') => Some("e"),
            (b'o', b'z') => Some("ei"),
            (b'o', b'f') => Some("en"),
            (b'o', b'g') => Some("eng"),
            (b'o', b'r') => Some("er"),
            (b'o', b'o') => Some("o"),
            (b'o', b'b') => Some("ou"),
            _ => None,
        },
        ShuangpinScheme::FullPinyin => None,
    }
}

fn xiaohe_finals(c: u8) -> &'static [&'static str] {
    match c {
        b'a' => &["a"],
        b'b' => &["in"],
        b'c' => &["ao"],
        b'd' => &["ai"],
        b'e' => &["e"],
        b'f' => &["en"],
        b'g' => &["eng"],
        b'h' => &["ang"],
        b'i' => &["i"],
        b'j' => &["an"],
        b'k' => &["ing", "uai"],
        b'l' => &["iang", "uang"],
        b'm' => &["ian"],
        b'n' => &["iao"],
        b'o' => &["uo", "o"],
        b'p' => &["ie"],
        b'q' => &["iu"],
        b'r' => &["uan"],
        b's' => &["ong", "iong"],
        b't' => &["ue", "ve"],
        b'u' => &["u"],
        b'v' => &["ui", "v"],
        b'w' => &["ei"],
        b'x' => &["ia", "ua"],
        b'y' => &["un"],
        b'z' => &["ou"],
        _ => &[],
    }
}

fn microsoft_finals(c: u8) -> &'static [&'static str] {
    match c {
        b'a' => &["a"],
        b'b' => &["ou"],
        b'c' => &["iao"],
        b'd' => &["iang", "uang"],
        b'e' => &["e"],
        b'f' => &["en"],
        b'g' => &["eng"],
        b'h' => &["ang"],
        b'i' => &["i"],
        b'j' => &["an"],
        b'k' => &["ao"],
        b'l' => &["ai"],
        b'm' => &["ian"],
        b'n' => &["in"],
        b'o' => &["uo", "o"],
        b'p' => &["un"],
        b'q' => &["iu"],
        b'r' => &["uan"],
        b's' => &["ong", "iong"],
        b't' => &["ue", "ve"],
        b'u' => &["u"],
        b'v' => &["ui", "v"],
        b'w' => &["ia", "ua"],
        b'x' => &["ie"],
        b'y' => &["ing", "uai"],
        b'z' => &["ei"],
        _ => &[],
    }
}

fn match_static_syllable(initial: &str, fin: &str) -> Option<&'static str> {
    // Fast stack buffer check against the canonical 411-syllable table in crate::pinyin
    let mut buf = [0u8; 8];
    let n = initial.len() + fin.len();
    if n > buf.len() {
        return None;
    }
    buf[..initial.len()].copy_from_slice(initial.as_bytes());
    buf[initial.len()..n].copy_from_slice(fin.as_bytes());
    let candidate = std::str::from_utf8(&buf[..n]).ok()?;
    if is_syllable(candidate) {
        crate::pinyin::lookup_static_syllable(candidate)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xiaohe_decodes_common_phrases() {
        // 你好: ni + hc (h + ao)
        assert_eq!(expand_shuangpin("nihc", ShuangpinScheme::Xiaohe), "nihao");
        // 中国: vs (zh+ong) + go (g+uo)
        assert_eq!(
            expand_shuangpin("vsgo", ShuangpinScheme::Xiaohe),
            "zhongguo"
        );
        // 电脑: dm (d+ian) + nc (n+ao)
        assert_eq!(expand_shuangpin("dmnc", ShuangpinScheme::Xiaohe), "diannao");
        // 人工智能: rf (r+en) + gs (g+ong) + vi (zh+i) + ng (n+eng)
        assert_eq!(
            expand_shuangpin("rfgsving", ShuangpinScheme::Xiaohe),
            "rengongzhineng"
        );
        // 安全: an + qr (q+uan)
        assert_eq!(expand_shuangpin("anqr", ShuangpinScheme::Xiaohe), "anquan");
    }

    #[test]
    fn microsoft_decodes_common_phrases() {
        // 你好: ni + hk (h + ao)
        assert_eq!(
            expand_shuangpin("nihk", ShuangpinScheme::Microsoft),
            "nihao"
        );
        // 中国: vs (zh+ong) + go (g+uo)
        assert_eq!(
            expand_shuangpin("vsgo", ShuangpinScheme::Microsoft),
            "zhongguo"
        );
        // 电脑: dm (d+ian) + nk (n+ao)
        assert_eq!(
            expand_shuangpin("dmnk", ShuangpinScheme::Microsoft),
            "diannao"
        );
        // 人工智能: rf (r+en) + gs (g+ong) + vi (zh+i) + ng (n+eng)
        assert_eq!(
            expand_shuangpin("rfgsving", ShuangpinScheme::Microsoft),
            "rengongzhineng"
        );
        // 安全: oj (an) + qr (q+uan)
        assert_eq!(
            expand_shuangpin("ojqr", ShuangpinScheme::Microsoft),
            "anquan"
        );
    }

    #[test]
    fn preserves_partial_trailing_key() {
        assert_eq!(expand_shuangpin("nih", ShuangpinScheme::Xiaohe), "nih");
        assert_eq!(
            expand_shuangpin("nihao", ShuangpinScheme::FullPinyin),
            "nihao"
        );
    }
}
