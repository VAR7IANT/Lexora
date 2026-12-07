//! Pure-Rust (`#![forbid(unsafe_code)]`) frozen-base PersonalAdapter trainer.
//!
//! Trains a tiny bottleneck hidden-residual MLP + vocab bias delta on top of a frozen
//! `ContextGruModel`:
//!   `z = W_down @ h_norm + b_down`
//!   `act = SiLU(z)`
//!   `dh = W_up @ act + b_up`
//!   `h' = h_norm + alpha * dh`
//!   `logits = E @ h' + base_out_bias + alpha * delta_bias`
//!
//! Objective per token (weighted by `w`):
//!   `L = w * (CE(logits, target) + lambda_kl * KL(P_base || P_adapted))`
//! plus AdamW decoupled weight decay and optional EMA smoothing against the previous version.

use std::fs;
use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::archive::CachedTokenFeature;

#[derive(Debug, Error)]
pub enum TrainError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid training configuration or dimension mismatch")]
    InvalidConfig,
    #[error("no training samples available")]
    NoSamples,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdapterTrainConfig {
    pub bottleneck_dim: usize,
    pub alpha: f32,
    pub learning_rate: f32,
    /// Relative LR multiplier for global `delta_bias` so context-dependent MLP residual leads.
    pub delta_bias_lr_scale: f32,
    pub weight_decay: f32,
    pub lambda_kl: f32,
    pub max_grad_norm: f32,
    pub batch_size: usize,
    pub steps: usize,
    /// Fraction of each mini-batch drawn from general Chinese replay samples (`0.0..=0.5`).
    pub replay_ratio: f32,
    /// EMA smoothing factor against previous accepted checkpoint (`0.0` disables EMA).
    pub ema_decay: f32,
    /// Hard wall-clock cap in seconds for polite 1C2G VPS operation (0 = unlimited).
    pub max_train_secs: u64,
    pub seed: u64,
}

impl Default for AdapterTrainConfig {
    fn default() -> Self {
        Self {
            bottleneck_dim: 64,
            alpha: 0.5,
            learning_rate: 8.0e-4,
            delta_bias_lr_scale: 0.15,
            weight_decay: 2e-2,
            lambda_kl: 1.5,
            max_grad_norm: 1.0,
            batch_size: 16,
            steps: 200,
            replay_ratio: 0.30,
            ema_decay: 0.70,
            max_train_secs: 600,
            seed: 42,
        }
    }
}

/// FP32 trainable parameters + AdamW optimizer state persisted between incremental VPS runs.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdapterCheckpoint {
    pub base_model_sha256: String,
    pub hidden_dim: usize,
    pub bottleneck_dim: usize,
    pub vocab_size: usize,
    pub total_steps: u64,
    pub w_down: Vec<f32>,     // [R * D]
    pub b_down: Vec<f32>,     // [R]
    pub w_up: Vec<f32>,       // [D * R]
    pub b_up: Vec<f32>,       // [D]
    pub delta_bias: Vec<f32>, // [V]
    // AdamW first & second moments
    pub m_w_down: Vec<f32>,
    pub v_w_down: Vec<f32>,
    pub m_b_down: Vec<f32>,
    pub v_b_down: Vec<f32>,
    pub m_w_up: Vec<f32>,
    pub v_w_up: Vec<f32>,
    pub m_b_up: Vec<f32>,
    pub v_b_up: Vec<f32>,
    pub m_delta_bias: Vec<f32>,
    pub v_delta_bias: Vec<f32>,
}

impl AdapterCheckpoint {
    /// Initializes a fresh adapter whose initial output is **bit-for-bit identical** to the base
    /// model: `w_down` uses deterministic small Xavier-scale init, while `w_up`, `b_up`, and
    /// `delta_bias` start at exact zero.
    pub fn new_zero_identity(
        base_model_sha256: String,
        hidden_dim: usize,
        bottleneck_dim: usize,
        vocab_size: usize,
        seed: u64,
    ) -> Self {
        let mut rng = XorShift64::new(seed);
        let scale = (2.0 / (hidden_dim + bottleneck_dim) as f32).sqrt() * 0.5;
        let w_down: Vec<f32> = (0..bottleneck_dim * hidden_dim)
            .map(|_| rng.next_uniform_sym() * scale)
            .collect();
        let r = bottleneck_dim;
        let d = hidden_dim;
        let v = vocab_size;
        Self {
            base_model_sha256,
            hidden_dim: d,
            bottleneck_dim: r,
            vocab_size: v,
            total_steps: 0,
            w_down,
            b_down: vec![0.0; r],
            w_up: vec![0.0; d * r],
            b_up: vec![0.0; d],
            delta_bias: vec![0.0; v],
            m_w_down: vec![0.0; r * d],
            v_w_down: vec![0.0; r * d],
            m_b_down: vec![0.0; r],
            v_b_down: vec![0.0; r],
            m_w_up: vec![0.0; d * r],
            v_w_up: vec![0.0; d * r],
            m_b_up: vec![0.0; d],
            v_b_up: vec![0.0; d],
            m_delta_bias: vec![0.0; v],
            v_delta_bias: vec![0.0; v],
        }
    }

    pub fn load(path: &Path) -> Result<Self, TrainError> {
        let bytes = fs::read(path)?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub fn save(&self, path: &Path) -> Result<(), TrainError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let tmp = path.with_extension("ckpt.tmp");
        let bytes = serde_json::to_vec(self)?;
        fs::write(&tmp, bytes)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Blends `self` smoothly toward `prev` via `ema_decay * prev + (1 - ema_decay) * self`.
    pub fn apply_ema_from(&mut self, prev: &Self, ema_decay: f32) {
        if !(0.0..1.0).contains(&ema_decay)
            || prev.hidden_dim != self.hidden_dim
            || prev.bottleneck_dim != self.bottleneck_dim
            || prev.vocab_size != self.vocab_size
        {
            return;
        }
        let keep = ema_decay;
        let fresh = 1.0 - ema_decay;
        blend(&mut self.w_down, &prev.w_down, keep, fresh);
        blend(&mut self.b_down, &prev.b_down, keep, fresh);
        blend(&mut self.w_up, &prev.w_up, keep, fresh);
        blend(&mut self.b_up, &prev.b_up, keep, fresh);
        blend(&mut self.delta_bias, &prev.delta_bias, keep, fresh);
    }

    pub fn is_compatible(&self, base_sha256: &str, d: usize, r: usize, v: usize) -> bool {
        self.base_model_sha256.eq_ignore_ascii_case(base_sha256)
            && self.hidden_dim == d
            && self.bottleneck_dim == r
            && self.vocab_size == v
            && self.w_down.len() == r * d
            && self.b_down.len() == r
            && self.w_up.len() == d * r
            && self.b_up.len() == d
            && self.delta_bias.len() == v
    }
}

fn blend(dst: &mut [f32], prev: &[f32], keep_prev: f32, keep_new: f32) {
    for (d, &p) in dst.iter_mut().zip(prev.iter()) {
        *d = keep_prev * p + keep_new * *d;
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrainSummary {
    pub steps_run: usize,
    pub tokens_processed: usize,
    pub initial_loss: f32,
    pub final_loss: f32,
    pub elapsed_secs: f32,
    pub tokens_per_sec: f32,
    pub stopped_by_time_budget: bool,
}

#[derive(Debug)]
struct AdapterGrads {
    w_down: Vec<f32>,
    b_down: Vec<f32>,
    w_up: Vec<f32>,
    b_up: Vec<f32>,
    delta_bias: Vec<f32>,
}

impl AdapterGrads {
    fn new(d: usize, r: usize, v: usize) -> Self {
        Self {
            w_down: vec![0.0; r * d],
            b_down: vec![0.0; r],
            w_up: vec![0.0; d * r],
            b_up: vec![0.0; d],
            delta_bias: vec![0.0; v],
        }
    }

    fn zero(&mut self) {
        self.w_down.fill(0.0);
        self.b_down.fill(0.0);
        self.w_up.fill(0.0);
        self.b_up.fill(0.0);
        self.delta_bias.fill(0.0);
    }

    fn clip_global_norm(&mut self, max_norm: f32) {
        if max_norm <= 0.0 {
            return;
        }
        let sq = sum_sq(&self.w_down)
            + sum_sq(&self.b_down)
            + sum_sq(&self.w_up)
            + sum_sq(&self.b_up)
            + sum_sq(&self.delta_bias);
        let norm = sq.sqrt();
        if norm > max_norm && norm.is_finite() {
            let scale = max_norm / norm;
            scale_slice(&mut self.w_down, scale);
            scale_slice(&mut self.b_down, scale);
            scale_slice(&mut self.w_up, scale);
            scale_slice(&mut self.b_up, scale);
            scale_slice(&mut self.delta_bias, scale);
        }
    }
}

struct StepScratch {
    z: Vec<f32>,
    sig: Vec<f32>,
    act: Vec<f32>,
    dh: Vec<f32>,
    h_prime: Vec<f32>,
    l_base: Vec<f32>,
    p_base: Vec<f32>,
    logits: Vec<f32>,
    probs: Vec<f32>,
    g_logits: Vec<f32>,
    g_h_prime: Vec<f32>,
    g_act: Vec<f32>,
}

impl StepScratch {
    fn new(d: usize, r: usize, v: usize) -> Self {
        Self {
            z: vec![0.0; r],
            sig: vec![0.0; r],
            act: vec![0.0; r],
            dh: vec![0.0; d],
            h_prime: vec![0.0; d],
            l_base: vec![0.0; v],
            p_base: vec![0.0; v],
            logits: vec![0.0; v],
            probs: vec![0.0; v],
            g_logits: vec![0.0; v],
            g_h_prime: vec![0.0; d],
            g_act: vec![0.0; r],
        }
    }
}

/// Evaluates weighted loss + accumulates exact gradients for one mini-batch of token features.
/// Each item is `(feature, is_replay)`:
/// - Personal samples optimize `CE + lambda_kl * KL(P_base || P_adapted)`
/// - General replay samples optimize pure LwF functional anchor `(1 + lambda_kl) * KL(P_base || P_adapted)`
///   so general Chinese fluency is strictly preserved without overfitting to the small replay text.
#[allow(clippy::too_many_arguments)]
fn accumulate_batch_loss_and_grads(
    ckpt: &AdapterCheckpoint,
    embed_f32: &[f32],
    base_out_bias: &[f32],
    batch: &[(&CachedTokenFeature, bool)],
    alpha: f32,
    lambda_kl: f32,
    grads: &mut AdapterGrads,
    sc: &mut StepScratch,
) -> f32 {
    grads.zero();
    let d = ckpt.hidden_dim;
    let r = ckpt.bottleneck_dim;
    let v = ckpt.vocab_size;

    let total_w: f32 = batch
        .iter()
        .map(|(s, _)| s.weight.max(0.0))
        .sum::<f32>()
        .max(1e-6);
    let mut total_loss = 0.0f32;

    for &(sample, is_replay) in batch {
        if sample.h_norm.len() != d || sample.target_id >= v {
            continue;
        }
        let norm_w = sample.weight.max(0.0) / total_w;
        let h = &sample.h_norm;
        let need_base = is_replay || lambda_kl > 0.0;

        // 1. Base distribution for KL anchor
        if need_base {
            matvec_f32(embed_f32, v, d, h, Some(base_out_bias), &mut sc.l_base);
            softmax_into(&sc.l_base, &mut sc.p_base);
        }

        // 2. Adapter forward: z = W_down @ h + b_down; act = z * sigmoid(z)
        matvec_f32(&ckpt.w_down, r, d, h, Some(&ckpt.b_down), &mut sc.z);
        for i in 0..r {
            let s = sigmoid(sc.z[i]);
            sc.sig[i] = s;
            sc.act[i] = sc.z[i] * s;
        }

        // 3. dh = W_up @ act + b_up; h' = h + alpha * dh
        matvec_f32(&ckpt.w_up, d, r, &sc.act, Some(&ckpt.b_up), &mut sc.dh);
        for ((dst, &hj), &dhj) in sc.h_prime.iter_mut().zip(h.iter()).zip(sc.dh.iter()) {
            *dst = hj + alpha * dhj;
        }

        // 4. Adapted logits = E @ h' + base_out_bias + alpha * delta_bias
        matvec_f32(
            embed_f32,
            v,
            d,
            &sc.h_prime,
            Some(base_out_bias),
            &mut sc.logits,
        );
        if alpha != 0.0 {
            for idx in 0..v {
                sc.logits[idx] += alpha * ckpt.delta_bias[idx];
            }
        }
        let lse = softmax_into(&sc.logits, &mut sc.probs);

        // 5. Loss & exact logit gradient
        let one_plus_kl = 1.0 + lambda_kl;
        let kl = if need_base {
            let mut acc = 0.0f32;
            for idx in 0..v {
                let pb = sc.p_base[idx];
                if pb > 1e-12 {
                    let log_p = sc.logits[idx] - lse;
                    acc += pb * (pb.ln() - log_p);
                }
            }
            acc.max(0.0)
        } else {
            0.0
        };

        if is_replay {
            total_loss += norm_w * one_plus_kl * kl;
            for idx in 0..v {
                let gl = norm_w * one_plus_kl * (sc.probs[idx] - sc.p_base[idx]);
                sc.g_logits[idx] = gl;
                grads.delta_bias[idx] += alpha * gl;
            }
        } else {
            let ce = -(sc.logits[sample.target_id] - lse);
            total_loss += norm_w * (ce + lambda_kl * kl);
            if lambda_kl > 0.0 {
                for idx in 0..v {
                    let mut g = one_plus_kl * sc.probs[idx] - lambda_kl * sc.p_base[idx];
                    if idx == sample.target_id {
                        g -= 1.0;
                    }
                    let gl = norm_w * g;
                    sc.g_logits[idx] = gl;
                    grads.delta_bias[idx] += alpha * gl;
                }
            } else {
                for idx in 0..v {
                    let mut g = sc.probs[idx];
                    if idx == sample.target_id {
                        g -= 1.0;
                    }
                    let gl = norm_w * g;
                    sc.g_logits[idx] = gl;
                    grads.delta_bias[idx] += alpha * gl;
                }
            }
        }

        // 7. Backprop through E @ h': g_h' = E^T @ g_logits
        matvec_transpose_f32(embed_f32, v, d, &sc.g_logits, &mut sc.g_h_prime);

        // 8. Backprop through h' = h + alpha * (W_up @ act + b_up)
        sc.g_act.fill(0.0);
        for j in 0..d {
            let g_dh = alpha * sc.g_h_prime[j];
            grads.b_up[j] += g_dh;
            let w_row = &ckpt.w_up[j * r..(j + 1) * r];
            let g_row = &mut grads.w_up[j * r..(j + 1) * r];
            for i in 0..r {
                g_row[i] += g_dh * sc.act[i];
                sc.g_act[i] += w_row[i] * g_dh;
            }
        }

        // 9. Backprop through SiLU and W_down @ h + b_down
        for i in 0..r {
            let s = sc.sig[i];
            let dsilu = s * (1.0 + sc.z[i] * (1.0 - s));
            let g_z = sc.g_act[i] * dsilu;
            grads.b_down[i] += g_z;
            let g_row = &mut grads.w_down[i * d..(i + 1) * d];
            for j in 0..d {
                g_row[j] += g_z * h[j];
            }
        }
    }

    total_loss
}

/// Runs incremental AdamW training on `ckpt` using personal archived token features + optional
/// general Chinese replay features, bounded by `cfg.steps` and `cfg.max_train_secs`.
pub fn train_personal_adapter(
    ckpt: &mut AdapterCheckpoint,
    embed_f32: &[f32],
    base_out_bias: &[f32],
    personal_samples: &[CachedTokenFeature],
    replay_samples: &[CachedTokenFeature],
    cfg: &AdapterTrainConfig,
) -> Result<TrainSummary, TrainError> {
    if personal_samples.is_empty() {
        return Err(TrainError::NoSamples);
    }
    let d = ckpt.hidden_dim;
    let r = ckpt.bottleneck_dim;
    let v = ckpt.vocab_size;
    if embed_f32.len() != v * d || base_out_bias.len() != v || cfg.batch_size == 0 || cfg.steps == 0
    {
        return Err(TrainError::InvalidConfig);
    }

    let mut grads = AdapterGrads::new(d, r, v);
    let mut sc = StepScratch::new(d, r, v);
    let mut rng = XorShift64::new(cfg.seed ^ ckpt.total_steps.wrapping_mul(0x9E37_79B9_7F4A_7C15));

    // Cumulative distribution for importance sampling personal habits by decayed weight
    let personal_cdf = build_cdf(personal_samples);
    let replay_count = if replay_samples.is_empty() {
        0
    } else {
        ((cfg.batch_size as f32) * cfg.replay_ratio.clamp(0.0, 0.5)).round() as usize
    };
    let personal_count = cfg.batch_size.saturating_sub(replay_count).max(1);

    let start = Instant::now();
    let mut initial_loss = 0.0f32;
    let mut final_loss = 0.0f32;
    let mut steps_run = 0usize;
    let mut tokens_processed = 0usize;
    let mut stopped_by_time_budget = false;

    let mut batch: Vec<(&CachedTokenFeature, bool)> = Vec::with_capacity(cfg.batch_size);

    for step in 0..cfg.steps {
        if cfg.max_train_secs > 0 && step > 0 && start.elapsed().as_secs() >= cfg.max_train_secs {
            stopped_by_time_budget = true;
            break;
        }
        batch.clear();
        for _ in 0..personal_count {
            let idx = sample_cdf(&personal_cdf, rng.next_f32());
            batch.push((&personal_samples[idx], false));
        }
        for _ in 0..replay_count {
            let idx = (rng.next_u64() as usize) % replay_samples.len();
            batch.push((&replay_samples[idx], true));
        }

        let loss = accumulate_batch_loss_and_grads(
            ckpt,
            embed_f32,
            base_out_bias,
            &batch,
            cfg.alpha,
            cfg.lambda_kl,
            &mut grads,
            &mut sc,
        );
        if step == 0 {
            initial_loss = loss;
        }
        final_loss = loss;

        grads.clip_global_norm(cfg.max_grad_norm);
        ckpt.total_steps += 1;
        let lr = cosine_lr(cfg.learning_rate, step, cfg.steps);
        adamw_step(ckpt, &grads, lr, cfg.delta_bias_lr_scale, cfg.weight_decay);

        steps_run += 1;
        tokens_processed += batch.len();
    }

    let elapsed = start.elapsed().as_secs_f32().max(1e-6);
    Ok(TrainSummary {
        steps_run,
        tokens_processed,
        initial_loss,
        final_loss,
        elapsed_secs: elapsed,
        tokens_per_sec: (tokens_processed as f32) / elapsed,
        stopped_by_time_budget,
    })
}

fn cosine_lr(base_lr: f32, step: usize, total_steps: usize) -> f32 {
    if total_steps <= 1 {
        return base_lr;
    }
    let warmup = (total_steps / 10).max(1);
    if step < warmup {
        return base_lr * ((step + 1) as f32 / warmup as f32);
    }
    let progress = ((step - warmup) as f32 / (total_steps - warmup).max(1) as f32).clamp(0.0, 1.0);
    let min_lr = base_lr * 0.1;
    min_lr + 0.5 * (base_lr - min_lr) * (1.0 + (std::f32::consts::PI * progress).cos())
}

fn adamw_step(
    ckpt: &mut AdapterCheckpoint,
    grads: &AdapterGrads,
    lr: f32,
    delta_bias_lr_scale: f32,
    wd: f32,
) {
    const BETA1: f32 = 0.9;
    const BETA2: f32 = 0.999;
    const EPS: f32 = 1e-8;
    let t = ckpt.total_steps.max(1) as i32;
    let bc1 = 1.0 - BETA1.powi(t);
    let bc2 = 1.0 - BETA2.powi(t);

    update_param(
        &mut ckpt.w_down,
        &grads.w_down,
        &mut ckpt.m_w_down,
        &mut ckpt.v_w_down,
        lr,
        wd,
        BETA1,
        BETA2,
        EPS,
        bc1,
        bc2,
    );
    update_param(
        &mut ckpt.b_down,
        &grads.b_down,
        &mut ckpt.m_b_down,
        &mut ckpt.v_b_down,
        lr,
        0.0,
        BETA1,
        BETA2,
        EPS,
        bc1,
        bc2,
    );
    update_param(
        &mut ckpt.w_up,
        &grads.w_up,
        &mut ckpt.m_w_up,
        &mut ckpt.v_w_up,
        lr,
        wd,
        BETA1,
        BETA2,
        EPS,
        bc1,
        bc2,
    );
    update_param(
        &mut ckpt.b_up,
        &grads.b_up,
        &mut ckpt.m_b_up,
        &mut ckpt.v_b_up,
        lr * delta_bias_lr_scale.clamp(0.0, 2.0),
        wd * 5.0,
        BETA1,
        BETA2,
        EPS,
        bc1,
        bc2,
    );
    update_param(
        &mut ckpt.delta_bias,
        &grads.delta_bias,
        &mut ckpt.m_delta_bias,
        &mut ckpt.v_delta_bias,
        lr * delta_bias_lr_scale.clamp(0.0, 2.0),
        wd * 5.0,
        BETA1,
        BETA2,
        EPS,
        bc1,
        bc2,
    );
}

#[allow(clippy::too_many_arguments)]
fn update_param(
    param: &mut [f32],
    grad: &[f32],
    m: &mut [f32],
    v: &mut [f32],
    lr: f32,
    wd: f32,
    beta1: f32,
    beta2: f32,
    eps: f32,
    bc1: f32,
    bc2: f32,
) {
    let decay = 1.0 - lr * wd;
    for i in 0..param.len() {
        let g = grad[i];
        if !g.is_finite() {
            continue;
        }
        m[i] = beta1 * m[i] + (1.0 - beta1) * g;
        v[i] = beta2 * v[i] + (1.0 - beta2) * g * g;
        let mh = m[i] / bc1;
        let vh = v[i] / bc2;
        let next = param[i] * decay - lr * mh / (vh.sqrt() + eps);
        if next.is_finite() {
            param[i] = next;
        }
    }
}

/// Computes `out = W @ x (+ bias)` with 4-row unrolling for clean SIMD auto-vectorization.
fn matvec_f32(
    w: &[f32],
    rows: usize,
    cols: usize,
    x: &[f32],
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    let blocks = rows / 4;
    for b in 0..blocks {
        let r0 = b * 4;
        let row0 = &w[r0 * cols..(r0 + 1) * cols];
        let row1 = &w[(r0 + 1) * cols..(r0 + 2) * cols];
        let row2 = &w[(r0 + 2) * cols..(r0 + 3) * cols];
        let row3 = &w[(r0 + 3) * cols..(r0 + 4) * cols];
        let mut a0 = 0.0f32;
        let mut a1 = 0.0f32;
        let mut a2 = 0.0f32;
        let mut a3 = 0.0f32;
        for k in 0..cols {
            let xk = x[k];
            a0 += row0[k] * xk;
            a1 += row1[k] * xk;
            a2 += row2[k] * xk;
            a3 += row3[k] * xk;
        }
        if let Some(bs) = bias {
            out[r0] = a0 + bs[r0];
            out[r0 + 1] = a1 + bs[r0 + 1];
            out[r0 + 2] = a2 + bs[r0 + 2];
            out[r0 + 3] = a3 + bs[r0 + 3];
        } else {
            out[r0] = a0;
            out[r0 + 1] = a1;
            out[r0 + 2] = a2;
            out[r0 + 3] = a3;
        }
    }
    for r in (blocks * 4)..rows {
        let row = &w[r * cols..(r + 1) * cols];
        let mut acc = 0.0f32;
        for k in 0..cols {
            acc += row[k] * x[k];
        }
        out[r] = acc + bias.map_or(0.0, |bs| bs[r]);
    }
}

/// Computes `out = W^T @ y` where `W` is `[rows, cols]` and `y` is `[rows]`.
fn matvec_transpose_f32(w: &[f32], rows: usize, cols: usize, y: &[f32], out: &mut [f32]) {
    out.fill(0.0);
    for r in 0..rows {
        let yr = y[r];
        if yr == 0.0 {
            continue;
        }
        let row = &w[r * cols..(r + 1) * cols];
        for c in 0..cols {
            out[c] += yr * row[c];
        }
    }
}

#[inline]
fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

fn softmax_into(logits: &[f32], out: &mut [f32]) -> f32 {
    let mut max_v = f32::NEG_INFINITY;
    for &x in logits {
        if x > max_v {
            max_v = x;
        }
    }
    let mut sum = 0.0f32;
    for (dst, &x) in out.iter_mut().zip(logits.iter()) {
        let e = (x - max_v).exp();
        *dst = e;
        sum += e;
    }
    let inv = 1.0 / sum.max(1e-30);
    for dst in out.iter_mut() {
        *dst *= inv;
    }
    max_v + sum.ln()
}

fn sum_sq(xs: &[f32]) -> f32 {
    xs.iter().map(|&v| v * v).sum()
}

fn scale_slice(xs: &mut [f32], s: f32) {
    for v in xs {
        *v *= s;
    }
}

fn build_cdf(samples: &[CachedTokenFeature]) -> Vec<f32> {
    let mut cdf = Vec::with_capacity(samples.len());
    let mut acc = 0.0f32;
    for s in samples {
        acc += s.weight.max(1e-4);
        cdf.push(acc);
    }
    let total = acc.max(1e-6);
    for v in &mut cdf {
        *v /= total;
    }
    if let Some(last) = cdf.last_mut() {
        *last = 1.0;
    }
    cdf
}

fn sample_cdf(cdf: &[f32], u: f32) -> usize {
    match cdf.binary_search_by(|v| v.total_cmp(&u)) {
        Ok(i) | Err(i) => i.min(cdf.len().saturating_sub(1)),
    }
}

struct XorShift64(u64);

impl XorShift64 {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
    }

    fn next_uniform_sym(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_gradients_match_centered_finite_differences() {
        let d = 6usize;
        let r = 4usize;
        let v = 10usize;
        let mut ckpt = AdapterCheckpoint::new_zero_identity("0".repeat(64), d, r, v, 7);
        // Put non-zero weights in every tensor so every branch has active gradient flow
        for (i, w) in ckpt.w_up.iter_mut().enumerate() {
            *w = ((i as f32) * 0.37).sin() * 0.25;
        }
        for (i, b) in ckpt.b_down.iter_mut().enumerate() {
            *b = ((i as f32) * 0.5).cos() * 0.1;
        }
        for (i, b) in ckpt.b_up.iter_mut().enumerate() {
            *b = ((i as f32) * 0.7).sin() * 0.1;
        }
        for (i, b) in ckpt.delta_bias.iter_mut().enumerate() {
            *b = ((i as f32) * 0.9).cos() * 0.15;
        }

        let embed: Vec<f32> = (0..v * d)
            .map(|i| ((i as f32) * 0.41).sin() * 0.4)
            .collect();
        let out_bias: Vec<f32> = (0..v).map(|i| ((i as f32) * 0.23).cos() * 0.2).collect();
        let s1 = CachedTokenFeature {
            target_id: 5,
            h_norm: (0..d).map(|i| ((i as f32) * 0.6).sin()).collect(),
            weight: 1.5,
        };
        let s2 = CachedTokenFeature {
            target_id: 8,
            h_norm: (0..d).map(|i| ((i as f32) * 1.1).cos()).collect(),
            weight: 0.75,
        };
        let batch = [(&s1, false), (&s2, true)];

        let alpha = 0.85f32;
        let lambda_kl = 0.4f32;
        let mut grads = AdapterGrads::new(d, r, v);
        let mut sc = StepScratch::new(d, r, v);
        let _loss = accumulate_batch_loss_and_grads(
            &ckpt, &embed, &out_bias, &batch, alpha, lambda_kl, &mut grads, &mut sc,
        );

        let eps = 1e-3f32;
        let mut scratch_fd = StepScratch::new(d, r, v);
        let mut dummy_g = AdapterGrads::new(d, r, v);

        // Helper checking a parameter slice against centered finite difference
        let mut check = |ckpt_orig: &AdapterCheckpoint,
                         analytic: &[f32],
                         indices: &[usize],
                         getter: fn(&mut AdapterCheckpoint) -> &mut [f32]| {
            for &idx in indices {
                let mut plus = ckpt_orig.clone();
                getter(&mut plus)[idx] += eps;
                let lp = accumulate_batch_loss_and_grads(
                    &plus,
                    &embed,
                    &out_bias,
                    &batch,
                    alpha,
                    lambda_kl,
                    &mut dummy_g,
                    &mut scratch_fd,
                );
                let mut minus = ckpt_orig.clone();
                getter(&mut minus)[idx] -= eps;
                let lm = accumulate_batch_loss_and_grads(
                    &minus,
                    &embed,
                    &out_bias,
                    &batch,
                    alpha,
                    lambda_kl,
                    &mut dummy_g,
                    &mut scratch_fd,
                );
                let num = (lp - lm) / (2.0 * eps);
                let diff = (num - analytic[idx]).abs();
                assert!(
                    diff < 2e-3,
                    "gradient mismatch at idx={idx}: analytic={} numeric={} diff={diff}",
                    analytic[idx],
                    num
                );
            }
        };

        check(&ckpt, &grads.w_down, &[0, 5, 11, 23], |c| &mut c.w_down);
        check(&ckpt, &grads.b_down, &[0, 1, 2, 3], |c| &mut c.b_down);
        check(&ckpt, &grads.w_up, &[0, 7, 15, 22], |c| &mut c.w_up);
        check(&ckpt, &grads.b_up, &[0, 2, 5], |c| &mut c.b_up);
        check(&ckpt, &grads.delta_bias, &[0, 5, 8, 9], |c| {
            &mut c.delta_bias
        });
    }

    #[test]
    fn training_reduces_personal_loss_steadily() {
        let d = 16usize;
        let r = 8usize;
        let v = 32usize;
        let mut ckpt = AdapterCheckpoint::new_zero_identity("a".repeat(64), d, r, v, 42);
        let embed: Vec<f32> = (0..v * d)
            .map(|i| ((i as f32) * 0.29).sin() * 0.35)
            .collect();
        let out_bias = vec![0.0f32; v];
        let samples = vec![
            CachedTokenFeature {
                target_id: 7,
                h_norm: (0..d).map(|i| ((i as f32) * 0.3).sin()).collect(),
                weight: 2.0,
            },
            CachedTokenFeature {
                target_id: 19,
                h_norm: (0..d).map(|i| ((i as f32) * 0.8).cos()).collect(),
                weight: 1.5,
            },
        ];
        let cfg = AdapterTrainConfig {
            bottleneck_dim: r,
            steps: 60,
            batch_size: 2,
            learning_rate: 1e-2,
            lambda_kl: 0.1,
            ..Default::default()
        };
        let summary =
            train_personal_adapter(&mut ckpt, &embed, &out_bias, &samples, &[], &cfg).unwrap();
        assert_eq!(summary.steps_run, 60);
        assert!(
            summary.final_loss < summary.initial_loss * 0.6,
            "expected substantial loss drop: init={} final={}",
            summary.initial_loss,
            summary.final_loss
        );
    }
}
