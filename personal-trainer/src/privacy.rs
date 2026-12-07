//! Defense-in-depth sensitive content and noise filter for personal habit archival.
//!
//! Even though clients enforce `InputContext::may_learn()` before exporting events,
//! the self-hosted trainer independently rejects secrets, credentials, PII, protected
//! technical literals, and oversized snippets before anything touches SQLite.

use lexora_intelligence::detect_protected_entity;

/// Maximum short-context characters retained ahead of a committed word (matches `ContextGruModel`).
pub const MAX_PREFIX_CHARS: usize = 16;
/// Maximum characters allowed in a single committed habit phrase.
pub const MAX_COMMITTED_CHARS: usize = 32;
/// Maximum characters allowed in a pinyin/input code.
pub const MAX_CODE_CHARS: usize = 64;

/// Returns `true` if `s` looks like a secret, credential, token, PII, or protected entity
/// that must never be archived or trained on.
pub fn is_sensitive_or_unlearnable(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return true;
    }

    // 1. PEM private keys or known API token prefixes
    let upper = trimmed.to_ascii_uppercase();
    if upper.contains("BEGIN") && upper.contains("PRIVATE KEY") {
        return true;
    }
    const SECRET_PREFIXES: &[&str] = &[
        "sk-",
        "sk_",
        "pk_live_",
        "rk_live_",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "akia",
        "asia",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "glpat-",
        "aiza",
        "eyj", // JWT header base64
    ];
    let lower = trimmed.to_ascii_lowercase();
    if SECRET_PREFIXES.iter().any(|p| lower.starts_with(p)) {
        return true;
    }

    // 2. JWT three-segment base64url token
    let dot_parts: Vec<&str> = trimmed.split('.').collect();
    if dot_parts.len() == 3
        && dot_parts.iter().all(|p| {
            p.len() >= 10
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
    {
        return true;
    }

    // 3. Long high-entropy ASCII token (>= 20 chars, no whitespace, >= 3 char classes)
    if trimmed.len() >= 20
        && trimmed.is_ascii()
        && !trimmed.bytes().any(|b| b.is_ascii_whitespace())
    {
        let classes = count_ascii_classes(trimmed);
        if classes >= 3 {
            return true;
        }
    }

    // 4. Password-like mixed string (upper + lower + digit + symbol, no spaces, len >= 8)
    if trimmed.len() >= 8
        && trimmed.is_ascii()
        && !trimmed.bytes().any(|b| b.is_ascii_whitespace())
        && count_ascii_classes(trimmed) == 4
    {
        return true;
    }

    // 5. Chinese 18-digit Resident ID (with ISO 7064 Mod 11-2 checksum)
    if looks_like_cn_id_card(trimmed) {
        return true;
    }

    // 6. Bank card number (13..=19 digits passing Luhn)
    if looks_like_bank_card(trimmed) {
        return true;
    }

    // 7. Chinese mobile phone number (11 digits starting with 1[3-9])
    if looks_like_cn_phone(trimmed) {
        return true;
    }

    // 8. URLs / emails / IP addresses / file paths via Lexora detector
    if let Some(kind) = detect_protected_entity(trimmed) {
        use lexora_intelligence::EntityKind;
        if matches!(
            kind,
            EntityKind::Url | EntityKind::Email | EntityKind::IpAddress | EntityKind::FilePath
        ) {
            return true;
        }
    }

    false
}

/// Sanitizes a short context prefix by rejecting sensitive tokens and keeping at most the
/// trailing `MAX_PREFIX_CHARS` characters.
pub fn sanitize_prefix(raw_prefix: &str) -> Option<String> {
    let trimmed = raw_prefix.trim();
    if trimmed.is_empty() {
        return Some(String::new());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return None;
    }
    for token in trimmed.split_whitespace() {
        if is_sensitive_or_unlearnable(token) {
            return None;
        }
    }
    if is_sensitive_or_unlearnable(trimmed) {
        return None;
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let start = chars.len().saturating_sub(MAX_PREFIX_CHARS);
    Some(chars[start..].iter().collect())
}

/// Validates and normalizes a committed text target before archival.
pub fn sanitize_committed(raw_committed: &str) -> Option<String> {
    let trimmed = raw_committed.trim();
    let char_len = trimmed.chars().count();
    if char_len == 0 || char_len > MAX_COMMITTED_CHARS {
        return None;
    }
    if is_sensitive_or_unlearnable(trimmed) {
        return None;
    }
    // Reject strings containing no CJK and no ASCII letters (e.g., pure punctuation/digits)
    let has_content = trimmed
        .chars()
        .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c) || c.is_ascii_alphabetic());
    if !has_content {
        return None;
    }
    Some(trimmed.to_owned())
}

fn count_ascii_classes(s: &str) -> u8 {
    let mut lower = false;
    let mut upper = false;
    let mut digit = false;
    let mut symbol = false;
    for b in s.bytes() {
        if b.is_ascii_lowercase() {
            lower = true;
        } else if b.is_ascii_uppercase() {
            upper = true;
        } else if b.is_ascii_digit() {
            digit = true;
        } else if b.is_ascii_punctuation() {
            symbol = true;
        }
    }
    (lower as u8) + (upper as u8) + (digit as u8) + (symbol as u8)
}

fn looks_like_cn_id_card(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 18 {
        return false;
    }
    if !bytes[..17].iter().all(|b| b.is_ascii_digit()) {
        return false;
    }
    const WEIGHTS: [u32; 17] = [7, 9, 10, 5, 8, 4, 2, 1, 6, 3, 7, 9, 10, 5, 8, 4, 2];
    const CHECKS: [u8; 11] = *b"10X98765432";
    let mut sum = 0u32;
    for i in 0..17 {
        sum += ((bytes[i] - b'0') as u32) * WEIGHTS[i];
    }
    let expected = CHECKS[(sum % 11) as usize];
    bytes[17].to_ascii_uppercase() == expected
}

fn looks_like_bank_card(s: &str) -> bool {
    let digits: Vec<u32> = s
        .bytes()
        .filter(|&b| b != b' ' && b != b'-')
        .map(|b| {
            if b.is_ascii_digit() {
                Some((b - b'0') as u32)
            } else {
                None
            }
        })
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    if !(13..=19).contains(&digits.len()) {
        return false;
    }
    // Luhn check
    let mut sum = 0u32;
    let mut double = false;
    for &d in digits.iter().rev() {
        let mut v = d;
        if double {
            v *= 2;
            if v > 9 {
                v -= 9;
            }
        }
        sum += v;
        double = !double;
    }
    sum.is_multiple_of(10)
}

fn looks_like_cn_phone(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 11
        && bytes[0] == b'1'
        && (b'3'..=b'9').contains(&bytes[1])
        && bytes.iter().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_secrets_pii_and_passwords() {
        assert!(is_sensitive_or_unlearnable(
            "sk-proj-1234567890abcdef1234567890"
        ));
        assert!(is_sensitive_or_unlearnable(
            "ghp_aBcDeFgHiJkLmNoPqRsTuVwXyZ123456"
        ));
        assert!(is_sensitive_or_unlearnable("P@ssw0rd!99"));
        assert!(is_sensitive_or_unlearnable("11010519491231002X"));
        assert!(is_sensitive_or_unlearnable("13812345678"));
        assert!(is_sensitive_or_unlearnable(
            "https://internal.example.com/secret"
        ));
        assert!(is_sensitive_or_unlearnable("user@example.com"));
        assert!(is_sensitive_or_unlearnable(
            "-----BEGIN OPENSSH PRIVATE KEY-----"
        ));
    }

    #[test]
    fn allows_normal_chinese_and_tech_terms() {
        assert_eq!(sanitize_committed("部署服务").as_deref(), Some("部署服务"));
        assert_eq!(sanitize_committed("Lexora").as_deref(), Some("Lexora"));
        assert_eq!(sanitize_committed("Rust开发").as_deref(), Some("Rust开发"));
        assert_eq!(
            sanitize_prefix("请帮我检查一下这台服务器的配置和状态信息是否正常").as_deref(),
            Some("台服务器的配置和状态信息是否正常")
        );
    }
}
