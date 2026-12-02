//! 信封明文载荷。只包含用户词库（词条、分类）与允许同步的设置——
//! 从不包含原始输入历史或候选上下文。

use std::collections::BTreeMap;

use lexora_dictionary::{Batch, Category, Entry, Setting, UserDictionary};
use serde::{Deserialize, Serialize};

use crate::identity::DeviceId;
use crate::{hexser, SyncError};

/// 设备链状态：已应用的最大序号与对应信封哈希。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainPos {
    pub seq: u64,
    #[serde(serialize_with = "hexser::ser", deserialize_with = "hexser::de")]
    pub hash: [u8; 32],
}

/// 版本向量：设备 → 链状态。
pub type VersionVector = BTreeMap<DeviceId, ChainPos>;

/// 载荷。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Payload {
    /// 增量（delta-state）：合并后的部分状态。
    Delta {
        entries: Vec<Entry>,
        categories: Vec<Category>,
        settings: Vec<Setting>,
    },
    /// 完整状态 + 它覆盖的版本向量。
    Snapshot {
        entries: Vec<Entry>,
        categories: Vec<Category>,
        settings: Vec<Setting>,
        covers: Vec<(DeviceId, ChainPos)>,
    },
    /// 链头声明（§9 冻结检测）：发送设备当前自己的链头。
    ChainHead { pos: ChainPos, at_ms: u64 },
}

impl Payload {
    /// 由本地待同步批次构造增量；不可同步的设置被丢弃。
    pub fn delta(batch: &Batch) -> Self {
        Self::Delta {
            entries: batch.entries.clone(),
            categories: batch.categories.clone(),
            settings: batch
                .settings
                .iter()
                .filter(|s| s.is_syncable())
                .cloned()
                .collect(),
        }
    }

    /// 由整个词库构造快照。
    pub fn snapshot(dict: &UserDictionary, covers: &VersionVector) -> Self {
        Self::Snapshot {
            entries: dict.entries().cloned().collect(),
            categories: dict.categories().cloned().collect(),
            settings: dict
                .settings()
                .filter(|s| s.is_syncable())
                .cloned()
                .collect(),
            covers: covers.iter().map(|(k, v)| (*k, *v)).collect(),
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, SyncError> {
        serde_json::to_vec(self).map_err(|_| SyncError::Payload)
    }

    pub fn decode(b: &[u8]) -> Result<Self, SyncError> {
        serde_json::from_slice(b).map_err(|_| SyncError::Payload)
    }

    /// 合并进本地词库。合并满足交换律、结合律与幂等性，重复应用无副作用。
    pub fn apply(&self, dict: &mut UserDictionary, wall_ms: u64) -> Result<(), SyncError> {
        let (entries, categories, settings) = match self {
            Self::Delta {
                entries,
                categories,
                settings,
            }
            | Self::Snapshot {
                entries,
                categories,
                settings,
                ..
            } => (entries, categories, settings),
            Self::ChainHead { .. } => return Ok(()),
        };
        for c in categories {
            dict.merge_category(c, wall_ms)
                .map_err(|_| SyncError::Payload)?;
        }
        for e in entries {
            dict.merge_entry(e, wall_ms)
                .map_err(|_| SyncError::Payload)?;
        }
        for s in settings {
            if s.is_syncable() {
                dict.merge_setting(s, wall_ms)
                    .map_err(|_| SyncError::Payload)?;
            }
        }
        Ok(())
    }
}
