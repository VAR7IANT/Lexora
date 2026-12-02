use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    normalize_code, normalize_text, CategoryId, DeviceId, DictError, EntryId, Hlc, Lww, Merge,
};

/// 词条类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    /// 普通词：拼音 → 词。
    Word,
    /// 快捷短语：自定义编码 → 文本（可含模板变量）。
    Phrase,
}

impl EntryKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            EntryKind::Word => "word",
            EntryKind::Phrase => "phrase",
        }
    }
}

/// 词条来源（首次写入后不变）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntrySource {
    User,
    Import,
    Learned,
}

/// 按设备的只增词频计数器（G-Counter）。
///
/// 每台设备只递增自己的计数；合并取各设备最大值；总词频为求和。
/// 因此重复同步同一份状态不会让词频膨胀。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreqCounter(pub BTreeMap<DeviceId, u64>);

impl FreqCounter {
    pub fn increment(&mut self, device: DeviceId, by: u64) {
        let c = self.0.entry(device).or_insert(0);
        *c = c.saturating_add(by);
    }

    pub fn total(&self) -> u64 {
        self.0.values().fold(0u64, |a, b| a.saturating_add(*b))
    }

    pub fn of(&self, device: DeviceId) -> u64 {
        self.0.get(&device).copied().unwrap_or(0)
    }
}

impl Merge for FreqCounter {
    fn merge(&mut self, other: &Self) -> Result<(), DictError> {
        for (dev, n) in &other.0 {
            let c = self.0.entry(*dev).or_insert(0);
            *c = (*c).max(*n);
        }
        Ok(())
    }
}

/// 个人词库词条。字段语义见 `docs/dictionary-model.md` §2.1。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: EntryId,
    pub kind: EntryKind,
    pub text: String,
    pub code: String,
    pub source: EntrySource,
    pub created: Hlc,
    pub category: Lww<Option<CategoryId>>,
    pub pinned: Lww<Option<u16>>,
    pub blocked: Lww<bool>,
    pub weight_adjust: Lww<i32>,
    pub note: Lww<String>,
    pub deleted: Lww<bool>,
    pub freq: FreqCounter,
}

impl Entry {
    /// 词条 ID：`SHA-256("lexora/entry/v1" ‖ 0x00 ‖ kind ‖ 0x00 ‖ code ‖ 0x00 ‖ text)` 前 16 字节。
    /// `code` 与 `text` 必须已规范化。
    pub fn compute_id(kind: EntryKind, code: &str, text: &str) -> EntryId {
        let mut h = Sha256::new();
        h.update(b"lexora/entry/v1");
        for part in [kind.as_str().as_bytes(), code.as_bytes(), text.as_bytes()] {
            h.update([0u8]);
            h.update(part);
        }
        let digest = h.finalize();
        let mut id = [0u8; 16];
        id.copy_from_slice(&digest[..16]);
        EntryId::from_bytes(id)
    }

    /// 新建词条。文本与编码会被规范化。
    pub fn new(
        kind: EntryKind,
        code: &str,
        text: &str,
        source: EntrySource,
        ts: Hlc,
    ) -> Result<Self, DictError> {
        let code = normalize_code(kind, code)?;
        let text = Self::normalize_entry_text(kind, text)?;
        Ok(Self {
            id: Self::compute_id(kind, &code, &text),
            kind,
            text,
            code,
            source,
            created: ts,
            // 默认值使用零时间戳：它们不是用户的写入，任何显式修改都必须胜过它们，
            // 否则另一台设备独立创建同一词条时会把这些字段重置。
            category: Lww::new(None, Hlc::ZERO),
            pinned: Lww::new(None, Hlc::ZERO),
            blocked: Lww::new(false, Hlc::ZERO),
            weight_adjust: Lww::new(0, Hlc::ZERO),
            note: Lww::new(String::new(), Hlc::ZERO),
            // 创建本身表达“该词条应当存在”，因此 deleted=false 带创建时间戳（等同显式恢复）。
            deleted: Lww::new(false, ts),
            freq: FreqCounter::default(),
        })
    }

    /// 验证反序列化的词条具有合法的规范化文本、编码和内容 ID。
    pub fn validate_identity(&self) -> Result<(), DictError> {
        if normalize_code(self.kind, &self.code)? != self.code
            || Self::normalize_entry_text(self.kind, &self.text)? != self.text
            || Self::compute_id(self.kind, &self.code, &self.text) != self.id
        {
            return Err(DictError::IdMismatch);
        }
        Ok(())
    }

    pub(crate) fn normalize_entry_text(kind: EntryKind, text: &str) -> Result<String, DictError> {
        let text = normalize_text(text)?;
        if kind == EntryKind::Word && text.contains(['\n', '\t']) {
            return Err(DictError::BadText);
        }
        Ok(text)
    }

    /// 未被删除。
    pub fn is_live(&self) -> bool {
        !*self.deleted.get()
    }

    /// 可以作为候选：未删除且未进黑名单。
    pub fn is_candidate(&self) -> bool {
        self.is_live() && !*self.blocked.get()
    }

    /// 写入墓碑。
    pub fn delete(&mut self, ts: Hlc) -> bool {
        self.deleted.set(true, ts)
    }

    /// 显式恢复。普通字段修改不会清除墓碑（ADR-0004），只有这里会。
    pub fn restore(&mut self, ts: Hlc) -> bool {
        self.deleted.set(false, ts)
    }

    /// 记录一次本设备上的使用。
    pub fn record_use(&mut self, device: DeviceId) {
        self.freq.increment(device, 1);
    }

    pub fn total_freq(&self) -> u64 {
        self.freq.total()
    }
}

impl Merge for Entry {
    fn merge(&mut self, other: &Self) -> Result<(), DictError> {
        if self.id != other.id
            || self.kind != other.kind
            || self.code != other.code
            || self.text != other.text
        {
            return Err(DictError::IdMismatch);
        }
        // “首次写入”字段：取创建时间较早的一方，保证结果与合并顺序无关。
        if (other.created, other.source) < (self.created, self.source) {
            self.created = other.created;
            self.source = other.source;
        }
        self.category.merge(&other.category)?;
        self.pinned.merge(&other.pinned)?;
        self.blocked.merge(&other.blocked)?;
        self.weight_adjust.merge(&other.weight_adjust)?;
        self.note.merge(&other.note)?;
        self.deleted.merge(&other.deleted)?;
        self.freq.merge(&other.freq)?;
        Ok(())
    }
}
