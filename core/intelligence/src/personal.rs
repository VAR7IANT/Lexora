//! Privacy-first local personalized learning engine.
//!
//! Stores ONLY compact word statistics `(code, word) -> (count, last_used_sec)`
//! and optional opt-in word-pair counts `(prev_word, word) -> (count, last_used_sec)`.
//! NEVER stores raw keystroke logs, full sentences, or chat history.
//! Strictly gated by `InputContext::may_learn()`.

use std::collections::HashMap;

use lexora_engine::InputContext;

use crate::lexicon::Domain;

const MAX_WORD_ENTRIES: usize = 4096;
const MAX_BIGRAM_ENTRIES: usize = 2048;
/// 14-day exponential decay half-life in seconds.
const HALF_LIFE_SECS: f64 = 14.0 * 24.0 * 3600.0;
/// 1-hour recency boost window in seconds.
const RECENCY_WINDOW_SECS: f64 = 3600.0;

#[derive(Clone, Debug, Default)]
struct Stat {
    count: u32,
    last_used_sec: u64,
    correction_boost: f32,
}

impl Stat {
    fn decayed_score(&self, now_sec: u64) -> f32 {
        if self.count == 0 {
            return 0.0;
        }
        let elapsed = now_sec.saturating_sub(self.last_used_sec) as f64;
        let decay = 0.5_f64.powf(elapsed / HALF_LIFE_SECS) as f32;
        let freq_term = (1.0 + self.count as f32).ln() * decay;
        let recency = if elapsed <= RECENCY_WINDOW_SECS {
            0.35 * (1.0 - (elapsed / RECENCY_WINDOW_SECS) as f32)
        } else {
            0.0
        };
        freq_term + recency + self.correction_boost * decay
    }
}

/// Pending commit awaiting undo-guard confirmation (prevents misclick pollution).
#[derive(Clone, Debug)]
struct PendingLearn {
    code: String,
    text: String,
    prev_word: Option<String>,
    domain: Option<Domain>,
    was_non_top1: bool,
    timestamp_sec: u64,
}

/// Local personalized learning state compatible with Lexora's encrypted storage & sync model.
#[derive(Clone, Debug, Default)]
pub struct PersonalLearner {
    words: HashMap<String, HashMap<String, Stat>>,
    bigrams: HashMap<String, HashMap<String, Stat>>,
    domain_counts: HashMap<Domain, u32>,
    word_entries: usize,
    bigram_entries: usize,
    pending: Option<PendingLearn>,
    pub bigram_learning_enabled: bool,
}

impl PersonalLearner {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues a commit for confirmation; call `confirm_pending()` once the user keeps the commit,
    /// or `discard_pending()` if the user immediately hits Backspace / Delete / Ctrl+Z.
    #[allow(clippy::too_many_arguments)]
    pub fn queue_commit(
        &mut self,
        ctx: &InputContext,
        code: &str,
        text: &str,
        prev_word: Option<&str>,
        domain: Option<Domain>,
        was_non_top1: bool,
        now_sec: u64,
    ) {
        if !ctx.may_learn() || !is_learnable_token(text) || code.is_empty() {
            self.pending = None;
            return;
        }
        self.pending = Some(PendingLearn {
            code: code.to_owned(),
            text: text.to_owned(),
            prev_word: prev_word
                .filter(|p| self.bigram_learning_enabled && is_learnable_token(p))
                .map(ToOwned::to_owned),
            domain,
            was_non_top1,
            timestamp_sec: now_sec,
        });
    }

    /// Discards the unconfirmed commit so accidental picks never pollute long-term learning.
    pub fn discard_pending(&mut self) {
        self.pending = None;
    }

    /// Confirms the pending commit and updates decayed local statistics.
    pub fn confirm_pending(&mut self, ctx: &InputContext) -> bool {
        let Some(p) = self.pending.take() else {
            return false;
        };
        if !ctx.may_learn() {
            return false;
        }
        self.record_direct(
            ctx,
            &p.code,
            &p.text,
            1,
            p.was_non_top1,
            p.prev_word.as_deref(),
            p.domain,
            p.timestamp_sec,
        )
    }

    /// Records a validated word frequency update directly (e.g., hydrating from encrypted local store).
    #[allow(clippy::too_many_arguments)]
    pub fn record_direct(
        &mut self,
        ctx: &InputContext,
        code: &str,
        text: &str,
        delta: u32,
        was_correction: bool,
        prev_word: Option<&str>,
        domain: Option<Domain>,
        now_sec: u64,
    ) -> bool {
        if !ctx.may_learn() || delta == 0 || code.is_empty() || !is_learnable_token(text) {
            return false;
        }
        let boost = if was_correction { 0.45 } else { 0.0 };
        if let Some(stat) = self.words.get_mut(code).and_then(|m| m.get_mut(text)) {
            stat.count = stat.count.saturating_add(delta);
            stat.last_used_sec = stat.last_used_sec.max(now_sec);
            stat.correction_boost = (stat.correction_boost + boost).min(1.5);
        } else if self.word_entries < MAX_WORD_ENTRIES {
            self.words.entry(code.to_owned()).or_default().insert(
                text.to_owned(),
                Stat {
                    count: delta,
                    last_used_sec: now_sec,
                    correction_boost: boost,
                },
            );
            self.word_entries += 1;
        }

        if let Some(dom) = domain {
            let entry = self.domain_counts.entry(dom).or_insert(0);
            *entry = entry.saturating_add(delta);
        }

        if self.bigram_learning_enabled {
            if let Some(prev) = prev_word.filter(|p| is_learnable_token(p)) {
                if let Some(stat) = self.bigrams.get_mut(prev).and_then(|m| m.get_mut(text)) {
                    stat.count = stat.count.saturating_add(1);
                    stat.last_used_sec = stat.last_used_sec.max(now_sec);
                } else if self.bigram_entries < MAX_BIGRAM_ENTRIES {
                    self.bigrams.entry(prev.to_owned()).or_default().insert(
                        text.to_owned(),
                        Stat {
                            count: 1,
                            last_used_sec: now_sec,
                            correction_boost: 0.0,
                        },
                    );
                    self.bigram_entries += 1;
                }
            }
        }
        true
    }

    /// Computes decayed personalization bonus for `(code, candidate)` in the given context.
    /// Returns `0.0` unconditionally when `ctx.may_learn()` is false (privacy/sensitive mode).
    pub fn score(
        &self,
        ctx: &InputContext,
        code: &str,
        candidate: &str,
        prev_word: Option<&str>,
        domain: Option<Domain>,
        now_sec: u64,
    ) -> f32 {
        if !ctx.may_learn() {
            return 0.0;
        }
        let word_score = self
            .words
            .get(code)
            .and_then(|m| m.get(candidate))
            .map_or(0.0, |s| s.decayed_score(now_sec));
        let bigram_score = if self.bigram_learning_enabled {
            prev_word
                .and_then(|p| self.bigrams.get(p))
                .and_then(|m| m.get(candidate))
                .map_or(0.0, |s| s.decayed_score(now_sec) * 0.65)
        } else {
            0.0
        };
        let domain_score = domain
            .and_then(|d| self.domain_counts.get(&d))
            .map_or(0.0, |&c| ((1.0 + c as f32).ln() * 0.08).min(0.35));
        word_score + bigram_score + domain_score
    }

    /// Returns personalized next-word suggestions for `prev_word` (empty in privacy/sensitive mode).
    pub fn next_words(
        &self,
        ctx: &InputContext,
        prev_word: &str,
        now_sec: u64,
        limit: usize,
    ) -> Vec<(String, f32)> {
        if !ctx.may_learn() || !self.bigram_learning_enabled || limit == 0 {
            return Vec::new();
        }
        let Some(map) = self.bigrams.get(prev_word) else {
            return Vec::new();
        };
        let mut items: Vec<(String, f32)> = map
            .iter()
            .map(|(w, s)| (w.clone(), s.decayed_score(now_sec)))
            .collect();
        items.sort_by(|a, b| b.1.total_cmp(&a.1));
        items.truncate(limit);
        items
    }

    pub fn clear(&mut self) {
        self.words.clear();
        self.bigrams.clear();
        self.domain_counts.clear();
        self.word_entries = 0;
        self.bigram_entries = 0;
        self.pending = None;
    }

    pub fn entry_count(&self) -> usize {
        self.word_entries
    }
}

/// Checks if a token is safe & compact to learn (1-6 CJK chars, or 3-24 ASCII letters).
/// Rejects numbers, punctuation, passwords, tokens, and long strings.
fn is_learnable_token(text: &str) -> bool {
    let chars = text.chars().count();
    let is_cjk = (1..=6).contains(&chars)
        && text
            .chars()
            .all(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch));
    let is_eng = (3..=24).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphabetic());
    is_cjk || is_eng
}

#[cfg(test)]
mod tests {
    use super::*;
    use lexora_engine::FieldKind;

    #[test]
    fn privacy_and_password_block_learning_and_scoring() {
        let mut learner = PersonalLearner::new();
        let normal = InputContext::new(FieldKind::Normal, false);
        let password = InputContext::new(FieldKind::Password, false);
        let private = InputContext::new(FieldKind::Normal, true);

        assert!(!learner.record_direct(&password, "ni", "拟", 5, true, None, None, 1000));
        assert!(!learner.record_direct(&private, "ni", "拟", 5, true, None, None, 1000));
        assert_eq!(learner.entry_count(), 0);

        assert!(learner.record_direct(&normal, "ni", "拟", 3, true, None, None, 1000));
        assert!(learner.score(&normal, "ni", "拟", None, None, 1010) > 0.5);
        assert_eq!(learner.score(&password, "ni", "拟", None, None, 1010), 0.0);
        assert_eq!(learner.score(&private, "ni", "拟", None, None, 1010), 0.0);
    }

    #[test]
    fn time_decay_and_undo_guard_work() {
        let mut learner = PersonalLearner::new();
        let normal = InputContext::default();

        learner.queue_commit(&normal, "ceshi", "测试", None, None, true, 1000);
        learner.discard_pending();
        assert!(!learner.confirm_pending(&normal));
        assert_eq!(learner.entry_count(), 0);

        learner.queue_commit(&normal, "ceshi", "测试", None, None, true, 1000);
        assert!(learner.confirm_pending(&normal));
        let fresh = learner.score(&normal, "ceshi", "测试", None, None, 1100);
        let decayed = learner.score(&normal, "ceshi", "测试", None, None, 1000 + 30 * 86400);
        assert!(fresh > decayed && decayed > 0.0);
    }
}
