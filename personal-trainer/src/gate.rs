//! Automated dual quality gate for newly trained `PersonalAdapter` LXMD artifacts.
//!
//! Evaluates the ACTUAL INT8-quantized LXMD bytes attached onto a cloned base bundle:
//! 1. General anti-regression gate on homophone context TSV (e.g. `homophone_context.tsv`).
//! 2. Personal holdout perplexity improvement gate on unseen archived habits (`is_holdout = 1`).

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use lexora_intelligence::{ContextGruModel, ContextLm, LoadedModelBundle, ModelError};
use serde::{Deserialize, Serialize};

use crate::archive::ArchivedHabit;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GateConfig {
    /// Maximum tolerated absolute drop in general homophone Top-1 percentage points (default 0.5%).
    pub max_general_drop_pct: f64,
    /// Minimum required relative perplexity improvement on personal holdout (default 0.005 = 0.5%).
    pub min_personal_ppl_gain: f64,
    /// Minimum holdout habits required before enforcing strict personal holdout gain.
    pub min_holdout_habits: usize,
}

impl Default for GateConfig {
    fn default() -> Self {
        Self {
            max_general_drop_pct: 0.5,
            min_personal_ppl_gain: 0.005,
            min_holdout_habits: 3,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GateReport {
    pub general_cases: usize,
    pub general_top1_base_pct: f64,
    pub general_top1_adapted_pct: f64,
    pub personal_holdout_tokens: usize,
    pub personal_ppl_base: f64,
    pub personal_ppl_adapted: f64,
    pub general_passed: bool,
    pub personal_passed: bool,
    pub passed: bool,
    pub reason: String,
}

#[derive(Clone, Debug)]
struct HomophoneCase {
    context: String,
    expected: String,
    contenders: Vec<String>,
}

/// Loads `group<TAB>context<TAB>pinyin<TAB>expected` TSV and groups words sharing identical pinyin
/// into true homophone disambiguation contender sets (zero librime dependency on VPS).
pub fn load_homophone_tsv(
    path: &Path,
) -> Result<Vec<(String, String, Vec<String>)>, std::io::Error> {
    let text = fs::read_to_string(path)?;
    let mut raw_rows: Vec<(String, String, String)> = Vec::new();
    let mut by_pinyin: HashMap<String, Vec<String>> = HashMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = trimmed.split('\t').collect();
        if parts.len() < 4 {
            continue;
        }
        let ctx = parts[1].trim().to_owned();
        let py = parts[2].trim().to_owned();
        let exp = parts[3].trim().to_owned();
        if ctx.is_empty() || py.is_empty() || exp.is_empty() {
            continue;
        }
        let entry = by_pinyin.entry(py.clone()).or_default();
        if !entry.contains(&exp) {
            entry.push(exp.clone());
        }
        raw_rows.push((ctx, py, exp));
    }

    let mut cases = Vec::new();
    for (ctx, py, exp) in raw_rows {
        if let Some(cands) = by_pinyin.get(&py) {
            if cands.len() >= 2 {
                cases.push((ctx, exp, cands.clone()));
            }
        }
    }
    Ok(cases)
}

/// Evaluates `candidate_adapter_bytes` against `base_bundle`, checking both general homophone
/// anti-regression and unseen personal holdout perplexity gain.
pub fn evaluate_quality_gate(
    base_bundle: &LoadedModelBundle,
    candidate_adapter_bytes: &[u8],
    holdout_habits: &[ArchivedHabit],
    homophone_tsv: Option<&Path>,
    cfg: &GateConfig,
) -> Result<GateReport, ModelError> {
    let adapter_bundle = LoadedModelBundle::from_bytes(candidate_adapter_bytes, None)?;
    let mut adapted_bundle = base_bundle.clone();
    adapted_bundle.attach_personal_adapter(adapter_bundle)?;

    let (base_gru, adapted_gru) = match (&base_bundle.context_lm, &adapted_bundle.context_lm) {
        (Some(ContextLm::Gru(b)), Some(ContextLm::Gru(a))) => (b, a),
        _ => return Err(ModelError::IncompatibleAdapter),
    };

    // 1. General homophone anti-regression gate
    let mut general_cases = 0usize;
    let mut general_top1_base_pct = 100.0f64;
    let mut general_top1_adapted_pct = 100.0f64;
    if let Some(tsv_path) = homophone_tsv {
        if let Ok(raw_cases) = load_homophone_tsv(tsv_path) {
            let cases: Vec<HomophoneCase> = raw_cases
                .into_iter()
                .map(|(context, expected, contenders)| HomophoneCase {
                    context,
                    expected,
                    contenders,
                })
                .collect();
            if !cases.is_empty() {
                general_cases = cases.len();
                general_top1_base_pct = eval_homophone_top1(base_gru, &cases);
                general_top1_adapted_pct = eval_homophone_top1(adapted_gru, &cases);
            }
        }
    }
    let general_passed = general_cases == 0
        || (general_top1_adapted_pct + cfg.max_general_drop_pct >= general_top1_base_pct);

    // 2. Personal holdout perplexity gate
    let (tok_count, base_ppl) = eval_habits_ppl(base_gru, holdout_habits);
    let (_, adapted_ppl) = eval_habits_ppl(adapted_gru, holdout_habits);

    let personal_passed = if holdout_habits.len() < cfg.min_holdout_habits || tok_count == 0 {
        // Too few holdout habits yet: require no degradation
        adapted_ppl <= base_ppl * 1.01
    } else {
        adapted_ppl <= base_ppl * (1.0 - cfg.min_personal_ppl_gain)
    };

    let passed = general_passed && personal_passed;
    let reason = if passed {
        "PASS: general anti-regression and personal gain gates satisfied".to_owned()
    } else if !general_passed {
        format!(
            "REJECT: general homophone Top-1 dropped from {general_top1_base_pct:.2}% to {general_top1_adapted_pct:.2}%"
        )
    } else {
        format!(
            "REJECT: personal holdout PPL did not improve enough ({base_ppl:.3} -> {adapted_ppl:.3})"
        )
    };

    Ok(GateReport {
        general_cases,
        general_top1_base_pct,
        general_top1_adapted_pct,
        personal_holdout_tokens: tok_count,
        personal_ppl_base: base_ppl,
        personal_ppl_adapted: adapted_ppl,
        general_passed,
        personal_passed,
        passed,
        reason,
    })
}

fn eval_homophone_top1(model: &ContextGruModel, cases: &[HomophoneCase]) -> f64 {
    let mut hits = 0usize;
    let budget = Duration::from_millis(250);
    for c in cases {
        let prefix = model.encode_prefix(&c.context);
        let refs: Vec<&str> = c.contenders.iter().map(String::as_str).collect();
        let scores = model.score_candidates(&prefix, &refs, budget);
        let best_idx = scores
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(i, _)| i)
            .unwrap_or(0);
        if c.contenders.get(best_idx).is_some_and(|w| w == &c.expected) {
            hits += 1;
        }
    }
    (hits as f64) * 100.0 / (cases.len().max(1) as f64)
}

fn eval_habits_ppl(model: &ContextGruModel, habits: &[ArchivedHabit]) -> (usize, f64) {
    let mut total_nll = 0.0f64;
    let mut total_tokens = 0usize;
    let budget = Duration::from_millis(250);
    for h in habits {
        let chars: Vec<char> = h.committed.chars().collect();
        let in_vocab = chars
            .iter()
            .filter(|&&c| model.token_id_for_char(c) >= 4)
            .count();
        if in_vocab == 0 {
            continue;
        }
        let prefix = model.encode_prefix(&h.prefix);
        let scores = model.score_candidates(&prefix, &[h.committed.as_str()], budget);
        if let Some(&avg_lp) = scores.first() {
            if avg_lp.is_finite() && avg_lp < 0.0 {
                let len = chars.len().min(12);
                total_nll += (-avg_lp as f64) * (len as f64);
                total_tokens += len;
            }
        }
    }
    if total_tokens == 0 {
        return (0, 1.0);
    }
    (total_tokens, (total_nll / (total_tokens as f64)).exp())
}
