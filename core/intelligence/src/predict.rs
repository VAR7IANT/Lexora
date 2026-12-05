//! Context-aware next-word and phrase association predictor.
//! Shares the loaded Context LM + compact statistical bigram table + opt-in
//! personalized word pairs, strictly respecting privacy and toggle settings.

use std::collections::HashMap;

use lexora_engine::InputContext;

use crate::model::{BigramTable, ContextLm, LmPrefixCache};
use crate::personal::PersonalLearner;

/// Built-in curated offline association fallback table (MIT OR Apache-2.0) used when
/// no external model is loaded or as backoff alongside the neural Context LM.
static BUILTIN_ASSOCIATIONS: &[(&str, &[&str])] = &[
    (
        "服务器",
        &[
            "部署", "配置", "性能", "运行", "维护", "监控", "重启", "内存",
        ],
    ),
    (
        "数据库",
        &[
            "查询", "索引", "备份", "迁移", "连接", "优化", "性能", "事务",
        ],
    ),
    (
        "模型",
        &[
            "训练", "推理", "量化", "评估", "部署", "权重", "参数", "压缩",
        ],
    ),
    (
        "输入法",
        &[
            "引擎", "词库", "候选", "拼音", "体验", "算法", "排序", "学习",
        ],
    ),
    (
        "代码",
        &[
            "审查", "提交", "仓库", "重构", "测试", "质量", "规范", "分支",
        ],
    ),
    (
        "网络",
        &[
            "协议", "连接", "延迟", "代理", "安全", "端口", "带宽", "状态",
        ],
    ),
    (
        "系统",
        &[
            "架构", "性能", "配置", "更新", "安全", "监控", "运行", "内存",
        ],
    ),
    (
        "文件",
        &[
            "保存", "打开", "上传", "下载", "备份", "格式", "路径", "权限",
        ],
    ),
    (
        "算法",
        &[
            "优化",
            "评估",
            "性能",
            "模型",
            "准确率",
            "测试",
            "排序",
            "效率",
        ],
    ),
    (
        "安全",
        &[
            "审计", "隐私", "加密", "策略", "漏洞", "防护", "验证", "模型",
        ],
    ),
    (
        "今天",
        &[
            "天气", "下午", "上午", "晚上", "需要", "开始", "完成", "会议",
        ],
    ),
    (
        "明天",
        &[
            "上午", "下午", "晚上", "天气", "会议", "计划", "开始", "出发",
        ],
    ),
    (
        "我们",
        &[
            "需要", "可以", "一起", "计划", "正在", "应该", "已经", "希望",
        ],
    ),
    (
        "用户",
        &[
            "隐私", "数据", "体验", "词库", "输入", "偏好", "设置", "反馈",
        ],
    ),
    (
        "项目",
        &[
            "进度", "计划", "架构", "测试", "文档", "开发", "发布", "代码",
        ],
    ),
    (
        "内存",
        &[
            "占用", "泄漏", "不足", "优化", "管理", "峰值", "限制", "使用",
        ],
    ),
    (
        "密钥",
        &[
            "管理", "轮换", "检验", "加密", "存储", "保护", "恢复", "生成",
        ],
    ),
    (
        "测试",
        &[
            "用例", "结果", "报告", "覆盖", "基准", "环境", "验证", "数据",
        ],
    ),
    (
        "开发",
        &[
            "环境", "工具", "文档", "进度", "分支", "框架", "流程", "人员",
        ],
    ),
    (
        "问题",
        &[
            "排查", "分析", "修复", "解决", "反馈", "定位", "原因", "处理",
        ],
    ),
];

/// Predicts up to `limit` contextually relevant next words/phrases given `context`.
/// Returns an empty list in sensitive fields or privacy mode.
#[allow(clippy::too_many_arguments)]
pub fn predict_next_words(
    ctx: &InputContext,
    context: &str,
    bigram: &BigramTable,
    context_lm: Option<&ContextLm>,
    prefix_cache: Option<&LmPrefixCache>,
    personal: &PersonalLearner,
    now_sec: u64,
    limit: usize,
) -> Vec<String> {
    if !ctx.may_keep_context() || context.trim().is_empty() || limit == 0 {
        return Vec::new();
    }

    let mut scores: HashMap<String, f32> = HashMap::new();
    let trimmed = context.trim();

    // Extract candidate trailing word keys (longest suffix up to 4 chars)
    let chars: Vec<char> = trimmed.chars().collect();
    let mut keys: Vec<String> = Vec::new();
    for len in (1..=4.min(chars.len())).rev() {
        keys.push(chars[chars.len() - len..].iter().collect());
    }

    // 1. User personalized word-pair bigrams (only if opt-in & non-sensitive)
    for key in &keys {
        for (word, sc) in personal.next_words(ctx, key, now_sec, limit) {
            *scores.entry(word).or_insert(0.0) += 4.0 + sc;
        }
    }

    // 2. Trained corpus bigram table from loaded LXMD model (filter encyclopedic filler bigrams)
    const ENCYCLOPEDIC_STOP: &[&str] = &[
        "是指", "位于", "称为", "属于", "之一", "也是", "一个", "一种", "主要", "包括", "通过",
        "进行", "使用", "以及", "其中", "可以", "具有", "通常", "一般",
    ];
    for key in &keys {
        if let Some(list) = bigram.next_map.get(key) {
            let bonus = (key.chars().count() as f32) * 0.25;
            for (word, sc) in list.iter().take(limit * 2) {
                if ENCYCLOPEDIC_STOP.contains(&word.as_str()) {
                    continue;
                }
                *scores.entry(word.clone()).or_insert(0.0) += 0.75 + bonus + (*sc * 0.22).min(1.0);
            }
        }
    }

    // 3. Shared Neural Context LM next-phrase beam search (supports both GRU and Transformer)
    if let (Some(lm), Some(cache)) = (context_lm, prefix_cache) {
        for (phrase, lp) in lm.predict_next_chars(cache, limit * 2) {
            if ENCYCLOPEDIC_STOP.contains(&phrase.as_str()) {
                continue;
            }
            let norm = (lp + 6.0).max(0.1) * 0.32;
            *scores.entry(phrase).or_insert(0.0) += norm;
        }
    }

    // 4. Built-in curated colloquial association priors
    for key in &keys {
        if let Some(&(_, words)) = BUILTIN_ASSOCIATIONS.iter().find(|&&(k, _)| k == key) {
            for (rank, &w) in words.iter().enumerate() {
                *scores.entry(w.to_owned()).or_insert(0.0) += 3.4 - (rank as f32) * 0.18;
            }
            break;
        }
    }

    let mut out: Vec<(String, f32)> = scores.into_iter().collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out.into_iter().take(limit).map(|(w, _)| w).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lexora_engine::FieldKind;

    #[test]
    fn predicts_server_associations_and_respects_privacy() {
        let normal = InputContext::default();
        let private = InputContext::new(FieldKind::Normal, true);
        let password = InputContext::new(FieldKind::Password, false);
        let bigram = BigramTable::default();
        let personal = PersonalLearner::new();

        let preds = predict_next_words(&normal, "服务器", &bigram, None, None, &personal, 1000, 5);
        assert!(preds.contains(&"部署".to_owned()));
        assert!(preds.contains(&"配置".to_owned()));

        assert!(
            predict_next_words(&private, "服务器", &bigram, None, None, &personal, 1000, 5)
                .is_empty()
        );
        assert!(
            predict_next_words(&password, "服务器", &bigram, None, None, &personal, 1000, 5)
                .is_empty()
        );
    }
}
