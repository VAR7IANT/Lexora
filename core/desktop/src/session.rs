use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use lexora_dictionary::{Entry, EntryKind, EntrySource, Hlc};
use lexora_engine::{Engine, EngineError, FieldKind, InputContext, Query};
use lexora_intelligence::{
    canonical_frequency_key, detect_protected_entity, expand_shuangpin,
    is_pinyin_with_partial_tail, mixed_jianpin_segments, segment_pinyin, simplified_to_traditional,
    CandidateOrigin, FuzzyPinyinConfig, IntelligenceConfig, IntelligencePipeline, ShuangpinScheme,
};
use lexora_rime::{RimeEngine, MAX_CANDIDATES, MAX_INPUT_BYTES};

use crate::english;

const PAGE_SIZE: usize = 5;
const MAX_MANUAL: usize = 256;
const MAX_LEARNED: usize = 4096;
const MAX_ALIAS_SCAN: usize = 128;
const MAX_HAN_CHARS: usize = 16;
const MAX_LEARNED_CODE_BYTES: usize = 64;
const DAY_MS: u64 = 86_400_000;
const PREVIEW_MS: u64 = 30_000;
/// Learned words for the exact code that the engine did not offer this time.
const MAX_RECALLED: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    Unknown,
    Text,
    Sensitive,
}

#[derive(Clone, Copy)]
pub(crate) enum Key {
    Letter(char),
    Backspace,
    Escape,
    Space,
    Enter,
    Previous,
    Next,
    Choose(usize),
    Toggle,
}

impl Key {
    pub(crate) fn decode(kind: u32, value: u32) -> Option<Self> {
        Some(match kind {
            1 if (b'a' as u32..=b'z' as u32).contains(&value)
                || (b'0' as u32..=b'9' as u32).contains(&value)
                || value == b'\'' as u32 =>
            {
                Self::Letter(char::from_u32(value)?)
            }
            2 if value == 0 => Self::Backspace,
            3 if value == 0 => Self::Escape,
            4 if value == 0 => Self::Space,
            5 if value == 0 => Self::Enter,
            6 if value == 0 => Self::Previous,
            7 if value == 0 => Self::Next,
            8 if value < PAGE_SIZE as u32 => Self::Choose(value as usize),
            9 if value == 0 => Self::Toggle,
            _ => return None,
        })
    }
}

#[derive(Clone)]
struct Candidate {
    text: String,
    native_index: Option<usize>,
    origin: &'static str,
    raw_score: f32,
    pinyin_score: f32,
    context_score: f32,
    base: f32,
    frequency: f32,
    recency: f32,
    correction: f32,
    match_strength: f32,
}

impl Candidate {
    fn new(text: String, native_index: Option<usize>, origin: &'static str) -> Self {
        Self {
            text,
            native_index,
            origin,
            raw_score: 0.0,
            pinyin_score: 0.0,
            context_score: 0.0,
            base: 0.0,
            frequency: 0.0,
            recency: 0.0,
            correction: 0.0,
            match_strength: 0.0,
        }
    }
    fn score(&self) -> f32 {
        self.base + self.frequency + self.recency + self.correction
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct LearnedStats {
    count: u32,
    last_seen_ms: u64,
    corrections: u32,
}

#[derive(Clone)]
struct Preview {
    code: String,
    text: String,
    at_ms: u64,
    correction: bool,
}

#[derive(Clone, Copy)]
struct LearningMatch {
    stats: LearnedStats,
    strength: f32,
    preview: bool,
    preview_correction: bool,
}

type RecencyIndex = BTreeSet<(Reverse<u64>, String, String)>;

#[derive(Clone, Copy)]
struct Pronunciation {
    ends: [u8; MAX_HAN_CHARS],
    count: usize,
}

impl Pronunciation {
    fn parse(code: &str) -> Option<Self> {
        if code.len() > MAX_LEARNED_CODE_BYTES {
            return None;
        }
        let syllables = segment_pinyin(code)?;
        if syllables.len() > MAX_HAN_CHARS {
            return None;
        }
        let mut ends = [0; MAX_HAN_CHARS];
        let mut offset = 0;
        for (syllable, end) in syllables.iter().zip(ends.iter_mut()) {
            offset += syllable.len();
            *end = offset as u8;
        }
        Some(Self {
            ends,
            count: syllables.len(),
        })
    }
}

pub(crate) struct Session {
    engine: RimeEngine,
    aux_engine: Option<RimeEngine>,
    intelligence: IntelligencePipeline,
    scope: Scope,
    chinese: bool,
    private: bool,
    learning: bool,
    shuangpin: ShuangpinScheme,
    raw: String,
    preedit: String,
    page: usize,
    remaining: usize,
    segment_selected: bool,
    cached_ranked: Vec<Candidate>,
    candidates: Vec<Candidate>,
    next_predictions: Vec<String>,
    commit: Option<String>,
    pending_learning: Option<(String, String, bool)>,
    manual: HashMap<String, Vec<String>>,
    frequencies: HashMap<String, HashMap<String, LearnedStats>>,
    english_frequencies: HashMap<String, LearnedStats>,
    recent_by_initial: [RecencyIndex; 26],
    pronunciations: HashMap<String, Option<Pronunciation>>,
    learning_preview: Option<Preview>,
    learned_count: usize,
    last_learning_ms: u64,
}

impl Session {
    pub(crate) fn new(engine: RimeEngine, aux_engine: Option<RimeEngine>) -> Self {
        Self {
            engine,
            aux_engine,
            intelligence: IntelligencePipeline::new(IntelligenceConfig::default()),
            scope: Scope::Unknown,
            chinese: true,
            private: false,
            learning: false,
            shuangpin: ShuangpinScheme::FullPinyin,
            raw: String::new(),
            preedit: String::new(),
            page: 0,
            remaining: 0,
            segment_selected: false,
            cached_ranked: Vec::new(),
            candidates: Vec::new(),
            next_predictions: Vec::new(),
            commit: None,
            pending_learning: None,
            manual: HashMap::new(),
            frequencies: HashMap::new(),
            english_frequencies: HashMap::new(),
            recent_by_initial: std::array::from_fn(|_| BTreeSet::new()),
            pronunciations: HashMap::new(),
            learning_preview: None,
            learned_count: 0,
            last_learning_ms: 0,
        }
    }

    fn input_context(&self) -> InputContext {
        let field = match self.scope {
            Scope::Sensitive => FieldKind::Password,
            Scope::Text | Scope::Unknown => FieldKind::Normal,
        };
        InputContext::new(field, self.private || self.scope != Scope::Text)
    }

    pub(crate) fn set_scope(&mut self, scope: Scope) {
        if self.scope != scope {
            self.reset();
            self.scope = scope;
            if scope != Scope::Text {
                self.intelligence.clear_short_context();
                self.next_predictions.clear();
            }
        }
    }

    pub(crate) fn set_learning(&mut self, enabled: bool) {
        if self.learning != enabled {
            self.pending_learning = None;
            self.learning_preview = None;
        }
        self.learning = enabled;
        // Desktop uses its persisted personal history once, in the final cross-source scorer.
        self.intelligence.config.personalized_learning = false;
    }

    pub(crate) fn set_private(&mut self, enabled: bool) {
        if self.private != enabled {
            self.reset();
            self.private = enabled;
            if enabled {
                self.intelligence.clear_short_context();
                self.next_predictions.clear();
            }
        }
    }

    pub(crate) fn set_intelligence_enabled(&mut self, enabled: bool) {
        self.intelligence.config.enabled = enabled;
    }

    pub(crate) fn set_fuzzy_pinyin(&mut self, enabled: bool) {
        self.intelligence.config.fuzzy_pinyin = if enabled {
            FuzzyPinyinConfig::all_enabled()
        } else {
            FuzzyPinyinConfig::default()
        };
    }

    pub(crate) fn set_traditional(&mut self, enabled: bool) {
        self.intelligence.config.traditional_chinese = enabled;
    }

    pub(crate) fn set_next_word_enabled(&mut self, enabled: bool) {
        self.intelligence.config.next_word_prediction = enabled;
        if !enabled {
            self.next_predictions.clear();
        }
    }

    pub(crate) fn set_neural_model_enabled(&mut self, enabled: bool) {
        self.intelligence.config.neural_model = enabled;
        self.intelligence.clear_caches();
    }

    pub(crate) fn set_shuangpin_xiaohe(&mut self, enabled: bool) {
        self.reset();
        self.shuangpin = if enabled {
            ShuangpinScheme::Xiaohe
        } else if self.shuangpin == ShuangpinScheme::Xiaohe {
            ShuangpinScheme::FullPinyin
        } else {
            self.shuangpin
        };
    }

    pub(crate) fn set_shuangpin_microsoft(&mut self, enabled: bool) {
        self.reset();
        self.shuangpin = if enabled {
            ShuangpinScheme::Microsoft
        } else if self.shuangpin == ShuangpinScheme::Microsoft {
            ShuangpinScheme::FullPinyin
        } else {
            self.shuangpin
        };
    }

    fn effective_input(&self) -> String {
        if self.shuangpin == ShuangpinScheme::FullPinyin {
            self.raw.clone()
        } else {
            expand_shuangpin(&self.raw, self.shuangpin)
        }
    }

    pub(crate) fn load_model_verified(
        &mut self,
        path: &Path,
        expected_sha256: &str,
    ) -> Result<(), SessionError> {
        self.intelligence
            .load_model_file_verified(path, expected_sha256)
            .map_err(|_| SessionError::BadArgument)?;
        self.try_attach_verified_personal_adapter(path);
        Ok(())
    }

    /// Best-effort attaches a SHA-256 + `base_model_sha256` verified `personal-adapter.lxmd`
    /// from the user's Lexora models directory or alongside the base model file.
    /// Any missing, corrupt, or mismatched adapter is silently ignored so base inference stays intact.
    fn try_attach_verified_personal_adapter(&mut self, base_model_path: &Path) {
        let mut search_dirs = Vec::with_capacity(2);
        #[cfg(windows)]
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            if !local_app_data.trim().is_empty() {
                search_dirs.push(
                    std::path::PathBuf::from(local_app_data)
                        .join("Lexora")
                        .join("models"),
                );
            }
        }
        #[cfg(not(windows))]
        {
            if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
                if !xdg.trim().is_empty() {
                    search_dirs.push(std::path::PathBuf::from(xdg).join("lexora").join("models"));
                }
            } else if let Ok(home) = std::env::var("HOME") {
                if !home.trim().is_empty() {
                    search_dirs.push(
                        std::path::PathBuf::from(home)
                            .join(".local")
                            .join("share")
                            .join("lexora")
                            .join("models"),
                    );
                }
            }
        }
        if let Some(parent) = base_model_path.parent() {
            search_dirs.push(parent.to_path_buf());
        }

        for dir in search_dirs {
            let adapter_path = dir.join("personal-adapter.lxmd");
            let sha_path = dir.join("personal-adapter.sha256");
            let Ok(sha_raw) = std::fs::read_to_string(&sha_path) else {
                continue;
            };
            let sha = sha_raw.split_whitespace().next().unwrap_or("");
            if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            if self
                .intelligence
                .load_personal_adapter_file(&adapter_path, Some(sha))
                .is_ok()
            {
                break;
            }
        }
    }

    pub(crate) fn set_context(&mut self, text: Option<&str>) {
        let ctx = self.input_context();
        self.intelligence.set_short_context(&ctx, text);
        self.refresh_next_predictions();
    }

    pub(crate) fn clear_learning(&mut self) {
        self.reset();
        self.replace_learned_snapshot();
        self.intelligence.personal.clear();
        self.intelligence.clear_short_context();
        self.next_predictions.clear();
    }

    pub(crate) fn replace_learned_snapshot(&mut self) {
        self.frequencies.clear();
        self.english_frequencies.clear();
        self.pronunciations.clear();
        for records in &mut self.recent_by_initial {
            records.clear();
        }
        self.learned_count = 0;
        self.last_learning_ms = 0;
    }

    pub(crate) fn record_learned(
        &mut self,
        code: &str,
        text: &str,
        delta: u32,
    ) -> Result<(), SessionError> {
        self.record_learned_internal(code, text, delta, false)
    }

    pub(crate) fn add_word(&mut self, code: &str, text: &str) -> Result<(), SessionError> {
        let entry = Entry::new(EntryKind::Word, code, text, EntrySource::User, Hlc::ZERO)
            .map_err(|_| SessionError::BadArgument)?;
        let code = compact(&entry.code);
        if self
            .manual
            .get(&code)
            .is_some_and(|v| v.contains(&entry.text))
        {
            return Ok(());
        }
        if self.manual.values().map(Vec::len).sum::<usize>() >= MAX_MANUAL {
            return Err(SessionError::Limit);
        }
        self.manual.entry(code).or_default().push(entry.text);
        Ok(())
    }

    pub(crate) fn reset(&mut self) {
        self.engine.reset();
        self.raw.clear();
        self.preedit.clear();
        self.cached_ranked.clear();
        self.candidates.clear();
        self.page = 0;
        self.remaining = 0;
        self.segment_selected = false;
        self.commit = None;
        self.pending_learning = None;
        self.learning_preview = None;
    }

    pub(crate) fn handles(&self, key: Key) -> bool {
        if self.scope == Scope::Sensitive {
            return false;
        }
        match key {
            Key::Toggle => true,
            Key::Letter(ch) => {
                if !self.chinese {
                    return false;
                }
                if ch == '\'' || ch.is_ascii_digit() {
                    !self.raw.is_empty()
                } else {
                    true
                }
            }
            Key::Choose(index) => index < self.candidates.len(),
            Key::Previous => self.page > 0,
            Key::Next => self.remaining > (self.page + 1) * PAGE_SIZE,
            _ => !self.raw.is_empty(),
        }
    }

    pub(crate) fn event(&mut self, key: Key) -> Result<bool, SessionError> {
        self.commit = None;
        self.pending_learning = None;
        if !self.handles(key) {
            return Ok(false);
        }
        match key {
            Key::Letter(ch) => {
                if self.raw.len() < MAX_INPUT_BYTES {
                    self.raw.push(ch);
                    self.refresh(false)?;
                }
            }
            Key::Backspace => {
                self.raw.pop();
                self.segment_selected = false;
                self.refresh(true)?;
            }
            Key::Escape => self.reset(),
            Key::Toggle => {
                self.reset();
                self.chinese = !self.chinese;
            }
            Key::Enter => {
                let eligible = self.learning
                    && self.personalize()
                    && !self.segment_selected
                    && learnable_english(&self.raw);
                let raw = std::mem::take(&mut self.raw);
                let learn = eligible.then(|| (raw.clone(), raw.clone(), false));
                self.reset();
                self.commit = Some(raw);
                self.pending_learning = learn;
            }
            Key::Space if self.candidates.is_empty() => {
                let raw = std::mem::take(&mut self.raw);
                self.reset();
                self.commit = Some(raw);
            }
            Key::Space => self.select(0)?,
            Key::Choose(index) => self.select(index)?,
            Key::Previous => {
                self.page -= 1;
                self.slice_or_read_page()?;
            }
            Key::Next => {
                self.page += 1;
                self.slice_or_read_page()?;
            }
        }
        Ok(true)
    }

    fn personalize(&self) -> bool {
        self.may_learn() && !self.segment_selected
    }

    fn personal_ranking(&self) -> bool {
        self.learning && self.personalize() && detect_protected_entity(&self.raw).is_none()
    }

    fn may_learn(&self) -> bool {
        self.scope == Scope::Text && !self.private
    }

    fn rime_compatible(&self) -> bool {
        !self.raw.is_empty()
            && self
                .raw
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'\'')
    }

    fn refresh(&mut self, restart: bool) -> Result<(), EngineError> {
        if self.raw.is_empty() {
            self.reset();
            return Ok(());
        }
        let eff = self.effective_input();
        if self.rime_compatible() {
            let context = self.input_context();
            let query = Query::new(&eff, 0, &context);
            if restart || self.shuangpin != ShuangpinScheme::FullPinyin {
                self.engine.candidates(&query)?;
            } else {
                self.engine.update_composition(&query)?;
            }
            self.refresh_preedit()?;
        } else {
            self.engine.reset();
            self.preedit = eff;
        }
        self.page = 0;
        self.read_page()
    }

    fn refresh_preedit(&mut self) -> Result<(), EngineError> {
        self.preedit = self.engine.preedit()?.unwrap_or_else(|| self.raw.clone());
        Ok(())
    }

    fn slice_or_read_page(&mut self) -> Result<(), EngineError> {
        if !self.segment_selected
            && self.intelligence.config.enabled
            && !self.cached_ranked.is_empty()
        {
            let offset = self.page * PAGE_SIZE;
            self.remaining = self.cached_ranked.len();
            self.candidates = self
                .cached_ranked
                .iter()
                .skip(offset)
                .take(PAGE_SIZE)
                .cloned()
                .collect();
            return Ok(());
        }
        self.read_page()
    }

    fn read_page(&mut self) -> Result<(), EngineError> {
        let offset = self.page * PAGE_SIZE;

        // During partial segmented selection, strictly preserve native Rime behavior!
        if self.segment_selected || !self.intelligence.config.enabled {
            self.cached_ranked.clear();
            return self.read_page_legacy(offset);
        }

        let eff = self.effective_input();
        let code = self.personalize().then(|| compact(&eff));
        let manual_words: Vec<String> = code
            .as_ref()
            .and_then(|c| self.manual.get(c))
            .cloned()
            .unwrap_or_default();
        let (english_front, english_after_first) = self.english_suggestions();

        let native = if self.rime_compatible() {
            let fetch_limit = if eff.len() == 1
                || (eff.len() <= 6
                    && !eff.contains('\'')
                    && segment_pinyin(&eff).is_some_and(|s| s.len() == 1))
            {
                64
            } else {
                32
            };
            self.engine.candidate_page(0, fetch_limit)?
        } else {
            Vec::new()
        };
        let native_texts: Vec<String> = native.into_iter().map(|c| c.text).collect();
        let ctx = self.input_context();
        let now_sec = now_epoch_secs();
        let aux = &mut self.aux_engine;

        let ranked = self.intelligence.rank(
            &eff,
            &ctx,
            &native_texts,
            &manual_words,
            now_sec,
            |alt_py, limit| query_aux_rime(aux, alt_py, limit),
        );

        let has_mixed_top = ranked.first().is_some_and(|c| {
            matches!(
                c.origin,
                CandidateOrigin::MixedEnZh | CandidateOrigin::ProtectedEntity
            )
        });

        let mut final_list: Vec<Candidate> = Vec::with_capacity(ranked.len() + 6);
        let push_unique = |list: &mut Vec<Candidate>, cand: Candidate| {
            if !list.iter().any(|c| c.text == cand.text) {
                list.push(cand);
            }
        };

        // Preserve manual words first
        for word in &manual_words {
            push_unique(
                &mut final_list,
                Candidate::new(word.clone(), None, "manual"),
            );
        }

        // Pure English near-matches go front ONLY when input is NOT mixed EN-ZH,
        // NOT a jianpin/domain lexicon match, and NOT a pinyin typo correction
        // (while still keeping exact/prefix/learned English words and pure English typos like `pyhton`).
        let top_is_zh_enhanced = ranked.first().is_some_and(|c| {
            matches!(
                c.origin,
                CandidateOrigin::PinyinCorrected | CandidateOrigin::DomainOrJianpin
            )
        });
        let raw_is_exact_or_prefix_eng = english_front.iter().any(|w| {
            w == &self.raw
                || w.starts_with(&self.raw)
                || (self.personal_ranking()
                    && self.english_frequencies.get(w).is_some_and(|record| {
                        now_epoch_ms().saturating_sub(record.last_seen_ms) <= 30 * DAY_MS
                    }))
        });
        if !has_mixed_top
            && !english_front.is_empty()
            && (!top_is_zh_enhanced
                || raw_is_exact_or_prefix_eng
                || detect_protected_entity(&self.raw).is_some())
        {
            for w in &english_front {
                push_unique(&mut final_list, Candidate::new(w.clone(), None, "english"));
            }
        }

        let mut ranked_iter = ranked.into_iter().map(|c| {
            let origin = match c.origin {
                CandidateOrigin::NativeRime(_) => "rime",
                CandidateOrigin::MixedEnZh => "mixed",
                CandidateOrigin::ProtectedEntity => "protected",
                CandidateOrigin::PinyinCorrected => "pinyin-corrected",
                CandidateOrigin::DomainOrJianpin => "lexicon",
                CandidateOrigin::ManualUser => "manual",
            };
            let mut candidate = Candidate::new(c.text, c.native_index, origin);
            candidate.raw_score = c.score;
            candidate.pinyin_score = c.pinyin_match;
            candidate.context_score = c.context_lm_score;
            candidate
        });
        if !english_after_first.is_empty() {
            for c in ranked_iter.by_ref().take(3) {
                push_unique(&mut final_list, c);
            }
            for w in &english_after_first {
                push_unique(&mut final_list, Candidate::new(w.clone(), None, "english"));
            }
        }
        for c in ranked_iter {
            push_unique(&mut final_list, c);
        }
        // Any remaining English suggestions go after Chinese candidates
        for w in &english_front {
            push_unique(&mut final_list, Candidate::new(w.clone(), None, "english"));
        }

        self.rank_personal(
            &mut final_list,
            &eff,
            self.intelligence.config.traditional_chinese,
        );
        self.remaining = final_list.len();
        self.cached_ranked = final_list;
        self.candidates = self
            .cached_ranked
            .iter()
            .skip(offset)
            .take(PAGE_SIZE)
            .cloned()
            .collect();
        Ok(())
    }

    fn read_page_legacy(&mut self, offset: usize) -> Result<(), EngineError> {
        let code = self.personalize().then(|| compact(&self.raw));
        let manual = code.as_ref().and_then(|code| self.manual.get(code));
        let has_personal =
            self.personal_ranking() && (self.learned_count > 0 || self.learning_preview.is_some());
        let (english_front, english_after_first) = self.english_suggestions();
        let has_english = !english_front.is_empty() || !english_after_first.is_empty();
        let ranked = manual.is_some() || has_personal || has_english;
        let native_offset = if ranked { 0 } else { offset };
        let native_limit = if ranked {
            MAX_CANDIDATES
        } else {
            PAGE_SIZE + 1
        };
        let native = self.engine.candidate_page(native_offset, native_limit)?;
        if !ranked {
            self.remaining = offset + native.len();
            self.candidates = native
                .into_iter()
                .take(PAGE_SIZE)
                .enumerate()
                .map(|(index, candidate)| {
                    let mut cand = Candidate::new(candidate.text, Some(index), "rime");
                    cand.base = base_for_position(offset + index);
                    cand
                })
                .collect();
            return Ok(());
        }
        let mut candidates = Vec::new();
        if let Some(words) = manual {
            candidates.extend(
                words
                    .iter()
                    .cloned()
                    .map(|text| Candidate::new(text, None, "manual")),
            );
        }
        for word in &english_front {
            if !candidates.iter().any(|c| c.text == *word) {
                candidates.push(Candidate::new(word.clone(), None, "english"));
            }
        }
        let native: Vec<_> = native
            .into_iter()
            .enumerate()
            .filter(|(_, c)| {
                !manual.is_some_and(|words| words.contains(&c.text))
                    && !english_front.iter().any(|w| w == &c.text)
                    && !english_after_first.iter().any(|w| w == &c.text)
            })
            .collect();
        let mut native_iter = native
            .into_iter()
            .map(|(index, candidate)| Candidate::new(candidate.text, Some(index), "rime"));
        if !english_after_first.is_empty() {
            for c in native_iter.by_ref().take(3) {
                candidates.push(c);
            }
            for word in &english_after_first {
                if !candidates.iter().any(|c| c.text == *word) {
                    candidates.push(Candidate::new(word.clone(), None, "english"));
                }
            }
        }
        candidates.extend(native_iter);
        self.rank_personal(&mut candidates, &self.effective_input(), false);
        self.remaining = candidates.len();
        self.candidates = candidates
            .into_iter()
            .skip(offset)
            .take(PAGE_SIZE)
            .collect();
        Ok(())
    }

    fn english_suggestions(&self) -> (Vec<String>, Vec<String>) {
        if self.segment_selected
            || self.raw.len() < 3
            || self.raw.contains('\'')
            || !self.raw.bytes().all(|b| b.is_ascii_lowercase())
        {
            return (Vec::new(), Vec::new());
        }
        // The English lookup contributes candidates, not an alternative personal ranking.
        let learned: HashMap<String, u32> = if self.personal_ranking() {
            let now = now_epoch_ms();
            self.english_frequencies
                .iter()
                .map(|(word, stats)| (word.clone(), 1 + (retention(*stats, now) * 1_000.0) as u32))
                .collect()
        } else {
            HashMap::new()
        };
        let matches = english::suggest_with_learned(&self.raw, &learned, 3);
        if matches.is_empty() {
            return (Vec::new(), Vec::new());
        }
        if english::is_valid_full_pinyin(&self.raw) {
            let hints = matches
                .into_iter()
                .filter(|(w, tier)| *tier == 0 || learned.contains_key(w))
                .take(1)
                .map(|(w, _)| w)
                .collect();
            return (Vec::new(), hints);
        }
        // Whole syllables plus an unfinished one (`woyes`) or mixed jianpin (`weism`) are
        // Chinese being typed: a two-edit English guess must not jump ahead of the Chinese reading.
        let partial_pinyin =
            is_pinyin_with_partial_tail(&self.raw) || mixed_jianpin_segments(&self.raw).is_some();
        if self.raw.len() == 3 {
            let exact: Vec<_> = matches
                .into_iter()
                .filter(|(_, tier)| *tier == 0)
                .map(|(w, _)| w)
                .collect();
            return (exact, Vec::new());
        }
        let front = matches
            .into_iter()
            .filter(|(_, tier)| !partial_pinyin || *tier <= 2)
            .map(|(w, _)| w)
            .collect();
        (front, Vec::new())
    }

    fn select(&mut self, index: usize) -> Result<(), EngineError> {
        let Some(chosen) = self.candidates.get(index) else {
            return Ok(());
        };
        let segmented = self.segment_selected;
        let was_non_top1 = segmented || self.page > 0 || index > 0;
        let allowed = self.learning && self.may_learn();
        let chosen_text = chosen.text.clone();
        let result = match chosen.native_index {
            Some(idx) => self.engine.select_candidate(idx)?,
            None => Some(chosen_text.clone()),
        };
        if let Some(text) = result {
            // A phrase finished piece by piece (`我也` then `是`) is learned whole for the full
            // code, as a direct pick is, so the next time it comes back in one step.
            let learnable_pick = if segmented {
                learnable(&text)
            } else {
                text == chosen_text && (learnable(&text) || learnable_english(&text))
            };
            let learn = (allowed && learnable_pick)
                .then(|| (compact(&self.effective_input()), text.clone(), was_non_top1));
            self.reset();
            let ctx = self.input_context();
            self.intelligence.append_short_context(&ctx, &text);
            self.refresh_next_predictions();
            self.commit = Some(text);
            self.pending_learning = learn;
        } else {
            self.segment_selected = true;
            self.page = 0;
            self.refresh_preedit()?;
            self.read_page()?;
        }
        Ok(())
    }

    fn refresh_next_predictions(&mut self) {
        let ctx = self.input_context();
        self.next_predictions = self.intelligence.predict_next(&ctx, now_epoch_secs(), 5);
    }

    pub(crate) fn finish_commit(&mut self, inserted: bool) {
        self.commit = None;
        if let Some((code, text, was_non_top1)) = self.pending_learning.take().filter(|_| inserted)
        {
            let _ = self.record_learned_internal(&code, &text, 1, was_non_top1);
        }
    }

    fn record_learned_internal(
        &mut self,
        code: &str,
        text: &str,
        delta: u32,
        is_correction: bool,
    ) -> Result<(), SessionError> {
        if delta == 0 {
            return Err(SessionError::BadArgument);
        }
        let (key, word, english) = learning_key(code, text).ok_or(SessionError::BadArgument)?;
        let prev = self.stats(&key, &word, english).unwrap_or_default();
        self.record_learned_v2(
            code,
            text,
            prev.count.saturating_add(delta),
            now_epoch_ms().max(self.last_learning_ms.saturating_add(1)),
            prev.corrections
                .saturating_add(if is_correction { delta } else { 0 }),
        )
    }

    fn stats(&self, code: &str, word: &str, english: bool) -> Option<LearnedStats> {
        if english {
            self.english_frequencies.get(word).copied()
        } else {
            self.frequencies.get(code)?.get(word).copied()
        }
    }

    pub(crate) fn record_learned_v2(
        &mut self,
        code: &str,
        text: &str,
        count: u32,
        last_seen_ms: u64,
        corrections: u32,
    ) -> Result<(), SessionError> {
        let (key, word, english) = learning_key(code, text).ok_or(SessionError::BadArgument)?;
        if corrections > count {
            return Err(SessionError::BadArgument);
        }
        let last_seen_ms = last_seen_ms.min(now_epoch_ms().saturating_add(1_000));
        let old = self.stats(&key, &word, english);
        if count > 0
            && old.is_some_and(|prev| {
                (prev.last_seen_ms, prev.count, prev.corrections)
                    > (last_seen_ms, count, corrections)
            })
        {
            // The Windows snapshot can contain both scripts for the same canonical pair.
            // Replaying an older variant must not undo a newer confirmed preference.
            return Ok(());
        }
        self.last_learning_ms = self.last_learning_ms.max(last_seen_ms);
        if count == 0 {
            if let Some(old) = old {
                self.remove_record(&key, &word, english, old);
            }
        } else {
            if let Some(old) = old {
                if !english {
                    self.recent_by_initial[initial(&key)].remove(&(
                        Reverse(old.last_seen_ms),
                        key.clone(),
                        word.clone(),
                    ));
                }
            } else {
                if self.learned_count >= MAX_LEARNED {
                    self.evict_record();
                }
                self.learned_count += 1;
            }
            let stats = LearnedStats {
                count,
                last_seen_ms,
                corrections,
            };
            if english {
                self.english_frequencies.insert(word.clone(), stats);
            } else {
                self.recent_by_initial[initial(&key)].insert((
                    Reverse(last_seen_ms),
                    key.clone(),
                    word.clone(),
                ));
                if !self.pronunciations.contains_key(&key) {
                    self.pronunciations
                        .insert(key.clone(), Pronunciation::parse(&key));
                }
                self.frequencies
                    .entry(key.clone())
                    .or_default()
                    .insert(word.clone(), stats);
            }
        }
        if self
            .learning_preview
            .as_ref()
            .is_some_and(|p| p.code == key && p.text == word)
        {
            self.learning_preview = None;
        }
        Ok(())
    }

    fn remove_record(&mut self, code: &str, word: &str, english: bool, old: LearnedStats) {
        if english {
            self.english_frequencies.remove(word);
        } else {
            self.recent_by_initial[initial(code)].remove(&(
                Reverse(old.last_seen_ms),
                code.to_owned(),
                word.to_owned(),
            ));
            if let Some(words) = self.frequencies.get_mut(code) {
                words.remove(word);
                if words.is_empty() {
                    self.frequencies.remove(code);
                    self.pronunciations.remove(code);
                }
            }
        }
        self.learned_count -= 1;
    }

    fn evict_record(&mut self) {
        let now = now_epoch_ms();
        let zh = self.frequencies.iter().flat_map(|(code, words)| {
            words
                .iter()
                .map(move |(word, stats)| (code.as_str(), word.as_str(), *stats, false))
        });
        let en = self
            .english_frequencies
            .iter()
            .map(|(word, stats)| (word.as_str(), word.as_str(), *stats, true));
        let victim = zh
            .chain(en)
            .min_by(|a, b| {
                retention(a.2, now)
                    .total_cmp(&retention(b.2, now))
                    .then_with(|| a.2.last_seen_ms.cmp(&b.2.last_seen_ms))
                    .then_with(|| a.0.cmp(b.0))
                    .then_with(|| a.1.cmp(b.1))
            })
            .map(|(code, word, stats, en)| (code.to_owned(), word.to_owned(), stats, en));
        if let Some((code, word, stats, en)) = victim {
            self.remove_record(&code, &word, en, stats);
        }
    }

    pub(crate) fn preview_learned(
        &mut self,
        code: &str,
        text: &str,
        correction: bool,
    ) -> Result<(), SessionError> {
        if !self.learning || !self.may_learn() {
            return Err(SessionError::BadArgument);
        }
        let (code, text, _) = learning_key(code, text).ok_or(SessionError::BadArgument)?;
        self.learning_preview = Some(Preview {
            code,
            text,
            at_ms: now_epoch_ms(),
            correction,
        });
        Ok(())
    }

    pub(crate) fn cancel_learning_preview(&mut self) {
        self.learning_preview = None;
    }

    pub(crate) fn candidate_diagnostic(&self, index: usize) -> Option<String> {
        if self.private || self.scope != Scope::Text {
            return None;
        }
        let c = self.candidates.get(index)?;
        Some(format!(
            "source={} base={:.3} engine={:.3} pinyin={:.3} lm={:.3} learning={:.3} recency={:.3} correction={:.3} match={:.2} final={:.3}",
            c.origin, c.base, c.raw_score, c.pinyin_score, c.context_score, c.frequency, c.recency,
            c.correction, c.match_strength, c.score(),
        ))
    }

    fn rank_personal(&self, candidates: &mut Vec<Candidate>, effective: &str, traditional: bool) {
        // The base preserves ordinary cross-source ordering; score margins retain context/LM
        // confidence without treating unrelated sources' raw numeric scales as equivalent.
        let top_score = candidates
            .iter()
            .find(|c| c.raw_score.is_finite() && c.raw_score != 0.0)
            .map_or(0.0, |c| c.raw_score);
        let mut ceiling = 1.0_f32;
        for (position, candidate) in candidates.iter_mut().enumerate() {
            let confidence_margin = if candidate.raw_score != 0.0 {
                ((top_score - candidate.raw_score) * 0.035).clamp(0.0, 0.21)
            } else {
                0.0
            };
            candidate.base = (base_for_position(position) - confidence_margin).min(ceiling);
            ceiling = candidate.base - 0.000_1;
        }
        if !self.personal_ranking() || (self.learned_count == 0 && self.learning_preview.is_none())
        {
            return;
        }
        let raw = compact(&self.raw);
        let code = compact(effective);
        if raw.is_empty() || code.is_empty() || !self.rime_compatible() {
            return;
        }
        let now = now_epoch_ms();
        let mut history: HashMap<String, LearningMatch> = HashMap::new();
        let exact = |stats| LearningMatch {
            stats,
            strength: 1.0,
            preview: false,
            preview_correction: false,
        };
        let mut found: BTreeSet<String> = candidates
            .iter()
            .map(|c| canonical_frequency_key(&c.text))
            .collect();
        // Exact typed encoding and expanded shuangpin may share one learned pair.
        for key in [raw.as_str(), code.as_str()] {
            if let Some(words) = self.frequencies.get(key) {
                for (word, stats) in words {
                    keep_best(&mut history, word, exact(*stats), now);
                }
            }
        }
        // Cross-code recall is only grounded in a complete previously observed spelling.
        // Reverse transfer from an abbreviation requires the current engine to offer the
        // exact word, so an ambiguous short code cannot invent words for a new reading.
        if self.shuangpin == ShuangpinScheme::FullPinyin && code.len() <= MAX_LEARNED_CODE_BYTES {
            let query_pronunciation = Pronunciation::parse(&code);
            for (_, key, text) in self.recent_by_initial[initial(&code)]
                .iter()
                .take(MAX_ALIAS_SCAN)
            {
                if key == &code {
                    continue;
                }
                let count = text.chars().count();
                let recorded_pronunciation = self.pronunciations.get(key).copied().flatten();
                let strength = alias_strength(
                    key,
                    recorded_pronunciation,
                    &code,
                    query_pronunciation,
                    count,
                    found.contains(text),
                );
                if strength > 0.0 {
                    if let Some(stats) = self.stats(key, text, false) {
                        keep_best(
                            &mut history,
                            text,
                            LearningMatch {
                                strength,
                                ..exact(stats)
                            },
                            now,
                        );
                    }
                }
            }
        }
        for cand in candidates.iter().filter(|c| c.origin == "english") {
            if let Some(stats) = self.english_frequencies.get(&cand.text) {
                let strength = if raw == cand.text { 1.0 } else { 0.45 };
                keep_best(
                    &mut history,
                    &cand.text,
                    LearningMatch {
                        strength,
                        ..exact(*stats)
                    },
                    now,
                );
            }
        }
        if let Some(p) = self.learning_preview.as_ref().filter(|p| {
            now.saturating_sub(p.at_ms) <= PREVIEW_MS && (p.code == raw || p.code == code)
        }) {
            let value = history
                .entry(p.text.clone())
                .or_insert_with(|| exact(LearnedStats::default()));
            value.strength = 1.0;
            value.preview = true;
            value.preview_correction = p.correction;
        }
        let preferred = history
            .iter()
            .filter(|(_, item)| {
                item.strength == 1.0
                    && (item.preview || (item.stats.count > 0 && item.stats.last_seen_ms > 0))
            })
            .max_by(|(a_word, a), (b_word, b)| {
                a.preview
                    .cmp(&b.preview)
                    .then_with(|| a.stats.last_seen_ms.cmp(&b.stats.last_seen_ms))
                    .then_with(|| a.stats.corrections.cmp(&b.stats.corrections))
                    .then_with(|| a.stats.count.cmp(&b.stats.count))
                    .then_with(|| b_word.cmp(a_word))
            })
            .map(|(word, _)| word.as_str());
        let preference = |word: &str, item: LearningMatch| {
            let repeated = repeated_preference(item, now);
            if preferred == Some(word) {
                let recent = if item.preview_correction {
                    2.10
                } else {
                    2.10 * decay(item.stats.last_seen_ms, now, DAY_MS / 12)
                };
                recent.max(repeated)
            } else {
                repeated
            }
        };
        let mut missing: Vec<_> = history
            .iter()
            .filter(|(word, _)| learnable(word) && !found.contains(*word))
            .collect();
        missing.sort_by(|a, b| {
            (learning_score(*b.1, now) + preference(b.0, *b.1))
                .total_cmp(&(learning_score(*a.1, now) + preference(a.0, *a.1)))
                .then_with(|| a.0.cmp(b.0))
        });
        for (word, metadata) in missing.into_iter().take(MAX_RECALLED) {
            if learning_score(*metadata, now) + preference(word, *metadata) < 0.12 {
                continue;
            }
            let text = if traditional {
                simplified_to_traditional(word)
            } else {
                word.clone()
            };
            if found.insert(word.clone()) {
                let mut candidate = Candidate::new(text, None, "learned");
                candidate.base = 0.17 + 0.08 * metadata.strength;
                candidates.push(candidate);
            }
        }
        for candidate in candidates.iter_mut() {
            let word = canonical_frequency_key(&candidate.text);
            if let Some(metadata) = history.get(&word) {
                let (frequency, recency, correction) = learning_components(*metadata, now);
                candidate.frequency = frequency;
                candidate.recency = recency;
                candidate.correction = correction + preference(&word, *metadata);
                candidate.match_strength = metadata.strength;
            }
        }
        // Manual and protected candidates are semantics, not learned scores; keep their priority.
        candidates.sort_by(|a, b| {
            source_priority(b.origin)
                .cmp(&source_priority(a.origin))
                // Recent exact successful insertion wins even over another word's
                // accumulated preference. Manual/protected source semantics stay first.
                .then_with(|| {
                    let recent = |c: &Candidate| {
                        preferred == Some(canonical_frequency_key(&c.text).as_str())
                    };
                    recent(b).cmp(&recent(a))
                })
                .then_with(|| b.score().total_cmp(&a.score()))
        });
    }

    pub(crate) fn snapshot(&self, handled: bool) -> (u32, usize, usize) {
        let flags = u32::from(handled)
            | (u32::from(!self.raw.is_empty()) << 1)
            | (u32::from(self.commit.is_some()) << 2)
            | (u32::from(self.chinese) << 3)
            | (u32::from(self.private) << 4)
            | (u32::from(self.learning) << 5);
        (flags, self.candidates.len(), self.page)
    }

    pub(crate) fn text(&self, kind: u32, index: usize) -> Option<&str> {
        match kind {
            1 => Some(&self.preedit),
            2 => self.candidates.get(index).map(|c| c.text.as_str()),
            3 => self.commit.as_deref(),
            4 => self.next_predictions.get(index).map(String::as_str),
            _ => None,
        }
    }
}

fn source_priority(origin: &str) -> u8 {
    match origin {
        "manual" => 2,
        "protected" => 1,
        _ => 0,
    }
}

fn base_for_position(position: usize) -> f32 {
    // Flatten large lists into a bounded range without losing baseline order.
    0.64 / (1.0 + 0.38 * position as f32) + 0.04
}

fn initial(code: &str) -> usize {
    (code.as_bytes()[0] - b'a') as usize
}

fn learning_key(code: &str, text: &str) -> Option<(String, String, bool)> {
    if learnable_english(text) {
        return Some((text.to_owned(), text.to_owned(), true));
    }
    if !learnable(text)
        || code.is_empty()
        || code.len() > MAX_LEARNED_CODE_BYTES
        || !code.bytes().all(|b| b.is_ascii_lowercase() || b == b'\'')
    {
        return None;
    }
    let code = compact(code);
    (!code.is_empty()).then(|| (code, canonical_frequency_key(text), false))
}

fn decay(last_seen: u64, now: u64, half_life_ms: u64) -> f32 {
    if last_seen == 0 {
        return 0.0;
    }
    (-(now.saturating_sub(last_seen) as f32 / half_life_ms as f32)).exp2()
}

fn retention(stats: LearnedStats, now: u64) -> f32 {
    (stats.count as f32).ln_1p().min(4.0) * decay(stats.last_seen_ms, now, 30 * DAY_MS)
        + 0.25
            * (stats.corrections as f32).ln_1p().min(3.0)
            * decay(stats.last_seen_ms, now, 30 * DAY_MS)
}

fn learning_components(record: LearningMatch, now: u64) -> (f32, f32, f32) {
    let stats = record.stats;
    let frequency = ((stats.count as f32).ln_1p() * 0.18).min(0.52)
        * decay(stats.last_seen_ms, now, 21 * DAY_MS);
    let recency = (0.39 * decay(stats.last_seen_ms, now, DAY_MS / 2)).max(if record.preview {
        0.39
    } else {
        0.0
    });
    let correction = if stats.corrections > 0 {
        0.76 * decay(stats.last_seen_ms, now, DAY_MS / 48)
            + ((stats.corrections.saturating_sub(1) as f32).ln_1p() * 0.14).min(0.30)
                * decay(stats.last_seen_ms, now, 14 * DAY_MS)
    } else {
        0.0
    };
    let correction = correction.max(if record.preview_correction { 0.76 } else { 0.0 });
    let s = record.strength;
    (frequency * s, recency * s, correction * s)
}

fn repeated_preference(item: LearningMatch, now: u64) -> f32 {
    if item.strength == 1.0
        && (item.stats.corrections >= 2 || (item.stats.corrections > 0 && item.stats.count >= 3))
    {
        // Repeated confirmations create a sustained but finite preference. Context
        // can matter again as that signal ages.
        1.45 * decay(item.stats.last_seen_ms, now, 14 * DAY_MS)
    } else {
        0.0
    }
}

fn learning_score(record: LearningMatch, now: u64) -> f32 {
    let (a, b, c) = learning_components(record, now);
    a + b + c
}

fn keep_best(history: &mut HashMap<String, LearningMatch>, word: &str, m: LearningMatch, now: u64) {
    if let Some(old) = history.get_mut(word) {
        let strength = |item: LearningMatch| {
            // Keep a recent exact correction attached to this code even if a
            // different spelling happened to have more usage for the same word.
            let specific =
                item.strength == 1.0 && item.stats.count > 0 && item.stats.last_seen_ms > 0;
            (
                specific,
                learning_score(item, now) + repeated_preference(item, now),
            )
        };
        let new = strength(m);
        let current = strength(*old);
        if new
            .0
            .cmp(&current.0)
            .then_with(|| new.1.total_cmp(&current.1))
            .is_gt()
        {
            *old = m;
        }
    } else {
        history.insert(word.to_owned(), m);
    }
}

fn alias_strength(
    recorded: &str,
    recorded_pronunciation: Option<Pronunciation>,
    query: &str,
    query_pronunciation: Option<Pronunciation>,
    chars: usize,
    listed: bool,
) -> f32 {
    let expected = |p: Pronunciation| p.count == chars;
    if let Some(full) = recorded_pronunciation.filter(|&p| expected(p)) {
        // Any input that is already a complete valid full-pinyin spelling (whether
        // 1 syllable like `jin`/`fang`/`hen` or multi-syllable like `wohen`/`nihai`)
        // must not be hijacked by cross-code recall of a longer learned phrase.
        if query_pronunciation.is_none() && prefix_sequence_matches(query, recorded, full) {
            return 0.66;
        }
    }
    if listed {
        if let Some(full) = query_pronunciation.filter(|&p| expected(p)) {
            if prefix_sequence_matches(recorded, query, full) {
                return 0.52;
            }
        }
    }
    0.0
}

fn prefix_sequence_matches(short: &str, full: &str, pronunciation: Pronunciation) -> bool {
    if full.len() <= short.len() || short.len() < pronunciation.count || pronunciation.count < 2 {
        return false;
    }
    let short = short.as_bytes();
    let mut reachable = [false; MAX_LEARNED_CODE_BYTES + 1];
    reachable[0] = true;
    let mut start = 0;
    for end in pronunciation.ends[..pronunciation.count]
        .iter()
        .copied()
        .map(usize::from)
    {
        let syllable = &full.as_bytes()[start..end];
        start = end;
        let mut next = [false; MAX_LEARNED_CODE_BYTES + 1];
        for pos in 0..short.len() {
            if reachable[pos] {
                for n in 1..=syllable.len().min(short.len() - pos) {
                    if syllable[..n] == short[pos..pos + n] {
                        next[pos + n] = true;
                    }
                }
            }
        }
        reachable = next;
    }
    reachable[short.len()]
}

fn query_aux_rime(aux: &mut Option<RimeEngine>, pinyin: &str, limit: usize) -> Vec<String> {
    let Some(engine) = aux.as_mut() else {
        return Vec::new();
    };
    if pinyin.is_empty()
        || pinyin.len() > MAX_INPUT_BYTES
        || !pinyin.bytes().all(|b| b.is_ascii_lowercase() || b == b'\'')
    {
        return Vec::new();
    }
    let ctx = InputContext::new(FieldKind::Normal, true);
    let q = Query::new(pinyin, limit, &ctx);
    let out = engine
        .candidates(&q)
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.text)
        .collect();
    engine.reset();
    out
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().try_into().unwrap_or(u64::MAX))
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn compact(code: &str) -> String {
    code.chars().filter(char::is_ascii_lowercase).collect()
}

fn learnable(text: &str) -> bool {
    let length = text.chars().count();
    (1..=MAX_HAN_CHARS).contains(&length)
        && text
            .chars()
            .all(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch))
}

fn learnable_english(text: &str) -> bool {
    crate::learning::english_word(text)
}

pub(crate) enum SessionError {
    BadArgument,
    Limit,
    Backend,
}

impl From<EngineError> for SessionError {
    fn from(_: EngineError) -> Self {
        Self::Backend
    }
}

#[cfg(test)]
mod learning_rank_tests {
    use super::*;

    fn rec(count: u32, last_seen_ms: u64, corrections: u32) -> LearningMatch {
        LearningMatch {
            stats: LearnedStats {
                count,
                last_seen_ms,
                corrections,
            },
            strength: 1.0,
            preview: false,
            preview_correction: false,
        }
    }

    #[test]
    fn frequency_saturates_and_decays_without_overriding_context() {
        let now = 200 * DAY_MS;
        let same_time = now - 120 * DAY_MS;
        let large_prior = rec(u32::MAX, same_time, 0);
        assert!(learning_score(large_prior, now) < 0.02);
        assert!(learning_score(rec(u32::MAX, now, 0), now) <= 0.92);
        assert_eq!(learning_score(rec(128, 0, 0), now), 0.0);
    }

    #[test]
    fn repeated_exact_correction_remains_meaningful_days_after_reopen() {
        let now = 200 * DAY_MS;
        let correct = rec(3, now - 3 * DAY_MS, 1);
        let competitor = rec(u32::MAX, now - 2 * DAY_MS, 0);
        let recalled_base = 0.25;
        assert!(
            recalled_base + learning_score(correct, now) + repeated_preference(correct, now)
                > base_for_position(0) + learning_score(competitor, now)
        );
        let two_corrections = rec(2, now - 3 * DAY_MS, 2);
        assert!(
            recalled_base
                + learning_score(two_corrections, now)
                + repeated_preference(two_corrections, now)
                > base_for_position(0) + learning_score(competitor, now)
        );
        assert_eq!(repeated_preference(rec(2, now, 1), now), 0.0);
        assert_eq!(repeated_preference(rec(32, now, 0), now), 0.0);
        assert!(repeated_preference(correct, now + 70 * DAY_MS) < 0.05);
    }

    #[test]
    fn aliases_require_whole_phrase_prefix_alignment_and_reverse_evidence() {
        let strength = |record, query, chars, listed| {
            alias_strength(
                record,
                Pronunciation::parse(record),
                query,
                Pronunciation::parse(query),
                chars,
                listed,
            )
        };
        assert_eq!(strength("nihao", "nh", 2, false), 0.66);
        assert_eq!(strength("nihao", "nih", 2, false), 0.66);
        assert_eq!(strength("nizhuangsha", "nzs", 3, false), 0.66);
        assert_eq!(strength("nizhuangsha", "nizhs", 3, false), 0.66);
        assert_eq!(strength("nh", "nihao", 2, true), 0.52);
        assert_eq!(strength("nh", "nihao", 2, false), 0.0);
        assert_eq!(strength("nihao", "nihai", 2, true), 0.0);
        assert_eq!(strength("nihao", "ni", 2, true), 0.0);
        assert_eq!(strength("nihao", "nih", 3, true), 0.0);
        // Valid shorter full-pinyin readings must never be hijacked by longer learned phrases.
        assert_eq!(strength("jinian", "jin", 2, false), 0.0);
        assert_eq!(strength("fangan", "fang", 2, false), 0.0);
        assert_eq!(strength("henan", "hen", 2, false), 0.0);
        assert_eq!(strength("yange", "yang", 2, false), 0.0);
        assert_eq!(strength("wohenan", "wohen", 3, false), 0.0);
    }

    #[test]
    fn accepts_long_bounded_phrases_without_broadening_code_shape() {
        assert!(learning_key("nihao", &"词".repeat(MAX_HAN_CHARS)).is_some());
        assert!(learning_key("nihao", &"词".repeat(MAX_HAN_CHARS + 1)).is_none());
        assert!(learning_key("ni5hao", "词组").is_none());
        assert!(learning_key("ni'hao", "词组").is_some());
        assert!(learning_key(&"x".repeat(MAX_LEARNED_CODE_BYTES + 1), "词组").is_none());
    }
}
