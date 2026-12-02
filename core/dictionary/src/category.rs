use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{CategoryId, DictError, Hlc, Lww, Merge};

/// 预设专业词库分类（`docs/dictionary-model.md` §2.3）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PresetCategory {
    Computing,
    Linux,
    Networking,
    ArtificialIntelligence,
    Programming,
    Medicine,
    Law,
    Finance,
    Gaming,
    DailyLife,
}

impl PresetCategory {
    pub const ALL: [PresetCategory; 10] = [
        Self::Computing,
        Self::Linux,
        Self::Networking,
        Self::ArtificialIntelligence,
        Self::Programming,
        Self::Medicine,
        Self::Law,
        Self::Finance,
        Self::Gaming,
        Self::DailyLife,
    ];

    /// 稳定的字符串键，如 `preset:computing`。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Computing => "preset:computing",
            Self::Linux => "preset:linux",
            Self::Networking => "preset:networking",
            Self::ArtificialIntelligence => "preset:ai",
            Self::Programming => "preset:programming",
            Self::Medicine => "preset:medicine",
            Self::Law => "preset:law",
            Self::Finance => "preset:finance",
            Self::Gaming => "preset:gaming",
            Self::DailyLife => "preset:daily",
        }
    }

    /// 默认显示名称。
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Computing => "计算机与软件工程",
            Self::Linux => "Linux",
            Self::Networking => "网络与服务器",
            Self::ArtificialIntelligence => "人工智能",
            Self::Programming => "编程语言",
            Self::Medicine => "医学",
            Self::Law => "法律",
            Self::Finance => "金融",
            Self::Gaming => "游戏",
            Self::DailyLife => "日常生活",
        }
    }

    /// 固定 ID：`SHA-256("lexora/category/v1" ‖ 0x00 ‖ key)` 前 16 字节，所有设备一致。
    pub fn id(self) -> CategoryId {
        let d = Sha256::new()
            .chain_update(b"lexora/category/v1")
            .chain_update([0u8])
            .chain_update(self.key().as_bytes())
            .finalize();
        let mut id = [0u8; 16];
        id.copy_from_slice(&d[..16]);
        CategoryId::from_bytes(id)
    }
}

/// 词库分类。删除分类时其中词条转入“未分类”，不会被删除。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    pub id: CategoryId,
    pub name: Lww<String>,
    pub enabled: Lww<bool>,
    /// 排序加权优先级，越大越靠前。
    pub priority: Lww<i32>,
    pub deleted: Lww<bool>,
}

impl Category {
    pub fn new(id: CategoryId, name: &str, ts: Hlc) -> Self {
        Self {
            id,
            name: Lww::new(name.to_string(), ts),
            // 默认值使用零时间戳，避免另一台设备创建同一预设分类时覆盖显式修改。
            enabled: Lww::new(true, Hlc::ZERO),
            priority: Lww::new(0, Hlc::ZERO),
            deleted: Lww::new(false, ts),
        }
    }

    pub fn preset(p: PresetCategory, ts: Hlc) -> Self {
        Self::new(p.id(), p.display_name(), ts)
    }

    pub fn is_active(&self) -> bool {
        *self.enabled.get() && !*self.deleted.get()
    }
}

impl Merge for Category {
    fn merge(&mut self, other: &Self) -> Result<(), DictError> {
        if self.id != other.id {
            return Err(DictError::IdMismatch);
        }
        self.name.merge(&other.name)?;
        self.enabled.merge(&other.enabled)?;
        self.priority.merge(&other.priority)?;
        self.deleted.merge(&other.deleted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_ids_are_stable_and_distinct() {
        let ids: std::collections::BTreeSet<_> =
            PresetCategory::ALL.iter().map(|p| p.id()).collect();
        assert_eq!(ids.len(), PresetCategory::ALL.len());
        assert_eq!(PresetCategory::Linux.id(), PresetCategory::Linux.id());
    }
}
