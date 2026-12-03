use std::collections::HashMap;

use lexora_dictionary::{Entry, EntryKind, EntrySource, Hlc};
use lexora_engine::{Engine, EngineError, FieldKind, InputContext, Query};
use lexora_rime::{RimeEngine, MAX_CANDIDATES, MAX_INPUT_BYTES};

const PAGE_SIZE: usize = 5;
const MAX_MANUAL: usize = 256;
const MAX_LEARNED: usize = 2048;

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
            1 if (b'a' as u32..=b'z' as u32).contains(&value) || value == b'\'' as u32 => {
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

struct Candidate {
    text: String,
    native_index: Option<usize>,
}

pub(crate) struct Session {
    engine: RimeEngine,
    scope: Scope,
    chinese: bool,
    private: bool,
    learning: bool,
    raw: String,
    preedit: String,
    page: usize,
    remaining: usize,
    segment_selected: bool,
    candidates: Vec<Candidate>,
    commit: Option<String>,
    pending_learning: Option<(String, String)>,
    manual: HashMap<String, Vec<String>>,
    frequencies: HashMap<String, HashMap<String, u32>>,
    learned_count: usize,
}

impl Session {
    pub(crate) fn new(engine: RimeEngine) -> Self {
        Self {
            engine,
            scope: Scope::Unknown,
            chinese: true,
            private: false,
            learning: false,
            raw: String::new(),
            preedit: String::new(),
            page: 0,
            remaining: 0,
            segment_selected: false,
            candidates: Vec::new(),
            commit: None,
            pending_learning: None,
            manual: HashMap::new(),
            frequencies: HashMap::new(),
            learned_count: 0,
        }
    }

    pub(crate) fn set_scope(&mut self, scope: Scope) {
        if self.scope != scope {
            self.reset();
            self.scope = scope;
        }
    }

    pub(crate) fn set_learning(&mut self, enabled: bool) {
        self.pending_learning = None;
        self.learning = enabled;
    }

    pub(crate) fn set_private(&mut self, enabled: bool) {
        if self.private != enabled {
            self.reset();
            self.private = enabled;
        }
    }

    pub(crate) fn clear_learning(&mut self) {
        self.reset();
        self.frequencies.clear();
        self.learned_count = 0;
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
            Key::Letter(ch) => self.chinese && (ch != '\'' || !self.raw.is_empty()),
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
                let raw = std::mem::take(&mut self.raw);
                self.reset();
                self.commit = Some(raw);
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
                self.read_page()?;
            }
            Key::Next => {
                self.page += 1;
                self.read_page()?;
            }
        }
        Ok(true)
    }

    fn personalize(&self) -> bool {
        self.scope == Scope::Text && !self.private && !self.segment_selected
    }

    fn refresh(&mut self, restart: bool) -> Result<(), EngineError> {
        if self.raw.is_empty() {
            self.reset();
            return Ok(());
        }
        let context =
            InputContext::new(FieldKind::Normal, self.private || self.scope != Scope::Text);
        let query = Query::new(&self.raw, 0, &context);
        if restart {
            self.engine.candidates(&query)?;
        } else {
            self.engine.update_composition(&query)?;
        }
        self.page = 0;
        self.refresh_preedit()?;
        self.read_page()
    }

    fn refresh_preedit(&mut self) -> Result<(), EngineError> {
        self.preedit = self.engine.preedit()?.unwrap_or_else(|| self.raw.clone());
        Ok(())
    }

    fn read_page(&mut self) -> Result<(), EngineError> {
        // Keep the native selection indices valid after sorting and adding words.
        let offset = self.page * PAGE_SIZE;
        let code = self.personalize().then(|| compact(&self.raw));
        let manual = code.as_ref().and_then(|code| self.manual.get(code));
        let frequencies = code.as_ref().and_then(|code| self.frequencies.get(code));
        let ranked = manual.is_some() || frequencies.is_some();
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
        let mut native: Vec<_> = native
            .into_iter()
            .enumerate()
            .filter(|(_, c)| !manual.is_some_and(|words| words.contains(&c.text)))
            .collect();
        if let Some(counts) = frequencies {
            native
                .sort_by_key(|(_, c)| std::cmp::Reverse(counts.get(&c.text).copied().unwrap_or(0)));
        }
        candidates.extend(native.into_iter().map(|(index, candidate)| Candidate {
            text: candidate.text,
            native_index: Some(index),
        }));
        self.remaining = candidates.len();
        self.candidates = candidates
            .into_iter()
            .skip(offset)
            .take(PAGE_SIZE)
            .collect();
        Ok(())
    }

    fn select(&mut self, index: usize) -> Result<(), EngineError> {
        let chosen = &self.candidates[index];
        let eligible = self.learning && self.personalize() && learnable(&chosen.text);
        let result = match chosen.native_index {
            Some(index) => self.engine.select_candidate(index)?,
            None => Some(chosen.text.clone()),
        };
        if let Some(text) = result {
            let learn =
                (eligible && text == chosen.text).then(|| (compact(&self.raw), text.clone()));
            self.reset();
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

    pub(crate) fn finish_commit(&mut self, inserted: bool) {
        self.commit = None;
        if let Some((code, text)) = self.pending_learning.take().filter(|_| inserted) {
            if let Some(count) = self
                .frequencies
                .get_mut(&code)
                .and_then(|words| words.get_mut(&text))
            {
                *count = count.saturating_add(1);
            } else if self.learned_count < MAX_LEARNED {
                self.frequencies.entry(code).or_default().insert(text, 1);
                self.learned_count += 1;
            }
        }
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
            _ => None,
        }
    }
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
