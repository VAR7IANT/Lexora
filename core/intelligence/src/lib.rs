//! Lexora offline intelligent input algorithm pipeline (`#![forbid(unsafe_code)]`).
//!
//! Zero network access, zero Python/PyTorch runtime dependency, deterministic CPU
//! execution, independent feature switches, and automatic fallback to native Rime.

#![forbid(unsafe_code)]

pub mod char_prior;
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

pub use lexora_engine::{FieldKind, InputContext};

pub use config::{FuzzyPinyinConfig, IntelligenceConfig};
pub use detector::{detect_protected_entity, EntityKind};
pub use lexicon::{Domain, DomainLexicon, DynamicHotwordIndex};
pub use mixed::{canonical_english, join_mixed_tokens, segment_mixed, MixedPlan, MixedSegment};
pub use model::{
    encode_personal_adapter_lxmd, encode_personal_adapter_lxmd_with_hotwords, ContextGruModel,
    ContextLm, HotwordLexiconEntry, LmPrefixCache, LoadedModelBundle, ModelError, ModelManifest,
    PersonalAdapter, PersonalAdapterMetadata, PrefixCache, TransformerPrefixCache,
    MODEL_TYPE_PERSONAL_ADAPTER,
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
    hotwords_count: usize,
}

/// Complete offline intelligence coordinator owned by a desktop/mobile input session.
#[derive(Debug)]
pub struct IntelligencePipeline {
    pub config: IntelligenceConfig,
    pub lexicon: DomainLexicon,
    pub dynamic_hotwords: DynamicHotwordIndex,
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
            dynamic_hotwords: DynamicHotwordIndex::default(),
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
        self.dynamic_hotwords = DynamicHotwordIndex::default();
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
        self.dynamic_hotwords = DynamicHotwordIndex::default();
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
        self.dynamic_hotwords = DynamicHotwordIndex::default();
        self.prefix_cache = None;
        self.rank_cache.clear();
        Ok(())
    }

    pub fn unload_model(&mut self) {
        self.model = None;
        self.dynamic_hotwords = DynamicHotwordIndex::default();
        self.clear_caches();
    }

    /// Loads and attaches a `MODEL_TYPE_PERSONAL_ADAPTER` LXMD v1 file onto the active base model.
    /// Rejects base SHA-256 or dimension mismatches without disrupting the base model.
    pub fn load_personal_adapter_file(
        &mut self,
        path: &Path,
        expected_sha256: Option<&str>,
    ) -> Result<(), ModelError> {
        let Some(base) = self.model.as_mut() else {
            return Err(ModelError::IncompatibleAdapter);
        };
        let adapter_bundle = LoadedModelBundle::load_file(path, expected_sha256)?;
        base.attach_personal_adapter(adapter_bundle)?;
        self.dynamic_hotwords = DynamicHotwordIndex::from_entries(&base.hotwords);
        self.clear_caches();
        Ok(())
    }

    /// Loads and attaches a `MODEL_TYPE_PERSONAL_ADAPTER` LXMD v1 buffer onto the active base model.
    pub fn load_personal_adapter_bytes(
        &mut self,
        bytes: &[u8],
        expected_sha256: Option<&str>,
    ) -> Result<(), ModelError> {
        let Some(base) = self.model.as_mut() else {
            return Err(ModelError::IncompatibleAdapter);
        };
        let adapter_bundle = LoadedModelBundle::from_bytes(bytes, expected_sha256)?;
        base.attach_personal_adapter(adapter_bundle)?;
        self.dynamic_hotwords = DynamicHotwordIndex::from_entries(&base.hotwords);
        self.clear_caches();
        Ok(())
    }

    /// Detaches any active personal adapter, restoring pure base model inference immediately.
    pub fn unload_personal_adapter(&mut self) {
        if let Some(base) = self.model.as_mut() {
            base.detach_personal_adapter();
        }
        self.dynamic_hotwords = DynamicHotwordIndex::default();
        self.clear_caches();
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
                hotwords_count: self.dynamic_hotwords.len(),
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
        let is_single_syllable_query = compact.len() == 1 || pinyin::is_syllable(&compact);
        let is_exact_py = is_natural_full_pinyin(&compact);
        // Whole syllables plus an unfinished last one (`woyes` = wo+ye+s): Rime already reads the
        // tail as every syllable it can start, so its candidates are full readings, not garble.
        let is_prefix_py = !is_exact_py && is_pinyin_with_partial_tail(&compact);
        let is_jp = is_jianpin_like(&compact);
        let is_pure_jp = !is_exact_py
            && (2..=6).contains(&compact.len())
            && compact.bytes().all(|b| {
                b.is_ascii_lowercase() && !matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'v')
            })
            && native_candidates
                .first()
                .is_some_and(|c| c.chars().count() == compact.len());
        let is_mixed_jp = !is_exact_py
            && !is_pure_jp
            && mixed_jianpin_segments(&compact).is_some_and(|segs| {
                native_candidates
                    .first()
                    .is_some_and(|c| c.chars().count() == segs)
            });
        let native_exact = is_exact_py || is_pure_jp || is_mixed_jp || is_prefix_py;
        let trad_mode = self.config.traditional_chinese;
        for (rank, text) in native_candidates.iter().enumerate() {
            let base_prior = if is_single_syllable_query {
                9.0 - (rank as f32 * 0.28).min(14.0)
            } else {
                9.0 - (rank as f32 * 0.15).min(4.0)
            };
            let corpus_blended = if let Some(bundle) = self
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
            let personal_uni_boost = self
                .model
                .as_ref()
                .and_then(|b| b.personal_bigram.unigram_logp.get(text))
                .map_or(0.0, |uni| uni.clamp(0.0, 5.0) * 0.75);
            let lexicon_prior = corpus_blended
                + personal_uni_boost
                + char_prior::candidate_prior_delta(text, is_single_syllable_query, trad_mode);
            // If raw input is NOT natural full pinyin and NOT jianpin/mixed-jianpin, Rime's #0 is
            // often garbled partial-syllable output, so downweight its anchor.
            let effective_rank = if !is_exact_py && !is_jp && !is_mixed_jp {
                rank + 3
            } else if self.config.fuzzy_pinyin.enabled
                || (is_single_syllable_query && !has_context)
            {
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
            let allow_jp = self.config.jianpin_expansion
                && !is_exact_py
                && !pinyin::is_syllable(&compact);
            let matches = self.lexicon.lookup(&compact, allow_jp, 8);
            for m in matches {
                let dom_hit = active_domains.contains(&m.domain);
                let is_core_jianpin = m.jianpin_match || m.partial_match;
                if !self.config.domain_lexicon && !is_core_jianpin {
                    continue;
                }
                let is_short_non_core_jp =
                    m.jianpin_match && compact.len() <= 2 && m.domain != Domain::JianpinCore && !dom_hit;
                // Whole-phrase exact matches from domain/jianpin lexicon compete cleanly against
                // Rime's spliced multi-char compounds without artificial rank=None starvation.
                let synth_rank = if (m.exact_pinyin && (m.text.chars().count() >= 3 || dom_hit))
                    || (m.jianpin_match && !is_short_non_core_jp)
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
                    } else if is_short_non_core_jp {
                        0.0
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

            if !self.dynamic_hotwords.is_empty() {
                for m in self.dynamic_hotwords.lookup(&compact, allow_jp, 6) {
                    let is_valid_jp = m.jianpin_match && compact.len() >= 3;
                    let synth_rank = if m.exact_pinyin || is_valid_jp {
                        Some(0)
                    } else {
                        Some(1)
                    };
                    pool.push(RankableCandidate {
                        text: m.text,
                        origin: CandidateOrigin::DomainOrJianpin,
                        rime_rank: synth_rank,
                        lexicon_prior: 8.5 + m.base_weight.clamp(0.0, 6.0) * 0.65,
                        pinyin_match: if m.exact_pinyin { 1.18 } else { 1.10 },
                        completeness: 1.0,
                        context_lm_score: 0.0,
                        bigram_score: 0.0,
                        domain_boost: 0.85,
                        personal_score: 0.0,
                        recency_score: 0.0,
                        correction_confidence: 1.0,
                        mixed_confidence: 0.0,
                        length_feature: 0.8,
                    });
                }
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
            && !is_pure_jp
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
                let lex_hits = self.lexicon.lookup(&corr.corrected, false, 3);
                // When input is already valid natural full pinyin without fuzzy mode, only allow
                // missing-'h' repairs (`surufa -> shurufa`, `zongguo -> zhongguo`) backed by the
                // lexicon, never random single-letter insertions (`suoyi -> suoyin`).
                if is_exact_py
                    && !corr.is_fuzzy
                    && (!is_missing_h_correction(&compact, &corr.corrected) || lex_hits.is_empty())
                {
                    continue;
                }
                // With an unfinished last syllable, only relax strictness for a clean adjacent-key
                // transposition (`jintain -> jintian`, `cesih -> ceshi`) backed by the lexicon or
                // when Rime cannot already cover the syllable count.
                let strict = is_exact_py
                    || (is_prefix_py
                        && !(is_single_adjacent_swap(&compact, &corr.corrected)
                            && is_natural_full_pinyin(&corr.corrected)
                            && (!lex_hits.is_empty()
                                || native_candidates.first().is_none_or(|c| {
                                    c.chars().count()
                                        < segment_pinyin(&corr.corrected).map_or(0, |s| s.len())
                                }))));
                if strict && !corr.is_fuzzy && lex_hits.is_empty() {
                    continue;
                }
                // For valid natural full pinyin without fuzzy mode, never shorten (`nihao -> niao`)!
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

        // 6b. Low-spec CPU throttle check (used below to trim homophone scoring on slow CPUs)
        let low_spec_throttle =
            self.ema_neural_us > (self.config.inference_budget_us as f32 * 1.20);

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
                    for cand in &mut pool {
                        let sc = bundle.effective_bigram_score(prev, &cand.text);
                        if sc > 0.0 {
                            cand.bigram_score = sc;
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
        let personal_bigram = self
            .model
            .as_ref()
            .filter(|m| {
                !m.personal_bigram.next_map.is_empty() || !m.personal_bigram.unigram_logp.is_empty()
            })
            .map(|m| &m.personal_bigram);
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
            personal_bigram,
            lm,
            self.prefix_cache.as_ref(),
            &self.personal,
            now_sec,
            limit,
        )
    }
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

fn is_missing_h_correction(raw: &str, corrected: &str) -> bool {
    let rb = raw.as_bytes();
    let cb = corrected.as_bytes();
    if cb.len() != rb.len() + 1 {
        return false;
    }
    let mut i = 0;
    while i < rb.len() && rb[i] == cb[i] {
        i += 1;
    }
    i > 0
        && cb[i] == b'h'
        && matches!(cb[i - 1], b'z' | b'c' | b's')
        && rb[i..] == cb[i + 1..]
}

fn is_single_adjacent_swap(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() || ab.len() < 2 {
        return false;
    }
    for i in 0..ab.len() - 1 {
        if ab[i] != bb[i] {
            return ab[i] == bb[i + 1]
                && ab[i + 1] == bb[i]
                && ab[..i] == bb[..i]
                && ab[i + 2..] == bb[i + 2..];
        }
    }
    false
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

    #[test]
    fn valid_full_pinyin_is_not_hijacked_by_partial_jianpin_or_insertions() {
        let mut pipe = IntelligencePipeline::default();
        let ctx = InputContext::default();

        // `suoyi` must stay `所以`, not get hijacked by `suoyin -> 索引`
        let suoyi = pipe.rank(
            "suoyi",
            &ctx,
            &["所以".to_owned(), "蓑衣".to_owned()],
            &[],
            1000,
            |py, _| {
                if py == "suoyin" {
                    vec!["索引".to_owned()]
                } else {
                    Vec::new()
                }
            },
        );
        assert_eq!(suoyi[0].text, "所以");

        // `shiji` must keep `实际`, not get hijacked by `shi+ji -> 世界/时间` partial jianpin
        let shiji = pipe.rank(
            "shiji",
            &ctx,
            &["实际".to_owned(), "世纪".to_owned()],
            &[],
            1000,
            |_, _| Vec::new(),
        );
        assert_eq!(shiji[0].text, "实际");

        // `xixi` must keep `嘻嘻`, not get hijacked by `xie+xie -> 谢谢`
        let xixi = pipe.rank(
            "xixi",
            &ctx,
            &["嘻嘻".to_owned(), "细细".to_owned()],
            &[],
            1000,
            |_, _| Vec::new(),
        );
        assert_eq!(xixi[0].text, "嘻嘻");
    }

    #[test]
    fn prefix_typing_and_short_domain_jianpin_respect_everyday_words() {
        let mut pipe = IntelligencePipeline::default();
        let ctx = InputContext::default();

        for (code, rime_top) in [("suanf", "算法"), ("ruanj", "软件"), ("diann", "电脑")] {
            let out = pipe.rank(
                code,
                &ctx,
                &[rime_top.to_owned()],
                &[],
                1000,
                |_, _| vec!["误纠词".to_owned()],
            );
            assert_eq!(out[0].text, rime_top, "prefix {code} lost {rime_top}");
        }

        // Without tech context, `ky` keeps everyday `可以` at #1 while keeping `开源` accessible
        let ky = pipe.rank(
            "ky",
            &ctx,
            &["可以".to_owned(), "科研".to_owned()],
            &[],
            1000,
            |_, _| Vec::new(),
        );
        assert_eq!(ky[0].text, "可以");
        assert!(ky.iter().any(|c| c.text == "开源"));

        // With coding context active, `开源` promotes to #1
        pipe.set_short_context(&ctx, Some("我正在写Rust代码"));
        let ky_tech = pipe.rank(
            "ky",
            &ctx,
            &["可以".to_owned(), "科研".to_owned()],
            &[],
            1000,
            |_, _| Vec::new(),
        );
        assert_eq!(ky_tech[0].text, "开源");
    }

    #[test]
    fn attached_hotword_adapter_ranks_word_formation_and_predicts_next() {
        let mut pipe = IntelligencePipeline::default();
        let ctx = InputContext::default();
        let private_ctx = InputContext::new(lexora_engine::FieldKind::Normal, true);

        // Minimal GRU base model matching the tiny adapter vocab.
        let vocab: Vec<String> = ["<pad>", "<unk>", "<bos>", "<eos>", "具", "身", "智", "能"]
            .into_iter()
            .map(ToOwned::to_owned)
            .collect();
        let mut base_bytes = Vec::new();
        let d = 8usize;
        let v = vocab.len();
        let mk_i8 = |r: usize, c: usize| -> Vec<u8> {
            let mut p = Vec::new();
            let vals = vec![0.05f32; r * c];
            let max_abs = 0.05f32;
            p.extend_from_slice(&(r as u32).to_le_bytes());
            p.extend_from_slice(&(c as u32).to_le_bytes());
            let scale = max_abs / 127.0;
            for _ in 0..r {
                p.extend_from_slice(&scale.to_le_bytes());
            }
            for _ in &vals {
                p.push(127u8);
            }
            p
        };
        let push_sec = |out: &mut Vec<u8>, id: u32, payload: &[u8]| {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
            out.extend_from_slice(payload);
        };
        let push_f32_sec = |out: &mut Vec<u8>, name: &str, dims: &[usize], vals: &[f32]| {
            let mut p = Vec::new();
            let nb = name.as_bytes();
            p.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            p.extend_from_slice(nb);
            p.push(dims.len() as u8);
            for &dim in dims {
                p.extend_from_slice(&(dim as u32).to_le_bytes());
            }
            for &val in vals {
                p.extend_from_slice(&val.to_le_bytes());
            }
            push_sec(out, 2, &p);
        };
        let push_i8_sec = |out: &mut Vec<u8>, name: &str, r: usize, c: usize| {
            let mut p = Vec::new();
            let nb = name.as_bytes();
            p.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            p.extend_from_slice(nb);
            p.extend_from_slice(&mk_i8(r, c));
            push_sec(out, 3, &p);
        };

        base_bytes.extend_from_slice(b"LXMD");
        base_bytes.extend_from_slice(&1u32.to_le_bytes());
        base_bytes.extend_from_slice(&1u32.to_le_bytes()); // MODEL_TYPE_GRU
        base_bytes.extend_from_slice(&1u32.to_le_bytes());
        base_bytes.extend_from_slice(&(v as u32).to_le_bytes());
        base_bytes.extend_from_slice(&(d as u32).to_le_bytes());
        base_bytes.extend_from_slice(&1u32.to_le_bytes());
        base_bytes.extend_from_slice(&0u32.to_le_bytes());

        let mut vp = Vec::new();
        vp.extend_from_slice(&(v as u32).to_le_bytes());
        for tok in &vocab {
            let tb = tok.as_bytes();
            vp.extend_from_slice(&(tb.len() as u16).to_le_bytes());
            vp.extend_from_slice(tb);
        }
        push_sec(&mut base_bytes, 1, &vp);
        push_i8_sec(&mut base_bytes, "embed", v, d);
        push_i8_sec(&mut base_bytes, "gru.0.w_ih", 3 * d, d);
        push_i8_sec(&mut base_bytes, "gru.0.w_hh", 3 * d, d);
        push_f32_sec(&mut base_bytes, "gru.0.b_ih", &[3 * d], &vec![0.0; 3 * d]);
        push_f32_sec(&mut base_bytes, "gru.0.b_hh", &[3 * d], &vec![0.0; 3 * d]);
        push_f32_sec(&mut base_bytes, "out_bias", &[v], &vec![0.0; v]);

        pipe.load_model_bytes(&base_bytes, None).unwrap();
        let base_sha = pipe.model.as_ref().unwrap().sha256_hex.clone();

        let adapter_bytes = encode_personal_adapter_lxmd_with_hotwords(
            d,
            4,
            v,
            &vec![0.0; 4 * d],
            &[0.0; 4],
            &vec![0.0; d * 4],
            &vec![0.0; d],
            &vec![0.0; v],
            &[("智能".to_owned(), 2.8), ("具身智能".to_owned(), 3.2)],
            &[("具身".to_owned(), "智能".to_owned(), 3.5)],
            &[HotwordLexiconEntry {
                pinyin: "ju shen zhi neng".to_owned(),
                text: "具身智能".to_owned(),
                weight: 4.5,
            }],
            &PersonalAdapterMetadata {
                schema: "lexora-personal-adapter-v1".to_owned(),
                base_model_sha256: base_sha,
                alpha: 1.0,
                version: "hotword-test".to_owned(),
                created_unix_sec: 1_700_000_000,
                archived_samples: 1,
                train_steps: 1,
                ema_decay: 0.7,
            },
        )
        .unwrap();
        pipe.load_personal_adapter_bytes(&adapter_bytes, None).unwrap();

        let full = pipe.rank(
            "jushenzhineng",
            &ctx,
            &["据申支能".to_owned()],
            &[],
            1000,
            |_, _| Vec::new(),
        );
        assert_eq!(full[0].text, "具身智能");

        let jp = pipe.rank(
            "jszn",
            &ctx,
            &["精神".to_owned()],
            &[],
            1000,
            |_, _| Vec::new(),
        );
        assert_eq!(jp[0].text, "具身智能");

        pipe.set_short_context(&ctx, Some("具身"));
        let nexts = pipe.predict_next(&ctx, 1000, 5);
        assert_eq!(nexts.first().map(String::as_str), Some("智能"));

        assert!(pipe.predict_next(&private_ctx, 1000, 5).is_empty());
    }
}
