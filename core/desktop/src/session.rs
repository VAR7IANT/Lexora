use std::collections::HashMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use lexora_dictionary::{Entry, EntryKind, EntrySource, Hlc};
use lexora_engine::{Engine, EngineError, FieldKind, InputContext, Query};
use lexora_intelligence::{
    canonical_frequency_key, detect_protected_entity, expand_shuangpin,
    is_pinyin_with_partial_tail, simplified_to_traditional, CandidateOrigin, FuzzyPinyinConfig,
    IntelligenceConfig, IntelligencePipeline, ShuangpinScheme,
};
use lexora_rime::{RimeEngine, MAX_CANDIDATES, MAX_INPUT_BYTES};

use crate::english;

const PAGE_SIZE: usize = 5;
const MAX_MANUAL: usize = 256;
const MAX_LEARNED: usize = 2048;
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
    frequencies: HashMap<String, HashMap<String, u32>>,
    english_frequencies: HashMap<String, u32>,
    learned_count: usize,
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
            learned_count: 0,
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
        self.pending_learning = None;
        self.learning = enabled;
        self.intelligence.config.personalized_learning = enabled;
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
            .map_err(|_| SessionError::BadArgument)
    }

    pub(crate) fn set_context(&mut self, text: Option<&str>) {
        let ctx = self.input_context();
        self.intelligence.set_short_context(&ctx, text);
        self.refresh_next_predictions();
    }

    pub(crate) fn clear_learning(&mut self) {
        self.reset();
        self.frequencies.clear();
        self.english_frequencies.clear();
        self.intelligence.personal.clear();
        self.intelligence.clear_short_context();
        self.next_predictions.clear();
        self.learned_count = 0;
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
        let frequencies = code.as_ref().and_then(|c| self.frequencies.get(c)).cloned();
        let (english_front, english_after_first) = self.english_suggestions();

        let native = if self.rime_compatible() {
            self.engine.candidate_page(0, 32)?
        } else {
            Vec::new()
        };
        let native_texts: Vec<String> = native.into_iter().map(|c| c.text).collect();
        let ctx = self.input_context();
        let now_sec = now_epoch_secs();
        let aux = &mut self.aux_engine;

        let mut ranked = self.intelligence.rank(
            &eff,
            &ctx,
            &native_texts,
            &manual_words,
            now_sec,
            |alt_py, limit| query_aux_rime(aux, alt_py, limit),
        );

        // Apply session frequency map (preserving exact existing frequency-boost contract in c_abi.rs)
        if let Some(counts) = frequencies.as_ref() {
            ranked.sort_by(|a, b| {
                let am = matches!(a.origin, CandidateOrigin::ManualUser);
                let bm = matches!(b.origin, CandidateOrigin::ManualUser);
                bm.cmp(&am).then_with(|| {
                    let fa = counts
                        .get(&canonical_frequency_key(&a.text))
                        .copied()
                        .unwrap_or(0);
                    let fb = counts
                        .get(&canonical_frequency_key(&b.text))
                        .copied()
                        .unwrap_or(0);
                    fb.cmp(&fa).then_with(|| b.score.total_cmp(&a.score))
                })
            });
        }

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
                Candidate {
                    text: word.clone(),
                    native_index: None,
                },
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
            w == &self.raw || w.starts_with(&self.raw) || self.english_frequencies.contains_key(w)
        });
        if !has_mixed_top
            && !english_front.is_empty()
            && (!top_is_zh_enhanced
                || raw_is_exact_or_prefix_eng
                || detect_protected_entity(&self.raw).is_some())
        {
            for w in &english_front {
                push_unique(
                    &mut final_list,
                    Candidate {
                        text: w.clone(),
                        native_index: None,
                    },
                );
            }
        }

        let mut ranked_iter = ranked.into_iter().map(|c| Candidate {
            text: c.text,
            native_index: c.native_index,
        });
        if !english_after_first.is_empty() {
            if let Some(first) = ranked_iter.next() {
                push_unique(&mut final_list, first);
            }
            for w in &english_after_first {
                push_unique(
                    &mut final_list,
                    Candidate {
                        text: w.clone(),
                        native_index: None,
                    },
                );
            }
        }
        for c in ranked_iter {
            push_unique(&mut final_list, c);
        }
        // Any remaining English suggestions go after Chinese candidates
        for w in &english_front {
            push_unique(
                &mut final_list,
                Candidate {
                    text: w.clone(),
                    native_index: None,
                },
            );
        }

        // Learned choices must survive the final English/Chinese merge as well, including
        // words built by picking a phrase piece by piece that the engine never offers whole.
        let traditional = self.intelligence.config.traditional_chinese;
        recall_learned_candidates(&mut final_list, frequencies.as_ref(), traditional);
        promote_learned_candidates(&mut final_list, frequencies.as_ref(), &manual_words);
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
        let frequencies = code.as_ref().and_then(|code| self.frequencies.get(code));
        let (english_front, english_after_first) = self.english_suggestions();
        let has_english = !english_front.is_empty() || !english_after_first.is_empty();
        let ranked = manual.is_some() || frequencies.is_some() || has_english;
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
                .map(|(index, candidate)| Candidate {
                    text: candidate.text,
                    native_index: Some(index),
                })
                .collect();
            return Ok(());
        }
        let mut candidates = Vec::new();
        if let Some(words) = manual {
            candidates.extend(words.iter().cloned().map(|text| Candidate {
                text,
                native_index: None,
            }));
        }
        for word in &english_front {
            if !candidates.iter().any(|c| c.text == *word) {
                candidates.push(Candidate {
                    text: word.clone(),
                    native_index: None,
                });
            }
        }
        let mut native: Vec<_> = native
            .into_iter()
            .enumerate()
            .filter(|(_, c)| {
                !manual.is_some_and(|words| words.contains(&c.text))
                    && !english_front.iter().any(|w| w == &c.text)
                    && !english_after_first.iter().any(|w| w == &c.text)
            })
            .collect();
        if let Some(counts) = frequencies {
            native
                .sort_by_key(|(_, c)| std::cmp::Reverse(counts.get(&c.text).copied().unwrap_or(0)));
        }
        let mut native_iter = native.into_iter().map(|(index, candidate)| Candidate {
            text: candidate.text,
            native_index: Some(index),
        });
        if !english_after_first.is_empty() {
            if let Some(first_native) = native_iter.next() {
                candidates.push(first_native);
            }
            for word in &english_after_first {
                if !candidates.iter().any(|c| c.text == *word) {
                    candidates.push(Candidate {
                        text: word.clone(),
                        native_index: None,
                    });
                }
            }
        }
        candidates.extend(native_iter);
        recall_learned_candidates(&mut candidates, frequencies, false);
        promote_learned_candidates(
            &mut candidates,
            frequencies,
            manual.map(Vec::as_slice).unwrap_or(&[]),
        );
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
        let empty = HashMap::new();
        let learned = if self.personalize() {
            &self.english_frequencies
        } else {
            &empty
        };
        let matches = english::suggest_with_learned(&self.raw, learned, 3);
        if matches.is_empty() {
            return (Vec::new(), Vec::new());
        }
        if english::is_valid_full_pinyin(&self.raw) {
            let hints = matches
                .into_iter()
                .filter(|(_, tier)| *tier <= 1)
                .take(2)
                .map(|(w, _)| w)
                .collect();
            return (Vec::new(), hints);
        }
        // Whole syllables plus an unfinished one (`woyes`) are Chinese being typed: a two-edit
        // English guess (`words`) must not jump ahead of the Chinese reading.
        let partial_pinyin = is_pinyin_with_partial_tail(&self.raw);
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
                .then(|| (compact(&self.raw), text.clone(), was_non_top1));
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
        if learnable_english(text) {
            let word = text.to_ascii_lowercase();
            if let Some(count) = self.english_frequencies.get_mut(&word) {
                *count = count.saturating_add(delta);
            } else if self.learned_count < MAX_LEARNED {
                self.english_frequencies.insert(word, delta);
                self.learned_count += 1;
            }
            return Ok(());
        }
        if learnable(text) {
            let code = compact(code);
            if code.is_empty() {
                return Err(SessionError::BadArgument);
            }
            let canon = canonical_frequency_key(text);
            if let Some(count) = self
                .frequencies
                .get_mut(&code)
                .and_then(|words| words.get_mut(&canon))
            {
                *count = count.saturating_add(delta);
            } else if self.learned_count < MAX_LEARNED {
                self.frequencies
                    .entry(code.clone())
                    .or_default()
                    .insert(canon.clone(), delta);
                self.learned_count += 1;
            }
            let normal_ctx = InputContext::new(FieldKind::Normal, false);
            self.intelligence.personal.record_direct(
                &normal_ctx,
                &code,
                &canon,
                delta,
                is_correction,
                None,
                None,
                now_epoch_secs(),
            );
            return Ok(());
        }
        Err(SessionError::BadArgument)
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

// Adds learned words for this exact code that are missing from the list, most used first, so a
// phrase the engine never offers whole (one picked piece by piece) can still come back.
fn recall_learned_candidates(
    candidates: &mut Vec<Candidate>,
    frequencies: Option<&HashMap<String, u32>>,
    traditional: bool,
) {
    let Some(counts) = frequencies else {
        return;
    };
    let mut learned: Vec<(&String, u32)> = counts
        .iter()
        .filter(|(text, &count)| count > 0 && learnable(text))
        .map(|(text, &count)| (text, count))
        .collect();
    learned.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    for (canon, _) in learned.into_iter().take(MAX_RECALLED) {
        if candidates
            .iter()
            .any(|c| canonical_frequency_key(&c.text) == *canon)
        {
            continue;
        }
        let text = if traditional {
            simplified_to_traditional(canon)
        } else {
            canon.clone()
        };
        candidates.push(Candidate {
            text,
            native_index: None,
        });
    }
}

// Stable final priority: explicit user words, learned choices for this code, then
// the existing merged order. Keep candidate identities/native indices unchanged.
fn promote_learned_candidates(
    candidates: &mut [Candidate],
    frequencies: Option<&HashMap<String, u32>>,
    manual_words: &[String],
) {
    let Some(counts) = frequencies else {
        return;
    };
    candidates.sort_by_cached_key(|candidate| {
        let manual = manual_words.contains(&candidate.text);
        let count = if manual {
            0
        } else {
            counts
                .get(&canonical_frequency_key(&candidate.text))
                .copied()
                .unwrap_or(0)
        };
        (!manual, std::cmp::Reverse(count))
    });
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
    (1..=4).contains(&length)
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
