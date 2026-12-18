//! Internet hotword harvester and privacy-preserving cleaner for `lexora-personal-trainer`.
//!
//! Fetches public trending topic lists over HTTPS via `curl` (or local `file:` fixtures),
//! cleans headlines into simplified Chinese / mixed tech hotwords, derives normalized
//! Mandarin pinyin via [`crate::pinyin_gen`], extracts bounded `(prev, next)` collocation
//! bigrams, and filters out PII, secrets, URLs, and clickbait noise before storage.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::process::Command;

use lexora_intelligence::char_prior::{is_common_simplified_char, is_common_simplified_word};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::pinyin_gen::phrase_to_pinyin;
use crate::privacy;

const DEFAULT_SOURCES: &[&str] = &["baidu", "bilibili", "zhihu", "toutiao"];

const BUILTIN_FEEDS: &[(&str, &str)] = &[
    ("baidu", "https://top.baidu.com/api/board?platform=wise&tab=realtime"),
    ("bilibili", "https://s.search.bilibili.com/main/hotword"),
    (
        "zhihu",
        "https://www.zhihu.com/api/v3/feed/topstory/hot-lists/total?limit=50",
    ),
    (
        "toutiao",
        "https://www.toutiao.com/hot-event/hot-board/?origin=toutiao_pc",
    ),
];

const HOTWORD_STOPWORDS: &[&str] = &[
    "最新", "回应", "曝光", "网友", "热议", "官方", "突发", "刚刚", "今日", "视频", "直播",
    "记者", "媒体", "消息", "表示", "认为", "已经", "可以", "自己", "我们", "他们", "一个",
    "怎么", "什么", "为什么", "为何", "究竟", "到底", "真的", "竟然", "居然", "突然", "宣布",
    "正式", "发布", "出来", "来了", "引发", "关注", "冲上", "热搜", "第一", "第二", "第三",
    "多少", "哪里", "哪些", "如何", "是不是", "有没有", "知道", "看看", "大家", "今天", "明天",
    "昨天", "今年", "去年", "明年", "时候", "事情", "问题", "原因", "情况", "方面", "这个",
    "那个", "这些", "那些", "这样", "那样", "因为", "所以", "但是", "而且", "如果", "虽然",
    "正式发布", "官方回应", "最新消息", "冲上热搜", "最新曝光",
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct HotwordPolicy {
    pub sources: Vec<String>,
    pub max_hotwords: usize,
    pub half_life_days: f64,
    pub min_score: f32,
    pub max_fetch_bytes: usize,
    pub http_timeout_secs: u64,
}

impl Default for HotwordPolicy {
    fn default() -> Self {
        Self {
            sources: DEFAULT_SOURCES.iter().map(|s| (*s).to_owned()).collect(),
            max_hotwords: 3_000,
            half_life_days: 14.0,
            min_score: 0.15,
            max_fetch_bytes: 2 * 1024 * 1024,
            http_timeout_secs: 10,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtractedHotword {
    pub text: String,
    pub pinyin: String,
    pub score: f32,
    pub source: String,
    pub collocations: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HotwordFetchReport {
    pub fetched_sources: Vec<String>,
    pub failed_sources: Vec<(String, String)>,
    pub raw_items: usize,
    pub accepted: Vec<ExtractedHotword>,
    pub rejected: usize,
}

/// Fetches hotword feeds according to `policy` and returns cleaned, pinyin-indexed candidates.
/// Network errors on individual sources are recorded in `failed_sources` without failing the run.
pub fn fetch_hotwords(policy: &HotwordPolicy) -> HotwordFetchReport {
    let mut report = HotwordFetchReport::default();
    let mut source_batches: Vec<(String, Vec<String>)> = Vec::new();

    for spec in &policy.sources {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            continue;
        }
        match fetch_single_source(trimmed, policy.http_timeout_secs, policy.max_fetch_bytes) {
            Ok((label, body)) => {
                let titles = parse_hotword_payload(&label, &body);
                report.raw_items += titles.len();
                report.fetched_sources.push(label.clone());
                source_batches.push((label, titles));
            }
            Err(err) => {
                report.failed_sources.push((trimmed.to_owned(), err));
            }
        }
    }

    let (accepted, rejected) = extract_hotwords_from_texts(&source_batches, policy.max_hotwords);
    report.accepted = accepted;
    report.rejected = rejected;
    report
}

fn fetch_single_source(
    spec: &str,
    timeout_secs: u64,
    max_bytes: usize,
) -> Result<(String, String), String> {
    if let Some(path) = spec.strip_prefix("file:") {
        let body = fs::read_to_string(path).map_err(|e| format!("file read failed: {e}"))?;
        if body.len() > max_bytes {
            return Err(format!("file exceeds max_fetch_bytes ({max_bytes})"));
        }
        return Ok(("file".to_owned(), body));
    }

    if let Some(raw_url) = spec.strip_prefix("url:") {
        let url = raw_url.trim();
        if !url.starts_with("https://") {
            return Err("only https:// URLs are permitted".to_owned());
        }
        let body = fetch_https_with_curl(url, timeout_secs, max_bytes)?;
        return Ok(("url".to_owned(), body));
    }

    let key = spec.to_ascii_lowercase();
    if let Some(&(_, url)) = BUILTIN_FEEDS.iter().find(|&&(name, _)| name == key) {
        let body = fetch_https_with_curl(url, timeout_secs, max_bytes)?;
        return Ok((key, body));
    }

    Err(format!("unknown hotword source: {spec}"))
}

fn fetch_https_with_curl(url: &str, timeout_secs: u64, max_bytes: usize) -> Result<String, String> {
    let timeout_arg = timeout_secs.clamp(1, 60).to_string();
    let max_size_arg = max_bytes.max(1024).to_string();
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            &timeout_arg,
            "--max-filesize",
            &max_size_arg,
            "--proto",
            "=https",
            "--tlsv1.2",
            "-A",
            "LexoraPersonalTrainer/0.1",
            url,
        ])
        .output()
        .map_err(|e| format!("curl launch failed: {e}"))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let msg = stderr.trim();
        return Err(if msg.is_empty() {
            format!("curl exited with status {}", out.status)
        } else {
            msg.chars().take(200).collect()
        });
    }

    String::from_utf8(out.stdout).map_err(|e| format!("non-utf8 HTTP response: {e}"))
}

/// Parses trending titles/keywords from a feed payload (JSON, JSONL, or plain text lines).
pub fn parse_hotword_payload(_source: &str, body: &str) -> Vec<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut push_unique = |s: &str| {
        let clean = s.trim();
        if !clean.is_empty() && seen.insert(clean.to_owned()) {
            out.push(clean.to_owned());
        }
    };

    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            collect_json_strings(&val, &mut push_unique);
            return out;
        }
    }

    for line in trimmed.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        if l.starts_with('{') || l.starts_with('[') {
            if let Ok(val) = serde_json::from_str::<Value>(l) {
                collect_json_strings(&val, &mut push_unique);
                continue;
            }
        }
        push_unique(l);
    }

    out
}

fn collect_json_strings<F: FnMut(&str)>(val: &Value, push: &mut F) {
    const TITLE_KEYS: &[&str] = &[
        "keyword",
        "show_name",
        "word",
        "query",
        "title",
        "hotword",
        "name",
        "label",
    ];
    const CONTAINER_KEYS: &[&str] = &[
        "target",
        "data",
        "cards",
        "content",
        "list",
        "hot_list",
        "trending",
        "realtime",
        "items",
        "topContent",
        "fixed_top_data",
    ];

    match val {
        Value::String(s) => push(s),
        Value::Array(arr) => {
            for item in arr {
                collect_json_strings(item, push);
            }
        }
        Value::Object(map) => {
            let mut found_title = false;
            for key in TITLE_KEYS {
                if let Some(Value::String(s)) = map.get(*key) {
                    push(s);
                    found_title = true;
                    break;
                }
            }
            for key in CONTAINER_KEYS {
                if let Some(child) = map.get(*key) {
                    collect_json_strings(child, push);
                }
            }
            if !found_title {
                for (k, child) in map {
                    if !TITLE_KEYS.contains(&k.as_str()) && !CONTAINER_KEYS.contains(&k.as_str()) {
                        if matches!(child, Value::Array(_) | Value::Object(_)) {
                            collect_json_strings(child, push);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

/// Cleans raw trending headlines into validated Simplified / mixed phrases with pinyin & collocations.
pub fn extract_hotwords_from_texts(
    source_items: &[(String, Vec<String>)],
    max_hotwords: usize,
) -> (Vec<ExtractedHotword>, usize) {
    #[derive(Clone)]
    struct Accum {
        pinyin: String,
        score: f32,
        sources: Vec<String>,
        collocations: Vec<(String, String)>,
    }

    let mut map: HashMap<String, Accum> = HashMap::new();
    let mut rejected = 0usize;

    for (source, items) in source_items {
        for (rank, raw) in items.iter().enumerate() {
            let raw_trimmed = raw.trim();
            if raw_trimmed.is_empty() {
                continue;
            }
            if privacy::sanitize_committed(raw_trimmed).is_none() {
                rejected += 1;
                continue;
            }

            let rank_weight = (3.4 - (rank as f32) * 0.04).clamp(1.2, 3.4);
            let mut headline_phrases: Vec<String> = Vec::new();
            let mut any_accepted_in_item = false;

            for seg in split_headline_segments(raw_trimmed) {
                let candidate = seg.trim();
                if candidate.is_empty() {
                    continue;
                }
                let Some((clean_text, pinyin)) = validate_hotword_phrase(candidate) else {
                    rejected += 1;
                    continue;
                };
                any_accepted_in_item = true;
                headline_phrases.push(clean_text.clone());

                let mut colls = extract_internal_collocations(&clean_text);
                let entry = map.entry(clean_text).or_insert_with(|| Accum {
                    pinyin,
                    score: 0.0,
                    sources: Vec::new(),
                    collocations: Vec::new(),
                });
                entry.score = (entry.score + rank_weight).min(6.0);
                if !entry.sources.contains(source) {
                    entry.sources.push(source.clone());
                }
                for pair in colls.drain(..) {
                    if !entry.collocations.contains(&pair) {
                        entry.collocations.push(pair);
                    }
                }
            }

            if !any_accepted_in_item {
                continue;
            }

            // Emit adjacent 2..=4 char headline phrase collocations (e.g. `具身智能 大模型 -> (具身智能, 大模型)`).
            for pair in headline_phrases.windows(2) {
                let (w1, w2) = (&pair[0], &pair[1]);
                if w1 == w2 {
                    continue;
                }
                let len1 = w1.chars().count();
                let len2 = w2.chars().count();
                if (2..=4).contains(&len1)
                    && (2..=4).contains(&len2)
                    && is_clean_collocation_part(w1)
                    && is_clean_collocation_part(w2)
                {
                    if let Some(acc) = map.get_mut(w1) {
                        let c = (w1.clone(), w2.clone());
                        if !acc.collocations.contains(&c) {
                            acc.collocations.push(c);
                        }
                    }
                }
            }
        }
    }

    let mut out: Vec<ExtractedHotword> = map
        .into_iter()
        .map(|(text, acc)| ExtractedHotword {
            text,
            pinyin: acc.pinyin,
            score: acc.score.clamp(1.0, 6.0),
            source: acc.sources.join(","),
            collocations: acc.collocations,
        })
        .collect();

    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.text.cmp(&b.text))
    });
    out.truncate(max_hotwords);
    (out, rejected)
}

fn split_headline_segments(raw: &str) -> Vec<&str> {
    raw.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '，' | '。'
                    | '！'
                    | '？'
                    | '、'
                    | '：'
                    | '；'
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
                    | '（'
                    | '）'
                    | '('
                    | ')'
                    | '【'
                    | '】'
                    | '['
                    | ']'
                    | '《'
                    | '》'
                    | '|'
                    | '#'
                    | '·'
                    | '/'
                    | '—'
                    | '-'
                    | ','
                    | '.'
                    | '!'
                    | '?'
                    | ':'
                    | ';'
                    | '"'
                    | '\''
            )
    })
    .filter(|s| !s.is_empty())
    .collect()
}

fn validate_hotword_phrase(phrase: &str) -> Option<(String, String)> {
    let char_count = phrase.chars().count();
    if !(2..=8).contains(&char_count) {
        return None;
    }
    if HOTWORD_STOPWORDS.contains(&phrase) {
        return None;
    }
    let has_cjk = phrase
        .chars()
        .any(|c| (0x4E00..=0x9FFF).contains(&(c as u32)));
    if !has_cjk {
        return None;
    }
    if !phrase
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || is_common_simplified_char(c))
    {
        return None;
    }
    let clean = privacy::sanitize_committed(phrase)?;
    if HOTWORD_STOPWORDS.contains(&clean.as_str()) {
        return None;
    }
    let pinyin = phrase_to_pinyin(&clean)?;
    Some((clean, pinyin))
}

fn extract_internal_collocations(phrase: &str) -> Vec<(String, String)> {
    let chars: Vec<char> = phrase.chars().collect();
    if chars.len() == 4 && chars.iter().all(|c| !c.is_ascii()) {
        let left: String = chars[..2].iter().collect();
        let right: String = chars[2..].iter().collect();
        if is_clean_collocation_part(&left) && is_clean_collocation_part(&right) {
            return vec![(left, right)];
        }
    }
    Vec::new()
}

fn is_clean_collocation_part(word: &str) -> bool {
    !word.is_empty()
        && !HOTWORD_STOPWORDS.contains(&word)
        && privacy::sanitize_committed(word).is_some()
        && (is_common_simplified_word(word)
            || (word
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || is_common_simplified_char(c))
                && word.chars().any(|c| !c.is_ascii())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_baidu_bilibili_zhihu_toutiao_json_and_extracts_clean_hotwords() {
        let baidu = r#"{"data":{"cards":[{"content":[{"word":"具身智能"},{"query":"大模型微调"}]}]}}"#;
        let bili = r#"{"list":[{"keyword":"黑神话悟空"},{"show_name":"AI眼镜 正式发布"}]}"#;
        let zhihu = r#"{"data":[{"target":{"title":"低空经济，最新曝光"}}]}"#;
        let toutiao = r#"{"data":[{"Title":"ignore"},{"title":"端到端"}]}"#;

        let b_titles = parse_hotword_payload("baidu", baidu);
        assert_eq!(b_titles, vec!["具身智能", "大模型微调"]);

        let l_titles = parse_hotword_payload("bilibili", bili);
        assert_eq!(l_titles, vec!["黑神话悟空", "AI眼镜 正式发布"]);

        let z_titles = parse_hotword_payload("zhihu", zhihu);
        assert_eq!(z_titles, vec!["低空经济，最新曝光"]);

        let t_titles = parse_hotword_payload("toutiao", toutiao);
        assert_eq!(t_titles, vec!["端到端"]);

        let (extracted, rejected) = extract_hotwords_from_texts(
            &[
                ("baidu".to_owned(), vec!["具身智能".to_owned(), "sk-proj-secret123456789012345".to_owned()]),
                ("zhihu".to_owned(), vec!["具身智能".to_owned(), "低空经济，最新曝光".to_owned(), "13812345678".to_owned()]),
                ("bilibili".to_owned(), vec!["AI眼镜 正式发布".to_owned(), "龍馬精神".to_owned()]),
            ],
            100,
        );

        assert!(rejected >= 5);
        let embodied = extracted.iter().find(|h| h.text == "具身智能").unwrap();
        assert_eq!(embodied.pinyin, "ju shen zhi neng");
        assert!(embodied.source.contains("baidu") && embodied.source.contains("zhihu"));
        assert!(embodied.score > 5.0);
        assert_eq!(
            embodied.collocations,
            vec![("具身".to_owned(), "智能".to_owned())]
        );

        let low_alt = extracted.iter().find(|h| h.text == "低空经济").unwrap();
        assert_eq!(
            low_alt.collocations,
            vec![("低空".to_owned(), "经济".to_owned())]
        );

        let ai_glasses = extracted.iter().find(|h| h.text == "AI眼镜").unwrap();
        assert_eq!(ai_glasses.pinyin, "ai yan jing");

        assert!(extracted.iter().all(|h| !h.text.contains("sk-")));
        assert!(extracted.iter().all(|h| h.text != "正式发布"));
        assert!(extracted.iter().all(|h| h.text != "最新"));
        assert!(extracted.iter().all(|h| h.text != "龍馬精神"));
    }

    #[test]
    fn fetch_hotwords_reads_file_fixtures_and_rejects_insecure_http_urls() {
        let tmp = tempfile::tempdir().unwrap();
        let fixture = tmp.path().join("trends.json");
        fs::write(&fixture, r#"{"data":["具身智能","低空经济","13812345678"]}"#).unwrap();

        let policy = HotwordPolicy {
            sources: vec![
                format!("file:{}", fixture.display()),
                "url:http://insecure.example.com/hot.json".to_owned(),
            ],
            ..Default::default()
        };
        let rep = fetch_hotwords(&policy);
        assert_eq!(rep.fetched_sources, vec!["file".to_owned()]);
        assert_eq!(rep.failed_sources.len(), 1);
        assert!(rep.failed_sources[0].1.contains("https://"));
        assert!(rep.accepted.iter().any(|h| h.text == "具身智能"));
        assert!(rep.accepted.iter().any(|h| h.text == "低空经济"));
        assert_eq!(rep.rejected, 1);
    }
}
