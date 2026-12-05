//! Conservative automatic learning policy, shared with the Windows persistence layer.
//! Unknown ASCII identifiers belong in explicit personal dictionary management.

pub(crate) fn english_word(text: &str) -> bool {
    if !(3..=24).contains(&text.len()) || !text.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    include_str!("../include/learning_words.inc")
        .lines()
        .any(|line| line.strip_prefix('"').and_then(|s| s.strip_suffix("\",")) == Some(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_learning_rejects_identifiers_and_secrets() {
        for text in [
            "qwertyuiopasdf",
            "MySecretPassword",
            "alice@example.com",
            "hello123",
            "hello_world",
            "",
            "HELLO",
        ] {
            assert!(!english_word(text));
        }
        for text in ["hello", "world", "python", "privacy"] {
            assert!(english_word(text));
        }
    }

    #[test]
    fn shared_allowlist_is_sorted_unique_and_bounded() {
        let words: Vec<_> = include_str!("../include/learning_words.inc")
            .lines()
            .skip(1)
            .map(|line| line.strip_prefix('"').unwrap().strip_suffix("\",").unwrap())
            .collect();
        assert!(words.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(words.iter().all(|w| english_word(w)));
    }
}
