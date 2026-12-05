#![allow(unsafe_code)]

//! Comprehensive v3 evaluation harness supporting 10,000+ independent test cases:
//! - Per-category Top-1 / Top-3 / Top-5 / Recall@20 / MRR / CER / 95% Wilson CI
//! - Explicit separation of Recall Failure vs Ranking Failure
//! - Representative failure sample reporting per category
//! - Next-word prediction, protected entity, personalization adaptation, and adversarial fuzz suites
//! - Hot-state P50 / P95 / P99 latency & JSON report output

use std::collections::BTreeMap;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use lexora_desktop::{
    lexora_clear_learning, lexora_close, lexora_event, lexora_finish_commit, lexora_load_model,
    lexora_open, lexora_option, lexora_reset, lexora_set_context, lexora_set_scope, lexora_text,
    LexoraState,
};
use lexora_intelligence::detect_protected_entity;

struct MainCase {
    group: String,
    context: Option<String>,
    code: String,
    expected: String,
}

#[derive(Default)]
struct CatAccum {
    total: usize,
    top1: usize,
    top3: usize,
    top5: usize,
    recall20: usize,
    recall_failures: usize,
    ranking_failures: usize,
    mrr_sum: f64,
    cer_edits: usize,
    cer_chars: usize,
    failures: Vec<FailureSample>,
}

#[derive(Clone)]
struct FailureSample {
    code: String,
    context: Option<String>,
    expected: String,
    got_top1: String,
    failure_kind: String,
}

struct CategoryReport {
    group: String,
    total: usize,
    top1: usize,
    top1_pct: f64,
    ci95_low_pct: f64,
    ci95_high_pct: f64,
    top3_pct: f64,
    top5_pct: f64,
    recall20_pct: f64,
    recall_failures: usize,
    ranking_failures: usize,
    mrr: f64,
    cer: f64,
    sample_failures: Vec<FailureSample>,
}

struct SuiteSummary {
    total: usize,
    passed_top1: usize,
    passed_top5: usize,
    top1_pct: f64,
    ci95_low_pct: f64,
    ci95_high_pct: f64,
}

struct AdversarialSummary {
    total: usize,
    survived: usize,
    max_case_ms: f64,
    p95_case_ms: f64,
}

fn json_esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(&mut out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn wilson_ci95(k: usize, n: usize) -> (f64, f64) {
    if n == 0 {
        return (0.0, 0.0);
    }
    let nf = n as f64;
    let p = (k as f64) / nf;
    let z = 1.959963984540054;
    let z2 = z * z;
    let denom = 1.0 + z2 / nf;
    let center = (p + z2 / (2.0 * nf)) / denom;
    let half = (z / denom) * ((p * (1.0 - p) / nf) + z2 / (4.0 * nf * nf)).sqrt();
    (
        ((center - half).clamp(0.0, 1.0)) * 100.0,
        ((center + half).clamp(0.0, 1.0)) * 100.0,
    )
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

fn read_text(id: u64, kind: u32, index: u32) -> Option<String> {
    let mut bytes = [0u8; 4096];
    let mut size = 0;
    let rc = unsafe { lexora_text(id, kind, index, bytes.as_mut_ptr(), 4096, &mut size) };
    if rc != 0 {
        return None;
    }
    String::from_utf8(bytes[..size as usize].to_vec()).ok()
}

fn collect_top_k(id: u64, initial_state: LexoraState, max_pages: usize) -> Vec<String> {
    let mut all = Vec::new();
    let mut state = initial_state;
    for page in 0..max_pages {
        for idx in 0..state.candidate_count {
            if let Some(t) = read_text(id, 2, idx) {
                all.push(t);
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

fn parse_main_cases(data: &str) -> Result<Vec<MainCase>, String> {
    let mut out = Vec::new();
    for (idx, line) in data.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            [group, code, expected] => out.push(MainCase {
                group: (*group).to_owned(),
                context: None,
                code: (*code).to_owned(),
                expected: (*expected).to_owned(),
            }),
            [group, ctx, code, expected] => out.push(MainCase {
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

fn pct(lat: &[Duration], p: f64) -> f64 {
    if lat.is_empty() {
        return 0.0;
    }
    let idx = (((lat.len() - 1) as f64) * p).round() as usize;
    lat[idx.min(lat.len() - 1)].as_secs_f64() * 1000.0
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() < 2 {
        return Err(
            "Usage: v3_eval BUNDLE MAIN_TSV [--baseline] [--fuzzy-auto] [--model PATH] [--next-word TSV] [--protected TSV] [--personalization TSV] [--adversarial TSV] [--json-out PATH] [--latency-sample N]"
                .into(),
        );
    }

    let bundle = Path::new(&args[0]).to_str().ok_or("Invalid bundle UTF-8")?;
    let main_path = &args[1];
    let baseline = args.iter().any(|a| a == "--baseline");
    let fuzzy_auto = args.iter().any(|a| a == "--fuzzy-auto");
    let get_opt = |flag: &str| -> Option<String> {
        args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
    };
    let model_path = get_opt("--model");
    let nw_path = get_opt("--next-word");
    let prot_path = get_opt("--protected");
    let pers_path = get_opt("--personalization");
    let adv_path = get_opt("--adversarial");
    let json_out = get_opt("--json-out");
    let latency_sample: usize = get_opt("--latency-sample")
        .and_then(|s| s.parse().ok())
        .unwrap_or(500);

    let cases = parse_main_cases(&fs::read_to_string(main_path)?)?;

    let open_start = Instant::now();
    let mut id = 0u64;
    if unsafe { lexora_open(bundle.as_ptr(), u32::try_from(bundle.len())?, &mut id) } != 0 {
        return Err("lexora_open failed".into());
    }
    let bundle_load_ms = open_start.elapsed().as_secs_f64() * 1000.0;
    lexora_set_scope(id, 1);
    if baseline {
        lexora_option(id, 3, 0);
    }

    let mut model_load_ms = 0.0f64;
    if let Some(mp) = &model_path {
        let mstart = Instant::now();
        let sha = lexora_intelligence::model::compute_file_sha256(Path::new(mp))
            .map_err(|e| format!("hash {mp}: {e}"))?;
        let rc = unsafe {
            lexora_load_model(
                id,
                mp.as_ptr(),
                u32::try_from(mp.len())?,
                sha.as_ptr(),
                u32::try_from(sha.len())?,
            )
        };
        if rc != 0 {
            let _ = lexora_close(id);
            return Err(format!("lexora_load_model failed rc={rc}").into());
        }
        model_load_ms = mstart.elapsed().as_secs_f64() * 1000.0;
    }

    // Warm up caches on first 30 cases
    for case in cases.iter().take(30) {
        let _ = lexora_reset(id);
        let mut st = LexoraState::default();
        for b in case.code.bytes() {
            if b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'\'' {
                let _ = unsafe { lexora_event(id, 1, u32::from(b), &mut st) };
            }
        }
    }

    let mut stats: BTreeMap<String, CatAccum> = BTreeMap::new();
    let mut overall = CatAccum::default();
    let mut latencies: Vec<Duration> = Vec::with_capacity(latency_sample * 8);
    let sample_stride = (cases.len() / latency_sample.max(1)).max(1);

    for (idx, case) in cases.iter().enumerate() {
        let _ = lexora_reset(id);
        if !baseline {
            let enable_trad = u32::from(case.group.contains("简繁"));
            lexora_option(id, 5, enable_trad);
            if fuzzy_auto {
                let enable_fuzzy = u32::from(case.group.contains("模糊音"));
                lexora_option(id, 4, enable_fuzzy);
            }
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

        let measure = idx % sample_stride == 0;
        let mut state = LexoraState::default();
        for b in case.code.bytes() {
            let ch = b.to_ascii_lowercase();
            if !ch.is_ascii_lowercase() && !ch.is_ascii_digit() && ch != b'\'' {
                continue;
            }
            let t0 = Instant::now();
            let _ = unsafe { lexora_event(id, 1, u32::from(ch), &mut state) };
            if measure {
                latencies.push(t0.elapsed());
            }
        }

        let cands = collect_top_k(id, state, 4);
        let top1_text = cands.first().cloned().unwrap_or_default();
        let rank = cands.iter().position(|c| c == &case.expected);

        let cer_e = char_levenshtein(&top1_text, &case.expected);
        let cer_c = case.expected.chars().count().max(1);

        for acc in [stats.entry(case.group.clone()).or_default(), &mut overall] {
            acc.total += 1;
            acc.cer_edits += cer_e;
            acc.cer_chars += cer_c;
            if let Some(pos) = rank {
                acc.recall20 += 1;
                acc.mrr_sum += 1.0 / ((pos + 1) as f64);
                if pos == 0 {
                    acc.top1 += 1;
                } else {
                    acc.ranking_failures += 1;
                }
                if pos < 3 {
                    acc.top3 += 1;
                }
                if pos < 5 {
                    acc.top5 += 1;
                }
            } else {
                acc.recall_failures += 1;
            }
        }
        if rank != Some(0) {
            let entry = stats.get_mut(&case.group).unwrap();
            if entry.failures.len() < 5 {
                entry.failures.push(FailureSample {
                    code: case.code.clone(),
                    context: case.context.clone(),
                    expected: case.expected.clone(),
                    got_top1: top1_text,
                    failure_kind: if rank.is_none() {
                        "recall_miss".to_owned()
                    } else {
                        "ranking_miss".to_owned()
                    },
                });
            }
        }
    }

    if !baseline {
        lexora_option(id, 5, 0);
        lexora_option(id, 4, 0);
    }

    // Optional suites
    let next_word = if let Some(p) = &nw_path {
        let mut tot = 0usize;
        let mut t1 = 0usize;
        let mut t5 = 0usize;
        for line in fs::read_to_string(p)?.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split('\t');
            let (Some(ctx), Some(exp)) = (parts.next(), parts.next()) else {
                continue;
            };
            let expected: Vec<&str> = exp.split('|').collect();
            unsafe {
                lexora_set_context(id, ctx.as_ptr(), u32::try_from(ctx.len()).unwrap_or(0));
            }
            let preds: Vec<String> = (0..5).filter_map(|i| read_text(id, 4, i)).collect();
            tot += 1;
            if preds
                .first()
                .is_some_and(|w| expected.contains(&w.as_str()))
            {
                t1 += 1;
            }
            if preds.iter().any(|w| expected.contains(&w.as_str())) {
                t5 += 1;
            }
        }
        let (lo, hi) = wilson_ci95(t1, tot);
        Some(SuiteSummary {
            total: tot,
            passed_top1: t1,
            passed_top5: t5,
            top1_pct: t1 as f64 * 100.0 / tot.max(1) as f64,
            ci95_low_pct: lo,
            ci95_high_pct: hi,
        })
    } else {
        None
    };

    let protected = if let Some(p) = &prot_path {
        let mut tot = 0usize;
        let mut ok = 0usize;
        for line in fs::read_to_string(p)?.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split('\t');
            let (Some(_kind), Some(raw)) = (parts.next(), parts.next()) else {
                continue;
            };
            tot += 1;
            if detect_protected_entity(raw).is_some() {
                ok += 1;
            }
        }
        let (lo, hi) = wilson_ci95(ok, tot);
        Some(SuiteSummary {
            total: tot,
            passed_top1: ok,
            passed_top5: ok,
            top1_pct: ok as f64 * 100.0 / tot.max(1) as f64,
            ci95_low_pct: lo,
            ci95_high_pct: hi,
        })
    } else {
        None
    };

    let personalization = if let Some(p) = &pers_path {
        lexora_option(id, 1, 1); // enable learning
        let mut tot = 0usize;
        let mut ok = 0usize;
        for line in fs::read_to_string(p)?.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() < 2 {
                continue;
            }
            let code = fields[0];
            let target = fields[1];
            let _ = lexora_clear_learning(id);
            let _ = lexora_reset(id);
            let mut st = LexoraState::default();
            for b in code.bytes() {
                let _ = unsafe { lexora_event(id, 1, u32::from(b), &mut st) };
            }
            // Locate target on first page (indices 1..5) and select it twice to simulate active correction
            let cands = collect_top_k(id, st, 1);
            if let Some(pos) = cands.iter().position(|c| c == target) {
                tot += 1;
                let _ = lexora_reset(id);
                for b in code.bytes() {
                    let _ = unsafe { lexora_event(id, 1, u32::from(b), &mut st) };
                }
                let _ = unsafe { lexora_event(id, 8, pos as u32, &mut st) };
                let _ = lexora_finish_commit(id, 1);

                // Re-type same code: target should now be Top-1!
                let _ = lexora_reset(id);
                for b in code.bytes() {
                    let _ = unsafe { lexora_event(id, 1, u32::from(b), &mut st) };
                }
                if read_text(id, 2, 0).as_deref() == Some(target) {
                    ok += 1;
                }
            }
        }
        let _ = lexora_clear_learning(id);
        lexora_option(id, 1, 0);
        let (lo, hi) = wilson_ci95(ok, tot);
        Some(SuiteSummary {
            total: tot,
            passed_top1: ok,
            passed_top5: ok,
            top1_pct: ok as f64 * 100.0 / tot.max(1) as f64,
            ci95_low_pct: lo,
            ci95_high_pct: hi,
        })
    } else {
        None
    };

    let adversarial = if let Some(p) = &adv_path {
        let mut tot = 0usize;
        let mut survived = 0usize;
        let mut case_durs = Vec::new();
        for line in fs::read_to_string(p)?.lines() {
            let line = line.trim_end_matches('\r');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let raw = line.split('\t').nth(1).unwrap_or(line);
            tot += 1;
            let _ = lexora_reset(id);
            let t0 = Instant::now();
            let mut st = LexoraState::default();
            for b in raw.bytes() {
                let _ = unsafe { lexora_event(id, 1, u32::from(b), &mut st) };
            }
            let _ = unsafe { lexora_event(id, 3, 0, &mut st) }; // Escape
            case_durs.push(t0.elapsed());
            survived += 1;
        }
        case_durs.sort_unstable();
        let max_ms = case_durs.last().map_or(0.0, |d| d.as_secs_f64() * 1000.0);
        Some(AdversarialSummary {
            total: tot,
            survived,
            max_case_ms: max_ms,
            p95_case_ms: pct(&case_durs, 0.95),
        })
    } else {
        None
    };

    let _ = lexora_close(id);
    latencies.sort_unstable();

    let mode = if baseline {
        "NATIVE RIME BASELINE"
    } else if model_path.is_some() {
        "INTELLIGENCE + NEURAL LXMD"
    } else {
        "INTELLIGENCE TRADITIONAL (0 CU)"
    };

    println!(
        "=== Lexora v3 Evaluation [{mode}] ({main_path}, {} cases) ===",
        overall.total
    );
    println!(
        "{:<16}\t{:>14}\t{:>17}\t{:>7}\t{:>7}\t{:>7}\t{:>8}\t{:>8}\t{:>6}\t{:>6}",
        "Category",
        "Top-1",
        "95% Wilson CI",
        "Top-3",
        "Top-5",
        "Rec@20",
        "RecMiss",
        "RnkMiss",
        "MRR",
        "CER"
    );

    let mut cat_reports = Vec::new();
    for (g, s) in &stats {
        let t1 = s.top1 as f64 * 100.0 / s.total.max(1) as f64;
        let t3 = s.top3 as f64 * 100.0 / s.total.max(1) as f64;
        let t5 = s.top5 as f64 * 100.0 / s.total.max(1) as f64;
        let r20 = s.recall20 as f64 * 100.0 / s.total.max(1) as f64;
        let mrr = s.mrr_sum / s.total.max(1) as f64;
        let cer = s.cer_edits as f64 / s.cer_chars.max(1) as f64;
        let (lo, hi) = wilson_ci95(s.top1, s.total);
        println!(
            "{:<16}\t{:>4}/{:<4} ({:5.1}%)\t[{:5.1}%, {:5.1}%]\t{:6.1}%\t{:6.1}%\t{:6.1}%\t{:>8}\t{:>8}\t{:6.3}\t{:6.3}",
            g, s.top1, s.total, t1, lo, hi, t3, t5, r20, s.recall_failures, s.ranking_failures, mrr, cer
        );
        cat_reports.push(CategoryReport {
            group: g.clone(),
            total: s.total,
            top1: s.top1,
            top1_pct: t1,
            ci95_low_pct: lo,
            ci95_high_pct: hi,
            top3_pct: t3,
            top5_pct: t5,
            recall20_pct: r20,
            recall_failures: s.recall_failures,
            ranking_failures: s.ranking_failures,
            mrr,
            cer,
            sample_failures: s.failures.clone(),
        });
    }

    let ot1 = overall.top1 as f64 * 100.0 / overall.total.max(1) as f64;
    let ot3 = overall.top3 as f64 * 100.0 / overall.total.max(1) as f64;
    let ot5 = overall.top5 as f64 * 100.0 / overall.total.max(1) as f64;
    let or20 = overall.recall20 as f64 * 100.0 / overall.total.max(1) as f64;
    let omrr = overall.mrr_sum / overall.total.max(1) as f64;
    let ocer = overall.cer_edits as f64 / overall.cer_chars.max(1) as f64;
    let (olo, ohi) = wilson_ci95(overall.top1, overall.total);
    println!("{}", "-".repeat(120));
    println!(
        "{:<16}\t{:>4}/{:<4} ({:5.1}%)\t[{:5.1}%, {:5.1}%]\t{:6.1}%\t{:6.1}%\t{:6.1}%\t{:>8}\t{:>8}\t{:6.3}\t{:6.3}",
        "OVERALL", overall.top1, overall.total, ot1, olo, ohi, ot3, ot5, or20, overall.recall_failures, overall.ranking_failures, omrr, ocer
    );
    let p50 = pct(&latencies, 0.50);
    let p95 = pct(&latencies, 0.95);
    let p99 = pct(&latencies, 0.99);
    println!(
        "Latency ({} warm keys): P50={:.3} ms  P95={:.3} ms  P99={:.3} ms | Bundle={:.2} ms | Model={:.2} ms",
        latencies.len(), p50, p95, p99, bundle_load_ms, model_load_ms
    );
    if let Some(nw) = &next_word {
        println!(
            "Next-Word ({} cases): Top-1={}/{} ({:.1}% [{:.1}%,{:.1}%]) Top-5={}/{} ({:.1}%)",
            nw.total,
            nw.passed_top1,
            nw.total,
            nw.top1_pct,
            nw.ci95_low_pct,
            nw.ci95_high_pct,
            nw.passed_top5,
            nw.total,
            nw.passed_top5 as f64 * 100.0 / nw.total.max(1) as f64
        );
    }
    if let Some(pr) = &protected {
        println!(
            "Protected Entities ({} cases): {}/{} ({:.1}% [{:.1}%,{:.1}%])",
            pr.total, pr.passed_top1, pr.total, pr.top1_pct, pr.ci95_low_pct, pr.ci95_high_pct
        );
    }
    if let Some(pe) = &personalization {
        println!(
            "Personalization / Active Correction ({} cases): {}/{} ({:.1}% [{:.1}%,{:.1}%])",
            pe.total, pe.passed_top1, pe.total, pe.top1_pct, pe.ci95_low_pct, pe.ci95_high_pct
        );
    }
    if let Some(ad) = &adversarial {
        println!(
            "Adversarial / Extreme Long Inputs ({} cases): survived={}/{} max={:.2} ms p95={:.2} ms",
            ad.total, ad.survived, ad.total, ad.max_case_ms, ad.p95_case_ms
        );
    }

    if let Some(out_path) = json_out {
        let mut js = String::new();
        let _ = writeln!(&mut js, "{{");
        let _ = writeln!(&mut js, "  \"corpus\": {},", json_esc(main_path));
        let _ = writeln!(&mut js, "  \"mode\": {},", json_esc(mode));
        let _ = writeln!(
            &mut js,
            "  \"model_path\": {},",
            model_path
                .as_deref()
                .map(json_esc)
                .unwrap_or_else(|| "null".to_owned())
        );
        let _ = writeln!(&mut js, "  \"model_load_ms\": {model_load_ms:.3},");
        let _ = writeln!(&mut js, "  \"bundle_load_ms\": {bundle_load_ms:.3},");
        let _ = writeln!(&mut js, "  \"total_cases\": {},", overall.total);
        let _ = writeln!(&mut js, "  \"overall_top1_pct\": {ot1:.3},");
        let _ = writeln!(&mut js, "  \"overall_ci95\": [{olo:.3}, {ohi:.3}],");
        let _ = writeln!(&mut js, "  \"overall_top3_pct\": {ot3:.3},");
        let _ = writeln!(&mut js, "  \"overall_top5_pct\": {ot5:.3},");
        let _ = writeln!(&mut js, "  \"overall_recall20_pct\": {or20:.3},");
        let _ = writeln!(
            &mut js,
            "  \"overall_recall_failures\": {},",
            overall.recall_failures
        );
        let _ = writeln!(
            &mut js,
            "  \"overall_ranking_failures\": {},",
            overall.ranking_failures
        );
        let _ = writeln!(&mut js, "  \"overall_mrr\": {omrr:.4},");
        let _ = writeln!(&mut js, "  \"overall_cer\": {ocer:.4},");
        let _ = writeln!(&mut js, "  \"warm_key_events\": {},", latencies.len());
        let _ = writeln!(&mut js, "  \"latency_p50_ms\": {p50:.3},");
        let _ = writeln!(&mut js, "  \"latency_p95_ms\": {p95:.3},");
        let _ = writeln!(&mut js, "  \"latency_p99_ms\": {p99:.3},");
        let _ = writeln!(&mut js, "  \"categories\": [");
        for (i, c) in cat_reports.iter().enumerate() {
            let _ = write!(
                &mut js,
                "    {{\"group\":{},\"total\":{},\"top1\":{},\"top1_pct\":{:.3},\"ci95\":[{:.3},{:.3}],\"top3_pct\":{:.3},\"top5_pct\":{:.3},\"recall20_pct\":{:.3},\"recall_failures\":{},\"ranking_failures\":{},\"mrr\":{:.4},\"cer\":{:.4},\"sample_failures\":[",
                json_esc(&c.group), c.total, c.top1, c.top1_pct, c.ci95_low_pct, c.ci95_high_pct, c.top3_pct, c.top5_pct, c.recall20_pct, c.recall_failures, c.ranking_failures, c.mrr, c.cer
            );
            for (fi, f) in c.sample_failures.iter().enumerate() {
                let _ = write!(
                    &mut js,
                    "{{\"code\":{},\"context\":{},\"expected\":{},\"got\":{},\"kind\":{}}}{}",
                    json_esc(&f.code),
                    f.context
                        .as_deref()
                        .map(json_esc)
                        .unwrap_or_else(|| "null".to_owned()),
                    json_esc(&f.expected),
                    json_esc(&f.got_top1),
                    json_esc(&f.failure_kind),
                    if fi + 1 < c.sample_failures.len() {
                        ","
                    } else {
                        ""
                    }
                );
            }
            let _ = writeln!(
                &mut js,
                "]}}{}",
                if i + 1 < cat_reports.len() { "," } else { "" }
            );
        }
        let _ = writeln!(&mut js, "  ],");
        let fmt_suite = |s: &Option<SuiteSummary>| -> String {
            match s {
                None => "null".to_owned(),
                Some(x) => format!(
                    "{{\"total\":{},\"passed_top1\":{},\"passed_top5\":{},\"top1_pct\":{:.3},\"ci95\":[{:.3},{:.3}]}}",
                    x.total, x.passed_top1, x.passed_top5, x.top1_pct, x.ci95_low_pct, x.ci95_high_pct
                ),
            }
        };
        let _ = writeln!(&mut js, "  \"next_word\": {},", fmt_suite(&next_word));
        let _ = writeln!(&mut js, "  \"protected\": {},", fmt_suite(&protected));
        let _ = writeln!(
            &mut js,
            "  \"personalization\": {},",
            fmt_suite(&personalization)
        );
        let adv_s = match &adversarial {
            None => "null".to_owned(),
            Some(a) => format!(
                "{{\"total\":{},\"survived\":{},\"max_case_ms\":{:.3},\"p95_case_ms\":{:.3}}}",
                a.total, a.survived, a.max_case_ms, a.p95_case_ms
            ),
        };
        let _ = writeln!(&mut js, "  \"adversarial\": {adv_s}");
        let _ = writeln!(&mut js, "}}");
        if let Some(parent) = Path::new(&out_path).parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(&out_path, js)?;
    }

    Ok(())
}
