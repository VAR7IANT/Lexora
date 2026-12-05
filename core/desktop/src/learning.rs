//! Shape validation for opt-in English learning, shared with Windows persistence.
//! Custom lowercase words are allowed; scope and confirmed edits gate learning.

pub(crate) fn english_word(text: &str) -> bool {
    (3..=24).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learning_accepts_custom_lowercase_words_and_rejects_other_shapes() {
        for text in [
            "MySecretPassword",
            "alice@example.com",
            "hello123",
            "hello_world",
            "",
            "ab",
            "HELLO",
            "你好",
            "abcdefghijklmnopqrstuvwxyz",
        ] {
            assert!(!english_word(text), "unexpectedly accepted: {text}");
        }
        for text in [
            "hello",
            "world",
            "python",
            "privacy",
            "nodeseek",
            "lexoraword",
        ] {
            assert!(english_word(text), "custom word rejected: {text}");
        }
        assert!(english_word(&"a".repeat(24)));
        assert!(!english_word(&"a".repeat(25)));
    }
}
