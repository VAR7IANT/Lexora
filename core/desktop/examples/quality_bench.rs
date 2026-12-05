#![allow(unsafe_code)]

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use lexora_desktop::{
    lexora_close, lexora_event, lexora_load_model, lexora_open, lexora_option, lexora_reset,
    lexora_set_context, lexora_set_scope, lexora_text, LexoraState,
};

struct Case {
    group: String,
    context: Option<String>,
    code: String,
    expected: String,
}

#[derive(Default)]
struct GroupStats {
    total: usize,
    top1: usize,
    top3: usize,
    top5: usize,
    recall20: usize,
    mrr_sum: f64,
    cer_edits: usize,
    cer_chars: usize,
    total_keystrokes: usize,
    total_output_chars: usize,
    page_flips: usize,
    non_top1_selections: usize,
}

fn parse_cases(data: &str) -> Result<Vec<Case>, String> {
    let mut out = Vec::new();
    for (idx, line) in data.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            [group, code, expected] => out.push(Case {
                group: (*group).to_owned(),
                context: None,
                code: (*code).to_owned(),
                expected: (*expected).to_owned(),
            }),
            [group, ctx, code, expected] => out.push(Case {
                group: (*group).to_owned(),
                context: (*ctx != "-" && !ctx.is_empty()).then(|| (*ctx).to_owned()),
                code: (*code).to_owned(),
                expected: (*expected).to_owned(),
            }),
            _ => return Err(format!("Invalid TSV row at line {}", idx + 1)),
        }
    }
    Ok(out)
}

fn read_candidate(id: u64, index: u32) -> Option<String> {
    let mut bytes = [0u8; 4096];
    let mut size = 0;
    let rc = unsafe { lexora_text(id, 2, index, bytes.as_mut_ptr(), 4096, &mut size) };
    if rc != 0 {
        return None;
    }
    String::from_utf8(bytes[..size as usize].to_vec()).ok()
}

fn char_levenshtein(a: &str, b: &str) -> usize {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    let n = ac.len();
    let m = bc.len();
    let mut prev: Vec<usize> = (0..=m).collect();
    let mut curr = vec![0usize; m + 1];
    for i in 1..=n {
        curr[0] = i;
        for j in 1..=m {
            let cost = usize::from(ac[i - 1] != bc[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[m]
}

fn collect_top_k(id: u64, initial_state: LexoraState, max_pages: usize) -> Vec<String> {
    let mut all = Vec::new();
    let mut state = initial_state;
    for page in 0..max_pages {
        for idx in 0..state.candidate_count {
            if let Some(text) = read_candidate(id, idx) {
                all.push(text);
            }
        }
        if page + 1 >= max_pages {
            break;
        }
        let mut next_state = LexoraState::default();
        let rc = unsafe { lexora_event(id, 7, 0, &mut next_state) };
        if rc != 0 || (next_state.flags & 1) == 0 || next_state.page <= state.page {
            break;
        }
        state = next_state;
    }
    all
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() < 2 {
        return Err(
            "Usage: quality_bench BUNDLE CORPUS [PASSES] [--baseline] [--fuzzy-auto] [--model PATH] [--sha256 HEX]"
                .into(),
        );
    }
    let bundle = Path::new(&args[0])
        .to_str()
        .ok_or("Bundle path is not UTF-8")?;
    let corpus_path = &args[1];
    let mut passes: usize = 3;
    let mut baseline = false;
    let mut fuzzy_auto = false;
    let mut show_misses = false;
    let mut model_path: Option<String> = None;
    let mut model_sha: Option<String> = None;

    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--baseline" => baseline = true,
            "--fuzzy-auto" => fuzzy_auto = true,
            "--show-misses" => show_misses = true,
            "--model" if i + 1 < args.len() => {
                i += 1;
                model_path = Some(args[i].clone());
            }
            "--sha256" if i + 1 < args.len() => {
                i += 1;
                model_sha = Some(args[i].clone());
            }
            s if s.parse::<usize>().is_ok() => {
                passes = s.parse().unwrap();
            }
            _ => {}
        }
        i += 1;
    }

    let contents = fs::read_to_string(corpus_path)?;
    let cases = parse_cases(&contents)?;
    if cases.is_empty() {
        return Err("Corpus is empty".into());
    }

    let open_start = Instant::now();
    let mut id = 0u64;
    if unsafe { lexora_open(bundle.as_ptr(), u32::try_from(bundle.len())?, &mut id) } != 0 {
        return Err("Lexora bundle could not be opened".into());
    }
    let bundle_load_ms = open_start.elapsed().as_secs_f64() * 1000.0;
    lexora_set_scope(id, 1);

    if baseline {
        lexora_option(id, 3, 0); // Disable intelligence pipeline for pure native baseline
    }

    let mut model_load_ms = 0.0f64;
    if let Some(mpath) = &model_path {
        let mstart = Instant::now();
        let resolved_sha = match &model_sha {
            Some(s) if !s.is_empty() => s.clone(),
            _ => lexora_intelligence::model::compute_file_sha256(Path::new(mpath))
                .map_err(|e| format!("Failed to hash LXMD model {mpath}: {e}"))?,
        };
        let rc = unsafe {
            lexora_load_model(
                id,
                mpath.as_ptr(),
                u32::try_from(mpath.len())?,
                resolved_sha.as_ptr(),
                u32::try_from(resolved_sha.len())?,
            )
        };
        if rc != 0 {
            let _ = lexora_close(id);
            return Err(format!("Failed to load LXMD model {mpath} (rc={rc})").into());
        }
        model_load_ms = mstart.elapsed().as_secs_f64() * 1000.0;
    }

    let mut stats: BTreeMap<String, GroupStats> = BTreeMap::new();
    let mut overall = GroupStats::default();
    let mut latencies: Vec<Duration> = Vec::new();
    let mut cold_first_key_ms = 0.0f64;

    for pass in 0..passes {
        for (case_idx, case) in cases.iter().enumerate() {
            let _ = lexora_reset(id);
            if !baseline && fuzzy_auto {
                let enable_fuzzy = u32::from(case.group == "模糊音");
                lexora_option(id, 4, enable_fuzzy);
            }
            if let Some(ctx) = &case.context {
                unsafe {
                    lexora_set_context(id, ctx.as_ptr(), u32::try_from(ctx.len()).unwrap_or(0));
                }
            } else {
                unsafe {
                    lexora_set_context(id, std::ptr::null(), 0);
                }
            }

            let mut state = LexoraState::default();
            let mut aborted = false;
            for (byte_idx, byte) in case.code.bytes().enumerate() {
                if !byte.is_ascii_lowercase() && !byte.is_ascii_digit() && byte != b'\'' {
                    aborted = true;
                    break;
                }
                let start = Instant::now();
                let rc = unsafe { lexora_event(id, 1, u32::from(byte), &mut state) };
                let elapsed = start.elapsed();
                if pass == 0 && case_idx == 0 && byte_idx == 0 {
                    cold_first_key_ms = elapsed.as_secs_f64() * 1000.0;
                }
                if pass > 0 {
                    latencies.push(elapsed);
                }
                if rc != 0 || (state.flags & 1) == 0 {
                    aborted = true;
                    break;
                }
            }
            if pass == 0 {
                let cands = if aborted {
                    Vec::new()
                } else {
                    collect_top_k(id, state, 4)
                };
                let pos = cands.iter().position(|c| c == &case.expected);
                let top1_text = cands.first().map(String::as_str).unwrap_or("");
                if show_misses && pos != Some(0) {
                    let preview: Vec<&str> = cands.iter().take(5).map(String::as_str).collect();
                    println!(
                        "MISS [{}] input={} expected={} rank={:?} top5={:?}",
                        case.group, case.code, case.expected, pos, preview
                    );
                }
                let edits = char_levenshtein(top1_text, &case.expected);
                let exp_chars = case.expected.chars().count().max(1);

                let rank_flips = pos.map(|p| p / 5).unwrap_or(0);
                let non_top1 = usize::from(pos.is_some_and(|p| p > 0));
                let ks = case.code.len() + rank_flips + 1;

                let record = |st: &mut GroupStats| {
                    st.total += 1;
                    if let Some(p) = pos {
                        if p == 0 {
                            st.top1 += 1;
                        }
                        if p < 3 {
                            st.top3 += 1;
                        }
                        if p < 5 {
                            st.top5 += 1;
                        }
                        if p < 20 {
                            st.recall20 += 1;
                            st.mrr_sum += 1.0 / ((p + 1) as f64);
                        }
                    }
                    st.cer_edits += edits;
                    st.cer_chars += exp_chars;
                    st.total_keystrokes += ks;
                    st.total_output_chars += exp_chars;
                    st.page_flips += rank_flips;
                    st.non_top1_selections += non_top1;
                };
                record(stats.entry(case.group.clone()).or_default());
                record(&mut overall);
            }
        }
    }

    let _ = lexora_close(id);

    let mode_label = if baseline {
        "BASELINE (Native Rime Only)"
    } else if model_path.is_some() {
        "INTELLIGENCE + NEURAL LXMD MODEL"
    } else {
        "INTELLIGENCE (Traditional Rules + Lexicon)"
    };
    println!(
        "=== Lexora Quality Benchmark [{mode_label}] ({corpus_path}, {} cases) ===",
        cases.len()
    );
    println!(
        "{:<14}\t{:>12}\t{:>12}\t{:>12}\t{:>12}\t{:>7}\t{:>7}\t{:>8}",
        "Group", "Top-1", "Top-3", "Top-5", "Recall@20", "MRR", "CER", "KSPC"
    );
    for (group, st) in &stats {
        let t = st.total.max(1) as f64;
        println!(
            "{:<14}\t{:>3}/{:<3} ({:>5.1}%)\t{:>3}/{:<3} ({:>5.1}%)\t{:>3}/{:<3} ({:>5.1}%)\t{:>3}/{:<3} ({:>5.1}%)\t{:>6.3}\t{:>6.3}\t{:>7.1}",
            group,
            st.top1, st.total, st.top1 as f64 * 100.0 / t,
            st.top3, st.total, st.top3 as f64 * 100.0 / t,
            st.top5, st.total, st.top5 as f64 * 100.0 / t,
            st.recall20, st.total, st.recall20 as f64 * 100.0 / t,
            st.mrr_sum / t,
            st.cer_edits as f64 / st.cer_chars.max(1) as f64,
            st.total_keystrokes as f64 * 100.0 / st.total_output_chars.max(1) as f64,
        );
    }
    let ot = overall.total.max(1) as f64;
    println!("------------------------------------------------------------------------------------------------------");
    println!(
        "{:<14}\t{:>3}/{:<3} ({:>5.1}%)\t{:>3}/{:<3} ({:>5.1}%)\t{:>3}/{:<3} ({:>5.1}%)\t{:>3}/{:<3} ({:>5.1}%)\t{:>6.3}\t{:>6.3}\t{:>7.1}",
        "OVERALL",
        overall.top1, overall.total, overall.top1 as f64 * 100.0 / ot,
        overall.top3, overall.total, overall.top3 as f64 * 100.0 / ot,
        overall.top5, overall.total, overall.top5 as f64 * 100.0 / ot,
        overall.recall20, overall.total, overall.recall20 as f64 * 100.0 / ot,
        overall.mrr_sum / ot,
        overall.cer_edits as f64 / overall.cer_chars.max(1) as f64,
        overall.total_keystrokes as f64 * 100.0 / overall.total_output_chars.max(1) as f64,
    );

    if !latencies.is_empty() {
        latencies.sort_unstable();
        let pct = |p: usize| -> f64 {
            let idx = (latencies.len() * p).div_ceil(100).saturating_sub(1);
            latencies[idx].as_secs_f64() * 1000.0
        };
        println!(
            "Latency ({} warm key events): P50={:.3} ms  P95={:.3} ms  P99={:.3} ms | Cold first-key={:.3} ms | Bundle load={:.2} ms | Model load={:.2} ms",
            latencies.len(),
            pct(50),
            pct(95),
            pct(99),
            cold_first_key_ms,
            bundle_load_ms,
            model_load_ms,
        );
    }
    Ok(())
}
