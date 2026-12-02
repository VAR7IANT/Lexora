use serde::{Deserialize, Serialize};

use crate::{DictError, Hlc, Lww, Merge};

/// 允许同步的设置键白名单。不在白名单中的键（窗口位置、DPI 等设备相关设置）只保存在本地。
pub const SYNCABLE_SETTING_KEYS: &[&str] = &[
    "input.shuangpin_scheme",
    "input.fuzzy_rules",
    "input.candidate_count",
    "input.simplified",
    "input.punctuation_full_width",
    "appearance.theme",
    "appearance.font_family",
    "appearance.font_size",
    "appearance.candidate_layout",
];

/// 键值设置，值为 JSON 文本，LWW 合并。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    pub key: String,
    pub value: Lww<String>,
}

impl Setting {
    pub fn new(key: &str, value: &serde_json::Value, ts: Hlc) -> Self {
        Self {
            key: key.to_string(),
            value: Lww::new(value.to_string(), ts),
        }
    }

    pub fn is_syncable(&self) -> bool {
        SYNCABLE_SETTING_KEYS.contains(&self.key.as_str())
    }

    pub fn json(&self) -> Option<serde_json::Value> {
        serde_json::from_str(self.value.get()).ok()
    }
}

impl Merge for Setting {
    fn merge(&mut self, other: &Self) -> Result<(), DictError> {
        if self.key != other.key {
            return Err(DictError::IdMismatch);
        }
        self.value.merge(&other.value)
    }
}
