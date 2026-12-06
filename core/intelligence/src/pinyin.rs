//! Mandarin Pinyin syllable parser, DP segmenter, keyboard-aware noisy-channel
//! error corrector, and user-configurable fuzzy-pinyin expander.

use std::collections::HashMap;

use crate::config::FuzzyPinyinConfig;

/// Complete sorted table of valid standard Mandarin Pinyin syllables (411 entries).
pub static SYLLABLES: &[&str] = &[
    "a", "ai", "an", "ang", "ao", "ba", "bai", "ban", "bang", "bao", "bei", "ben", "beng", "bi",
    "bian", "biao", "bie", "bin", "bing", "bo", "bu", "ca", "cai", "can", "cang", "cao", "ce",
    "cen", "ceng", "cha", "chai", "chan", "chang", "chao", "che", "chen", "cheng", "chi", "chong",
    "chou", "chu", "chua", "chuai", "chuan", "chuang", "chui", "chun", "chuo", "ci", "cong", "cou",
    "cu", "cuan", "cui", "cun", "cuo", "da", "dai", "dan", "dang", "dao", "de", "dei", "den",
    "deng", "di", "dia", "dian", "diao", "die", "ding", "diu", "dong", "dou", "du", "duan", "dui",
    "dun", "duo", "e", "ei", "en", "eng", "er", "fa", "fan", "fang", "fei", "fen", "feng", "fo",
    "fou", "fu", "ga", "gai", "gan", "gang", "gao", "ge", "gei", "gen", "geng", "gong", "gou",
    "gu", "gua", "guai", "guan", "guang", "gui", "gun", "guo", "ha", "hai", "han", "hang", "hao",
    "he", "hei", "hen", "heng", "hong", "hou", "hu", "hua", "huai", "huan", "huang", "hui", "hun",
    "huo", "ji", "jia", "jian", "jiang", "jiao", "jie", "jin", "jing", "jiong", "jiu", "ju",
    "juan", "jue", "jun", "ka", "kai", "kan", "kang", "kao", "ke", "kei", "ken", "keng", "kong",
    "kou", "ku", "kua", "kuai", "kuan", "kuang", "kui", "kun", "kuo", "la", "lai", "lan", "lang",
    "lao", "le", "lei", "leng", "li", "lia", "lian", "liang", "liao", "lie", "lin", "ling", "liu",
    "lo", "long", "lou", "lu", "luan", "lue", "lun", "luo", "lv", "lve", "ma", "mai", "man",
    "mang", "mao", "me", "mei", "men", "meng", "mi", "mian", "miao", "mie", "min", "ming", "miu",
    "mo", "mou", "mu", "na", "nai", "nan", "nang", "nao", "ne", "nei", "nen", "neng", "ni", "nian",
    "niang", "niao", "nie", "nin", "ning", "niu", "nong", "nou", "nu", "nuan", "nue", "nun", "nuo",
    "nv", "nve", "o", "ou", "pa", "pai", "pan", "pang", "pao", "pei", "pen", "peng", "pi", "pian",
    "piao", "pie", "pin", "ping", "po", "pou", "pu", "qi", "qia", "qian", "qiang", "qiao", "qie",
    "qin", "qing", "qiong", "qiu", "qu", "quan", "que", "qun", "ran", "rang", "rao", "re", "ren",
    "reng", "ri", "rong", "rou", "ru", "rua", "ruan", "rui", "run", "ruo", "sa", "sai", "san",
    "sang", "sao", "se", "sen", "seng", "sha", "shai", "shan", "shang", "shao", "she", "shei",
    "shen", "sheng", "shi", "shou", "shu", "shua", "shuai", "shuan", "shuang", "shui", "shun",
    "shuo", "si", "song", "sou", "su", "suan", "sui", "sun", "suo", "ta", "tai", "tan", "tang",
    "tao", "te", "tei", "teng", "ti", "tian", "tiao", "tie", "ting", "tong", "tou", "tu", "tuan",
    "tui", "tun", "tuo", "wa", "wai", "wan", "wang", "wei", "wen", "weng", "wo", "wu", "xi", "xia",
    "xian", "xiang", "xiao", "xie", "xin", "xing", "xiong", "xiu", "xu", "xuan", "xue", "xun",
    "ya", "yan", "yang", "yao", "ye", "yi", "yin", "ying", "yo", "yong", "you", "yu", "yuan",
    "yue", "yun", "za", "zai", "zan", "zang", "zao", "ze", "zei", "zen", "zeng", "zha", "zhai",
    "zhan", "zhang", "zhao", "zhe", "zhei", "zhen", "zheng", "zhi", "zhong", "zhou", "zhu", "zhua",
    "zhuai", "zhuan", "zhuang", "zhui", "zhun", "zhuo", "zi", "zong", "zou", "zu", "zuan", "zui",
    "zun", "zuo",
];

pub fn is_syllable(s: &str) -> bool {
    SYLLABLES.binary_search(&s).is_ok()
}

pub fn lookup_static_syllable(s: &str) -> Option<&'static str> {
    SYLLABLES.binary_search(&s).ok().map(|idx| SYLLABLES[idx])
}

/// Checks whether `raw` (lowercase ASCII, optional `'`) decomposes cleanly into valid syllables
/// WITHOUT suspicious bare-vowel artifacts (e.g. `nihaoo -> ni+hao+o`, `nioa -> ni+o+a`,
/// `kaifaa -> kai+fa+a`, `bucuoo -> bu+cuo+o`).
pub fn is_natural_full_pinyin(raw: &str) -> bool {
    let Some(syls) = segment_pinyin(raw) else {
        return false;
    };
    if raw.contains('\'') {
        return true;
    }
    // Doubled identical vowel at the very end (oo, aa, ii, uu, ee) is never natural Mandarin pinyin
    let bytes = raw.as_bytes();
    if bytes.len() >= 3 {
        let last = bytes[bytes.len() - 1];
        let prev = bytes[bytes.len() - 2];
        if last == prev && matches!(last, b'a' | b'e' | b'i' | b'o' | b'u') {
            return false;
        }
    }
    // Check for suspicious bare single-vowel syllables (`o`, `a`, `e`) attached inside a multi-syllable word
    let mut bare_vowels = 0usize;
    for (idx, &s) in syls.iter().enumerate() {
        if matches!(s, "o" | "a" | "e") && idx > 0 {
            bare_vowels += 1;
        }
    }
    bare_vowels == 0
}

/// Checks whether `raw` (lowercase ASCII, optional `'`) decomposes completely into valid syllables.
pub fn is_full_pinyin(raw: &str) -> bool {
    if raw.is_empty() || raw.len() > 128 {
        return false;
    }
    raw.split('\'')
        .all(|seg| !seg.is_empty() && segment_segment(seg).is_some())
}

/// Checks whether `raw` is whole syllables followed by one unfinished syllable, such as
/// `woyes` (wo+ye+s) or `nihaozh` (ni+hao+zh). Rime already expands that tail over every
/// syllable it can start, so this is ordinary typing, not a typo to correct.
pub fn is_pinyin_with_partial_tail(raw: &str) -> bool {
    let n = raw.len();
    if !(2..=64).contains(&n) || !raw.bytes().all(|b| b.is_ascii_lowercase()) || is_full_pinyin(raw)
    {
        return false;
    }
    (1..=(n - 1).min(5)).any(|k| {
        let (head, tail) = raw.split_at(n - k);
        !tail.starts_with(['a', 'e', 'i', 'o', 'u', 'v'])
            && !is_syllable(tail)
            && SYLLABLES
                .iter()
                .any(|s| s.len() > tail.len() && s.starts_with(tail))
            && is_natural_full_pinyin(head)
    })
}

/// Minimum-syllable greedy/DP segmentation of a contiguous lowercase pinyin string.
pub fn segment_pinyin(raw: &str) -> Option<Vec<&str>> {
    if raw.is_empty() || raw.len() > 128 {
        return None;
    }
    let mut all = Vec::new();
    for seg in raw.split('\'') {
        if seg.is_empty() {
            continue;
        }
        all.extend(segment_segment(seg)?);
    }
    if all.is_empty() {
        None
    } else {
        Some(all)
    }
}

fn segment_segment(s: &str) -> Option<Vec<&str>> {
    let n = s.len();
    if n == 0 || !s.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    // Prefer fewer syllables (longer valid matches), tie-breaking with common syllable priors.
    let mut best_cost = vec![f32::INFINITY; n + 1];
    let mut prev: Vec<Option<usize>> = vec![None; n + 1];
    best_cost[0] = 0.0;
    for i in 0..n {
        if !best_cost[i].is_finite() {
            continue;
        }
        let max_len = (n - i).min(6);
        for len in 1..=max_len {
            let sub = &s[i..i + len];
            if is_syllable(sub) {
                let step = 1.0 + syllable_rarity_penalty(sub);
                let cand = best_cost[i] + step;
                if cand < best_cost[i + len] {
                    best_cost[i + len] = cand;
                    prev[i + len] = Some(i);
                }
            }
        }
    }
    if !best_cost[n].is_finite() {
        return None;
    }
    let mut out = Vec::new();
    let mut cur = n;
    while cur > 0 {
        let p = prev[cur]?;
        out.push(&s[p..cur]);
        cur = p;
    }
    out.reverse();
    Some(out)
}

fn syllable_rarity_penalty(s: &str) -> f32 {
    // Penalize bare vowel / ultra-rare syllables so "shijie" beats "shi+ji+ei" and "dian" beats "di+an"
    match s {
        "a" | "o" | "e" | "ei" | "en" | "ou" | "ao" | "ai" | "an" | "ang" | "er" => 0.45,
        "lo" | "den" | "kei" | "tei" | "zhei" | "shei" | "rua" | "chua" | "dia" | "nou" | "nun"
        | "fo" | "fou" | "pou" | "miu" | "weng" => 0.40,
        _ => 0.0,
    }
}

/// Returns `Some(seg_count)` when `s` is a valid trailing-initial mixed jianpin sequence
/// (`>= 1` full pinyin syllables followed by `>= 2` trailing consonant initials, e.g.,
/// `zhongxy` -> 3, `yitdw` -> 4, `yizf` -> 3, `guancy` -> 3, `jintq` -> 3).
/// Rejects interior broken-syllable typos like `qianjang`, `longmne`, `xiajgwei`, `dainnao`.
pub fn mixed_jianpin_segments(s: &str) -> Option<usize> {
    let n = s.len();
    if !(4..=16).contains(&n) || !s.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    // Count trailing consonant initials (excluding bare vowels a/e/i/o/u/v)
    let mut tail_inits = 0usize;
    for &b in s.as_bytes().iter().rev() {
        if matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'v') {
            break;
        }
        tail_inits += 1;
    }
    if tail_inits < 2 {
        return None;
    }
    // Prefer the longest full-pinyin head (fewest trailing initials, e.g., `guan+c+y` over `gua+n+c+y`)
    for k in 2..=tail_inits {
        let head = &s[..n - k];
        if head.len() < 2 {
            continue;
        }
        if let Some(head_segs) = segment_pinyin(head) {
            if head_segs.iter().all(|seg| seg.len() >= 2) {
                let total = head_segs.len() + k;
                if (3..=6).contains(&total) {
                    return Some(total);
                }
            }
        }
    }
    None
}

/// QWERTY physical keyboard coordinates for adjacent-key error modeling.
fn qwerty_coord(b: u8) -> Option<(f32, f32)> {
    let pos = match b {
        b'q' => (0.0, 0.0),
        b'w' => (1.0, 0.0),
        b'e' => (2.0, 0.0),
        b'r' => (3.0, 0.0),
        b't' => (4.0, 0.0),
        b'y' => (5.0, 0.0),
        b'u' => (6.0, 0.0),
        b'i' => (7.0, 0.0),
        b'o' => (8.0, 0.0),
        b'p' => (9.0, 0.0),
        b'a' => (0.25, 1.0),
        b's' => (1.25, 1.0),
        b'd' => (2.25, 1.0),
        b'f' => (3.25, 1.0),
        b'g' => (4.25, 1.0),
        b'h' => (5.25, 1.0),
        b'j' => (6.25, 1.0),
        b'k' => (7.25, 1.0),
        b'l' => (8.25, 1.0),
        b'z' => (0.75, 2.0),
        b'x' => (1.75, 2.0),
        b'c' => (2.75, 2.0),
        b'v' => (3.75, 2.0),
        b'b' => (4.75, 2.0),
        b'n' => (5.75, 2.0),
        b'm' => (6.75, 2.0),
        _ => return None,
    };
    Some(pos)
}

/// Returns weighted substitution cost between two ASCII letters based on QWERTY proximity.
pub fn keyboard_sub_cost(a: u8, b: u8) -> f32 {
    if a == b {
        return 0.0;
    }
    if let (Some((x1, y1)), Some((x2, y2))) = (qwerty_coord(a), qwerty_coord(b)) {
        let dist2 = (x1 - x2) * (x1 - x2) + (y1 - y2) * (y1 - y2);
        if dist2 <= 1.6 {
            return 0.65; // Directly adjacent key on QWERTY
        }
        if dist2 <= 3.5 {
            return 0.90;
        }
    }
    1.15
}

/// Weighted Optimal String Alignment (Damerau-Levenshtein) cost between observed slice `obs`
/// and target valid Mandarin syllable `syl`. Returns `f32::INFINITY` if cost > `max_cost`.
fn syllable_edit_cost(obs: &[u8], syl: &[u8], max_cost: f32) -> f32 {
    let n = obs.len();
    let m = syl.len();
    if obs == syl {
        return 0.0;
    }
    if n.abs_diff(m) > 2 || n == 0 || m == 0 {
        return f32::INFINITY;
    }
    // Common doubled-letter typo at end or inside: e.g., "haoo" -> "hao", "kuu" -> "ku"
    if n == m + 1 {
        for skip in 0..n {
            let is_dup = (skip > 0 && obs[skip] == obs[skip - 1])
                || (skip + 1 < n && obs[skip] == obs[skip + 1]);
            if is_dup {
                let mut ok = true;
                let mut k = 0;
                for (idx, &ch) in obs.iter().enumerate() {
                    if idx == skip {
                        continue;
                    }
                    if ch != syl[k] {
                        ok = false;
                        break;
                    }
                    k += 1;
                }
                if ok {
                    return 0.42;
                }
            }
        }
    }
    // Single adjacent transposition: e.g., "dain" -> "dian", "nioa" -> "niao", "hsu" -> "shu"
    if n == m && n >= 2 {
        for i in 0..n - 1 {
            if obs[i] == syl[i + 1]
                && obs[i + 1] == syl[i]
                && obs[..i] == syl[..i]
                && obs[i + 2..] == syl[i + 2..]
            {
                return 0.45;
            }
        }
    }

    // General weighted OSA DP (n, m <= 8)
    let mut dp = [[f32::INFINITY; 9]; 9];
    dp[0][0] = 0.0;
    for (i, row) in dp.iter_mut().enumerate().take(n + 1).skip(1) {
        row[0] = i as f32 * 0.85;
    }
    for (j, slot) in dp[0].iter_mut().enumerate().take(m + 1).skip(1) {
        *slot = j as f32 * 0.85;
    }
    for i in 1..=n {
        let mut row_min = f32::INFINITY;
        for j in 1..=m {
            let sub = dp[i - 1][j - 1] + keyboard_sub_cost(obs[i - 1], syl[j - 1]);
            // Slightly lower cost for deleting a repeated char or inserting missing 'h'/'i'/'u'/'g'
            let del_cost = if i >= 2 && obs[i - 1] == obs[i - 2] {
                0.45
            } else {
                0.80
            };
            let ins_cost = if matches!(syl[j - 1], b'h' | b'g' | b'i' | b'u') {
                0.65
            } else {
                0.85
            };
            let del = dp[i - 1][j] + del_cost;
            let ins = dp[i][j - 1] + ins_cost;
            let mut best = sub.min(del).min(ins);
            if i > 1 && j > 1 && obs[i - 1] == syl[j - 2] && obs[i - 2] == syl[j - 1] {
                best = best.min(dp[i - 2][j - 2] + 0.48);
            }
            dp[i][j] = best;
            if best < row_min {
                row_min = best;
            }
        }
        if row_min > max_cost + 0.5 {
            return f32::INFINITY;
        }
    }
    let cost = dp[n][m];
    if cost <= max_cost {
        cost
    } else {
        f32::INFINITY
    }
}

/// Generates fuzzy-pinyin equivalent syllables according to the user's explicit settings.
pub fn fuzzy_variants(syl: &str, cfg: &FuzzyPinyinConfig) -> Vec<String> {
    if !cfg.enabled || syl.is_empty() {
        return Vec::new();
    }
    let mut initial_forms: Vec<String> = vec![syl.to_owned()];

    let push_if_new = |list: &mut Vec<String>, cand: String| {
        if !list.contains(&cand) {
            list.push(cand);
        }
    };

    // Initial fuzzy pairs
    if cfg.zh_z {
        if let Some(rest) = syl.strip_prefix("zh") {
            push_if_new(&mut initial_forms, format!("z{rest}"));
        } else if let Some(rest) = syl.strip_prefix('z') {
            push_if_new(&mut initial_forms, format!("zh{rest}"));
        }
    }
    if cfg.ch_c {
        if let Some(rest) = syl.strip_prefix("ch") {
            push_if_new(&mut initial_forms, format!("c{rest}"));
        } else if let Some(rest) = syl.strip_prefix('c') {
            push_if_new(&mut initial_forms, format!("ch{rest}"));
        }
    }
    if cfg.sh_s {
        if let Some(rest) = syl.strip_prefix("sh") {
            push_if_new(&mut initial_forms, format!("s{rest}"));
        } else if let Some(rest) = syl.strip_prefix('s') {
            push_if_new(&mut initial_forms, format!("sh{rest}"));
        }
    }
    if cfg.n_l {
        if let Some(rest) = syl.strip_prefix('n') {
            push_if_new(&mut initial_forms, format!("l{rest}"));
        } else if let Some(rest) = syl.strip_prefix('l') {
            push_if_new(&mut initial_forms, format!("n{rest}"));
        }
    }
    if cfg.r_l {
        if let Some(rest) = syl.strip_prefix('r') {
            push_if_new(&mut initial_forms, format!("l{rest}"));
        } else if let Some(rest) = syl.strip_prefix('l') {
            push_if_new(&mut initial_forms, format!("r{rest}"));
        }
    }
    if cfg.f_h {
        if let Some(rest) = syl.strip_prefix('f') {
            push_if_new(&mut initial_forms, format!("h{rest}"));
            if rest == "a" || rest == "an" || rest == "ang" {
                push_if_new(&mut initial_forms, format!("hu{rest}"));
            }
        } else if let Some(rest) = syl.strip_prefix("hu") {
            if rest == "a" || rest == "an" || rest == "ang" {
                push_if_new(&mut initial_forms, format!("f{rest}"));
            }
        } else if let Some(rest) = syl.strip_prefix('h') {
            push_if_new(&mut initial_forms, format!("f{rest}"));
        }
    }

    // Final fuzzy pairs applied on top of initial forms
    let mut all_forms = initial_forms.clone();
    for form in &initial_forms {
        if cfg.in_ing {
            if let Some(stem) = form.strip_suffix("ing") {
                push_if_new(&mut all_forms, format!("{stem}in"));
            } else if let Some(stem) = form.strip_suffix("in") {
                push_if_new(&mut all_forms, format!("{stem}ing"));
            }
        }
        if cfg.en_eng {
            if let Some(stem) = form.strip_suffix("eng") {
                push_if_new(&mut all_forms, format!("{stem}en"));
            } else if let Some(stem) = form.strip_suffix("en") {
                push_if_new(&mut all_forms, format!("{stem}eng"));
            }
        }
        if cfg.an_ang {
            if let Some(stem) = form.strip_suffix("ang") {
                push_if_new(&mut all_forms, format!("{stem}an"));
            } else if let Some(stem) = form.strip_suffix("an") {
                push_if_new(&mut all_forms, format!("{stem}ang"));
            }
        }
    }

    all_forms
        .into_iter()
        .filter(|cand| cand != syl && is_syllable(cand))
        .collect()
}

/// A corrected canonical pinyin string with edit cost and confidence.
#[derive(Clone, Debug, PartialEq)]
pub struct PinyinCorrection {
    pub corrected: String,
    pub edit_cost: f32,
    pub is_fuzzy: bool,
    pub confidence: f32,
}

/// Generates top canonical pinyin corrections for a lowercase ASCII pinyin query
/// using fast single-edit checks + syllable-lattice beam Viterbi DP + fuzzy expansion.
pub fn correct_pinyin(
    raw: &str,
    fuzzy_cfg: &FuzzyPinyinConfig,
    max_results: usize,
) -> Vec<PinyinCorrection> {
    if raw.len() < 2 || raw.len() > 48 || !raw.bytes().all(|b| b.is_ascii_lowercase()) {
        return Vec::new();
    }
    let mut best_map: HashMap<String, (f32, bool)> = HashMap::new();
    let record =
        |map: &mut HashMap<String, (f32, bool)>, cand: String, cost: f32, is_fuzzy: bool| {
            if cand == raw || cand.is_empty() {
                return;
            }
            map.entry(cand)
                .and_modify(|(c, f)| {
                    if cost < *c {
                        *c = cost;
                        *f = is_fuzzy;
                    }
                })
                .or_insert((cost, is_fuzzy));
        };

    let bytes = raw.as_bytes();
    let n = bytes.len();

    let score_syls = |syls: &[&str]| -> f32 {
        (syls.len() as f32) * 0.06 + syls.iter().map(|s| syllable_rarity_penalty(s)).sum::<f32>()
    };

    // 1. Fast exact adjacent transposition (catches nioa, dainnao, jintain, beijign, xitnog, etc.)
    for i in 0..n.saturating_sub(1) {
        if bytes[i] == bytes[i + 1] {
            continue;
        }
        let mut buf = bytes.to_vec();
        buf.swap(i, i + 1);
        if let Ok(s) = std::str::from_utf8(&buf) {
            if let Some(syls) = segment_pinyin(s) {
                record(&mut best_map, s.to_owned(), 0.42 + score_syls(&syls), false);
            }
        }
    }

    // 1b. Fast single-character rhythm shift (moves 1 keystroke 2-3 positions, e.g. shjiei -> shijie)
    if n <= 24 {
        for from in 0..n {
            let lo = from.saturating_sub(3);
            let hi = (from + 3).min(n - 1);
            for to in lo..=hi {
                if from.abs_diff(to) < 2 {
                    continue;
                }
                let mut buf = bytes.to_vec();
                let ch = buf.remove(from);
                buf.insert(to, ch);
                if let Ok(s) = std::str::from_utf8(&buf) {
                    if let Some(syls) = segment_pinyin(s) {
                        record(&mut best_map, s.to_owned(), 0.56 + score_syls(&syls), false);
                    }
                }
            }
        }
    }

    // 2. Fast single-character deletion (catches doubled letters: nihaoo, diannaoo, fuwuqiq, baogaoo)
    if n >= 3 {
        for i in 0..n {
            let mut buf = Vec::with_capacity(n - 1);
            buf.extend_from_slice(&bytes[..i]);
            buf.extend_from_slice(&bytes[i + 1..]);
            if let Ok(s) = std::str::from_utf8(&buf) {
                if let Some(syls) = segment_pinyin(s) {
                    let is_dup = (i > 0 && bytes[i] == bytes[i - 1])
                        || (i + 1 < n && bytes[i] == bytes[i + 1]);
                    let base = if is_dup { 0.38 } else { 0.65 };
                    record(&mut best_map, s.to_owned(), base + score_syls(&syls), false);
                }
            }
        }
    }

    // 3. Fast single-character insertion for common omitted letters (h, i, u, n, g, a, e, o)
    if n <= 24 {
        for i in 0..=n {
            for &ch in b"hiungaeo" {
                let mut buf = Vec::with_capacity(n + 1);
                buf.extend_from_slice(&bytes[..i]);
                buf.push(ch);
                buf.extend_from_slice(&bytes[i..]);
                if let Ok(s) = std::str::from_utf8(&buf) {
                    if let Some(syls) = segment_pinyin(s) {
                        let base = if ch == b'h' { 0.52 } else { 0.72 };
                        record(&mut best_map, s.to_owned(), base + score_syls(&syls), false);
                    }
                }
            }
        }
    }

    // 4. Fuzzy-pinyin expansion on segmented syllables (strictly gated by fuzzy_cfg.enabled)
    if fuzzy_cfg.enabled {
        if let Some(syls) = segment_pinyin(raw) {
            let mut beam: Vec<(String, f32, usize)> = vec![(String::new(), 0.0, 0)];
            for syl in &syls {
                let mut next_beam: Vec<(String, f32, usize)> = Vec::new();
                let variants = fuzzy_variants(syl, fuzzy_cfg);
                for (prefix, cost, edits) in &beam {
                    next_beam.push((format!("{prefix}{syl}"), *cost, *edits));
                    if *edits < 2 {
                        for (vi, v) in variants.iter().enumerate() {
                            let step = 0.22 + (vi as f32) * 0.015;
                            next_beam.push((format!("{prefix}{v}"), cost + step, edits + 1));
                        }
                    }
                }
                next_beam.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
                next_beam.truncate(20);
                beam = next_beam;
            }
            for (cand, cost, edits) in beam {
                if edits > 0 {
                    record(&mut best_map, cand, cost, true);
                }
            }
        }
    }

    // 5. Syllable-lattice Beam Viterbi DP for multi-edit typos (e.g. shjiei, shujkuu, xuweixi)
    if best_map.is_empty() || !is_full_pinyin(raw) {
        let dp_results = lattice_typo_beam(raw, fuzzy_cfg);
        for (cand, cost, is_fuzzy) in dp_results {
            record(&mut best_map, cand, cost, is_fuzzy);
        }
    }

    let mut out: Vec<PinyinCorrection> = best_map
        .into_iter()
        .map(|(corrected, (edit_cost, is_fuzzy))| {
            let confidence = (-0.75 * edit_cost).exp().clamp(0.05, 0.98);
            PinyinCorrection {
                corrected,
                edit_cost,
                is_fuzzy,
                confidence,
            }
        })
        .collect();

    out.sort_by(|a, b| {
        a.edit_cost
            .total_cmp(&b.edit_cost)
            .then_with(|| a.corrected.cmp(&b.corrected))
    });
    out.truncate(max_results);
    out
}

fn lattice_typo_beam(raw: &str, fuzzy_cfg: &FuzzyPinyinConfig) -> Vec<(String, f32, bool)> {
    let n = raw.len();
    let bytes = raw.as_bytes();
    if !(2..=24).contains(&n) {
        return Vec::new();
    }
    const BEAM_WIDTH: usize = 8;
    const MAX_TOTAL_COST: f32 = 2.15;

    let mut states: Vec<Vec<(String, f32, bool)>> = vec![Vec::new(); n + 1];
    states[0].push((String::new(), 0.0, false));

    for i in 0..n {
        if states[i].is_empty() {
            continue;
        }
        let max_span = (n - i).min(7);
        // Precompute candidate syllables matching obs = raw[i..i+span]
        for span in 1..=max_span {
            let obs = &bytes[i..i + span];
            let obs_str = &raw[i..i + span];
            let mut matched: Vec<(&str, f32, bool)> = Vec::new();

            if is_syllable(obs_str) {
                matched.push((obs_str, 0.0 + syllable_rarity_penalty(obs_str) * 0.2, false));
                if fuzzy_cfg.enabled {
                    for v in fuzzy_variants(obs_str, fuzzy_cfg) {
                        if let Ok(idx) = SYLLABLES.binary_search(&v.as_str()) {
                            matched.push((SYLLABLES[idx], 0.28, true));
                        }
                    }
                }
            }

            // Fuzzy/typo syllable matches for spans >= 2 (or span == 1 when followed by valid rest)
            let max_syl_cost = if span == 1 { 0.70 } else { 1.05 };
            for &syl in SYLLABLES {
                if syl == obs_str || syl.len().abs_diff(span) > 2 {
                    continue;
                }
                // Quick letter-overlap filter to keep beam ultra-fast (< 0.1 ms)
                let sb = syl.as_bytes();
                let first_ok = sb[0] == obs[0]
                    || (span >= 2 && sb[0] == obs[1])
                    || (sb.len() >= 2 && sb[1] == obs[0])
                    || keyboard_sub_cost(sb[0], obs[0]) <= 0.70
                    || (fuzzy_cfg.enabled
                        && matches!(
                            (obs[0], sb[0]),
                            (b'n', b'l')
                                | (b'l', b'n')
                                | (b'f', b'h')
                                | (b'h', b'f')
                                | (b'r', b'l')
                                | (b'l', b'r')
                        ));
                if !first_ok {
                    continue;
                }
                let cost = syllable_edit_cost(obs, sb, max_syl_cost);
                if cost <= max_syl_cost {
                    matched.push((syl, cost + 0.05 + syllable_rarity_penalty(syl) * 0.2, false));
                }
            }

            matched.sort_by(|a, b| a.1.total_cmp(&b.1));
            matched.truncate(5);

            let cur_states = states[i].clone();
            for &(syl, step_cost, step_fuzzy) in &matched {
                for (prefix, prev_cost, prev_fuzzy) in &cur_states {
                    let total = prev_cost + step_cost + 0.06;
                    if total <= MAX_TOTAL_COST {
                        let next_str = format!("{prefix}{syl}");
                        states[i + span].push((next_str, total, *prev_fuzzy || step_fuzzy));
                    }
                }
            }
        }
        // Prune target beam states lazily as we advance
        for bucket in states
            .iter_mut()
            .take((i + max_span).min(n) + 1)
            .skip(i + 1)
        {
            if bucket.len() > BEAM_WIDTH * 2 {
                bucket.sort_by(|a, b| a.1.total_cmp(&b.1));
                let mut dedup: Vec<(String, f32, bool)> = Vec::with_capacity(BEAM_WIDTH);
                for item in bucket.drain(..) {
                    if !dedup.iter().any(|x| x.0 == item.0) {
                        dedup.push(item);
                        if dedup.len() == BEAM_WIDTH {
                            break;
                        }
                    }
                }
                *bucket = dedup;
            }
        }
    }

    let mut final_states = std::mem::take(&mut states[n]);
    final_states.sort_by(|a, b| a.1.total_cmp(&b.1));
    final_states
}

/// Checks whether `input` looks like an initial-only or partial-full jianpin query
/// (e.g., `nh`, `wsm`, `jntq`, `jintq`, `shurf`, `fuwq`).
pub fn is_jianpin_like(input: &str) -> bool {
    let n = input.len();
    if !(2..=12).contains(&n) || !input.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    if !is_full_pinyin(input) {
        return true;
    }
    // Short 2-3 char strings like "nh", "sj", "xx", "wx", "dz" or "srf" are often jianpin
    n <= 3 && !is_syllable(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_unfinished_last_syllable() {
        for raw in ["woyes", "woyesh", "nihaozh", "kend", "zhongguor"] {
            assert!(is_pinyin_with_partial_tail(raw), "{raw}");
        }
        for raw in [
            "woyeshi", "nihao", "jntq", "wsm", "pyhton", "nihoa", "s", "",
        ] {
            assert!(!is_pinyin_with_partial_tail(raw), "{raw}");
        }
    }

    #[test]
    fn mixed_jianpin_accepts_trailing_initials_and_rejects_typos() {
        assert_eq!(mixed_jianpin_segments("zhongxy"), Some(3));
        assert_eq!(mixed_jianpin_segments("yitdw"), Some(4));
        assert_eq!(mixed_jianpin_segments("yizf"), Some(3));
        assert_eq!(mixed_jianpin_segments("guancy"), Some(3));
        assert_eq!(mixed_jianpin_segments("jintq"), Some(3));
        for typo in [
            "qianjang", "longmne", "xiajgwei", "dainnao", "jintain", "xihuna",
        ] {
            assert_eq!(mixed_jianpin_segments(typo), None, "{typo}");
        }
    }

    #[test]
    fn segments_full_pinyin() {
        assert_eq!(segment_pinyin("nihao"), Some(vec!["ni", "hao"]));
        assert_eq!(segment_pinyin("diannao"), Some(vec!["dian", "nao"]));
        assert_eq!(
            segment_pinyin("womingtianyaoqubeijing"),
            Some(vec!["wo", "ming", "tian", "yao", "qu", "bei", "jing"])
        );
        assert_eq!(segment_pinyin("python"), None);
    }

    #[test]
    fn corrects_diverse_typos() {
        let no_fuzzy = FuzzyPinyinConfig::default();
        let cases = [
            ("nioa", "niao"),
            ("dainnao", "diannao"),
            ("nihaoo", "nihao"),
            ("jintain", "jintian"),
            ("surufa", "shurufa"),
            ("shjiei", "shijie"),
            ("xieixe", "xiexie"),
            ("beijign", "beijing"),
            ("putonguha", "putonghua"),
            ("jihsu", "jishu"),
            ("zongguo", "zhongguo"),
            ("fuwuqiq", "fuwuqi"),
            ("shujkuu", "shujuku"),
            ("xitnog", "xitong"),
            ("wangulo", "wangluo"),
            ("wenjain", "wenjian"),
        ];
        for (typo, expected) in cases {
            let res = correct_pinyin(typo, &no_fuzzy, 8);
            assert!(
                res.iter().any(|c| c.corrected == expected),
                "expected {expected} in corrections for {typo}, got: {res:?}"
            );
        }
    }

    #[test]
    fn respects_fuzzy_pinyin_toggle() {
        let off = FuzzyPinyinConfig::default();
        assert!(fuzzy_variants("lan", &off).is_empty());

        let on = FuzzyPinyinConfig::all_enabled();
        let res = correct_pinyin("lanfang", &on, 6);
        assert!(res.iter().any(|c| c.corrected == "nanfang"));
        let res2 = correct_pinyin("xingxi", &on, 6);
        assert!(res2.iter().any(|c| c.corrected == "xinxi"));
    }
}
