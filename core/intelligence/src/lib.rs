//! Lexora offline intelligent input algorithm pipeline (`#![forbid(unsafe_code)]`).
//!
//! Zero network access, zero Python/PyTorch runtime dependency, deterministic CPU
//! execution, independent feature switches, and automatic fallback to native Rime.

#![forbid(unsafe_code)]

pub mod config;
pub mod detector;
pub mod lexicon;
pub mod mixed;
pub mod model;
pub mod personal;
pub mod pinyin;
pub mod predict;
pub mod rerank;
pub mod shuangpin;
pub mod traditional;

use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, Instant};

use lexora_engine::InputContext;

pub use config::{FuzzyPinyinConfig, IntelligenceConfig};
pub use detector::{detect_protected_entity, EntityKind};
pub use lexicon::{Domain, DomainLexicon};
pub use mixed::{canonical_english, join_mixed_tokens, segment_mixed, MixedPlan, MixedSegment};
pub use model::{
    ContextLm, LmPrefixCache, LoadedModelBundle, ModelError, ModelManifest, PrefixCache,
    TransformerPrefixCache,
};
pub use personal::PersonalLearner;
pub use pinyin::{
    correct_pinyin, is_full_pinyin, is_jianpin_like, is_natural_full_pinyin,
    is_pinyin_with_partial_tail, mixed_jianpin_segments, segment_pinyin, PinyinCorrection,
};
pub use predict::predict_next_words;
pub use rerank::{rerank_candidates, CandidateOrigin, RankableCandidate};
pub use shuangpin::{expand_shuangpin, ShuangpinScheme};
pub use traditional::{canonical_frequency_key, simplified_to_traditional};

/// A resolved candidate returned by the intelligence pipeline, retaining native Rime
/// indices whenever a candidate originates from Rime so segmented selection works intact.
#[derive(Clone, Debug, PartialEq)]
pub struct FinalCandidate {
    pub text: String,
    pub native_index: Option<usize>,
    pub origin: CandidateOrigin,
    pub score: f32,
    pub pinyin_match: f32,
    pub context_lm_score: f32,
}

const RANK_CACHE_CAP: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
struct RankCacheKey {
    raw: String,
    ctx_tail: String,
    fuzzy: bool,
    trad: bool,
    neural: bool,
    native_top: String,
    native_len: usize,
    personal_entries: usize,
}

/// Complete offline intelligence coordinator owned by a desktop/mobile input session.
#[derive(Debug)]
pub struct IntelligencePipeline {
    pub config: IntelligenceConfig,
    pub lexicon: DomainLexicon,
    pub personal: PersonalLearner,
    pub model: Option<LoadedModelBundle>,
    prefix_cache: Option<LmPrefixCache>,
    short_context: String,
    rank_cache: VecDeque<(RankCacheKey, Vec<FinalCandidate>)>,
    ema_neural_us: f32,
    low_cpu_cooldown: u8,
}

impl Default for IntelligencePipeline {
    fn default() -> Self {
        Self::new(IntelligenceConfig::default())
    }
}

impl IntelligencePipeline {
    pub fn new(config: IntelligenceConfig) -> Self {
        Self {
            config,
            lexicon: DomainLexicon::new(),
            personal: PersonalLearner::new(),
            model: None,
            prefix_cache: None,
            short_context: String::new(),
            rank_cache: VecDeque::with_capacity(RANK_CACHE_CAP),
            ema_neural_us: 0.0,
            low_cpu_cooldown: 0,
        }
    }

    /// Clears transient caches (called automatically on model reload, privacy change, or learning update).
    pub fn clear_caches(&mut self) {
        self.rank_cache.clear();
        self.prefix_cache = None;
    }

    /// Loads an `LXMD v1` offline model bundle with mandatory 64-hex SHA-256 verification.
    pub fn load_model_file_verified(
        &mut self,
        path: &Path,
        expected_sha256: &str,
    ) -> Result<(), ModelError> {
        let bundle = LoadedModelBundle::load_file_verified(path, expected_sha256)?;
        self.model = Some(bundle);
        self.clear_caches();
        self.ema_neural_us = 0.0;
        Ok(())
    }

    /// Loads an `LXMD v1` offline model bundle with optional SHA-256 verification.
    /// On failure, leaves `self.model` unchanged (or `None`) so input falls back seamlessly.
    pub fn load_model_file(
        &mut self,
        path: &Path,
        expected_sha256: Option<&str>,
    ) -> Result<(), ModelError> {
        let bundle = LoadedModelBundle::load_file(path, expected_sha256)?;
        self.model = Some(bundle);
        self.clear_caches();
        self.ema_neural_us = 0.0;
        Ok(())
    }

    pub fn load_model_bytes(
        &mut self,
        bytes: &[u8],
        expected_sha256: Option<&str>,
    ) -> Result<(), ModelError> {
        let bundle = LoadedModelBundle::from_bytes(bytes, expected_sha256)?;
        self.model = Some(bundle);
        self.prefix_cache = None;
        Ok(())
    }

    pub fn unload_model(&mut self) {
        self.model = None;
        self.prefix_cache = None;
    }

    /// Updates short-term in-memory context (strictly cleared in privacy/sensitive contexts).
    pub fn set_short_context(&mut self, ctx: &InputContext, text: Option<&str>) {
        if !ctx.may_keep_context() {
            self.clear_short_context();
            return;
        }
        match text {
            Some(t) if !t.is_empty() => {
                // Retain at most the last 32 Unicode characters in volatile memory only
                let chars: Vec<char> = t.chars().collect();
                let start = chars.len().saturating_sub(32);
                self.short_context = chars[start..].iter().collect();
            }
            _ => self.clear_short_context(),
        }
    }

    pub fn append_short_context(&mut self, ctx: &InputContext, committed: &str) {
        if !ctx.may_keep_context() || committed.is_empty() {
            self.clear_short_context();
            return;
        }
        self.short_context.push_str(committed);
        let chars: Vec<char> = self.short_context.chars().collect();
        if chars.len() > 32 {
            self.short_context = chars[chars.len() - 32..].iter().collect();
        }
    }

    pub fn clear_short_context(&mut self) {
        self.short_context.clear();
        self.clear_caches();
    }

    pub fn short_context(&self, ctx: &InputContext) -> Option<&str> {
        if ctx.may_keep_context() && !self.short_context.is_empty() {
            Some(&self.short_context)
        } else {
            None
        }
    }

    /// Computes candidate rankings by fusing:
    /// - Native Rime candidates (preserving `native_index`)
    /// - Protected entity / mixed EN-ZH candidates
    /// - Domain / jianpin / partial-pinyin Trie candidates
    /// - Typo / fuzzy-pinyin corrected candidates (supplied via `lookup_rime_alt`)
    /// - Contextual Neural LM & Bigram PMI scores (with prefix caching + budget timeout)
    /// - Local time-decayed personalized learning scores
    pub fn rank<F>(
        &mut self,
        raw: &str,
        ctx: &InputContext,
        native_candidates: &[String],
        manual_words: &[String],
        now_sec: u64,
        mut lookup_rime_alt: F,
    ) -> Vec<FinalCandidate>
    where
        F: FnMut(&str, usize) -> Vec<String>,
    {
        // Fast path: intelligence disabled -> pure native passthrough
        if !self.config.enabled || raw.is_empty() {
            return native_candidates
                .iter()
                .enumerate()
                .map(|(i, text)| FinalCandidate {
                    text: text.clone(),
                    native_index: Some(i),
                    origin: CandidateOrigin::NativeRime(i),
                    pinyin_match: 0.0,
                    context_lm_score: 0.0,
                    score: -(i as f32),
                })
                .collect();
        }

        let compact: String = raw
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        let active_ctx = self.short_context(ctx).map(ToOwned::to_owned);
        let has_context = active_ctx.is_some();

        // Bounded repeat-input cache (strictly disabled & cleared in sensitive/privacy mode and when manual words are present)
        let cache_key = if ctx.may_keep_context() && manual_words.is_empty() && raw.len() <= 48 {
            Some(RankCacheKey {
                raw: raw.to_owned(),
                ctx_tail: active_ctx.clone().unwrap_or_default(),
                fuzzy: self.config.fuzzy_pinyin.enabled,
                trad: self.config.traditional_chinese,
                neural: self.config.neural_model && self.model.is_some(),
                native_top: native_candidates.first().cloned().unwrap_or_default(),
                native_len: native_candidates.len(),
                personal_entries: self.personal.entry_count(),
            })
        } else {
            if !ctx.may_keep_context() {
                self.rank_cache.clear();
            }
            None
        };
        if let Some(ref key) = cache_key {
            if let Some(pos) = self.rank_cache.iter().position(|(k, _)| k == key) {
                let entry = self.rank_cache.remove(pos).unwrap();
                let res = entry.1.clone();
                self.rank_cache.push_back(entry);
                return res;
            }
        }

        let active_domains = self.lexicon.active_domains(active_ctx.as_deref());
        let prev_word = active_ctx.as_deref().and_then(trailing_word);

        let mut pool: Vec<RankableCandidate> = Vec::with_capacity(native_candidates.len() + 24);

        // 1. Manual user words
        for word in manual_words {
            pool.push(RankableCandidate {
                text: word.clone(),
                origin: CandidateOrigin::ManualUser,
                rime_rank: None,
                lexicon_prior: 12.0,
                pinyin_match: 1.0,
                completeness: 1.0,
                context_lm_score: 0.0,
                bigram_score: 0.0,
                domain_boost: 0.0,
                personal_score: 0.0,
                recency_score: 0.0,
                correction_confidence: 1.0,
                mixed_confidence: 0.0,
                length_feature: 0.5,
            });
        }

        // 2. Protected technical entity guard (URL, IP, email, path, CLI, code, version, model)
        if self.config.entity_protection {
            if let Some(_kind) = detect_protected_entity(raw) {
                pool.push(RankableCandidate {
                    text: raw.to_owned(),
                    origin: CandidateOrigin::ProtectedEntity,
                    rime_rank: None,
                    lexicon_prior: 12.0,
                    pinyin_match: 1.0,
                    completeness: 1.0,
                    context_lm_score: 0.0,
                    bigram_score: 0.0,
                    domain_boost: 0.0,
                    personal_score: 0.0,
                    recency_score: 0.0,
                    correction_confidence: 1.0,
                    mixed_confidence: 1.0,
                    length_feature: 0.5,
                });
            }
        }

        // 3. Mixed Chinese-English segmentation & composition (capped at 40 chars to prevent DoS)
        let mut produced_mixed = false;
        if self.config.mixed_en_zh && !raw.contains('\'') && compact.len() <= 40 {
            if let Some(plan) = segment_mixed(&compact) {
                if let Some(composed) =
                    compose_mixed_plan(&plan, &self.lexicon, &mut lookup_rime_alt)
                {
                    produced_mixed = true;
                    pool.push(RankableCandidate {
                        text: composed,
                        origin: CandidateOrigin::MixedEnZh,
                        rime_rank: None,
                        lexicon_prior: 11.5,
                        pinyin_match: 1.0,
                        completeness: 1.0,
                        context_lm_score: 0.0,
                        bigram_score: 0.0,
                        domain_boost: 0.5,
                        personal_score: 0.0,
                        recency_score: 0.0,
                        correction_confidence: 1.0,
                        mixed_confidence: plan.confidence,
                        length_feature: 0.8,
                    });
                }
            }
        }

        // 4. Native Rime candidates (preserve exact native_index!)
        let is_exact_py = is_natural_full_pinyin(&compact);
        // Whole syllables plus an unfinished last one (`woyes` = wo+ye+s): Rime already reads the
        // tail as every syllable it can start, so its candidates are full readings, not garble.
        let is_prefix_py = !is_exact_py && is_pinyin_with_partial_tail(&compact);
        let is_jp = is_jianpin_like(&compact);
        let is_mixed_jp = !is_exact_py
            && !is_jp
            && mixed_jianpin_segments(&compact).is_some_and(|segs| {
                native_candidates
                    .first()
                    .is_some_and(|c| c.chars().count() == segs)
            });
        let native_exact = is_exact_py || is_mixed_jp || is_prefix_py;
        for (rank, text) in native_candidates.iter().enumerate() {
            let base_prior = 9.0 - (rank as f32 * 0.15).min(4.0);
            let lexicon_prior = if let Some(bundle) = self
                .model
                .as_ref()
                .filter(|b| !b.bigram.unigram_logp.is_empty())
            {
                match bundle.bigram.unigram_logp.get(text) {
                    Some(&uni) => {
                        let corpus_prior = (uni + 15.0).clamp(3.0, 11.5);
                        base_prior * 0.55 + corpus_prior * 0.45
                    }
                    // Multi-char phrases, modern slang, idioms, and regional terms are often
                    // absent from compact word unigram tables; preserve Rime's strong rank prior
                    // instead of penalizing valid OOV phrases.
                    None => {
                        if text.chars().count() >= 3 {
                            base_prior
                        } else {
                            (base_prior * 0.80).max(2.5)
                        }
                    }
                }
            } else {
                base_prior
            };
            // If raw input is NOT natural full pinyin and NOT jianpin/mixed-jianpin, Rime's #0 is
            // often garbled partial-syllable output, so downweight its anchor.
            let effective_rank = if !is_exact_py && !is_jp && !is_mixed_jp {
                rank + 3
            } else if self.config.fuzzy_pinyin.enabled {
                rank + 1
            } else {
                rank
            };
            pool.push(RankableCandidate {
                text: text.clone(),
                origin: CandidateOrigin::NativeRime(rank),
                rime_rank: Some(effective_rank),
                lexicon_prior,
                pinyin_match: if native_exact { 1.0 } else { 0.45 },
                completeness: if native_exact { 1.0 } else { 0.55 },
                context_lm_score: 0.0,
                bigram_score: 0.0,
                domain_boost: 0.0,
                personal_score: 0.0,
                recency_score: 0.0,
                correction_confidence: if native_exact { 1.0 } else { 0.45 },
                mixed_confidence: 0.0,
                length_feature: (text.chars().count() as f32 / 8.0).min(1.0),
            });
        }

        // 5. Offline domain lexicon & jianpin / partial-pinyin expansion
        if (self.config.domain_lexicon || self.config.jianpin_expansion) && !produced_mixed {
            let allow_jp = self.config.jianpin_expansion && !pinyin::is_syllable(&compact);
            let matches = self.lexicon.lookup(&compact, allow_jp, 8);
            for m in matches {
                let dom_hit = active_domains.contains(&m.domain);
                let is_core_jianpin = m.jianpin_match || m.partial_match;
                if !self.config.domain_lexicon && !is_core_jianpin {
                    continue;
                }
                // Whole-phrase exact matches from domain/jianpin lexicon compete cleanly against
                // Rime's spliced multi-char compounds without artificial rank=None starvation.
                let synth_rank = if (m.exact_pinyin && (m.text.chars().count() >= 3 || dom_hit))
                    || m.jianpin_match
                    || m.partial_match
                {
                    Some(0)
                } else {
                    Some(1)
                };
                pool.push(RankableCandidate {
                    text: m.text,
                    origin: CandidateOrigin::DomainOrJianpin,
                    rime_rank: synth_rank,
                    lexicon_prior: m.base_weight,
                    pinyin_match: if m.exact_pinyin {
                        1.15
                    } else if m.jianpin_match {
                        1.08
                    } else {
                        1.02
                    },
                    completeness: 1.0,
                    context_lm_score: 0.0,
                    bigram_score: 0.0,
                    domain_boost: if dom_hit {
                        1.1
                    } else if m.exact_pinyin {
                        0.65
                    } else {
                        0.45
                    },
                    personal_score: 0.0,
                    recency_score: 0.0,
                    correction_confidence: 1.0,
                    mixed_confidence: 0.0,
                    length_feature: 0.75,
                });
            }
        }

        // 6. Pinyin error correction & user-configurable fuzzy-pinyin expansion
        // Guard: if `raw` is ALREADY valid natural full pinyin and matches a known lexicon word
        // (e.g. `nihao -> 你好`), never trigger destructive non-fuzzy typo edits like `nihao -> niao`.
        let exact_lex_match = is_exact_py
            && self
                .lexicon
                .lookup(&compact, false, 1)
                .iter()
                .any(|m| m.exact_pinyin);
        let should_correct = !produced_mixed
            && !is_mixed_jp
            && detect_protected_entity(raw).is_none()
            && canonical_english(&compact).is_none()
            && ((self.config.pinyin_correction
                && (!is_exact_py || (!exact_lex_match && compact.len() >= 5)))
                || self.config.fuzzy_pinyin.enabled);
        if should_correct
            && compact.bytes().all(|b| b.is_ascii_lowercase())
            && (4..=22).contains(&compact.len())
        {
            let max_corr = if self.config.fuzzy_pinyin.enabled {
                10
            } else {
                5
            };
            let corrections = correct_pinyin(&compact, &self.config.fuzzy_pinyin, max_corr);
            for corr in corrections {
                // With an unfinished last syllable, completing (`woyes -> woyesi`) or cutting
                // (`woyes -> woye`) the tail only guesses one reading Rime already offers, so it
                // gets the same strict treatment as valid full pinyin. A same-length fix to clean
                // full pinyin (`jintain -> jintian`) is still a real typo correction.
                let strict = is_exact_py
                    || (is_prefix_py
                        && !(corr.corrected.len() == compact.len()
                            && is_natural_full_pinyin(&corr.corrected)));
                let lex_hits = self.lexicon.lookup(&corr.corrected, false, 3);
                if strict && !corr.is_fuzzy && lex_hits.is_empty() {
                    continue;
                }
                // For valid natural full pinyin without fuzzy mode, only accept missing-'h'
                // / transposition edits of length >= 5 that map to a higher-syllable lexicon word
                // (e.g. `surufa -> shurufa`, `zongguo -> zhongguo`), never shortening (`nihao -> niao`)!
                if strict && !corr.is_fuzzy && corr.corrected.len() < compact.len() {
                    continue;
                }
                let mut alt_texts: Vec<String> = lex_hits.iter().map(|m| m.text.clone()).collect();
                if alt_texts.is_empty() || !strict || corr.is_fuzzy {
                    for t in lookup_rime_alt(&corr.corrected, 3) {
                        if !alt_texts.contains(&t) {
                            alt_texts.push(t);
                        }
                    }
                }
                for (alt_rank, text) in alt_texts.into_iter().enumerate() {
                    let is_lex = lex_hits.iter().any(|m| m.text == text);
                    let synth_rank = if alt_rank == 0
                        && (!strict || corr.is_fuzzy || (is_lex && !exact_lex_match))
                    {
                        Some(0)
                    } else {
                        Some(alt_rank + 2)
                    };
                    let boost_match = if !strict || corr.is_fuzzy {
                        1.25 - (alt_rank as f32 * 0.15)
                    } else if is_lex && !exact_lex_match {
                        1.05
                    } else {
                        0.45
                    };
                    pool.push(RankableCandidate {
                        text,
                        origin: CandidateOrigin::PinyinCorrected,
                        rime_rank: synth_rank,
                        lexicon_prior: if is_lex {
                            12.0
                        } else {
                            10.6 - (alt_rank as f32 * 0.4)
                        },
                        pinyin_match: boost_match,
                        completeness: 1.0,
                        context_lm_score: 0.0,
                        bigram_score: 0.0,
                        domain_boost: if corr.is_fuzzy && alt_rank == 0 {
                            1.1
                        } else if !strict && alt_rank == 0 {
                            1.0
                        } else {
                            0.25
                        },
                        personal_score: 0.0,
                        recency_score: 0.0,
                        correction_confidence: corr.confidence + if is_lex { 0.55 } else { 0.15 },
                        mixed_confidence: 0.0,
                        length_feature: 0.70,
                    });
                }
            }
        }

        // 6b. Long-sentence neural homophone recall & bidirectional context refinement
        // Adaptive guard: on low-spec CPUs whose EMA neural time exceeds 120% of budget, skip
        // multi-window refinement while keeping primary homophone scoring & native Rime intact.
        let low_spec_throttle =
            self.ema_neural_us > (self.config.inference_budget_us as f32 * 1.20);
        if self.config.context_rerank
            && self.config.neural_model
            && is_exact_py
            && !produced_mixed
            && !low_spec_throttle
            && (12..=72).contains(&compact.len())
        {
            if let (Some(bundle), Some(base_sent)) = (&self.model, native_candidates.first()) {
                let t_ref = Instant::now();
                if let Some(refined) = refine_long_sentence(
                    &compact,
                    base_sent,
                    bundle,
                    Duration::from_micros(self.config.inference_budget_us.clamp(2_000, 6_000)),
                    &mut lookup_rime_alt,
                ) {
                    pool.push(RankableCandidate {
                        text: refined,
                        origin: CandidateOrigin::DomainOrJianpin,
                        rime_rank: Some(0),
                        lexicon_prior: 11.8,
                        pinyin_match: 1.15,
                        completeness: 1.0,
                        context_lm_score: 2.5,
                        bigram_score: 0.0,
                        domain_boost: 0.5,
                        personal_score: 0.0,
                        recency_score: 0.0,
                        correction_confidence: 1.0,
                        mixed_confidence: 0.0,
                        length_feature: 1.0,
                    });
                }
                let us = t_ref.elapsed().as_micros() as f32;
                self.ema_neural_us = if self.ema_neural_us == 0.0 {
                    us
                } else {
                    self.ema_neural_us * 0.85 + us * 0.15
                };
            }
        }

        // 7. Contextual Neural LM scoring + Bigram PMI + Personalization
        // Apply bigram PMI and personalization first, then pre-rank to pick top-8 candidates
        // for neural Context LM scoring so latency stays well under 5 ms and unscored
        // low-rank candidates can NEVER beat scored candidates!
        if self.config.personalized_learning && ctx.may_learn() {
            for cand in &mut pool {
                let key = canonical_frequency_key(&cand.text);
                let p_sc = self
                    .personal
                    .score(ctx, &compact, &key, prev_word, None, now_sec);
                cand.personal_score = p_sc;
            }
        }

        if self.config.context_rerank {
            if let Some(bundle) = &self.model {
                if let Some(prev) = prev_word {
                    if let Some(nexts) = bundle.bigram.next_map.get(prev) {
                        for cand in &mut pool {
                            if let Some((_, sc)) = nexts.iter().find(|(w, _)| w == &cand.text) {
                                cand.bigram_score = *sc;
                            }
                        }
                    }
                }
            }
        }

        let budget = Duration::from_micros(self.config.inference_budget_us.max(1_000));
        if self.config.context_rerank
            && self.config.neural_model
            && has_context
            && compact.len() >= 2
        {
            if let Some(bundle) = &self.model {
                // Pre-rank with traditional features first
                let pre = rerank_candidates(pool, None, false);
                pool = pre.into_iter().map(|(c, _)| c).collect();

                // Focus neural Context LM strictly on full-span homophone contenders
                // (matching the character length of the top candidate) so partial single-char
                // prefixes never jump ahead of full-span words, keeping Top-5 recall & speed high!
                // On slow CPUs where EMA neural latency exceeds budget, adaptively trim candidate
                // count and enter brief cooldown instead of stalling user keystrokes.
                let severe_throttle = if self.low_cpu_cooldown > 0 {
                    self.low_cpu_cooldown -= 1;
                    true
                } else {
                    false
                };
                let max_targets = if low_spec_throttle { 3 } else { 6 };
                let target_chars = pool.first().map_or(0, |c| c.text.chars().count());
                let target_indices: Vec<usize> = if severe_throttle {
                    Vec::new()
                } else {
                    pool.iter()
                        .enumerate()
                        .filter(|(_, c)| {
                            c.text.chars().count() == target_chars
                                && matches!(
                                    c.origin,
                                    CandidateOrigin::NativeRime(_)
                                        | CandidateOrigin::DomainOrJianpin
                                )
                        })
                        .take(max_targets)
                        .map(|(i, _)| i)
                        .collect()
                };

                if target_indices.len() >= 2 {
                    let ctx_str = active_ctx.as_deref().unwrap_or("");
                    let cand_refs: Vec<&str> = target_indices
                        .iter()
                        .map(|&i| pool[i].text.as_str())
                        .collect();
                    let t_lm = Instant::now();
                    let lm_scores = if let Some(lm) = &bundle.context_lm {
                        let cache_hit = self
                            .prefix_cache
                            .as_ref()
                            .is_some_and(|c| c.context_key() == ctx_str);
                        if !cache_hit {
                            self.prefix_cache = Some(lm.encode_prefix(ctx_str));
                        }
                        lm.score_candidates(self.prefix_cache.as_ref().unwrap(), &cand_refs, budget)
                    } else {
                        Vec::new()
                    };
                    let us = t_lm.elapsed().as_micros() as f32;
                    self.ema_neural_us = if self.ema_neural_us == 0.0 {
                        us
                    } else {
                        self.ema_neural_us * 0.85 + us * 0.15
                    };
                    if us > (self.config.inference_budget_us as f32 * 1.8) {
                        self.low_cpu_cooldown = 4;
                    }

                    // Zero-mean normalize ONLY across the compared full-span homophone group
                    // so the best contextual homophone gets a positive lift and weaker ones
                    // shift down slightly without disrupting other candidate tiers!
                    let valid: Vec<f32> = lm_scores
                        .iter()
                        .copied()
                        .filter(|&s| s.is_finite() && s != 0.0)
                        .collect();
                    if valid.len() >= 2 {
                        let mean_lp = valid.iter().sum::<f32>() / (valid.len() as f32);
                        for (&pool_idx, raw_lp) in target_indices.iter().zip(lm_scores) {
                            if raw_lp.is_finite() && raw_lp != 0.0 {
                                pool[pool_idx].context_lm_score =
                                    (raw_lp - mean_lp).clamp(-3.5, 4.5);
                            }
                        }
                    }
                }
            }
        }

        let neural_reranker = if self.config.neural_model {
            self.model.as_ref().and_then(|m| m.reranker.as_ref())
        } else {
            None
        };

        let ranked = rerank_candidates(pool, neural_reranker, has_context);
        let trad = self.config.traditional_chinese;
        let final_out: Vec<FinalCandidate> = ranked
            .into_iter()
            .map(|(cand, score)| {
                let text = if trad
                    && !matches!(
                        cand.origin,
                        CandidateOrigin::ProtectedEntity | CandidateOrigin::MixedEnZh
                    ) {
                    simplified_to_traditional(&cand.text)
                } else {
                    cand.text
                };
                let native_index = match cand.origin {
                    CandidateOrigin::NativeRime(idx) => Some(idx),
                    _ => None,
                };
                FinalCandidate {
                    text,
                    native_index,
                    origin: cand.origin,
                    score,
                    pinyin_match: cand.pinyin_match,
                    context_lm_score: cand.context_lm_score,
                }
            })
            .collect();
        if let Some(key) = cache_key {
            if self.rank_cache.len() >= RANK_CACHE_CAP {
                self.rank_cache.pop_front();
            }
            self.rank_cache.push_back((key, final_out.clone()));
        }
        final_out
    }

    /// Returns context-aware next-word predictions sharing the loaded Context LM.
    pub fn predict_next(&mut self, ctx: &InputContext, now_sec: u64, limit: usize) -> Vec<String> {
        if !self.config.enabled || !self.config.next_word_prediction || !ctx.may_keep_context() {
            return Vec::new();
        }
        let Some(context) = self.short_context(ctx).map(ToOwned::to_owned) else {
            return Vec::new();
        };
        let empty_bigram = model::BigramTable::default();
        let bigram = self
            .model
            .as_ref()
            .map(|m| &m.bigram)
            .unwrap_or(&empty_bigram);
        let lm = if self.config.neural_model {
            self.model.as_ref().and_then(|m| m.context_lm.as_ref())
        } else {
            None
        };
        if let Some(lm) = lm {
            let hit = self
                .prefix_cache
                .as_ref()
                .is_some_and(|c| c.context_key() == context);
            if !hit {
                self.prefix_cache = Some(lm.encode_prefix(&context));
            }
        }
        predict_next_words(
            ctx,
            &context,
            bigram,
            lm,
            self.prefix_cache.as_ref(),
            &self.personal,
            now_sec,
            limit,
        )
    }
}

fn refine_long_sentence<F>(
    compact_pinyin: &str,
    base_sentence: &str,
    bundle: &LoadedModelBundle,
    budget: Duration,
    lookup_rime_alt: &mut F,
) -> Option<String>
where
    F: FnMut(&str, usize) -> Vec<String>,
{
    let lm = bundle.context_lm.as_ref()?;
    let syls = segment_pinyin(compact_pinyin)?;
    let mut chars: Vec<char> = base_sentence.chars().collect();
    if !(6..=20).contains(&syls.len()) || chars.len() != syls.len() {
        return None;
    }
    let start = std::time::Instant::now();
    let n = syls.len();
    let mut changed = false;

    // Inspect trailing 2-syllable phrase plus 1 interior 2-syllable window (single forward pass for GRU!)
    let mut positions: Vec<usize> = Vec::with_capacity(2);
    positions.push(n - 2);
    if n >= 6 {
        positions.push((n / 2).saturating_sub(1).max(2).min(n - 4));
    }

    let max_pos = positions.iter().copied().max().unwrap_or(0);
    let gru_states = match lm {
        ContextLm::Gru(gru) => Some(gru.encode_incremental_states(&chars, max_pos)),
        ContextLm::Transformer(_) => None,
    };

    for pos in positions {
        if start.elapsed() > budget {
            break;
        }
        let span_py = format!("{}{}", syls[pos], syls[pos + 1]);
        let orig_pair: String = chars[pos..pos + 2].iter().collect();
        let alts: Vec<String> = lookup_rime_alt(&span_py, 3)
            .into_iter()
            .filter(|w| {
                w.chars().count() == 2
                    && w != &orig_pair
                    && bundle
                        .bigram
                        .unigram_logp
                        .get(w)
                        .is_none_or(|&lp| lp > -12.0)
            })
            .take(2)
            .collect();
        if alts.is_empty() {
            continue;
        }
        let right_end = (pos + 4).min(n);
        let right_ctx: String = chars[pos + 2..right_end].iter().collect();

        let mut probes: Vec<String> = Vec::with_capacity(alts.len() + 1);
        probes.push(format!("{orig_pair}{right_ctx}"));
        for alt in &alts {
            probes.push(format!("{alt}{right_ctx}"));
        }
        let probe_refs: Vec<&str> = probes.iter().map(String::as_str).collect();
        let scores = match (lm, &gru_states) {
            (ContextLm::Gru(gru), Some(snaps)) if pos < snaps.len() => {
                let prefix = gru.prefix_from_states(snaps[pos].clone());
                gru.score_candidates(&prefix, &probe_refs, budget)
            }
            _ => {
                let left_ctx: String = chars[..pos].iter().collect();
                let prefix = lm.encode_prefix(&left_ctx);
                lm.score_candidates(&prefix, &probe_refs, budget)
            }
        };
        let base_sc = scores[0];
        let mut best_idx = 0usize;
        let mut best_sc = base_sc;
        for (i, &sc) in scores.iter().enumerate().skip(1) {
            if sc > best_sc {
                best_sc = sc;
                best_idx = i;
            }
        }
        // Require a strong log-prob margin so we only fix genuine contextual errors
        if best_idx > 0 && (best_sc - base_sc) >= 0.42 {
            let winner: Vec<char> = alts[best_idx - 1].chars().collect();
            if winner.len() == 2 {
                chars[pos] = winner[0];
                chars[pos + 1] = winner[1];
                changed = true;
            }
        }
    }

    changed.then(|| chars.into_iter().collect())
}

fn compose_mixed_plan<F>(
    plan: &MixedPlan,
    lexicon: &DomainLexicon,
    lookup_rime_alt: &mut F,
) -> Option<String>
where
    F: FnMut(&str, usize) -> Vec<String>,
{
    let mut parts: Vec<String> = Vec::with_capacity(plan.segments.len());
    for seg in &plan.segments {
        match seg {
            MixedSegment::English(e) => parts.push(e.clone()),
            MixedSegment::Number(n) => parts.push(n.clone()),
            MixedSegment::Pinyin(py) => {
                // Try offline domain lexicon exact match first, then Rime top candidate!
                let resolved = lexicon
                    .lookup(py, false, 1)
                    .into_iter()
                    .find(|m| m.exact_pinyin)
                    .map(|m| m.text)
                    .or_else(|| lookup_rime_alt(py, 1).into_iter().next())?;
                parts.push(resolved);
            }
        }
    }
    Some(join_mixed_tokens(&parts))
}

fn trailing_word(context: &str) -> Option<&str> {
    let trimmed = context.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Take trailing 2-3 CJK characters if present
    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    let len = chars.len();
    let start_idx = len.saturating_sub(2);
    Some(&trimmed[chars[start_idx].0..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn master_toggle_falls_back_to_pure_native() {
        let mut pipe = IntelligencePipeline::new(IntelligenceConfig::native_only());
        let ctx = InputContext::default();
        let native = vec!["你好".to_owned(), "拟好".to_owned()];
        let out = pipe.rank("nihao", &ctx, &native, &[], 1000, |_, _| Vec::new());
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].text, "你好");
        assert_eq!(out[0].native_index, Some(0));
    }

    #[test]
    fn mixed_en_zh_composes_with_rime_callback() {
        let mut pipe = IntelligencePipeline::default();
        let ctx = InputContext::default();
        let out = pipe.rank(
            "aiwangguan",
            &ctx,
            &["爱王冠".to_owned()],
            &[],
            1000,
            |py, _| {
                if py == "wangguan" {
                    vec!["网关".to_owned()]
                } else {
                    Vec::new()
                }
            },
        );
        assert_eq!(out[0].text, "AI 网关");
    }

    #[test]
    fn unfinished_last_syllable_keeps_rime_reading_over_tail_guesses() {
        let mut pipe = IntelligencePipeline::default();
        let ctx = InputContext::default();
        let native = ["我也是", "我也", "我"].map(str::to_owned);
        let out = pipe.rank("woyes", &ctx, &native, &[], 1000, |py, _| match py {
            "woyesi" => vec!["我也死".to_owned()],
            "woyesu" => vec!["我也速".to_owned()],
            "woyesa" => vec!["我也撒".to_owned()],
            "woyese" => vec!["我也色".to_owned()],
            "woye" => vec!["我也".to_owned()],
            _ => Vec::new(),
        });
        assert_eq!(
            out[0].text,
            "我也是",
            "{:?}",
            out.iter().map(|c| &c.text).collect::<Vec<_>>()
        );
        assert_eq!(out[0].native_index, Some(0));
    }

    #[test]
    fn same_length_typo_with_partial_looking_tail_is_still_corrected() {
        let mut pipe = IntelligencePipeline::default();
        let ctx = InputContext::default();
        let out = pipe.rank(
            "jintain",
            &ctx,
            &["金台".to_owned()],
            &[],
            1000,
            |py, _| {
                if py == "jintian" {
                    vec!["今天".to_owned()]
                } else {
                    Vec::new()
                }
            },
        );
        assert_eq!(
            out[0].text,
            "今天",
            "{:?}",
            out.iter().map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    #[test]
    fn corrupt_model_does_not_crash_pipeline() {
        let mut pipe = IntelligencePipeline::default();
        assert!(pipe.load_model_bytes(b"NOT_A_VALID_MODEL", None).is_err());
        assert!(pipe.model.is_none());
        let ctx = InputContext::default();
        let out = pipe.rank("nihao", &ctx, &["你好".to_owned()], &[], 1000, |_, _| {
            Vec::new()
        });
        assert_eq!(out[0].text, "你好");
    }
}
