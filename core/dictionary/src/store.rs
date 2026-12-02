//! 本地持久化接口。SQLite 实现见模块 2；加密层见模块 5（ADR-0006）。

use std::collections::BTreeMap;

use crate::{Category, CategoryId, Entry, EntryId, Hlc, Setting};

/// 一次批量写入。实现必须保证整个批次原子提交。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Batch {
    pub entries: Vec<Entry>,
    pub categories: Vec<Category>,
    pub settings: Vec<Setting>,
    /// 本地 HLC 的最新值，重启后用于恢复时钟单调性。
    pub last_hlc: Option<Hlc>,
}

impl Batch {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
            && self.categories.is_empty()
            && self.settings.is_empty()
            && self.last_hlc.is_none()
    }
}

/// 启动时载入的完整状态。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub entries: Vec<Entry>,
    pub categories: Vec<Category>,
    pub settings: Vec<Setting>,
    pub last_hlc: Option<Hlc>,
}

/// 个人数据存储。写入语义为“按 ID 覆盖为调用方给出的合并后状态”。
/// 一个词库由一个写入方管理，取出的批次按顺序串行写入。
/// 写入失败后应交回词库重新生成批次，避免旧状态覆盖新状态。
pub trait Store {
    type Error: std::error::Error + Send + Sync + 'static;

    fn load(&self) -> Result<Snapshot, Self::Error>;
    fn write(&mut self, batch: &Batch) -> Result<(), Self::Error>;
}

/// 仅内存的存储，用于测试与隐私模式下的临时会话。
#[derive(Clone, Debug, Default)]
pub struct MemoryStore {
    entries: BTreeMap<EntryId, Entry>,
    categories: BTreeMap<CategoryId, Category>,
    settings: BTreeMap<String, Setting>,
    last_hlc: Option<Hlc>,
}

impl Store for MemoryStore {
    type Error = std::convert::Infallible;

    fn load(&self) -> Result<Snapshot, Self::Error> {
        Ok(Snapshot {
            entries: self.entries.values().cloned().collect(),
            categories: self.categories.values().cloned().collect(),
            settings: self.settings.values().cloned().collect(),
            last_hlc: self.last_hlc,
        })
    }

    fn write(&mut self, batch: &Batch) -> Result<(), Self::Error> {
        for e in &batch.entries {
            self.entries.insert(e.id, e.clone());
        }
        for c in &batch.categories {
            self.categories.insert(c.id, c.clone());
        }
        for s in &batch.settings {
            self.settings.insert(s.key.clone(), s.clone());
        }
        if let Some(h) = batch.last_hlc {
            self.last_hlc = Some(self.last_hlc.map_or(h, |old| old.max(h)));
        }
        Ok(())
    }
}
