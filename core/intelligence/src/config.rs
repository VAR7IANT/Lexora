use serde::{Deserialize, Serialize};

/// Granular fuzzy-pinyin rules. Always disabled by default and strictly controlled
/// by user preferences so standard pinyin inputs are never degraded unexpectedly.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FuzzyPinyinConfig {
    pub enabled: bool,
    pub zh_z: bool,
    pub ch_c: bool,
    pub sh_s: bool,
    pub n_l: bool,
    pub f_h: bool,
    pub r_l: bool,
    pub in_ing: bool,
    pub en_eng: bool,
    pub an_ang: bool,
}

impl FuzzyPinyinConfig {
    /// Enables all standard Mandarin fuzzy pairs.
    pub fn all_enabled() -> Self {
        Self {
            enabled: true,
            zh_z: true,
            ch_c: true,
            sh_s: true,
            n_l: true,
            f_h: true,
            r_l: true,
            in_ing: true,
            en_eng: true,
            an_ang: true,
        }
    }
}

/// Independent feature toggles for every intelligent algorithm module.
/// Setting `enabled = false` bypasses all enhanced algorithms and falls back
/// directly to the native Rime engine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntelligenceConfig {
    /// Master switch for the intelligence pipeline.
    pub enabled: bool,
    /// Chinese-English mixed input segmentation and canonical casing.
    pub mixed_en_zh: bool,
    /// Protected entity guard (URL, IP, email, path, CLI command, code, version).
    pub entity_protection: bool,
    /// Keyboard-aware pinyin error correction (transposition, omission, extra, adjacent key).
    pub pinyin_correction: bool,
    /// User-configurable fuzzy pinyin expansion.
    pub fuzzy_pinyin: FuzzyPinyinConfig,
    /// Initial-only & partial-full jianpin expansion and reranking.
    pub jianpin_expansion: bool,
    /// Offline domain lexicon (CS, dev, Linux, VPS, network, AI, DB, gaming, office).
    pub domain_lexicon: bool,
    /// Contextual reranking using short-term in-memory context (never persisted).
    pub context_rerank: bool,
    /// Loaded quantized neural / statistical LXMD model scoring (auto-fallback on error).
    pub neural_model: bool,
    /// Next-word / phrase association sharing the context LM.
    pub next_word_prediction: bool,
    /// Time-decayed local personalized learning (blocked in privacy/sensitive mode).
    pub personalized_learning: bool,
    /// Traditional Chinese conversion & regional vocabulary mapping.
    pub traditional_chinese: bool,
    /// Maximum neural inference budget per keystroke in microseconds before graceful fallback.
    pub inference_budget_us: u64,
}

impl Default for IntelligenceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            mixed_en_zh: true,
            entity_protection: true,
            pinyin_correction: true,
            fuzzy_pinyin: FuzzyPinyinConfig::default(),
            jianpin_expansion: true,
            domain_lexicon: true,
            context_rerank: true,
            neural_model: true,
            next_word_prediction: true,
            personalized_learning: false, // Opt-in by default, matching Lexora privacy policy
            traditional_chinese: false,
            inference_budget_us: 12_000,
        }
    }
}

impl IntelligenceConfig {
    /// Pure native Rime passthrough configuration (all intelligence toggles off).
    pub fn native_only() -> Self {
        Self {
            enabled: false,
            mixed_en_zh: false,
            entity_protection: false,
            pinyin_correction: false,
            fuzzy_pinyin: FuzzyPinyinConfig::default(),
            jianpin_expansion: false,
            domain_lexicon: false,
            context_rerank: false,
            neural_model: false,
            next_word_prediction: false,
            personalized_learning: false,
            traditional_chinese: false,
            inference_budget_us: 12_000,
        }
    }
}
