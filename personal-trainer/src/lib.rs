//! Lexora pure-Rust personal habit archiver and frozen-base `PersonalAdapter` trainer.
//!
//! Designed specifically for low-resource self-hosted VPS nodes (e.g. 1 vCPU / 2 GB RAM):
//! - `#![forbid(unsafe_code)]`, zero Python/PyTorch dependency, ~50–120 MB RAM footprint
//! - SQLite WAL habit archival with defense-in-depth sensitive content filtering, deduplication,
//!   temporal half-life decay, rolling retention bounds, and frozen-base `h_norm` caching
//! - Exact backprop + KL-divergence anchor + general replay + AdamW + EMA smoothing
//! - Automated dual quality gate (general homophone anti-regression + unseen personal holdout gain)
//! - Detached Ed25519 signing for safe client hot-reloading.

#![forbid(unsafe_code)]

pub mod adapter_train;
pub mod archive;
pub mod gate;
pub mod hotwords;
pub mod pinyin_gen;
pub mod privacy;
pub mod signing;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use lexora_intelligence::{
    encode_personal_adapter_lxmd_with_hotwords, ContextLm, LoadedModelBundle, ModelError,
    PersonalAdapterMetadata,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::adapter_train::{
    train_personal_adapter, AdapterCheckpoint, AdapterTrainConfig, TrainError, TrainSummary,
};
use crate::archive::{
    encode_habit_features, AdapterVersionRecord, ArchiveError, ArchivePolicy, CachedTokenFeature,
    HabitArchive,
};
use crate::gate::{evaluate_quality_gate, GateConfig, GateReport};
use crate::hotwords::HotwordPolicy;
use crate::signing::{load_signing_key, sha256_hex, sign_adapter_bytes, SigningError};

#[derive(Debug, Error)]
pub enum PipelineError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("model error: {0}")]
    Model(#[from] ModelError),
    #[error("archive error: {0}")]
    Archive(#[from] ArchiveError),
    #[error("training error: {0}")]
    Train(#[from] TrainError),
    #[error("signing error: {0}")]
    Sign(#[from] SigningError),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Complete configuration for one incremental archival-and-training cycle.
#[derive(Clone, Debug)]
pub struct RunCycleOptions {
    pub db_path: PathBuf,
    pub base_model_path: PathBuf,
    pub expected_base_sha256: Option<String>,
    pub out_dir: PathBuf,
    pub replay_corpus_path: Option<PathBuf>,
    pub homophone_gate_tsv: Option<PathBuf>,
    pub signing_key_path: Option<PathBuf>,
    pub archive_policy: ArchivePolicy,
    pub train_config: AdapterTrainConfig,
    pub gate_config: GateConfig,
    pub max_personal_tokens: usize,
    pub max_replay_tokens: usize,
    pub max_personal_bigrams: usize,
    pub hotword_policy: HotwordPolicy,
    pub max_hotwords: usize,
    pub now_unix_sec: Option<u64>,
}

/// Full report emitted after one incremental training & quality-gate cycle.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CycleReport {
    pub version: String,
    pub base_model_sha256: String,
    pub newly_cached_habits: usize,
    pub train_tokens_loaded: usize,
    pub replay_tokens_loaded: usize,
    pub hotwords_exported: usize,
    pub train_summary: TrainSummary,
    pub gate_report: GateReport,
    pub adapter_bytes: usize,
    pub adapter_sha256: String,
    pub promoted: bool,
    pub artifact_path: Option<String>,
    pub signature_path: Option<String>,
}

/// Executes one end-to-end incremental personal adapter update cycle:
/// 1. Load frozen base LXMD (`v3_gru_6m_kd`)
/// 2. Lazily cache `h_norm` for newly archived habits in SQLite
/// 3. Warm-start from previous accepted checkpoint (if compatible)
/// 4. Train Adapter with KL anchor + general replay + AdamW + EMA smoothing
/// 5. Quantize & export `PersonalAdapter` LXMD + personal archived bigrams
/// 6. Run dual quality gate on ACTUAL quantized LXMD bytes
/// 7. Atomically promote + Ed25519 sign ONLY if the gate passes!
pub fn run_incremental_cycle(opts: &RunCycleOptions) -> Result<CycleReport, PipelineError> {
    let now_sec = opts.now_unix_sec.unwrap_or_else(unix_now_sec);
    fs::create_dir_all(&opts.out_dir)?;

    // 1. Load frozen base model
    let base_bundle =
        LoadedModelBundle::load_file(&opts.base_model_path, opts.expected_base_sha256.as_deref())?;
    let base_sha = base_bundle.sha256_hex.clone();
    let base_gru = match base_bundle.context_lm.as_ref() {
        Some(ContextLm::Gru(g)) => g,
        _ => return Err(ModelError::IncompatibleAdapter.into()),
    };

    // 2. Open habit archive, prune noise, lazily cache new frozen-base h_norm features
    let mut archive = HabitArchive::open(&opts.db_path)?;
    let _ = archive.prune(now_sec, &opts.archive_policy)?;
    let newly_cached_habits = archive.ensure_hidden_cache(base_gru, &base_sha)?;

    let train_features = archive.load_cached_features(
        &base_sha,
        false,
        now_sec,
        &opts.archive_policy,
        opts.max_personal_tokens,
    )?;
    let exported_hotwords =
        archive.export_hotword_lexicon(now_sec, &opts.hotword_policy, opts.max_hotwords)?;
    if train_features.is_empty() && exported_hotwords.is_empty() {
        return Err(TrainError::NoSamples.into());
    }
    let holdout_habits = archive.load_habits(Some(true))?;

    // Optional general Chinese replay features to protect against catastrophic forgetting
    let replay_features = match &opts.replay_corpus_path {
        Some(p) if p.exists() => encode_replay_corpus(base_gru, p, opts.max_replay_tokens)?,
        _ => Vec::new(),
    };

    // 3. Warm-start from previous accepted checkpoint if compatible
    let d = base_gru.hidden_dim();
    let r = opts.train_config.bottleneck_dim;
    let v = base_gru.vocab_size();
    let ckpt_path = opts.out_dir.join("adapter_state.ckpt.json");
    let prev_ckpt = if ckpt_path.exists() {
        AdapterCheckpoint::load(&ckpt_path)
            .ok()
            .filter(|c| c.is_compatible(&base_sha, d, r, v))
    } else {
        None
    };
    let mut working_ckpt = prev_ckpt.clone().unwrap_or_else(|| {
        AdapterCheckpoint::new_zero_identity(base_sha.clone(), d, r, v, opts.train_config.seed)
    });

    // 4. Run incremental AdamW training when habit token features exist (zero-step cold start for pure hotwords)
    let train_summary = if train_features.is_empty() {
        TrainSummary {
            steps_run: 0,
            tokens_processed: 0,
            initial_loss: 0.0,
            final_loss: 0.0,
            elapsed_secs: 0.0,
            tokens_per_sec: 0.0,
            stopped_by_time_budget: false,
        }
    } else {
        let embed_f32 = base_gru.dequantize_embed_f32();
        let summary = train_personal_adapter(
            &mut working_ckpt,
            &embed_f32,
            base_gru.out_bias(),
            &train_features,
            &replay_features,
            &opts.train_config,
        )?;
        // Smoothly blend toward previous accepted version via EMA (skip on cold start)
        if let Some(prev) = &prev_ckpt {
            working_ckpt.apply_ema_from(prev, opts.train_config.ema_decay);
        }
        summary
    };

    // 5. Extract personal archived bigrams, then run automatic safe-alpha calibration:
    //    try full configured `alpha` first, and only dial down if a borderline general
    //    homophone flips, picking the strongest `alpha` that satisfies BOTH quality gates.
    let (personal_unigrams, personal_bigrams) = archive.extract_personal_bigrams(
        now_sec,
        &opts.archive_policy,
        opts.max_personal_bigrams,
    )?;
    let version = format!("pa-{now_sec}-s{}", working_ckpt.total_steps);

    let alpha_factors = [1.0f32, 0.65, 0.40, 0.25];
    let mut chosen: Option<(Vec<u8>, String, GateReport)> = None;
    let mut first_attempt: Option<(Vec<u8>, String, GateReport)> = None;

    for &factor in &alpha_factors {
        let try_alpha = (opts.train_config.alpha * factor).clamp(0.05, 2.0);
        let metadata = PersonalAdapterMetadata {
            schema: "lexora-personal-adapter-v1".to_owned(),
            base_model_sha256: base_sha.clone(),
            alpha: try_alpha,
            version: version.clone(),
            created_unix_sec: now_sec,
            archived_samples: train_features.len() as u64,
            train_steps: working_ckpt.total_steps,
            ema_decay: opts.train_config.ema_decay,
        };
        let bytes = encode_personal_adapter_lxmd_with_hotwords(
            d,
            r,
            v,
            &working_ckpt.w_down,
            &working_ckpt.b_down,
            &working_ckpt.w_up,
            &working_ckpt.b_up,
            &working_ckpt.delta_bias,
            &personal_unigrams,
            &personal_bigrams,
            &exported_hotwords,
            &metadata,
        )?;
        let sha = sha256_hex(&bytes);
        let gate = evaluate_quality_gate(
            &base_bundle,
            &bytes,
            &holdout_habits,
            opts.homophone_gate_tsv.as_deref(),
            &opts.gate_config,
        )?;
        if gate.passed {
            chosen = Some((bytes, sha, gate));
            break;
        }
        if first_attempt.is_none() {
            first_attempt = Some((bytes, sha, gate));
        }
    }

    let (adapter_bytes, adapter_sha256, gate_report) = chosen
        .or(first_attempt)
        .expect("alpha_factors is non-empty");

    // 7. Promote + sign atomically ONLY if gate passes
    let mut artifact_path_str = None;
    let mut sig_path_str = None;
    if gate_report.passed {
        let ver_path = opts
            .out_dir
            .join(format!("personal-adapter-{version}.lxmd"));
        let current_path = opts.out_dir.join("current.lxmd");
        write_atomic(&ver_path, &adapter_bytes)?;
        write_atomic(&current_path, &adapter_bytes)?;
        working_ckpt.save(&ckpt_path)?;
        artifact_path_str = Some(ver_path.to_string_lossy().into_owned());

        if let Some(sk_path) = &opts.signing_key_path {
            let sk = load_signing_key(sk_path)?;
            let manifest = sign_adapter_bytes(&sk, &adapter_bytes, &base_sha, &version, now_sec)?;
            let sig_json = serde_json::to_vec_pretty(&manifest)?;
            let ver_sig = opts
                .out_dir
                .join(format!("personal-adapter-{version}.sig.json"));
            let cur_sig = opts.out_dir.join("current.sig.json");
            write_atomic(&ver_sig, &sig_json)?;
            write_atomic(&cur_sig, &sig_json)?;
            sig_path_str = Some(ver_sig.to_string_lossy().into_owned());
        }
    }

    // Record audit row in SQLite regardless of pass/fail
    archive.record_version(&AdapterVersionRecord {
        version: version.clone(),
        created_unix_sec: now_sec,
        base_sha256: base_sha.clone(),
        adapter_sha256: adapter_sha256.clone(),
        archived_samples: train_features.len() as u64,
        train_steps: working_ckpt.total_steps,
        personal_ppl_base: gate_report.personal_ppl_base,
        personal_ppl_adapted: gate_report.personal_ppl_adapted,
        general_top1_base: gate_report.general_top1_base_pct,
        general_top1_adapted: gate_report.general_top1_adapted_pct,
        gate_passed: gate_report.passed,
        artifact_path: artifact_path_str.clone().unwrap_or_default(),
    })?;

    Ok(CycleReport {
        version,
        base_model_sha256: base_sha,
        newly_cached_habits,
        train_tokens_loaded: train_features.len(),
        replay_tokens_loaded: replay_features.len(),
        hotwords_exported: exported_hotwords.len(),
        train_summary,
        gate_report,
        adapter_bytes: adapter_bytes.len(),
        adapter_sha256,
        promoted: artifact_path_str.is_some(),
        artifact_path: artifact_path_str,
        signature_path: sig_path_str,
    })
}

fn encode_replay_corpus(
    base_gru: &lexora_intelligence::ContextGruModel,
    path: &Path,
    max_tokens: usize,
) -> Result<Vec<CachedTokenFeature>, std::io::Error> {
    let text = fs::read_to_string(path)?;
    let mut out = Vec::new();
    for line in text.lines() {
        if out.len() >= max_tokens {
            break;
        }
        let trimmed = line.trim();
        if trimmed.chars().count() < 4 {
            continue;
        }
        let chars: Vec<char> = trimmed.chars().take(32).collect();
        let split = (chars.len() / 2).clamp(2, 16);
        let prefix: String = chars[..split].iter().collect();
        let target: String = chars[split..].iter().collect();
        let encoded = encode_habit_features(base_gru, &prefix, &target);
        // Decode inline via helper
        let dim = base_gru.hidden_dim();
        if encoded.len() >= 4 {
            let count = u32::from_le_bytes(encoded[0..4].try_into().unwrap()) as usize;
            let stride = 8 + dim * 2;
            let mut off = 4;
            for _ in 0..count {
                if off + stride > encoded.len() || out.len() >= max_tokens {
                    break;
                }
                let tid = u32::from_le_bytes(encoded[off..off + 4].try_into().unwrap()) as usize;
                let scale = f32::from_le_bytes(encoded[off + 4..off + 8].try_into().unwrap());
                off += 8;
                let mut h = Vec::with_capacity(dim);
                for _ in 0..dim {
                    let q = i16::from_le_bytes(encoded[off..off + 2].try_into().unwrap());
                    h.push((q as f32) * scale);
                    off += 2;
                }
                out.push(CachedTokenFeature {
                    target_id: tid,
                    h_norm: h,
                    weight: 1.0,
                });
            }
        }
    }
    Ok(out)
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<(), std::io::Error> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn unix_now_sec() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
