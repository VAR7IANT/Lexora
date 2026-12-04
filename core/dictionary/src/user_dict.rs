//! 内存中的个人词库：按编码索引、本地修改、远端合并、生成待写入批次。

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    Batch, Category, CategoryId, Clock, DeviceId, DictError, Entry, EntryId, EntryKind,
    EntrySource, Hlc, Merge, Setting, Snapshot,
};

/// 个人词库。所有修改先在内存中生效并标记为“脏”，由 [`UserDictionary::take_batch`]
/// 取出后在后台线程写盘，不阻塞按键处理。
#[derive(Debug)]
pub struct UserDictionary {
    clock: Clock,
    entries: BTreeMap<EntryId, Entry>,
    by_code: BTreeMap<(EntryKind, String), BTreeSet<EntryId>>,
    categories: BTreeMap<CategoryId, Category>,
    settings: BTreeMap<String, Setting>,
    dirty_entries: BTreeSet<EntryId>,
    dirty_categories: BTreeSet<CategoryId>,
    dirty_settings: BTreeSet<String>,
    clock_dirty: bool,
    /// 本地产生、尚未同步出去的修改。远端合并只写盘、不进入这里，
    /// 否则每台设备都会把收到的改动再广播回去，形成往复。
    out_entries: BTreeSet<EntryId>,
    out_categories: BTreeSet<CategoryId>,
    out_settings: BTreeSet<String>,
}

impl UserDictionary {
    pub fn new(device: DeviceId) -> Self {
        Self::from_snapshot(device, Snapshot::default())
    }

    /// 从存储载入的快照重建内存索引。
    pub fn from_snapshot(device: DeviceId, snap: Snapshot) -> Self {
        let clock = match snap.last_hlc {
            Some(h) => Clock::resume(device, h),
            None => Clock::new(device),
        };
        let mut d = Self {
            clock,
            entries: BTreeMap::new(),
            by_code: BTreeMap::new(),
            categories: BTreeMap::new(),
            settings: BTreeMap::new(),
            dirty_entries: BTreeSet::new(),
            dirty_categories: BTreeSet::new(),
            dirty_settings: BTreeSet::new(),
            clock_dirty: false,
            out_entries: BTreeSet::new(),
            out_categories: BTreeSet::new(),
            out_settings: BTreeSet::new(),
        };
        for e in snap.entries {
            d.index(&e);
            d.entries.insert(e.id, e);
        }
        for c in snap.categories {
            d.categories.insert(c.id, c);
        }
        for s in snap.settings {
            d.settings.insert(s.key.clone(), s);
        }
        d
    }

    pub fn device(&self) -> DeviceId {
        self.clock.device()
    }

    fn index(&mut self, e: &Entry) {
        self.by_code
            .entry((e.kind, e.code.clone()))
            .or_default()
            .insert(e.id);
    }

    fn tick(&mut self, wall_ms: u64) -> Hlc {
        self.clock_dirty = true;
        self.clock.tick(wall_ms)
    }

    /// 词条总数（含墓碑）。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, id: &EntryId) -> Option<&Entry> {
        self.entries.get(id)
    }

    /// 所有词条（含墓碑），按 ID 排序。
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.values()
    }

    pub fn categories(&self) -> impl Iterator<Item = &Category> {
        self.categories.values()
    }

    pub fn setting(&self, key: &str) -> Option<&Setting> {
        self.settings.get(key)
    }

    pub fn settings(&self) -> impl Iterator<Item = &Setting> {
        self.settings.values()
    }
}

/// 本地编辑操作。
impl UserDictionary {
    /// 本地修改：既要写盘，也要同步给其他设备。
    fn mark_entry(&mut self, id: EntryId) {
        self.dirty_entries.insert(id);
        self.out_entries.insert(id);
    }

    fn mark_category(&mut self, id: CategoryId) {
        self.dirty_categories.insert(id);
        self.out_categories.insert(id);
    }

    fn mark_setting(&mut self, key: String) {
        self.dirty_settings.insert(key.clone());
        self.out_settings.insert(key);
    }

    /// 添加词条。已存在则返回原 ID；已删除则显式恢复。
    pub fn add(
        &mut self,
        kind: EntryKind,
        code: &str,
        text: &str,
        source: EntrySource,
        wall_ms: u64,
    ) -> Result<EntryId, DictError> {
        let ts = self.tick(wall_ms);
        let fresh = Entry::new(kind, code, text, source, ts)?;
        let id = fresh.id;
        match self.entries.get_mut(&id) {
            Some(existing) => {
                if !existing.is_live() {
                    existing.restore(ts);
                    self.mark_entry(id);
                }
            }
            None => {
                self.index(&fresh);
                self.entries.insert(id, fresh);
                self.mark_entry(id);
            }
        }
        Ok(id)
    }

    fn edit(
        &mut self,
        id: &EntryId,
        wall_ms: u64,
        f: impl FnOnce(&mut Entry, Hlc) -> bool,
    ) -> Result<bool, DictError> {
        if !self.entries.contains_key(id) {
            return Err(DictError::NotFound);
        }
        let ts = self.tick(wall_ms);
        let e = self.entries.get_mut(id).expect("已检查存在");
        let changed = f(e, ts);
        if changed {
            self.mark_entry(*id);
        }
        Ok(changed)
    }

    pub fn delete(&mut self, id: &EntryId, wall_ms: u64) -> Result<bool, DictError> {
        self.edit(id, wall_ms, |e, ts| e.delete(ts))
    }

    pub fn restore(&mut self, id: &EntryId, wall_ms: u64) -> Result<bool, DictError> {
        self.edit(id, wall_ms, |e, ts| e.restore(ts))
    }

    /// 固定置顶到同编码下的第 `pos` 位；`None` 取消固定。
    pub fn set_pinned(
        &mut self,
        id: &EntryId,
        pos: Option<u16>,
        wall_ms: u64,
    ) -> Result<bool, DictError> {
        self.edit(id, wall_ms, |e, ts| e.pinned.set(pos, ts))
    }

    /// 加入或移出黑名单。
    pub fn set_blocked(
        &mut self,
        id: &EntryId,
        blocked: bool,
        wall_ms: u64,
    ) -> Result<bool, DictError> {
        self.edit(id, wall_ms, |e, ts| e.blocked.set(blocked, ts))
    }

    /// 手动提权（正数）或降权（负数）。
    pub fn set_weight_adjust(
        &mut self,
        id: &EntryId,
        adj: i32,
        wall_ms: u64,
    ) -> Result<bool, DictError> {
        self.edit(id, wall_ms, |e, ts| e.weight_adjust.set(adj, ts))
    }

    pub fn set_category(
        &mut self,
        id: &EntryId,
        cat: Option<CategoryId>,
        wall_ms: u64,
    ) -> Result<bool, DictError> {
        self.edit(id, wall_ms, |e, ts| e.category.set(cat, ts))
    }

    pub fn set_note(&mut self, id: &EntryId, note: &str, wall_ms: u64) -> Result<bool, DictError> {
        let note = note.trim().to_string();
        self.edit(id, wall_ms, |e, ts| e.note.set(note, ts))
    }

    /// 记录一次本设备上的使用。调用方必须先确认当前输入上下文允许学习。
    pub fn record_use(&mut self, id: &EntryId) -> Result<(), DictError> {
        let device = self.device();
        let e = self.entries.get_mut(id).ok_or(DictError::NotFound)?;
        e.record_use(device);
        self.mark_entry(*id);
        Ok(())
    }

    /// 导入时写入初始词频（计入本设备计数器）。
    pub fn add_imported_freq(&mut self, id: &EntryId, n: u64) -> Result<(), DictError> {
        let device = self.device();
        let e = self.entries.get_mut(id).ok_or(DictError::NotFound)?;
        e.freq.increment(device, n);
        self.mark_entry(*id);
        Ok(())
    }

    /// 新建或更新分类。
    pub fn upsert_category(&mut self, id: CategoryId, name: &str, wall_ms: u64) -> CategoryId {
        let ts = self.tick(wall_ms);
        match self.categories.get_mut(&id) {
            Some(c) => {
                c.name.set(name.to_string(), ts);
                c.deleted.set(false, ts);
            }
            None => {
                self.categories.insert(id, Category::new(id, name, ts));
            }
        }
        self.mark_category(id);
        id
    }

    /// 删除分类；其中词条在查询时视为“未分类”，不会被删除。
    pub fn delete_category(&mut self, id: &CategoryId, wall_ms: u64) -> Result<(), DictError> {
        let ts = self.tick(wall_ms);
        let c = self.categories.get_mut(id).ok_or(DictError::NotFound)?;
        c.deleted.set(true, ts);
        self.mark_category(*id);
        Ok(())
    }

    pub fn set_setting(&mut self, key: &str, value: &serde_json::Value, wall_ms: u64) {
        let ts = self.tick(wall_ms);
        let s = self
            .settings
            .entry(key.to_string())
            .or_insert_with(|| Setting::new(key, value, ts));
        s.value.set(value.to_string(), ts);
        self.mark_setting(key.to_string());
    }
}

/// 查询、合并与持久化。
impl UserDictionary {
    /// 某编码下可作为候选的词条（未删除、未进黑名单），按置顶位次、手动权重、总词频排序。
    pub fn lookup(&self, kind: EntryKind, code: &str) -> Vec<&Entry> {
        let mut out: Vec<&Entry> = self
            .ids_for(kind, code)
            .filter_map(|id| self.entries.get(id))
            .filter(|e| e.is_candidate() && self.category_active(e))
            .collect();
        out.sort_by(|a, b| {
            let pa = (a.pinned.get().is_none(), *a.pinned.get());
            let pb = (b.pinned.get().is_none(), *b.pinned.get());
            pa.cmp(&pb)
                .then(b.weight_adjust.get().cmp(a.weight_adjust.get()))
                .then(b.total_freq().cmp(&a.total_freq()))
                .then(a.id.cmp(&b.id))
        });
        out
    }

    /// 某编码下被拉黑的文本，用于过滤基础引擎给出的候选。
    pub fn blocked_texts(&self, kind: EntryKind, code: &str) -> Vec<&str> {
        self.ids_for(kind, code)
            .filter_map(|id| self.entries.get(id))
            .filter(|e| e.is_live() && *e.blocked.get())
            .map(|e| e.text.as_str())
            .collect()
    }

    /// 编码以 `prefix` 开头的可用词条（按编码顺序），用于联想与词库管理。
    pub fn lookup_prefix(&self, kind: EntryKind, prefix: &str, limit: usize) -> Vec<&Entry> {
        self.by_code
            .range((kind, prefix.to_string())..)
            .take_while(|((k, c), _)| *k == kind && c.starts_with(prefix))
            .flat_map(|(_, ids)| ids.iter())
            .filter_map(|id| self.entries.get(id))
            .filter(|e| e.is_candidate() && self.category_active(e))
            .take(limit)
            .collect()
    }

    /// 词库管理界面的搜索：文本或编码包含 `query` 的未删除词条。
    pub fn search(&self, query: &str, limit: usize) -> Vec<&Entry> {
        let q = query.trim().to_lowercase();
        self.entries
            .values()
            .filter(|e| e.is_live())
            .filter(|e| q.is_empty() || e.text.to_lowercase().contains(&q) || e.code.contains(&q))
            .take(limit)
            .collect()
    }

    /// 重复检测：文本相同但编码不同的未删除词条组。
    pub fn duplicate_texts(&self) -> Vec<Vec<&Entry>> {
        let mut groups: BTreeMap<(&str, EntryKind), Vec<&Entry>> = BTreeMap::new();
        for e in self.entries.values().filter(|e| e.is_live()) {
            groups.entry((e.text.as_str(), e.kind)).or_default().push(e);
        }
        groups.into_values().filter(|g| g.len() > 1).collect()
    }

    fn ids_for(&self, kind: EntryKind, code: &str) -> impl Iterator<Item = &EntryId> {
        self.by_code
            .get(&(kind, code.to_string()))
            .into_iter()
            .flatten()
    }

    fn category_active(&self, e: &Entry) -> bool {
        match e.category.get() {
            None => true,
            // 分类已删除：词条视为未分类，仍然可用；分类被禁用：不参与候选。
            Some(id) => self
                .categories
                .get(id)
                .is_none_or(|c| *c.deleted.get() || *c.enabled.get()),
        }
    }

    /// 合并远端词条状态（同步）。观察远端时间戳以保持本地时钟单调。
    pub fn merge_entry(&mut self, remote: &Entry, wall_ms: u64) -> Result<(), DictError> {
        remote.validate_identity()?;
        self.observe(remote_max_ts(remote), wall_ms)?;
        match self.entries.get_mut(&remote.id) {
            Some(local) => local.merge(remote)?,
            None => {
                self.index(remote);
                self.entries.insert(remote.id, remote.clone());
            }
        }
        self.dirty_entries.insert(remote.id);
        Ok(())
    }

    pub fn merge_category(&mut self, remote: &Category, wall_ms: u64) -> Result<(), DictError> {
        self.observe(
            remote
                .name
                .ts
                .max(remote.enabled.ts)
                .max(remote.priority.ts)
                .max(remote.deleted.ts),
            wall_ms,
        )?;
        match self.categories.get_mut(&remote.id) {
            Some(local) => local.merge(remote)?,
            None => {
                self.categories.insert(remote.id, remote.clone());
            }
        }
        self.dirty_categories.insert(remote.id);
        Ok(())
    }

    pub fn merge_setting(&mut self, remote: &Setting, wall_ms: u64) -> Result<(), DictError> {
        if !remote.is_syncable() {
            return Ok(());
        }
        self.observe(remote.value.ts, wall_ms)?;
        match self.settings.get_mut(&remote.key) {
            Some(local) => local.merge(remote)?,
            None => {
                self.settings.insert(remote.key.clone(), remote.clone());
            }
        }
        self.dirty_settings.insert(remote.key.clone());
        Ok(())
    }

    fn observe(&mut self, ts: Hlc, wall_ms: u64) -> Result<(), DictError> {
        self.clock.observe(ts, wall_ms)?;
        self.clock_dirty = true;
        Ok(())
    }

    /// 是否有尚未写盘的修改。
    pub fn has_pending(&self) -> bool {
        self.clock_dirty
            || !self.dirty_entries.is_empty()
            || !self.dirty_categories.is_empty()
            || !self.dirty_settings.is_empty()
    }

    /// 取出待写盘的修改并清空脏标记。写盘失败时调用方应把批次交回 [`Self::requeue`]。
    pub fn take_batch(&mut self) -> Batch {
        let entries = std::mem::take(&mut self.dirty_entries)
            .iter()
            .filter_map(|id| self.entries.get(id).cloned())
            .collect();
        let categories = std::mem::take(&mut self.dirty_categories)
            .iter()
            .filter_map(|id| self.categories.get(id).cloned())
            .collect();
        let settings = std::mem::take(&mut self.dirty_settings)
            .iter()
            .filter_map(|k| self.settings.get(k).cloned())
            .collect();
        let last_hlc = std::mem::take(&mut self.clock_dirty).then(|| self.clock.last());
        Batch {
            entries,
            categories,
            settings,
            last_hlc,
        }
    }

    /// 是否有本地产生、尚未同步出去的修改（远端合并不计入）。
    pub fn has_outbound(&self) -> bool {
        !self.out_entries.is_empty()
            || !self.out_categories.is_empty()
            || !self.out_settings.is_empty()
    }

    /// 取出本地产生的待同步修改（当前完整状态），清空同步标记；不影响写盘标记。
    /// 同步失败时调用方应把批次交回 [`Self::requeue_outbound`]。
    ///
    /// 同步标记只在内存中：进程在修改后、同步前退出，这些修改留在本地，直到下次
    /// 被再次修改或由快照带出。
    pub fn take_outbound(&mut self) -> Batch {
        let entries = std::mem::take(&mut self.out_entries)
            .iter()
            .filter_map(|id| self.entries.get(id).cloned())
            .collect();
        let categories = std::mem::take(&mut self.out_categories)
            .iter()
            .filter_map(|id| self.categories.get(id).cloned())
            .collect();
        let settings = std::mem::take(&mut self.out_settings)
            .iter()
            .filter_map(|k| self.settings.get(k).cloned())
            .collect();
        Batch {
            entries,
            categories,
            settings,
            last_hlc: None,
        }
    }

    /// 同步失败后把批次重新标记为待同步。
    pub fn requeue_outbound(&mut self, batch: &Batch) {
        self.out_entries.extend(batch.entries.iter().map(|e| e.id));
        self.out_categories
            .extend(batch.categories.iter().map(|c| c.id));
        self.out_settings
            .extend(batch.settings.iter().map(|s| s.key.clone()));
    }

    /// 写盘失败后把批次重新标记为脏，等待下次重试。
    pub fn requeue(&mut self, batch: &Batch) {
        self.dirty_entries
            .extend(batch.entries.iter().map(|e| e.id));
        self.dirty_categories
            .extend(batch.categories.iter().map(|c| c.id));
        self.dirty_settings
            .extend(batch.settings.iter().map(|s| s.key.clone()));
        self.clock_dirty |= batch.last_hlc.is_some();
    }
}

fn remote_max_ts(e: &Entry) -> Hlc {
    [
        e.created,
        e.category.ts,
        e.pinned.ts,
        e.blocked.ts,
        e.weight_adjust.ts,
        e.note.ts,
        e.deleted.ts,
    ]
    .into_iter()
    .max()
    .unwrap_or_default()
}
