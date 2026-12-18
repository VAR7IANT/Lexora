//! Pure-Rust, `#![forbid(unsafe_code)]`, fixed-operator `LXMD v1` model loader and
//! CPU inference engine supporting:
//! - Quantized INT8 per-row symmetric Tiny GRU Context LM (weight-tied, prefix-cached)
//! - Quantized INT8 per-row symmetric Tiny Causal Transformer Context LM
//! - Compact Word/Char Bigram & Association Table
//! - Multi-feature MLP / Linear Candidate Reranker
//! - SHA-256 integrity verification, strict bounds checking, and finite-value guards.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

const MAGIC: &[u8; 4] = b"LXMD";
const VERSION: u32 = 1;
const MAX_MODEL_BYTES: usize = 64 * 1024 * 1024; // 64 MiB hard cap
const MAX_VOCAB: usize = 65_536;
const MAX_DIM: usize = 4096;
const MAX_LAYERS: usize = 12;
const MAX_SEQ: usize = 512;
const MAX_SECTIONS: usize = 1024;
const MAX_UNIGRAMS: usize = 200_000;
const MAX_BIGRAMS: usize = 200_000;
const MAX_HOTWORDS: usize = 8_000;
const MAX_TOKEN_BYTES: usize = 256;
const MAX_ADAPTER_BOTTLENECK: usize = 256;

pub const MODEL_TYPE_GRU: u32 = 1;
pub const MODEL_TYPE_TRANSFORMER: u32 = 2;
pub const MODEL_TYPE_RERANKER: u32 = 3;
pub const MODEL_TYPE_BIGRAM: u32 = 4;
pub const MODEL_TYPE_BUNDLE: u32 = 5;
pub const MODEL_TYPE_PERSONAL_ADAPTER: u32 = 6;

const SEC_VOCAB: u32 = 1;
const SEC_TENSOR_F32: u32 = 2;
const SEC_TENSOR_I8_ROW: u32 = 3;
const SEC_BIGRAM_TABLE: u32 = 4;
const SEC_RERANKER_PARAMS: u32 = 5;
const SEC_METADATA_JSON: u32 = 6;
const SEC_HOTWORD_LEXICON: u32 = 7;

#[derive(Debug, Error)]
pub enum ModelError {
    #[error("model I/O error")]
    Io,
    #[error("model exceeds maximum allowed size")]
    TooLarge,
    #[error("model SHA-256 integrity check failed")]
    HashMismatch,
    #[error("invalid LXMD header or unsupported version")]
    InvalidHeader,
    #[error("corrupted or truncated LXMD section")]
    InvalidSection,
    #[error("non-finite weight detected in model")]
    NonFiniteWeight,
    #[error("missing required tensor: {0}")]
    MissingTensor(&'static str),
    #[error("personal adapter is incompatible with the loaded base model")]
    IncompatibleAdapter,
}

/// Metadata embedded inside a `MODEL_TYPE_PERSONAL_ADAPTER` LXMD v1 artifact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersonalAdapterMetadata {
    pub schema: String,
    pub base_model_sha256: String,
    pub alpha: f32,
    pub version: String,
    pub created_unix_sec: u64,
    pub archived_samples: u64,
    pub train_steps: u64,
    pub ema_decay: f32,
}

/// Lightweight bottleneck hidden-residual adapter + output bias delta that attaches to a
/// frozen `ContextGruModel` without modifying base weights or hurting latency.
///
/// Forward transform on normalized GRU hidden state `h_norm`:
/// `h' = h_norm + alpha * (W_up @ SiLU(W_down @ h_norm + b_down) + b_up)`
/// `logits = embed @ h' + (out_bias + alpha * delta_bias)`
#[derive(Clone, Debug)]
pub struct PersonalAdapter {
    pub base_model_sha256: String,
    pub alpha: f32,
    pub hidden_dim: usize,
    pub bottleneck_dim: usize,
    pub vocab_size: usize,
    pub w_down: MatrixI8,     // [bottleneck_dim, hidden_dim]
    pub b_down: Vec<f32>,     // [bottleneck_dim]
    pub w_up: MatrixI8,       // [hidden_dim, bottleneck_dim]
    pub b_up: Vec<f32>,       // [hidden_dim]
    pub delta_bias: Vec<f32>, // [vocab_size]
    pub metadata: PersonalAdapterMetadata,
}

impl PersonalAdapter {
    /// Applies the residual bottleneck transform in-place to `h_norm`.
    /// Guards every element with `is_finite()` so malformed values never corrupt base logits.
    pub fn apply_hidden_residual(&self, h_norm: &mut [f32]) {
        if h_norm.len() != self.hidden_dim || self.alpha == 0.0 || !self.alpha.is_finite() {
            return;
        }
        let mut z = vec![0.0f32; self.bottleneck_dim];
        self.w_down.matvec_add(h_norm, Some(&self.b_down), &mut z);
        for v in &mut z {
            let x = *v;
            *v = x * sigmoid(x);
        }
        let mut dh = vec![0.0f32; self.hidden_dim];
        self.w_up.matvec_add(&z, Some(&self.b_up), &mut dh);
        let alpha = self.alpha;
        for (dst, &delta) in h_norm.iter_mut().zip(dh.iter()) {
            let next = *dst + alpha * delta;
            if next.is_finite() {
                *dst = next;
            }
        }
    }
}

/// Verified model manifest stored in `models/manifests/*.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelManifest {
    pub model_id: String,
    pub version: String,
    pub architecture: String,
    pub quantization: String,
    pub sha256: String,
    pub file_bytes: u64,
    pub param_count: u64,
    pub dataset_version: String,
    pub git_sha: String,
    pub license: String,
}

/// Row-wise symmetric INT8 quantized matrix (`W[r, c] ≈ scales[r] * data[r * cols + c]`).
#[derive(Clone, Debug)]
pub struct MatrixI8 {
    pub rows: usize,
    pub cols: usize,
    pub scales: Vec<f32>,
    pub data: Vec<i8>,
}

impl MatrixI8 {
    pub fn from_f32(rows: usize, cols: usize, values: &[f32]) -> Result<Self, ModelError> {
        if values.len() != rows.saturating_mul(cols) {
            return Err(ModelError::InvalidSection);
        }
        let mut scales = Vec::with_capacity(rows);
        let mut data = Vec::with_capacity(values.len());
        for r in 0..rows {
            let row = &values[r * cols..(r + 1) * cols];
            let mut max_abs = 0.0f32;
            for &v in row {
                if !v.is_finite() {
                    return Err(ModelError::NonFiniteWeight);
                }
                max_abs = max_abs.max(v.abs());
            }
            let scale = if max_abs > 1e-12 {
                max_abs / 127.0
            } else {
                1.0
            };
            scales.push(scale);
            for &v in row {
                let q = (v / scale).round().clamp(-127.0, 127.0) as i8;
                data.push(q);
            }
        }
        Ok(Self {
            rows,
            cols,
            scales,
            data,
        })
    }

    #[inline]
    pub fn row_into(&self, row_idx: usize, out: &mut [f32]) {
        let scale = self.scales[row_idx];
        let base = row_idx * self.cols;
        let slice = &self.data[base..base + self.cols];
        for (dst, &q) in out.iter_mut().zip(slice.iter()) {
            *dst = (q as f32) * scale;
        }
    }

    /// Computes `out = W * x + bias` where `W` is `[rows, cols]` and `x` is `[cols]`.
    /// Quantizes activation `x` dynamically to `i8` once so inner loop is pure `i32` MACs,
    /// enabling fast LLVM SIMD auto-vectorization with `#![forbid(unsafe_code)]`.
    #[inline]
    pub fn matvec_add(&self, x: &[f32], bias: Option<&[f32]>, out: &mut [f32]) {
        let cols = self.cols;
        if cols == 0
            || cols > MAX_DIM
            || x.len() < cols
            || out.len() < self.rows
            || bias.is_some_and(|b| b.len() < self.rows)
        {
            for v in out.iter_mut().take(self.rows) {
                *v = 0.0;
            }
            return;
        }
        let mut x_max = 0.0f32;
        for &v in x.iter().take(cols) {
            if v.is_finite() {
                x_max = x_max.max(v.abs());
            }
        }
        if x_max <= 1e-12 {
            for (r, dst) in out.iter_mut().enumerate().take(self.rows) {
                *dst = bias.map_or(0.0, |bs| bs[r]);
            }
            return;
        }
        let x_scale = x_max / 127.0;
        let inv_x = 1.0 / x_scale;
        const STACK_DIM: usize = 768;
        let mut xq_stack = [0i32; STACK_DIM];
        let mut xq_heap: Vec<i32> = Vec::new();
        let xq_slice: &[i32] = if cols <= STACK_DIM {
            for (dst, &v) in xq_stack.iter_mut().zip(x.iter()).take(cols) {
                *dst = if v.is_finite() {
                    (v * inv_x).round().clamp(-127.0, 127.0) as i32
                } else {
                    0
                };
            }
            &xq_stack[..cols]
        } else {
            xq_heap.resize(cols, 0);
            for (dst, &v) in xq_heap.iter_mut().zip(x.iter()).take(cols) {
                *dst = if v.is_finite() {
                    (v * inv_x).round().clamp(-127.0, 127.0) as i32
                } else {
                    0
                };
            }
            &xq_heap[..cols]
        };

        let chunks = cols / 8;
        let rem_start = chunks * 8;
        let row_blocks = self.rows / 4;
        for rb in 0..row_blocks {
            let r0 = rb * 4;
            let row0 = &self.data[r0 * cols..(r0 + 1) * cols];
            let row1 = &self.data[(r0 + 1) * cols..(r0 + 2) * cols];
            let row2 = &self.data[(r0 + 2) * cols..(r0 + 3) * cols];
            let row3 = &self.data[(r0 + 3) * cols..(r0 + 4) * cols];
            let mut a0 = 0i32;
            let mut a1 = 0i32;
            let mut a2 = 0i32;
            let mut a3 = 0i32;
            for c in 0..chunks {
                let k = c * 8;
                let x0 = xq_slice[k];
                let x1 = xq_slice[k + 1];
                let x2 = xq_slice[k + 2];
                let x3 = xq_slice[k + 3];
                let x4 = xq_slice[k + 4];
                let x5 = xq_slice[k + 5];
                let x6 = xq_slice[k + 6];
                let x7 = xq_slice[k + 7];
                a0 += (row0[k] as i32) * x0
                    + (row0[k + 1] as i32) * x1
                    + (row0[k + 2] as i32) * x2
                    + (row0[k + 3] as i32) * x3
                    + (row0[k + 4] as i32) * x4
                    + (row0[k + 5] as i32) * x5
                    + (row0[k + 6] as i32) * x6
                    + (row0[k + 7] as i32) * x7;
                a1 += (row1[k] as i32) * x0
                    + (row1[k + 1] as i32) * x1
                    + (row1[k + 2] as i32) * x2
                    + (row1[k + 3] as i32) * x3
                    + (row1[k + 4] as i32) * x4
                    + (row1[k + 5] as i32) * x5
                    + (row1[k + 6] as i32) * x6
                    + (row1[k + 7] as i32) * x7;
                a2 += (row2[k] as i32) * x0
                    + (row2[k + 1] as i32) * x1
                    + (row2[k + 2] as i32) * x2
                    + (row2[k + 3] as i32) * x3
                    + (row2[k + 4] as i32) * x4
                    + (row2[k + 5] as i32) * x5
                    + (row2[k + 6] as i32) * x6
                    + (row2[k + 7] as i32) * x7;
                a3 += (row3[k] as i32) * x0
                    + (row3[k + 1] as i32) * x1
                    + (row3[k + 2] as i32) * x2
                    + (row3[k + 3] as i32) * x3
                    + (row3[k + 4] as i32) * x4
                    + (row3[k + 5] as i32) * x5
                    + (row3[k + 6] as i32) * x6
                    + (row3[k + 7] as i32) * x7;
            }
            for k in rem_start..cols {
                let xk = xq_slice[k];
                a0 += (row0[k] as i32) * xk;
                a1 += (row1[k] as i32) * xk;
                a2 += (row2[k] as i32) * xk;
                a3 += (row3[k] as i32) * xk;
            }
            if let Some(bs) = bias {
                out[r0] = (a0 as f32) * (self.scales[r0] * x_scale) + bs[r0];
                out[r0 + 1] = (a1 as f32) * (self.scales[r0 + 1] * x_scale) + bs[r0 + 1];
                out[r0 + 2] = (a2 as f32) * (self.scales[r0 + 2] * x_scale) + bs[r0 + 2];
                out[r0 + 3] = (a3 as f32) * (self.scales[r0 + 3] * x_scale) + bs[r0 + 3];
            } else {
                out[r0] = (a0 as f32) * (self.scales[r0] * x_scale);
                out[r0 + 1] = (a1 as f32) * (self.scales[r0 + 1] * x_scale);
                out[r0 + 2] = (a2 as f32) * (self.scales[r0 + 2] * x_scale);
                out[r0 + 3] = (a3 as f32) * (self.scales[r0 + 3] * x_scale);
            }
        }
        for r in (row_blocks * 4)..self.rows {
            let row = &self.data[r * cols..(r + 1) * cols];
            let mut acc = 0i32;
            for k in 0..cols {
                acc += (row[k] as i32) * xq_slice[k];
            }
            let b = bias.map_or(0.0, |bs| bs[r]);
            out[r] = (acc as f32) * (self.scales[r] * x_scale) + b;
        }
    }
}

#[derive(Clone, Debug)]
struct GruLayer {
    w_ih: MatrixI8, // [3*D, D]
    w_hh: MatrixI8, // [3*D, D]
    b_ih: Vec<f32>, // [3*D]
    b_hh: Vec<f32>, // [3*D]
}

#[derive(Clone, Debug)]
pub struct ContextGruModel {
    pub vocab: Vec<String>,
    pub char_to_id: HashMap<char, usize>,
    pub hidden_dim: usize,
    embed: MatrixI8, // [V, D] (weight-tied with output head)
    layers: Vec<GruLayer>,
    ln_weight: Option<Vec<f32>>,
    ln_bias: Option<Vec<f32>>,
    out_bias: Vec<f32>, // [V]
    adapter: Option<Box<PersonalAdapter>>,
    effective_out_bias: Option<Vec<f32>>,
}

#[derive(Clone, Debug)]
struct TransformerLayer {
    norm1_w: Vec<f32>,
    qkv: MatrixI8,    // [3*D, D]
    o_proj: MatrixI8, // [D, D]
    norm2_w: Vec<f32>,
    ff_w1: MatrixI8, // [ff, D]
    ff_w2: MatrixI8, // [D, ff]
}

#[derive(Clone, Debug)]
pub struct ContextTransformerModel {
    pub vocab: Vec<String>,
    pub char_to_id: HashMap<char, usize>,
    pub hidden_dim: usize,
    pub num_heads: usize,
    pub max_seq: usize,
    embed: MatrixI8,     // [V, D]
    pos_embed: Vec<f32>, // [max_seq * D]
    layers: Vec<TransformerLayer>,
    norm_f_w: Vec<f32>,
    out_bias: Vec<f32>, // [V]
}

/// Compact statistical word/char bigram & association table for fast backoff and next-word prediction.
#[derive(Clone, Debug, Default)]
pub struct BigramTable {
    /// `prev_word -> [(next_word, score)]` sorted descending by score.
    pub next_map: HashMap<String, Vec<(String, f32)>>,
    /// `word -> log_unigram_prob`
    pub unigram_logp: HashMap<String, f32>,
}

/// Lightweight 2-layer MLP or linear candidate reranker over normalized features.
#[derive(Clone, Debug)]
pub struct RerankerModel {
    pub num_features: usize,
    pub mean: Vec<f32>,
    pub std: Vec<f32>,
    pub w1: Vec<f32>, // [hidden * num_features]
    pub b1: Vec<f32>, // [hidden]
    pub w2: Vec<f32>, // [hidden]
    pub b2: f32,
}

impl RerankerModel {
    pub fn score(&self, features: &[f32]) -> f32 {
        if features.len() != self.num_features || self.b1.is_empty() {
            return 0.0;
        }
        let hidden = self.b1.len();
        let mut out = self.b2;
        for h in 0..hidden {
            let mut acc = self.b1[h];
            let row = &self.w1[h * self.num_features..(h + 1) * self.num_features];
            for j in 0..self.num_features {
                let s = self.std[j].max(1e-6);
                let xn = (features[j] - self.mean[j]) / s;
                acc += row[j] * xn;
            }
            // SiLU / ReLU smooth activation
            let act = if hidden == 1 { acc } else { acc.max(0.0) };
            out += self.w2[h] * act;
        }
        if out.is_finite() {
            out
        } else {
            0.0
        }
    }
}

/// Loaded offline intelligence model bundle (supports GRU, Transformer, Bigram, and Reranker).
#[derive(Clone, Debug)]
pub enum ContextLm {
    Gru(ContextGruModel),
    Transformer(ContextTransformerModel),
}

/// Dynamic cloud-learned hotword pinyin entry carried inside `MODEL_TYPE_PERSONAL_ADAPTER`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HotwordLexiconEntry {
    pub pinyin: String,
    pub text: String,
    pub weight: f32,
}

#[derive(Clone, Debug, Default)]
pub struct LoadedModelBundle {
    pub context_lm: Option<ContextLm>,
    pub bigram: BigramTable,
    pub personal_bigram: BigramTable,
    pub hotwords: Vec<HotwordLexiconEntry>,
    pub reranker: Option<RerankerModel>,
    pub personal_adapter: Option<PersonalAdapter>,
    pub metadata_json: Option<String>,
    pub sha256_hex: String,
    pub file_bytes: usize,
}

/// Cached GRU hidden state + output log-softmax denominator for a context string.
#[derive(Clone, Debug)]
pub struct PrefixCache {
    pub context_key: String,
    pub hidden_states: Vec<Vec<f32>>,
    pub base_logits: Vec<f32>,
    pub base_lse: f32,
}

/// Cached Causal Transformer per-layer KV tensors + output log-softmax denominator for a context string.
#[derive(Clone, Debug)]
pub struct TransformerPrefixCache {
    pub context_key: String,
    pub seq_len: usize,
    pub k_cache: Vec<Vec<Vec<f32>>>, // [num_layers][seq_len][d]
    pub v_cache: Vec<Vec<Vec<f32>>>, // [num_layers][seq_len][d]
    pub base_logits: Vec<f32>,
    pub base_lse: f32,
}

/// Architecture-agnostic cached prefix state for `ContextLm`.
#[derive(Clone, Debug)]
pub enum LmPrefixCache {
    Gru(PrefixCache),
    Transformer(TransformerPrefixCache),
}

impl LmPrefixCache {
    pub fn context_key(&self) -> &str {
        match self {
            Self::Gru(c) => &c.context_key,
            Self::Transformer(c) => &c.context_key,
        }
    }
}

impl ContextLm {
    pub fn encode_prefix(&self, context: &str) -> LmPrefixCache {
        match self {
            Self::Gru(g) => LmPrefixCache::Gru(g.encode_prefix(context)),
            Self::Transformer(t) => LmPrefixCache::Transformer(t.encode_prefix(context)),
        }
    }

    pub fn score_candidates(
        &self,
        prefix: &LmPrefixCache,
        candidates: &[&str],
        budget: Duration,
    ) -> Vec<f32> {
        match (self, prefix) {
            (Self::Gru(g), LmPrefixCache::Gru(c)) => g.score_candidates(c, candidates, budget),
            (Self::Transformer(t), LmPrefixCache::Transformer(c)) => {
                t.score_candidates_cached(c, candidates, budget)
            }
            _ => Vec::new(),
        }
    }

    pub fn predict_next_chars(&self, prefix: &LmPrefixCache, limit: usize) -> Vec<(String, f32)> {
        match (self, prefix) {
            (Self::Gru(g), LmPrefixCache::Gru(c)) => g.predict_next_chars(c, limit),
            (Self::Transformer(t), LmPrefixCache::Transformer(c)) => t.predict_next_chars(c, limit),
            _ => Vec::new(),
        }
    }
}

struct GruScratch {
    x: Vec<f32>,
    gi: Vec<f32>,
    gh: Vec<f32>,
}

impl GruScratch {
    fn new(d: usize) -> Self {
        Self {
            x: vec![0.0f32; d],
            gi: vec![0.0f32; 3 * d],
            gh: vec![0.0f32; 3 * d],
        }
    }
}

impl ContextGruModel {
    #[inline]
    fn token_id(&self, ch: char) -> usize {
        self.char_to_id.get(&ch).copied().unwrap_or(1) // 1 = <unk>
    }

    #[inline]
    pub fn hidden_dim(&self) -> usize {
        self.hidden_dim
    }

    #[inline]
    pub fn vocab_size(&self) -> usize {
        self.embed.rows
    }

    #[inline]
    pub fn out_bias(&self) -> &[f32] {
        &self.out_bias
    }

    #[inline]
    pub fn token_id_for_char(&self, ch: char) -> usize {
        self.token_id(ch)
    }

    /// Returns a row-major `[vocab_size * hidden_dim]` dequantized copy of the tied embedding
    /// matrix for offline frozen-base adapter training.
    pub fn dequantize_embed_f32(&self) -> Vec<f32> {
        let mut out = vec![0.0f32; self.embed.rows * self.embed.cols];
        for r in 0..self.embed.rows {
            let dst = &mut out[r * self.embed.cols..(r + 1) * self.embed.cols];
            self.embed.row_into(r, dst);
        }
        out
    }

    /// Normalizes a raw top-layer GRU hidden state identically to `compute_logits`.
    pub fn normalize_hidden(&self, last_h: &[f32]) -> Vec<f32> {
        let d = self.hidden_dim;
        let mut h_norm = last_h.to_vec();
        if let (Some(w), Some(b)) = (&self.ln_weight, &self.ln_bias) {
            let mean = h_norm.iter().sum::<f32>() / (d as f32);
            let var = h_norm.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / (d as f32);
            let inv_std = 1.0 / (var + 1e-5).sqrt();
            for i in 0..d {
                h_norm[i] = (h_norm[i] - mean) * inv_std * w[i] + b[i];
            }
        }
        h_norm
    }

    /// Runs `<bos>` followed by `chars` through the frozen GRU layers and returns the
    /// normalized top-layer hidden vector `h_norm` BEFORE each character position `0..=chars.len()`.
    /// Position `t` predicts `chars[t]`; position `chars.len()` predicts the next character after `chars`.
    pub fn encode_sequence_hidden_norms(&self, chars: &[char]) -> Vec<Vec<f32>> {
        let d = self.hidden_dim;
        let mut states: Vec<Vec<f32>> = (0..self.layers.len()).map(|_| vec![0.0f32; d]).collect();
        let mut sc = GruScratch::new(d);
        self.step_layers_scratch(2, &mut states, &mut sc); // <bos>
        let mut out = Vec::with_capacity(chars.len() + 1);
        out.push(self.normalize_hidden(states.last().unwrap()));
        for &ch in chars {
            self.step_layers_scratch(self.token_id(ch), &mut states, &mut sc);
            out.push(self.normalize_hidden(states.last().unwrap()));
        }
        out
    }

    /// Attaches a verified `PersonalAdapter`, binding its `base_model_sha256` and dimensions.
    /// Pre-merges `alpha * delta_bias` into `effective_out_bias` for zero-cost runtime bias shift.
    pub fn attach_adapter(
        &mut self,
        adapter: PersonalAdapter,
        base_sha256: &str,
    ) -> Result<(), ModelError> {
        if base_sha256.len() != 64
            || adapter.base_model_sha256.len() != 64
            || !constant_time_eq_ascii_lower(
                base_sha256.to_ascii_lowercase().as_bytes(),
                adapter.base_model_sha256.as_bytes(),
            )
            || adapter.hidden_dim != self.hidden_dim
            || adapter.vocab_size != self.embed.rows
            || !adapter.alpha.is_finite()
            || !(0.0..=2.0).contains(&adapter.alpha)
        {
            return Err(ModelError::IncompatibleAdapter);
        }
        let mut merged = self.out_bias.clone();
        if adapter.delta_bias.len() == merged.len() && adapter.alpha != 0.0 {
            for (dst, &db) in merged.iter_mut().zip(adapter.delta_bias.iter()) {
                let next = *dst + adapter.alpha * db;
                if next.is_finite() {
                    *dst = next;
                }
            }
        }
        self.effective_out_bias = Some(merged);
        self.adapter = Some(Box::new(adapter));
        Ok(())
    }

    pub fn detach_adapter(&mut self) {
        self.adapter = None;
        self.effective_out_bias = None;
    }

    pub fn adapter(&self) -> Option<&PersonalAdapter> {
        self.adapter.as_deref()
    }

    fn step_layers_scratch(&self, token_id: usize, states: &mut [Vec<f32>], sc: &mut GruScratch) {
        let d = self.hidden_dim;
        self.embed
            .row_into(token_id.min(self.embed.rows - 1), &mut sc.x);

        for (layer, h) in self.layers.iter().zip(states.iter_mut()) {
            layer.w_ih.matvec_add(&sc.x, Some(&layer.b_ih), &mut sc.gi);
            layer.w_hh.matvec_add(h, Some(&layer.b_hh), &mut sc.gh);
            for (i, hi) in h.iter_mut().enumerate().take(d) {
                let r = sigmoid(sc.gi[i] + sc.gh[i]);
                let z = sigmoid(sc.gi[d + i] + sc.gh[d + i]);
                let n = (sc.gi[2 * d + i] + r * sc.gh[2 * d + i]).tanh();
                let next_val = (1.0 - z) * n + z * *hi;
                *hi = next_val;
                sc.x[i] = next_val;
            }
        }
    }

    /// Runs a single forward pass over `chars`, returning cached hidden states BEFORE each position `pos`
    /// so long-sentence multi-window probes never re-encode the same left context repeatedly.
    pub fn encode_incremental_states(&self, chars: &[char], max_pos: usize) -> Vec<Vec<Vec<f32>>> {
        let d = self.hidden_dim;
        let mut states: Vec<Vec<f32>> = (0..self.layers.len()).map(|_| vec![0.0f32; d]).collect();
        let mut sc = GruScratch::new(d);
        self.step_layers_scratch(2, &mut states, &mut sc); // <bos>
        let limit = chars.len().min(max_pos);
        let mut snapshots = Vec::with_capacity(limit + 1);
        snapshots.push(states.clone());
        for &ch in &chars[..limit] {
            self.step_layers_scratch(self.token_id(ch), &mut states, &mut sc);
            snapshots.push(states.clone());
        }
        snapshots
    }

    /// Builds a `PrefixCache` directly from a pre-computed hidden state snapshot (zero prefix re-encoding).
    pub fn prefix_from_states(&self, states: Vec<Vec<f32>>) -> PrefixCache {
        let (base_logits, base_lse) = self.compute_logits(states.last().unwrap());
        PrefixCache {
            context_key: String::new(),
            hidden_states: states,
            base_logits,
            base_lse,
        }
    }

    fn compute_logits(&self, last_h: &[f32]) -> (Vec<f32>, f32) {
        let mut h_norm = self.normalize_hidden(last_h);
        if let Some(ad) = &self.adapter {
            ad.apply_hidden_residual(&mut h_norm);
        }
        let bias = self.effective_out_bias.as_deref().unwrap_or(&self.out_bias);
        let mut logits = vec![0.0f32; self.embed.rows];
        self.embed.matvec_add(&h_norm, Some(bias), &mut logits);
        let lse = logsumexp(&logits);
        (logits, lse)
    }

    /// Runs context prefix once and returns reusable prefix state + first-char log-prob distribution.
    pub fn encode_prefix(&self, context: &str) -> PrefixCache {
        let d = self.hidden_dim;
        let mut states: Vec<Vec<f32>> = (0..self.layers.len()).map(|_| vec![0.0f32; d]).collect();
        let mut sc = GruScratch::new(d);
        // Start with <bos> (id 2), then up to last 24 chars of short-term context
        self.step_layers_scratch(2, &mut states, &mut sc);
        let chars: Vec<char> = context.chars().collect();
        let start = chars.len().saturating_sub(24);
        for &ch in &chars[start..] {
            self.step_layers_scratch(self.token_id(ch), &mut states, &mut sc);
        }
        let (base_logits, base_lse) = self.compute_logits(states.last().unwrap());
        PrefixCache {
            context_key: context.to_owned(),
            hidden_states: states,
            base_logits,
            base_lse,
        }
    }

    /// Scores a batch of candidates `P(candidate | context)` with prefix-tree sharing and budget guard.
    /// Returns length-normalized average log-probability per character for each candidate.
    pub fn score_candidates(
        &self,
        prefix: &PrefixCache,
        candidates: &[&str],
        budget: Duration,
    ) -> Vec<f32> {
        let start = Instant::now();
        let mut scores = vec![0.0f32; candidates.len()];
        let mut sc = GruScratch::new(self.hidden_dim);
        // Share step-1 hidden state & logits for candidates sharing the same first character!
        type Step1Entry = (Vec<Vec<f32>>, Vec<f32>, f32);
        let mut step1_cache: HashMap<usize, Step1Entry> = HashMap::new();

        for (idx, &cand) in candidates.iter().enumerate() {
            if idx > 0 && start.elapsed() > budget {
                break;
            }
            let chars: Vec<char> = cand.chars().collect();
            if chars.is_empty() {
                continue;
            }
            let id0 = self.token_id(chars[0]);
            let mut total_lp = prefix.base_logits[id0] - prefix.base_lse;
            if chars.len() == 1 {
                scores[idx] = if total_lp.is_finite() { total_lp } else { 0.0 };
                continue;
            }

            // Advance 1 char (cached across homophones/phrases with identical first char)
            let (st1, l1, lse1) = step1_cache.entry(id0).or_insert_with(|| {
                let mut st1 = prefix.hidden_states.clone();
                self.step_layers_scratch(id0, &mut st1, &mut sc);
                let (l1, lse1) = self.compute_logits(st1.last().unwrap());
                (st1, l1, lse1)
            });
            let id1 = self.token_id(chars[1]);
            total_lp += l1[id1] - *lse1;

            if chars.len() > 2 {
                let mut st = st1.clone();
                self.step_layers_scratch(id1, &mut st, &mut sc);
                for &ch in &chars[2..chars.len().min(12)] {
                    let (lt, lset) = self.compute_logits(st.last().unwrap());
                    let id = self.token_id(ch);
                    total_lp += lt[id] - lset;
                    self.step_layers_scratch(id, &mut st, &mut sc);
                }
            }
            let denom = chars.len().min(12) as f32;
            let avg_lp = total_lp / denom;
            scores[idx] = if avg_lp.is_finite() { avg_lp } else { 0.0 };
        }
        scores
    }

    /// Generates top next-word / 2-char phrase predictions via beam search from the cached prefix.
    pub fn predict_next_chars(&self, prefix: &PrefixCache, limit: usize) -> Vec<(String, f32)> {
        if limit == 0 {
            return Vec::new();
        }
        let mut sc = GruScratch::new(self.hidden_dim);
        // Pick top-10 next CJK characters
        let mut top1: Vec<(usize, f32)> = prefix
            .base_logits
            .iter()
            .enumerate()
            .skip(4)
            .filter_map(|(id, &val)| {
                let tok = self.vocab.get(id)?;
                let ch = tok.chars().next()?;
                if tok.chars().count() == 1 && ('\u{4e00}'..='\u{9fff}').contains(&ch) {
                    Some((id, val - prefix.base_lse))
                } else {
                    None
                }
            })
            .collect();
        top1.sort_by(|a, b| b.1.total_cmp(&a.1));
        top1.truncate(10);

        let mut phrases: Vec<(String, f32)> = Vec::new();
        for &(id1, lp1) in &top1 {
            let mut st = prefix.hidden_states.clone();
            self.step_layers_scratch(id1, &mut st, &mut sc);
            let (l2, lse2) = self.compute_logits(st.last().unwrap());
            let mut best2: Vec<(usize, f32)> = l2
                .iter()
                .enumerate()
                .skip(4)
                .filter_map(|(id, &val)| {
                    let tok = self.vocab.get(id)?;
                    let ch = tok.chars().next()?;
                    if tok.chars().count() == 1 && ('\u{4e00}'..='\u{9fff}').contains(&ch) {
                        Some((id, val - lse2))
                    } else {
                        None
                    }
                })
                .collect();
            best2.sort_by(|a, b| b.1.total_cmp(&a.1));
            for &(id2, lp2) in best2.iter().take(2) {
                let text = format!("{}{}", self.vocab[id1], self.vocab[id2]);
                phrases.push((text, (lp1 + lp2) * 0.5));
            }
        }
        phrases.sort_by(|a, b| b.1.total_cmp(&a.1));
        phrases.truncate(limit);
        phrases
    }
}

impl ContextTransformerModel {
    #[inline]
    fn token_id(&self, ch: char) -> usize {
        self.char_to_id.get(&ch).copied().unwrap_or(1)
    }

    fn compute_logits(&self, hidden: &[f32]) -> (Vec<f32>, f32) {
        let last = rms_norm(hidden, &self.norm_f_w);
        let mut logits = vec![0.0f32; self.embed.rows];
        self.embed
            .matvec_add(&last, Some(&self.out_bias), &mut logits);
        let lse = logsumexp(&logits);
        (logits, lse)
    }

    /// Runs a single new token at position `pos` using and extending per-layer KV caches.
    fn step_one(
        &self,
        tid: usize,
        pos: usize,
        k_cache: &mut [Vec<Vec<f32>>],
        v_cache: &mut [Vec<Vec<f32>>],
    ) -> Vec<f32> {
        let d = self.hidden_dim;
        let head_dim = d / self.num_heads;
        let scale = 1.0 / (head_dim as f32).sqrt();
        let clamped_pos = pos.min(self.max_seq - 1);

        let mut x = vec![0.0f32; d];
        self.embed.row_into(tid.min(self.embed.rows - 1), &mut x);
        let pbase = clamped_pos * d;
        for (dst, &pe) in x.iter_mut().zip(&self.pos_embed[pbase..pbase + d]) {
            *dst += pe;
        }

        let mut qkv_buf = vec![0.0f32; 3 * d];
        let mut attn_out = vec![0.0f32; d];
        let mut proj = vec![0.0f32; d];
        for (l, layer) in self.layers.iter().enumerate() {
            let xn = rms_norm(&x, &layer.norm1_w);
            layer.qkv.matvec_add(&xn, None, &mut qkv_buf);
            let q = &qkv_buf[0..d];
            k_cache[l].push(qkv_buf[d..2 * d].to_vec());
            v_cache[l].push(qkv_buf[2 * d..3 * d].to_vec());

            let t_len = k_cache[l].len();
            attn_out.fill(0.0);
            for h in 0..self.num_heads {
                let h0 = h * head_dim;
                let mut weights = vec![0.0f32; t_len];
                let mut max_s = f32::NEG_INFINITY;
                for (t, kt_row) in k_cache[l].iter().enumerate() {
                    let kt = &kt_row[h0..h0 + head_dim];
                    let mut dot = 0.0f32;
                    for i in 0..head_dim {
                        dot += q[h0 + i] * kt[i];
                    }
                    let s = dot * scale;
                    weights[t] = s;
                    if s > max_s {
                        max_s = s;
                    }
                }
                let mut sum = 0.0f32;
                for w in &mut weights {
                    *w = (*w - max_s).exp();
                    sum += *w;
                }
                let inv = 1.0 / sum.max(1e-9);
                for (t, &w) in weights.iter().enumerate() {
                    let p = w * inv;
                    let vt = &v_cache[l][t][h0..h0 + head_dim];
                    for i in 0..head_dim {
                        attn_out[h0 + i] += p * vt[i];
                    }
                }
            }
            layer.o_proj.matvec_add(&attn_out, None, &mut proj);
            for i in 0..d {
                x[i] += proj[i];
            }

            let xn2 = rms_norm(&x, &layer.norm2_w);
            let ff = layer.ff_w1.rows;
            let mut h1 = vec![0.0f32; ff];
            let mut h2 = vec![0.0f32; d];
            layer.ff_w1.matvec_add(&xn2, None, &mut h1);
            for val in &mut h1 {
                *val = gelu(*val);
            }
            layer.ff_w2.matvec_add(&h1, None, &mut h2);
            for (dst, &delta) in x.iter_mut().zip(&h2) {
                *dst += delta;
            }
        }
        x
    }

    /// Encodes the context prefix once and caches per-layer KV tensors + base logits.
    pub fn encode_prefix(&self, context: &str) -> TransformerPrefixCache {
        let mut ctx_ids = vec![2usize]; // <bos>
        let chars: Vec<char> = context.chars().collect();
        let max_ctx = self.max_seq.saturating_sub(14).min(24);
        let cut = chars.len().saturating_sub(max_ctx);
        for &ch in &chars[cut..] {
            ctx_ids.push(self.token_id(ch));
        }
        let mut k_cache: Vec<Vec<Vec<f32>>> = (0..self.layers.len())
            .map(|_| Vec::with_capacity(ctx_ids.len() + 8))
            .collect();
        let mut v_cache: Vec<Vec<Vec<f32>>> = (0..self.layers.len())
            .map(|_| Vec::with_capacity(ctx_ids.len() + 8))
            .collect();

        let mut last_h = vec![0.0f32; self.hidden_dim];
        for (pos, &tid) in ctx_ids.iter().enumerate() {
            last_h = self.step_one(tid, pos, &mut k_cache, &mut v_cache);
        }
        let (base_logits, base_lse) = self.compute_logits(&last_h);
        TransformerPrefixCache {
            context_key: context.to_owned(),
            seq_len: ctx_ids.len(),
            k_cache,
            v_cache,
            base_logits,
            base_lse,
        }
    }

    /// Scores candidates using cached prefix KV tensors + step-1 prefix sharing (O(1) per char).
    pub fn score_candidates_cached(
        &self,
        prefix: &TransformerPrefixCache,
        candidates: &[&str],
        budget: Duration,
    ) -> Vec<f32> {
        let start = Instant::now();
        let mut scores = vec![0.0f32; candidates.len()];
        type Step1Tf = (Vec<Vec<Vec<f32>>>, Vec<Vec<Vec<f32>>>, Vec<f32>, f32);
        let mut step1_cache: HashMap<usize, Step1Tf> = HashMap::new();

        for (idx, &cand) in candidates.iter().enumerate() {
            if idx > 0 && start.elapsed() > budget {
                break;
            }
            let cchars: Vec<char> = cand.chars().collect();
            if cchars.is_empty() {
                continue;
            }
            let id0 = self.token_id(cchars[0]);
            let mut total_lp = prefix.base_logits[id0] - prefix.base_lse;
            if cchars.len() == 1 {
                scores[idx] = if total_lp.is_finite() { total_lp } else { 0.0 };
                continue;
            }

            let (kc1, vc1, l1, lse1) = step1_cache.entry(id0).or_insert_with(|| {
                let mut kc = prefix.k_cache.clone();
                let mut vc = prefix.v_cache.clone();
                let h1 = self.step_one(id0, prefix.seq_len, &mut kc, &mut vc);
                let (l1, lse1) = self.compute_logits(&h1);
                (kc, vc, l1, lse1)
            });
            let id1 = self.token_id(cchars[1]);
            total_lp += l1[id1] - *lse1;

            if cchars.len() > 2 {
                let mut kc = kc1.clone();
                let mut vc = vc1.clone();
                let mut pos = prefix.seq_len + 1;
                let mut h = self.step_one(id1, pos, &mut kc, &mut vc);
                pos += 1;
                for &ch in &cchars[2..cchars.len().min(12)] {
                    let (lt, lset) = self.compute_logits(&h);
                    let id = self.token_id(ch);
                    total_lp += lt[id] - lset;
                    if pos + 1 < self.max_seq {
                        h = self.step_one(id, pos, &mut kc, &mut vc);
                        pos += 1;
                    }
                }
            }
            let avg = total_lp / (cchars.len().min(12) as f32);
            scores[idx] = if avg.is_finite() { avg } else { 0.0 };
        }
        scores
    }

    pub fn score_candidates(
        &self,
        context: &str,
        candidates: &[&str],
        budget: Duration,
    ) -> Vec<f32> {
        let prefix = self.encode_prefix(context);
        self.score_candidates_cached(&prefix, candidates, budget)
    }

    /// Generates top next 2-char phrase predictions via beam search from the cached KV prefix.
    pub fn predict_next_chars(
        &self,
        prefix: &TransformerPrefixCache,
        limit: usize,
    ) -> Vec<(String, f32)> {
        if limit == 0 {
            return Vec::new();
        }
        let mut top1: Vec<(usize, f32)> = prefix
            .base_logits
            .iter()
            .enumerate()
            .skip(4)
            .filter_map(|(id, &val)| {
                let tok = self.vocab.get(id)?;
                let ch = tok.chars().next()?;
                if tok.chars().count() == 1 && ('\u{4e00}'..='\u{9fff}').contains(&ch) {
                    Some((id, val - prefix.base_lse))
                } else {
                    None
                }
            })
            .collect();
        top1.sort_by(|a, b| b.1.total_cmp(&a.1));
        top1.truncate(10);

        let mut phrases: Vec<(String, f32)> = Vec::new();
        for &(id1, lp1) in &top1 {
            let mut kc = prefix.k_cache.clone();
            let mut vc = prefix.v_cache.clone();
            let h1 = self.step_one(id1, prefix.seq_len, &mut kc, &mut vc);
            let (l2, lse2) = self.compute_logits(&h1);
            let mut best2: Vec<(usize, f32)> = l2
                .iter()
                .enumerate()
                .skip(4)
                .filter_map(|(id, &val)| {
                    let tok = self.vocab.get(id)?;
                    let ch = tok.chars().next()?;
                    if tok.chars().count() == 1 && ('\u{4e00}'..='\u{9fff}').contains(&ch) {
                        Some((id, val - lse2))
                    } else {
                        None
                    }
                })
                .collect();
            best2.sort_by(|a, b| b.1.total_cmp(&a.1));
            for &(id2, lp2) in best2.iter().take(2) {
                let text = format!("{}{}", self.vocab[id1], self.vocab[id2]);
                phrases.push((text, (lp1 + lp2) * 0.5));
            }
        }
        phrases.sort_by(|a, b| b.1.total_cmp(&a.1));
        phrases.truncate(limit);
        phrases
    }
}

impl LoadedModelBundle {
    /// Loads and validates an LXMD v1 binary model with **mandatory** 64-hex SHA-256 verification.
    /// Production and C ABI callers MUST use this method so tampered or unverified models cannot load.
    pub fn load_file_verified(path: &Path, expected_sha256: &str) -> Result<Self, ModelError> {
        let trimmed = expected_sha256.trim();
        if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ModelError::HashMismatch);
        }
        Self::load_file(path, Some(trimmed))
    }

    /// Loads and validates an LXMD v1 binary model from disk with optional SHA-256 verification.
    pub fn load_file(path: &Path, expected_sha256: Option<&str>) -> Result<Self, ModelError> {
        let meta = fs::metadata(path).map_err(|_| ModelError::Io)?;
        if meta.len() > MAX_MODEL_BYTES as u64 {
            return Err(ModelError::TooLarge);
        }
        let bytes = fs::read(path).map_err(|_| ModelError::Io)?;
        Self::from_bytes(&bytes, expected_sha256)
    }

    /// Parses and validates an LXMD v1 binary buffer with optional SHA-256 check.
    pub fn from_bytes(bytes: &[u8], expected_sha256: Option<&str>) -> Result<Self, ModelError> {
        if bytes.len() > MAX_MODEL_BYTES {
            return Err(ModelError::TooLarge);
        }
        if bytes.len() < 32 {
            return Err(ModelError::InvalidHeader);
        }
        let sha = sha256_hex(bytes);
        if let Some(expected) = expected_sha256 {
            let trimmed = expected.trim();
            if trimmed.len() != 64
                || !trimmed.bytes().all(|b| b.is_ascii_hexdigit())
                || !constant_time_eq_ascii_lower(sha.as_bytes(), trimmed.as_bytes())
            {
                return Err(ModelError::HashMismatch);
            }
        }
        if &bytes[0..4] != MAGIC {
            return Err(ModelError::InvalidHeader);
        }
        let version = read_u32(bytes, 4)?;
        if version != VERSION {
            return Err(ModelError::InvalidHeader);
        }
        let model_type = read_u32(bytes, 8)?;
        let _flags = read_u32(bytes, 12)?;
        let vocab_size = read_u32(bytes, 16)? as usize;
        let hidden_dim = read_u32(bytes, 20)? as usize;
        let num_layers = read_u32(bytes, 24)? as usize;
        let extra = read_u32(bytes, 28)? as usize;

        if vocab_size > MAX_VOCAB || hidden_dim > MAX_DIM || num_layers > MAX_LAYERS {
            return Err(ModelError::InvalidHeader);
        }

        let mut vocab: Vec<String> = Vec::new();
        let mut tensors_f32: HashMap<String, (Vec<usize>, Vec<f32>)> = HashMap::new();
        let mut tensors_i8: HashMap<String, MatrixI8> = HashMap::new();
        let mut bigram = BigramTable::default();
        let mut hotwords: Vec<HotwordLexiconEntry> = Vec::new();
        let mut reranker: Option<RerankerModel> = None;
        let mut metadata_json: Option<String> = None;

        let mut pos = 32usize;
        let mut section_count = 0usize;
        while pos < bytes.len() {
            section_count += 1;
            if section_count > MAX_SECTIONS {
                return Err(ModelError::InvalidSection);
            }
            let header_end = pos.checked_add(12).ok_or(ModelError::InvalidSection)?;
            if header_end > bytes.len() {
                return Err(ModelError::InvalidSection);
            }
            let sec_id = read_u32(bytes, pos)?;
            let sec_len_u64 = read_u64(bytes, pos + 4)?;
            let sec_len = usize::try_from(sec_len_u64).map_err(|_| ModelError::InvalidSection)?;
            pos = header_end;
            let payload_end = pos.checked_add(sec_len).ok_or(ModelError::InvalidSection)?;
            if payload_end > bytes.len() {
                return Err(ModelError::InvalidSection);
            }
            let payload = &bytes[pos..payload_end];
            pos = payload_end;

            match sec_id {
                SEC_VOCAB => {
                    vocab = parse_vocab(payload)?;
                }
                SEC_TENSOR_F32 => {
                    let (name, dims, data) = parse_tensor_f32(payload)?;
                    tensors_f32.insert(name, (dims, data));
                }
                SEC_TENSOR_I8_ROW => {
                    let (name, mat) = parse_tensor_i8(payload)?;
                    tensors_i8.insert(name, mat);
                }
                SEC_BIGRAM_TABLE => {
                    bigram = parse_bigram_table(payload)?;
                }
                SEC_RERANKER_PARAMS => {
                    reranker = Some(parse_reranker(payload)?);
                }
                SEC_METADATA_JSON => {
                    let s = std::str::from_utf8(payload).map_err(|_| ModelError::InvalidSection)?;
                    metadata_json = Some(s.to_owned());
                }
                SEC_HOTWORD_LEXICON => {
                    hotwords = parse_hotword_lexicon(payload)?;
                }
                _ => {} // Ignore unknown forward-compatible metadata sections safely
            }
        }

        let char_to_id: HashMap<char, usize> = vocab
            .iter()
            .enumerate()
            .filter_map(|(id, tok)| {
                let mut cs = tok.chars();
                let ch = cs.next()?;
                (cs.next().is_none()).then_some((ch, id))
            })
            .collect();

        let context_lm = match model_type {
            MODEL_TYPE_GRU | MODEL_TYPE_BUNDLE
                if tensors_i8.contains_key("embed") && tensors_i8.contains_key("gru.0.w_ih") =>
            {
                if hidden_dim == 0 || num_layers == 0 || vocab.len() < 4 {
                    return Err(ModelError::InvalidHeader);
                }
                let embed = tensors_i8
                    .remove("embed")
                    .ok_or(ModelError::MissingTensor("embed"))?;
                if embed.rows < vocab.len() || embed.rows < 4 || embed.cols != hidden_dim {
                    return Err(ModelError::InvalidSection);
                }
                let gate_dim = hidden_dim.checked_mul(3).ok_or(ModelError::InvalidHeader)?;
                let mut layers = Vec::with_capacity(num_layers);
                for l in 0..num_layers {
                    let w_ih = tensors_i8
                        .remove(&format!("gru.{l}.w_ih"))
                        .ok_or(ModelError::MissingTensor("gru.w_ih"))?;
                    let w_hh = tensors_i8
                        .remove(&format!("gru.{l}.w_hh"))
                        .ok_or(ModelError::MissingTensor("gru.w_hh"))?;
                    let b_ih = tensors_f32
                        .remove(&format!("gru.{l}.b_ih"))
                        .ok_or(ModelError::MissingTensor("gru.b_ih"))?
                        .1;
                    let b_hh = tensors_f32
                        .remove(&format!("gru.{l}.b_hh"))
                        .ok_or(ModelError::MissingTensor("gru.b_hh"))?
                        .1;
                    if w_ih.rows != gate_dim
                        || w_ih.cols != hidden_dim
                        || w_hh.rows != gate_dim
                        || w_hh.cols != hidden_dim
                        || b_ih.len() != gate_dim
                        || b_hh.len() != gate_dim
                    {
                        return Err(ModelError::InvalidSection);
                    }
                    layers.push(GruLayer {
                        w_ih,
                        w_hh,
                        b_ih,
                        b_hh,
                    });
                }
                let ln_weight = tensors_f32.remove("ln_f.weight").map(|(_, v)| v);
                let ln_bias = tensors_f32.remove("ln_f.bias").map(|(_, v)| v);
                if ln_weight.as_ref().is_some_and(|w| w.len() != hidden_dim)
                    || ln_bias.as_ref().is_some_and(|b| b.len() != hidden_dim)
                    || ln_weight.is_some() != ln_bias.is_some()
                {
                    return Err(ModelError::InvalidSection);
                }
                let out_bias = tensors_f32
                    .remove("out_bias")
                    .map(|(_, v)| v)
                    .unwrap_or_else(|| vec![0.0f32; embed.rows]);
                if out_bias.len() != embed.rows {
                    return Err(ModelError::InvalidSection);
                }
                Some(ContextLm::Gru(ContextGruModel {
                    vocab,
                    char_to_id,
                    hidden_dim,
                    embed,
                    layers,
                    ln_weight,
                    ln_bias,
                    out_bias,
                    adapter: None,
                    effective_out_bias: None,
                }))
            }
            MODEL_TYPE_TRANSFORMER | MODEL_TYPE_BUNDLE
                if tensors_i8.contains_key("embed") && tensors_i8.contains_key("tf.0.qkv") =>
            {
                if hidden_dim == 0 || num_layers == 0 || vocab.len() < 4 {
                    return Err(ModelError::InvalidHeader);
                }
                let embed = tensors_i8
                    .remove("embed")
                    .ok_or(ModelError::MissingTensor("embed"))?;
                if embed.rows < vocab.len() || embed.rows < 4 || embed.cols != hidden_dim {
                    return Err(ModelError::InvalidSection);
                }
                let (pos_dims, pos_embed) = tensors_f32
                    .remove("pos_embed")
                    .ok_or(ModelError::MissingTensor("pos_embed"))?;
                let max_seq = pos_dims.first().copied().unwrap_or(0);
                let expected_pos = max_seq
                    .checked_mul(hidden_dim)
                    .ok_or(ModelError::InvalidSection)?;
                if !(2..=MAX_SEQ).contains(&max_seq) || pos_embed.len() != expected_pos {
                    return Err(ModelError::InvalidSection);
                }
                let num_heads = extra.max(1);
                if !hidden_dim.is_multiple_of(num_heads) {
                    return Err(ModelError::InvalidHeader);
                }
                let qkv_rows = hidden_dim.checked_mul(3).ok_or(ModelError::InvalidHeader)?;
                let mut layers = Vec::with_capacity(num_layers);
                for l in 0..num_layers {
                    let norm1_w = tensors_f32
                        .remove(&format!("tf.{l}.norm1"))
                        .ok_or(ModelError::MissingTensor("tf.norm1"))?
                        .1;
                    let qkv = tensors_i8
                        .remove(&format!("tf.{l}.qkv"))
                        .ok_or(ModelError::MissingTensor("tf.qkv"))?;
                    let o_proj = tensors_i8
                        .remove(&format!("tf.{l}.o_proj"))
                        .ok_or(ModelError::MissingTensor("tf.o_proj"))?;
                    let norm2_w = tensors_f32
                        .remove(&format!("tf.{l}.norm2"))
                        .ok_or(ModelError::MissingTensor("tf.norm2"))?
                        .1;
                    let ff_w1 = tensors_i8
                        .remove(&format!("tf.{l}.ff_w1"))
                        .ok_or(ModelError::MissingTensor("tf.ff_w1"))?;
                    let ff_w2 = tensors_i8
                        .remove(&format!("tf.{l}.ff_w2"))
                        .ok_or(ModelError::MissingTensor("tf.ff_w2"))?;
                    if norm1_w.len() != hidden_dim
                        || qkv.rows != qkv_rows
                        || qkv.cols != hidden_dim
                        || o_proj.rows != hidden_dim
                        || o_proj.cols != hidden_dim
                        || norm2_w.len() != hidden_dim
                        || ff_w1.cols != hidden_dim
                        || ff_w1.rows == 0
                        || ff_w1.rows > MAX_DIM
                        || ff_w2.rows != hidden_dim
                        || ff_w2.cols != ff_w1.rows
                    {
                        return Err(ModelError::InvalidSection);
                    }
                    layers.push(TransformerLayer {
                        norm1_w,
                        qkv,
                        o_proj,
                        norm2_w,
                        ff_w1,
                        ff_w2,
                    });
                }
                let norm_f_w = tensors_f32
                    .remove("norm_f")
                    .ok_or(ModelError::MissingTensor("norm_f"))?
                    .1;
                if norm_f_w.len() != hidden_dim {
                    return Err(ModelError::InvalidSection);
                }
                let out_bias = tensors_f32
                    .remove("out_bias")
                    .map(|(_, v)| v)
                    .unwrap_or_else(|| vec![0.0f32; embed.rows]);
                if out_bias.len() != embed.rows {
                    return Err(ModelError::InvalidSection);
                }
                Some(ContextLm::Transformer(ContextTransformerModel {
                    vocab,
                    char_to_id,
                    hidden_dim,
                    num_heads,
                    max_seq,
                    embed,
                    pos_embed,
                    layers,
                    norm_f_w,
                    out_bias,
                }))
            }
            _ => None,
        };

        let personal_adapter = if model_type == MODEL_TYPE_PERSONAL_ADAPTER {
            let bottleneck_dim = extra;
            if hidden_dim == 0
                || vocab_size < 4
                || bottleneck_dim == 0
                || bottleneck_dim > MAX_ADAPTER_BOTTLENECK
            {
                return Err(ModelError::InvalidHeader);
            }
            let meta_str = metadata_json.as_deref().ok_or(ModelError::InvalidSection)?;
            let metadata: PersonalAdapterMetadata =
                serde_json::from_str(meta_str).map_err(|_| ModelError::InvalidSection)?;
            let base_sha = metadata.base_model_sha256.trim().to_ascii_lowercase();
            if base_sha.len() != 64
                || !base_sha.bytes().all(|b| b.is_ascii_hexdigit())
                || !metadata.alpha.is_finite()
                || !(0.0..=2.0).contains(&metadata.alpha)
            {
                return Err(ModelError::InvalidSection);
            }
            let w_down = tensors_i8
                .remove("adapter.w_down")
                .ok_or(ModelError::MissingTensor("adapter.w_down"))?;
            let w_up = tensors_i8
                .remove("adapter.w_up")
                .ok_or(ModelError::MissingTensor("adapter.w_up"))?;
            let b_down = tensors_f32
                .remove("adapter.b_down")
                .ok_or(ModelError::MissingTensor("adapter.b_down"))?
                .1;
            let b_up = tensors_f32
                .remove("adapter.b_up")
                .ok_or(ModelError::MissingTensor("adapter.b_up"))?
                .1;
            let delta_bias = tensors_f32
                .remove("adapter.delta_bias")
                .map(|(_, v)| v)
                .unwrap_or_else(|| vec![0.0f32; vocab_size]);

            if w_down.rows != bottleneck_dim
                || w_down.cols != hidden_dim
                || w_up.rows != hidden_dim
                || w_up.cols != bottleneck_dim
                || b_down.len() != bottleneck_dim
                || b_up.len() != hidden_dim
                || delta_bias.len() != vocab_size
            {
                return Err(ModelError::InvalidSection);
            }
            Some(PersonalAdapter {
                base_model_sha256: base_sha,
                alpha: metadata.alpha,
                hidden_dim,
                bottleneck_dim,
                vocab_size,
                w_down,
                b_down,
                w_up,
                b_up,
                delta_bias,
                metadata,
            })
        } else {
            None
        };

        Ok(Self {
            context_lm,
            bigram,
            personal_bigram: BigramTable::default(),
            hotwords,
            reranker,
            personal_adapter,
            metadata_json,
            sha256_hex: sha,
            file_bytes: bytes.len(),
        })
    }

    /// Attaches a parsed `MODEL_TYPE_PERSONAL_ADAPTER` bundle onto this loaded base bundle.
    /// Verifies `base_model_sha256` and dimensions before mutating state; rejects mismatches cleanly.
    pub fn attach_personal_adapter(
        &mut self,
        adapter_bundle: LoadedModelBundle,
    ) -> Result<(), ModelError> {
        let Some(adapter) = adapter_bundle.personal_adapter else {
            return Err(ModelError::IncompatibleAdapter);
        };
        match self.context_lm.as_mut() {
            Some(ContextLm::Gru(gru)) => {
                gru.attach_adapter(adapter.clone(), &self.sha256_hex)?;
            }
            _ => return Err(ModelError::IncompatibleAdapter),
        }
        self.personal_adapter = Some(adapter);
        self.personal_bigram = adapter_bundle.bigram;
        self.hotwords = adapter_bundle.hotwords;
        Ok(())
    }

    /// Detaches any active personal adapter and personal archived bigrams, restoring pure base behavior.
    pub fn detach_personal_adapter(&mut self) {
        if let Some(ContextLm::Gru(gru)) = self.context_lm.as_mut() {
            gru.detach_adapter();
        }
        self.personal_adapter = None;
        self.personal_bigram = BigramTable::default();
        self.hotwords.clear();
    }

    /// Looks up the combined bigram score for `(prev, cand)`, giving personal archived bigrams
    /// precedence / additive boost over the static base table.
    pub fn effective_bigram_score(&self, prev: &str, cand: &str) -> f32 {
        let base_sc = self
            .bigram
            .next_map
            .get(prev)
            .and_then(|nexts| nexts.iter().find(|(w, _)| w == cand).map(|(_, s)| *s))
            .unwrap_or(0.0);
        let personal_sc = self
            .personal_bigram
            .next_map
            .get(prev)
            .and_then(|nexts| nexts.iter().find(|(w, _)| w == cand).map(|(_, s)| *s))
            .unwrap_or(0.0);
        if personal_sc > 0.0 {
            base_sc.max(personal_sc) + 0.35 * base_sc.min(personal_sc)
        } else {
            base_sc
        }
    }
}

/// Encodes a `MODEL_TYPE_PERSONAL_ADAPTER` artifact into deterministic LXMD v1 binary bytes.
#[allow(clippy::too_many_arguments)]
pub fn encode_personal_adapter_lxmd(
    hidden_dim: usize,
    bottleneck_dim: usize,
    vocab_size: usize,
    w_down_f32: &[f32],
    b_down: &[f32],
    w_up_f32: &[f32],
    b_up: &[f32],
    delta_bias: &[f32],
    personal_unigrams: &[(String, f32)],
    personal_bigrams: &[(String, String, f32)],
    metadata: &PersonalAdapterMetadata,
) -> Result<Vec<u8>, ModelError> {
    encode_personal_adapter_lxmd_with_hotwords(
        hidden_dim,
        bottleneck_dim,
        vocab_size,
        w_down_f32,
        b_down,
        w_up_f32,
        b_up,
        delta_bias,
        personal_unigrams,
        personal_bigrams,
        &[],
        metadata,
    )
}

/// Encodes a `MODEL_TYPE_PERSONAL_ADAPTER` artifact including a dynamic cloud hotword lexicon.
#[allow(clippy::too_many_arguments)]
pub fn encode_personal_adapter_lxmd_with_hotwords(
    hidden_dim: usize,
    bottleneck_dim: usize,
    vocab_size: usize,
    w_down_f32: &[f32],
    b_down: &[f32],
    w_up_f32: &[f32],
    b_up: &[f32],
    delta_bias: &[f32],
    personal_unigrams: &[(String, f32)],
    personal_bigrams: &[(String, String, f32)],
    hotwords: &[HotwordLexiconEntry],
    metadata: &PersonalAdapterMetadata,
) -> Result<Vec<u8>, ModelError> {
    if hidden_dim == 0
        || hidden_dim > MAX_DIM
        || bottleneck_dim == 0
        || bottleneck_dim > MAX_ADAPTER_BOTTLENECK
        || !(4..=MAX_VOCAB).contains(&vocab_size)
        || b_down.len() != bottleneck_dim
        || b_up.len() != hidden_dim
        || delta_bias.len() != vocab_size
        || !metadata.alpha.is_finite()
        || !(0.0..=2.0).contains(&metadata.alpha)
    {
        return Err(ModelError::InvalidHeader);
    }
    let w_down = MatrixI8::from_f32(bottleneck_dim, hidden_dim, w_down_f32)?;
    let w_up = MatrixI8::from_f32(hidden_dim, bottleneck_dim, w_up_f32)?;

    let mut out = Vec::with_capacity(256 * 1024);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&MODEL_TYPE_PERSONAL_ADAPTER.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // bit 0: INT8 per-row quantization
    out.extend_from_slice(&(vocab_size as u32).to_le_bytes());
    out.extend_from_slice(&(hidden_dim as u32).to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // num_layers
    out.extend_from_slice(&(bottleneck_dim as u32).to_le_bytes()); // extra = bottleneck_dim

    write_section_i8(&mut out, "adapter.w_down", &w_down);
    write_section_i8(&mut out, "adapter.w_up", &w_up);
    write_section_f32(&mut out, "adapter.b_down", &[bottleneck_dim], b_down)?;
    write_section_f32(&mut out, "adapter.b_up", &[hidden_dim], b_up)?;
    write_section_f32(&mut out, "adapter.delta_bias", &[vocab_size], delta_bias)?;

    if !personal_unigrams.is_empty() || !personal_bigrams.is_empty() {
        write_section_bigram(&mut out, personal_unigrams, personal_bigrams)?;
    }

    if !hotwords.is_empty() {
        write_section_hotwords(&mut out, hotwords)?;
    }

    let meta_bytes = serde_json::to_vec(metadata).map_err(|_| ModelError::InvalidSection)?;
    write_section(&mut out, SEC_METADATA_JSON, &meta_bytes);
    if out.len() > MAX_MODEL_BYTES {
        return Err(ModelError::TooLarge);
    }
    Ok(out)
}

fn write_section(buf: &mut Vec<u8>, sec_id: u32, payload: &[u8]) {
    buf.extend_from_slice(&sec_id.to_le_bytes());
    buf.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    buf.extend_from_slice(payload);
}

fn write_section_i8(buf: &mut Vec<u8>, name: &str, mat: &MatrixI8) {
    let nb = name.as_bytes();
    let mut p = Vec::with_capacity(2 + nb.len() + 8 + mat.scales.len() * 4 + mat.data.len());
    p.extend_from_slice(&(nb.len() as u16).to_le_bytes());
    p.extend_from_slice(nb);
    p.extend_from_slice(&(mat.rows as u32).to_le_bytes());
    p.extend_from_slice(&(mat.cols as u32).to_le_bytes());
    for &s in &mat.scales {
        p.extend_from_slice(&s.to_le_bytes());
    }
    for &q in &mat.data {
        p.push(q as u8);
    }
    write_section(buf, SEC_TENSOR_I8_ROW, &p);
}

fn write_section_f32(
    buf: &mut Vec<u8>,
    name: &str,
    dims: &[usize],
    values: &[f32],
) -> Result<(), ModelError> {
    if values.iter().any(|v| !v.is_finite()) {
        return Err(ModelError::NonFiniteWeight);
    }
    let nb = name.as_bytes();
    let mut p = Vec::with_capacity(2 + nb.len() + 1 + dims.len() * 4 + values.len() * 4);
    p.extend_from_slice(&(nb.len() as u16).to_le_bytes());
    p.extend_from_slice(nb);
    p.push(dims.len() as u8);
    for &d in dims {
        p.extend_from_slice(&(d as u32).to_le_bytes());
    }
    for &v in values {
        p.extend_from_slice(&v.to_le_bytes());
    }
    write_section(buf, SEC_TENSOR_F32, &p);
    Ok(())
}

fn write_section_bigram(
    buf: &mut Vec<u8>,
    unigrams: &[(String, f32)],
    bigrams: &[(String, String, f32)],
) -> Result<(), ModelError> {
    if unigrams.len() > MAX_UNIGRAMS || bigrams.len() > MAX_BIGRAMS {
        return Err(ModelError::InvalidSection);
    }
    let mut p = Vec::with_capacity(8 + unigrams.len() * 16 + bigrams.len() * 24);
    p.extend_from_slice(&(unigrams.len() as u32).to_le_bytes());
    p.extend_from_slice(&(bigrams.len() as u32).to_le_bytes());
    for (w, lp) in unigrams {
        if !lp.is_finite() || w.len() > MAX_TOKEN_BYTES {
            return Err(ModelError::InvalidSection);
        }
        let wb = w.as_bytes();
        p.extend_from_slice(&(wb.len() as u16).to_le_bytes());
        p.extend_from_slice(wb);
        p.extend_from_slice(&lp.to_le_bytes());
    }
    for (prev, next, sc) in bigrams {
        if !sc.is_finite() || prev.len() > MAX_TOKEN_BYTES || next.len() > MAX_TOKEN_BYTES {
            return Err(ModelError::InvalidSection);
        }
        let pb = prev.as_bytes();
        let nb = next.as_bytes();
        p.extend_from_slice(&(pb.len() as u16).to_le_bytes());
        p.extend_from_slice(pb);
        p.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        p.extend_from_slice(nb);
        p.extend_from_slice(&sc.to_le_bytes());
    }
    write_section(buf, SEC_BIGRAM_TABLE, &p);
    Ok(())
}

fn write_section_hotwords(
    buf: &mut Vec<u8>,
    hotwords: &[HotwordLexiconEntry],
) -> Result<(), ModelError> {
    if hotwords.len() > MAX_HOTWORDS {
        return Err(ModelError::InvalidSection);
    }
    let mut p = Vec::with_capacity(4 + hotwords.len() * 24);
    p.extend_from_slice(&(hotwords.len() as u32).to_le_bytes());
    for entry in hotwords {
        let pb = entry.pinyin.as_bytes();
        let tb = entry.text.as_bytes();
        if pb.is_empty()
            || pb.len() > MAX_TOKEN_BYTES
            || tb.is_empty()
            || tb.len() > MAX_TOKEN_BYTES
            || !entry.weight.is_finite()
            || entry.weight < 0.0
        {
            return Err(ModelError::InvalidSection);
        }
        p.extend_from_slice(&(pb.len() as u16).to_le_bytes());
        p.extend_from_slice(pb);
        p.extend_from_slice(&(tb.len() as u16).to_le_bytes());
        p.extend_from_slice(tb);
        p.extend_from_slice(&entry.weight.to_le_bytes());
    }
    write_section(buf, SEC_HOTWORD_LEXICON, &p);
    Ok(())
}

fn constant_time_eq_ascii_lower(a_lower: &[u8], b_any_case: &[u8]) -> bool {
    if a_lower.len() != b_any_case.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a_lower.iter().zip(b_any_case.iter()) {
        diff |= x ^ y.to_ascii_lowercase();
    }
    diff == 0
}

/// Computes lowercase hex SHA-256 for a file bounded by `MAX_MODEL_BYTES`.
pub fn compute_file_sha256(path: &Path) -> Result<String, ModelError> {
    let meta = fs::metadata(path).map_err(|_| ModelError::Io)?;
    if meta.len() > MAX_MODEL_BYTES as u64 {
        return Err(ModelError::TooLarge);
    }
    let bytes = fs::read(path).map_err(|_| ModelError::Io)?;
    Ok(sha256_hex(&bytes))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn read_u16(b: &[u8], off: usize) -> Result<u16, ModelError> {
    let end = off.checked_add(2).ok_or(ModelError::InvalidSection)?;
    let arr: [u8; 2] = b
        .get(off..end)
        .ok_or(ModelError::InvalidSection)?
        .try_into()
        .map_err(|_| ModelError::InvalidSection)?;
    Ok(u16::from_le_bytes(arr))
}

fn read_u32(b: &[u8], off: usize) -> Result<u32, ModelError> {
    let end = off.checked_add(4).ok_or(ModelError::InvalidSection)?;
    let arr: [u8; 4] = b
        .get(off..end)
        .ok_or(ModelError::InvalidSection)?
        .try_into()
        .map_err(|_| ModelError::InvalidSection)?;
    Ok(u32::from_le_bytes(arr))
}

fn read_u64(b: &[u8], off: usize) -> Result<u64, ModelError> {
    let end = off.checked_add(8).ok_or(ModelError::InvalidSection)?;
    let arr: [u8; 8] = b
        .get(off..end)
        .ok_or(ModelError::InvalidSection)?
        .try_into()
        .map_err(|_| ModelError::InvalidSection)?;
    Ok(u64::from_le_bytes(arr))
}

fn read_f32(b: &[u8], off: usize) -> Result<f32, ModelError> {
    let end = off.checked_add(4).ok_or(ModelError::InvalidSection)?;
    let arr: [u8; 4] = b
        .get(off..end)
        .ok_or(ModelError::InvalidSection)?
        .try_into()
        .map_err(|_| ModelError::InvalidSection)?;
    let v = f32::from_le_bytes(arr);
    if !v.is_finite() {
        return Err(ModelError::NonFiniteWeight);
    }
    Ok(v)
}

fn parse_vocab(p: &[u8]) -> Result<Vec<String>, ModelError> {
    let count = read_u32(p, 0)? as usize;
    let min_bytes = count.checked_mul(2).ok_or(ModelError::InvalidSection)?;
    if count > MAX_VOCAB || p.len().saturating_sub(4) < min_bytes {
        return Err(ModelError::InvalidSection);
    }
    let mut out = Vec::with_capacity(count);
    let mut off = 4usize;
    for _ in 0..count {
        let len = read_u16(p, off)? as usize;
        if len > MAX_TOKEN_BYTES {
            return Err(ModelError::InvalidSection);
        }
        off = off.checked_add(2).ok_or(ModelError::InvalidSection)?;
        let end = off.checked_add(len).ok_or(ModelError::InvalidSection)?;
        let slice = p.get(off..end).ok_or(ModelError::InvalidSection)?;
        off = end;
        let s = std::str::from_utf8(slice).map_err(|_| ModelError::InvalidSection)?;
        out.push(s.to_owned());
    }
    Ok(out)
}

fn parse_tensor_f32(p: &[u8]) -> Result<(String, Vec<usize>, Vec<f32>), ModelError> {
    let name_len = read_u16(p, 0)? as usize;
    if name_len == 0 || name_len > MAX_TOKEN_BYTES {
        return Err(ModelError::InvalidSection);
    }
    let name_end = 2usize
        .checked_add(name_len)
        .ok_or(ModelError::InvalidSection)?;
    let name = std::str::from_utf8(p.get(2..name_end).ok_or(ModelError::InvalidSection)?)
        .map_err(|_| ModelError::InvalidSection)?
        .to_owned();
    let mut off = name_end;
    let ndim = *p.get(off).ok_or(ModelError::InvalidSection)? as usize;
    if ndim == 0 || ndim > 4 {
        return Err(ModelError::InvalidSection);
    }
    off = off.checked_add(1).ok_or(ModelError::InvalidSection)?;
    let mut dims = Vec::with_capacity(ndim);
    let mut elems = 1usize;
    for _ in 0..ndim {
        let d = read_u32(p, off)? as usize;
        off = off.checked_add(4).ok_or(ModelError::InvalidSection)?;
        dims.push(d);
        elems = elems.checked_mul(d).ok_or(ModelError::InvalidSection)?;
    }
    let data_bytes = elems.checked_mul(4).ok_or(ModelError::InvalidSection)?;
    let end = off
        .checked_add(data_bytes)
        .ok_or(ModelError::InvalidSection)?;
    if end > p.len() {
        return Err(ModelError::InvalidSection);
    }
    let mut data = Vec::with_capacity(elems);
    for _ in 0..elems {
        data.push(read_f32(p, off)?);
        off += 4;
    }
    Ok((name, dims, data))
}

fn parse_tensor_i8(p: &[u8]) -> Result<(String, MatrixI8), ModelError> {
    let name_len = read_u16(p, 0)? as usize;
    if name_len == 0 || name_len > MAX_TOKEN_BYTES {
        return Err(ModelError::InvalidSection);
    }
    let name_end = 2usize
        .checked_add(name_len)
        .ok_or(ModelError::InvalidSection)?;
    let name = std::str::from_utf8(p.get(2..name_end).ok_or(ModelError::InvalidSection)?)
        .map_err(|_| ModelError::InvalidSection)?
        .to_owned();
    let mut off = name_end;
    let rows = read_u32(p, off)? as usize;
    let cols = read_u32(p, off.checked_add(4).ok_or(ModelError::InvalidSection)?)? as usize;
    off = off.checked_add(8).ok_or(ModelError::InvalidSection)?;
    if rows == 0 || cols == 0 || rows > MAX_VOCAB || cols > MAX_DIM {
        return Err(ModelError::InvalidSection);
    }
    let elems = rows.checked_mul(cols).ok_or(ModelError::InvalidSection)?;
    let scales_bytes = rows.checked_mul(4).ok_or(ModelError::InvalidSection)?;
    let data_start = off
        .checked_add(scales_bytes)
        .ok_or(ModelError::InvalidSection)?;
    let data_end = data_start
        .checked_add(elems)
        .ok_or(ModelError::InvalidSection)?;
    if data_end > p.len() {
        return Err(ModelError::InvalidSection);
    }
    let mut scales = Vec::with_capacity(rows);
    for _ in 0..rows {
        let s = read_f32(p, off)?;
        if s < 0.0 {
            return Err(ModelError::InvalidSection);
        }
        scales.push(s);
        off += 4;
    }
    let raw = p
        .get(data_start..data_end)
        .ok_or(ModelError::InvalidSection)?;
    let data: Vec<i8> = raw.iter().map(|&b| b as i8).collect();
    Ok((
        name,
        MatrixI8 {
            rows,
            cols,
            scales,
            data,
        },
    ))
}

fn parse_bigram_table(p: &[u8]) -> Result<BigramTable, ModelError> {
    let uni_count = read_u32(p, 0)? as usize;
    let bi_count = read_u32(p, 4)? as usize;
    if uni_count > MAX_UNIGRAMS || bi_count > MAX_BIGRAMS {
        return Err(ModelError::InvalidSection);
    }
    let min_uni = uni_count.checked_mul(6).ok_or(ModelError::InvalidSection)?;
    let min_bi = bi_count.checked_mul(8).ok_or(ModelError::InvalidSection)?;
    let min_total = 8usize
        .checked_add(min_uni)
        .and_then(|v| v.checked_add(min_bi))
        .ok_or(ModelError::InvalidSection)?;
    if p.len() < min_total {
        return Err(ModelError::InvalidSection);
    }
    let mut off = 8usize;
    let mut table = BigramTable::default();
    for _ in 0..uni_count {
        let len = read_u16(p, off)? as usize;
        if len > MAX_TOKEN_BYTES {
            return Err(ModelError::InvalidSection);
        }
        off = off.checked_add(2).ok_or(ModelError::InvalidSection)?;
        let end = off.checked_add(len).ok_or(ModelError::InvalidSection)?;
        let w = std::str::from_utf8(p.get(off..end).ok_or(ModelError::InvalidSection)?)
            .map_err(|_| ModelError::InvalidSection)?
            .to_owned();
        off = end;
        let lp = read_f32(p, off)?;
        off = off.checked_add(4).ok_or(ModelError::InvalidSection)?;
        table.unigram_logp.insert(w, lp);
    }
    for _ in 0..bi_count {
        let l1 = read_u16(p, off)? as usize;
        if l1 > MAX_TOKEN_BYTES {
            return Err(ModelError::InvalidSection);
        }
        off = off.checked_add(2).ok_or(ModelError::InvalidSection)?;
        let end1 = off.checked_add(l1).ok_or(ModelError::InvalidSection)?;
        let prev = std::str::from_utf8(p.get(off..end1).ok_or(ModelError::InvalidSection)?)
            .map_err(|_| ModelError::InvalidSection)?
            .to_owned();
        off = end1;
        let l2 = read_u16(p, off)? as usize;
        if l2 > MAX_TOKEN_BYTES {
            return Err(ModelError::InvalidSection);
        }
        off = off.checked_add(2).ok_or(ModelError::InvalidSection)?;
        let end2 = off.checked_add(l2).ok_or(ModelError::InvalidSection)?;
        let next = std::str::from_utf8(p.get(off..end2).ok_or(ModelError::InvalidSection)?)
            .map_err(|_| ModelError::InvalidSection)?
            .to_owned();
        off = end2;
        let score = read_f32(p, off)?;
        off = off.checked_add(4).ok_or(ModelError::InvalidSection)?;
        table.next_map.entry(prev).or_default().push((next, score));
    }
    for list in table.next_map.values_mut() {
        list.sort_by(|a, b| b.1.total_cmp(&a.1));
    }
    Ok(table)
}

fn parse_hotword_lexicon(p: &[u8]) -> Result<Vec<HotwordLexiconEntry>, ModelError> {
    let count = read_u32(p, 0)? as usize;
    if count > MAX_HOTWORDS {
        return Err(ModelError::InvalidSection);
    }
    let min_bytes = count.checked_mul(10).ok_or(ModelError::InvalidSection)?;
    if p.len() < 4usize.saturating_add(min_bytes) {
        return Err(ModelError::InvalidSection);
    }
    let mut off = 4usize;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let lp = read_u16(p, off)? as usize;
        if lp == 0 || lp > MAX_TOKEN_BYTES {
            return Err(ModelError::InvalidSection);
        }
        off = off.checked_add(2).ok_or(ModelError::InvalidSection)?;
        let end_p = off.checked_add(lp).ok_or(ModelError::InvalidSection)?;
        let pinyin = std::str::from_utf8(p.get(off..end_p).ok_or(ModelError::InvalidSection)?)
            .map_err(|_| ModelError::InvalidSection)?
            .to_owned();
        off = end_p;

        let lt = read_u16(p, off)? as usize;
        if lt == 0 || lt > MAX_TOKEN_BYTES {
            return Err(ModelError::InvalidSection);
        }
        off = off.checked_add(2).ok_or(ModelError::InvalidSection)?;
        let end_t = off.checked_add(lt).ok_or(ModelError::InvalidSection)?;
        let text = std::str::from_utf8(p.get(off..end_t).ok_or(ModelError::InvalidSection)?)
            .map_err(|_| ModelError::InvalidSection)?
            .to_owned();
        off = end_t;

        let weight = read_f32(p, off)?;
        if !weight.is_finite() || weight < 0.0 {
            return Err(ModelError::InvalidSection);
        }
        off = off.checked_add(4).ok_or(ModelError::InvalidSection)?;
        out.push(HotwordLexiconEntry {
            pinyin,
            text,
            weight,
        });
    }
    if off != p.len() {
        return Err(ModelError::InvalidSection);
    }
    Ok(out)
}

fn parse_reranker(p: &[u8]) -> Result<RerankerModel, ModelError> {
    let num_features = read_u32(p, 0)? as usize;
    let hidden = read_u32(p, 4)? as usize;
    if num_features == 0 || num_features > 128 || hidden == 0 || hidden > 256 {
        return Err(ModelError::InvalidSection);
    }
    let total_floats = 2 * num_features + hidden * num_features + 2 * hidden + 1;
    let need_bytes = 8 + total_floats * 4;
    if p.len() < need_bytes {
        return Err(ModelError::InvalidSection);
    }
    let mut off = 8;
    let read_vec = |len: usize, off: &mut usize| -> Result<Vec<f32>, ModelError> {
        let mut v = Vec::with_capacity(len);
        for _ in 0..len {
            v.push(read_f32(p, *off)?);
            *off += 4;
        }
        Ok(v)
    };
    let mean = read_vec(num_features, &mut off)?;
    let std = read_vec(num_features, &mut off)?;
    if std.iter().any(|&s| s <= 0.0) {
        return Err(ModelError::InvalidSection);
    }
    let w1 = read_vec(hidden * num_features, &mut off)?;
    let b1 = read_vec(hidden, &mut off)?;
    let w2 = read_vec(hidden, &mut off)?;
    let b2 = read_f32(p, off)?;
    Ok(RerankerModel {
        num_features,
        mean,
        std,
        w1,
        b1,
        w2,
        b2,
    })
}

#[inline]
fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

#[inline]
fn gelu(x: f32) -> f32 {
    0.5 * x * (1.0 + ((0.797_884_6_f32) * (x + 0.044_715 * x * x * x)).tanh())
}

#[inline]
fn rms_norm(x: &[f32], weight: &[f32]) -> Vec<f32> {
    let ms = x.iter().map(|&v| v * v).sum::<f32>() / (x.len().max(1) as f32);
    let inv = 1.0 / (ms + 1e-5).sqrt();
    x.iter()
        .zip(weight.iter())
        .map(|(&v, &w)| v * inv * w)
        .collect()
}

#[inline]
fn logsumexp(xs: &[f32]) -> f32 {
    let mut max_v = f32::NEG_INFINITY;
    for &x in xs {
        if x > max_v {
            max_v = x;
        }
    }
    if !max_v.is_finite() {
        return 0.0;
    }
    let mut sum = 0.0f32;
    for &x in xs {
        sum += (x - max_v).exp();
    }
    max_v + sum.ln()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_corrupt_header_and_wrong_sha256() {
        assert!(matches!(
            LoadedModelBundle::from_bytes(b"BAD", None),
            Err(ModelError::InvalidHeader)
        ));
        let mut fake = vec![0u8; 32];
        fake[0..4].copy_from_slice(b"LXMD");
        fake[4..8].copy_from_slice(&1u32.to_le_bytes());
        assert!(matches!(
            LoadedModelBundle::from_bytes(&fake, Some("0000")),
            Err(ModelError::HashMismatch)
        ));
        // Valid empty header without hash mismatch loads cleanly with no neural model
        let loaded = LoadedModelBundle::from_bytes(&fake, None).unwrap();
        assert!(loaded.context_lm.is_none());
    }

    #[test]
    fn matrix_i8_quantization_preserves_dot_product() {
        let vals = vec![0.5, -1.0, 0.25, 0.75, -0.5, 0.125];
        let mat = MatrixI8::from_f32(2, 3, &vals).unwrap();
        let x = [1.0f32, 2.0, -4.0];
        let mut out = [0.0f32; 2];
        mat.matvec_add(&x, Some(&[0.1, -0.2]), &mut out);
        // Row 0: 0.5*1 - 1.0*2 + 0.25*(-4) + 0.1 = -2.4
        // Row 1: 0.75*1 - 0.5*2 + 0.125*(-4) - 0.2 = -0.95
        assert!((out[0] - (-2.4)).abs() < 0.05, "got {}", out[0]);
        assert!((out[1] - (-0.95)).abs() < 0.05, "got {}", out[1]);
    }

    #[test]
    fn transformer_kv_cache_scores_and_predicts_deterministically() {
        let vocab: Vec<String> = [
            "<pad>", "<unk>", "<bos>", "<eos>", "服", "务", "器", "部", "署",
        ]
        .into_iter()
        .map(ToOwned::to_owned)
        .collect();
        let mut char_to_id = HashMap::new();
        for (i, tok) in vocab.iter().enumerate() {
            if tok.chars().count() == 1 {
                if let Some(ch) = tok.chars().next() {
                    char_to_id.insert(ch, i);
                }
            }
        }
        let d = 8usize;
        let v = vocab.len();
        let mk = |r: usize, c: usize, seed: f32| -> MatrixI8 {
            let vals: Vec<f32> = (0..r * c)
                .map(|i| (((i as f32) * seed).sin()) * 0.2)
                .collect();
            MatrixI8::from_f32(r, c, &vals).unwrap()
        };
        let model = ContextTransformerModel {
            vocab,
            char_to_id,
            hidden_dim: d,
            num_heads: 2,
            max_seq: 16,
            embed: mk(v, d, 0.7),
            pos_embed: vec![0.01; 16 * d],
            layers: vec![TransformerLayer {
                norm1_w: vec![1.0; d],
                qkv: mk(3 * d, d, 0.3),
                o_proj: mk(d, d, 0.5),
                norm2_w: vec![1.0; d],
                ff_w1: mk(2 * d, d, 0.9),
                ff_w2: mk(d, 2 * d, 1.1),
            }],
            norm_f_w: vec![1.0; d],
            out_bias: vec![0.0; v],
        };
        let lm = ContextLm::Transformer(model);
        let cache = lm.encode_prefix("服务器");
        assert_eq!(cache.context_key(), "服务器");
        let s1 = lm.score_candidates(&cache, &["部署", "服务"], Duration::from_millis(50));
        let s2 = lm.score_candidates(&cache, &["部署", "服务"], Duration::from_millis(50));
        assert_eq!(s1.len(), 2);
        assert!(s1.iter().all(|x| x.is_finite() && *x < 0.0));
        assert_eq!(s1, s2);
        let preds = lm.predict_next_chars(&cache, 4);
        assert!(!preds.is_empty());
    }

    fn make_lxmd_header(model_type: u32, vocab: u32, dim: u32, layers: u32, extra: u32) -> Vec<u8> {
        let mut buf = Vec::with_capacity(64);
        buf.extend_from_slice(b"LXMD");
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&model_type.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&vocab.to_le_bytes());
        buf.extend_from_slice(&dim.to_le_bytes());
        buf.extend_from_slice(&layers.to_le_bytes());
        buf.extend_from_slice(&extra.to_le_bytes());
        buf
    }

    fn push_section(buf: &mut Vec<u8>, sec_id: u32, payload: &[u8]) {
        buf.extend_from_slice(&sec_id.to_le_bytes());
        buf.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        buf.extend_from_slice(payload);
    }

    #[test]
    fn rejects_oom_allocation_bombs_and_overflow_sections() {
        // 1. f32 tensor declaring 100M elements inside tiny payload MUST fail before allocating
        let mut bomb = make_lxmd_header(MODEL_TYPE_GRU, 8, 8, 1, 0);
        let mut p = Vec::new();
        p.extend_from_slice(&1u16.to_le_bytes());
        p.push(b'x');
        p.push(1u8); // ndim = 1
        p.extend_from_slice(&100_000_000u32.to_le_bytes());
        push_section(&mut bomb, SEC_TENSOR_F32, &p);
        assert!(matches!(
            LoadedModelBundle::from_bytes(&bomb, None),
            Err(ModelError::InvalidSection)
        ));

        // 2. i8 tensor declaring 500M rows x 1 col inside tiny payload MUST fail before allocating
        let mut i8_bomb = make_lxmd_header(MODEL_TYPE_GRU, 8, 8, 1, 0);
        let mut p2 = Vec::new();
        p2.extend_from_slice(&1u16.to_le_bytes());
        p2.push(b'w');
        p2.extend_from_slice(&500_000_000u32.to_le_bytes());
        p2.extend_from_slice(&1u32.to_le_bytes());
        push_section(&mut i8_bomb, SEC_TENSOR_I8_ROW, &p2);
        assert!(matches!(
            LoadedModelBundle::from_bytes(&i8_bomb, None),
            Err(ModelError::InvalidSection)
        ));

        // 3. Section with u64::MAX length MUST fail without integer wraparound
        let mut wrap = make_lxmd_header(MODEL_TYPE_GRU, 8, 8, 1, 0);
        wrap.extend_from_slice(&SEC_VOCAB.to_le_bytes());
        wrap.extend_from_slice(&u64::MAX.to_le_bytes());
        assert!(matches!(
            LoadedModelBundle::from_bytes(&wrap, None),
            Err(ModelError::InvalidSection)
        ));

        // 4. Negative or NaN scale in i8 tensor MUST fail cleanly
        let mut bad_scale = make_lxmd_header(MODEL_TYPE_GRU, 8, 8, 1, 0);
        let mut p3 = Vec::new();
        p3.extend_from_slice(&1u16.to_le_bytes());
        p3.push(b'w');
        p3.extend_from_slice(&1u32.to_le_bytes());
        p3.extend_from_slice(&2u32.to_le_bytes());
        p3.extend_from_slice(&(-0.5f32).to_le_bytes());
        p3.extend_from_slice(&[1u8, 2u8]);
        push_section(&mut bad_scale, SEC_TENSOR_I8_ROW, &p3);
        assert!(matches!(
            LoadedModelBundle::from_bytes(&bad_scale, None),
            Err(ModelError::InvalidSection)
        ));
    }

    #[test]
    fn enforces_strict_64_hex_sha256() {
        let valid = make_lxmd_header(MODEL_TYPE_BIGRAM, 0, 0, 0, 0);
        let sha = sha256_hex(&valid);
        assert!(LoadedModelBundle::from_bytes(&valid, Some(&sha)).is_ok());
        assert!(LoadedModelBundle::from_bytes(&valid, Some(&sha.to_uppercase())).is_ok());
        assert!(matches!(
            LoadedModelBundle::from_bytes(&valid, Some("")),
            Err(ModelError::HashMismatch)
        ));
        assert!(matches!(
            LoadedModelBundle::from_bytes(&valid, Some(&sha[..63])),
            Err(ModelError::HashMismatch)
        ));
    }

    #[test]
    fn personal_adapter_roundtrip_zero_identity_and_sha_binding() {
        let vocab: Vec<String> = ["<pad>", "<unk>", "<bos>", "<eos>", "公", "式", "共", "识"]
            .into_iter()
            .map(ToOwned::to_owned)
            .collect();
        let mut char_to_id = HashMap::new();
        for (i, tok) in vocab.iter().enumerate() {
            if tok.chars().count() == 1 {
                if let Some(ch) = tok.chars().next() {
                    char_to_id.insert(ch, i);
                }
            }
        }
        let d = 8usize;
        let v = vocab.len();
        let mk = |r: usize, c: usize, seed: f32| -> MatrixI8 {
            let vals: Vec<f32> = (0..r * c)
                .map(|i| (((i as f32) * seed).sin()) * 0.25)
                .collect();
            MatrixI8::from_f32(r, c, &vals).unwrap()
        };
        let base_gru = ContextGruModel {
            vocab,
            char_to_id,
            hidden_dim: d,
            embed: mk(v, d, 0.7),
            layers: vec![GruLayer {
                w_ih: mk(3 * d, d, 0.3),
                w_hh: mk(3 * d, d, 0.5),
                b_ih: vec![0.0; 3 * d],
                b_hh: vec![0.0; 3 * d],
            }],
            ln_weight: Some(vec![1.0; d]),
            ln_bias: Some(vec![0.0; d]),
            out_bias: vec![0.0; v],
            adapter: None,
            effective_out_bias: None,
        };
        let base_sha = "a".repeat(64);
        let mut bundle = LoadedModelBundle {
            context_lm: Some(ContextLm::Gru(base_gru)),
            bigram: BigramTable::default(),
            personal_bigram: BigramTable::default(),
            hotwords: Vec::new(),
            reranker: None,
            personal_adapter: None,
            metadata_json: None,
            sha256_hex: base_sha.clone(),
            file_bytes: 128,
        };

        let base_prefix = bundle.context_lm.as_ref().unwrap().encode_prefix("公");
        let base_scores = bundle.context_lm.as_ref().unwrap().score_candidates(
            &base_prefix,
            &["式", "识"],
            Duration::from_millis(50),
        );

        // 1. Zero-initialized adapter MUST preserve exact base scores
        let meta = PersonalAdapterMetadata {
            schema: "lexora-personal-adapter-v1".to_owned(),
            base_model_sha256: base_sha.clone(),
            alpha: 1.0,
            version: "test-zero".to_owned(),
            created_unix_sec: 1_700_000_000,
            archived_samples: 0,
            train_steps: 0,
            ema_decay: 0.7,
        };
        let zero_bytes = encode_personal_adapter_lxmd(
            d,
            4,
            v,
            &vec![0.0; 4 * d],
            &[0.0; 4],
            &vec![0.0; d * 4],
            &vec![0.0; d],
            &vec![0.0; v],
            &[],
            &[("团队".to_owned(), "共识".to_owned(), 2.5)],
            &meta,
        )
        .unwrap();
        let zero_bundle = LoadedModelBundle::from_bytes(&zero_bytes, None).unwrap();
        bundle.attach_personal_adapter(zero_bundle).unwrap();
        let zero_prefix = bundle.context_lm.as_ref().unwrap().encode_prefix("公");
        let zero_scores = bundle.context_lm.as_ref().unwrap().score_candidates(
            &zero_prefix,
            &["式", "识"],
            Duration::from_millis(50),
        );
        assert_eq!(base_scores, zero_scores);
        assert!(bundle.effective_bigram_score("团队", "共识") >= 2.5);

        // 2. Non-zero delta_bias boosts target token deterministically and detach restores base
        let mut delta_bias = vec![0.0f32; v];
        delta_bias[5] = 2.0; // boost "式"
        let active_bytes = encode_personal_adapter_lxmd(
            d,
            4,
            v,
            &vec![0.1; 4 * d],
            &[0.0; 4],
            &vec![0.05; d * 4],
            &vec![0.0; d],
            &delta_bias,
            &[],
            &[],
            &meta,
        )
        .unwrap();
        let active_bundle = LoadedModelBundle::from_bytes(&active_bytes, None).unwrap();
        bundle.attach_personal_adapter(active_bundle).unwrap();
        let active_prefix = bundle.context_lm.as_ref().unwrap().encode_prefix("公");
        let active_scores = bundle.context_lm.as_ref().unwrap().score_candidates(
            &active_prefix,
            &["式", "识"],
            Duration::from_millis(50),
        );
        assert!(active_scores[0] > base_scores[0]);

        bundle.detach_personal_adapter();
        let detached_prefix = bundle.context_lm.as_ref().unwrap().encode_prefix("公");
        let detached_scores = bundle.context_lm.as_ref().unwrap().score_candidates(
            &detached_prefix,
            &["式", "识"],
            Duration::from_millis(50),
        );
        assert_eq!(base_scores, detached_scores);

        // 3. Wrong base_model_sha256 MUST be rejected cleanly
        let bad_meta = PersonalAdapterMetadata {
            base_model_sha256: "b".repeat(64),
            ..meta
        };
        let bad_bytes = encode_personal_adapter_lxmd(
            d,
            4,
            v,
            &vec![0.0; 4 * d],
            &[0.0; 4],
            &vec![0.0; d * 4],
            &vec![0.0; d],
            &vec![0.0; v],
            &[],
            &[],
            &bad_meta,
        )
        .unwrap();
        let bad_bundle = LoadedModelBundle::from_bytes(&bad_bytes, None).unwrap();
        assert!(matches!(
            bundle.attach_personal_adapter(bad_bundle),
            Err(ModelError::IncompatibleAdapter)
        ));
    }

    #[test]
    fn hotword_lexicon_section_roundtrips_and_validates_bounds() {
        let vocab: Vec<String> = [
            "<pad>", "<unk>", "<bos>", "<eos>", "具", "身", "智", "能",
        ]
        .into_iter()
        .map(ToOwned::to_owned)
        .collect();
        let d = 8usize;
        let v = vocab.len();
        let base_bytes = encode_personal_adapter_lxmd(
            d,
            4,
            v,
            &vec![0.0; 4 * d],
            &[0.0; 4],
            &vec![0.0; d * 4],
            &vec![0.0; d],
            &vec![0.0; v],
            &[],
            &[],
            &PersonalAdapterMetadata {
                schema: "lexora-personal-adapter-v1".to_owned(),
                base_model_sha256: "a".repeat(64),
                alpha: 1.0,
                version: "empty-hw".to_owned(),
                created_unix_sec: 1_700_000_000,
                archived_samples: 0,
                train_steps: 0,
                ema_decay: 0.7,
            },
        )
        .unwrap();
        let empty_bundle = LoadedModelBundle::from_bytes(&base_bytes, None).unwrap();
        assert!(empty_bundle.hotwords.is_empty());

        let hotwords = vec![
            HotwordLexiconEntry {
                pinyin: "ju shen zhi neng".to_owned(),
                text: "具身智能".to_owned(),
                weight: 4.5,
            },
            HotwordLexiconEntry {
                pinyin: "di kong jing ji".to_owned(),
                text: "低空经济".to_owned(),
                weight: 3.25,
            },
        ];
        let meta = PersonalAdapterMetadata {
            schema: "lexora-personal-adapter-v1".to_owned(),
            base_model_sha256: "a".repeat(64),
            alpha: 1.0,
            version: "hw-1".to_owned(),
            created_unix_sec: 1_700_000_123,
            archived_samples: 10,
            train_steps: 5,
            ema_decay: 0.7,
        };
        let bytes = encode_personal_adapter_lxmd_with_hotwords(
            d,
            4,
            v,
            &vec![0.01; 4 * d],
            &[0.0; 4],
            &vec![0.01; d * 4],
            &vec![0.0; d],
            &vec![0.0; v],
            &[("具身智能".to_owned(), 2.5)],
            &[("具身".to_owned(), "智能".to_owned(), 2.2)],
            &hotwords,
            &meta,
        )
        .unwrap();
        let parsed = LoadedModelBundle::from_bytes(&bytes, None).unwrap();
        assert_eq!(parsed.hotwords, hotwords);
        assert_eq!(
            parsed.bigram.unigram_logp.get("具身智能").copied(),
            Some(2.5)
        );

        // Bounds rejection: invalid count and negative weight.
        let bad_count = (MAX_HOTWORDS as u32 + 1).to_le_bytes();
        assert!(matches!(
            parse_hotword_lexicon(&bad_count),
            Err(ModelError::InvalidSection)
        ));

        let bad_entry = HotwordLexiconEntry {
            pinyin: "a".to_owned(),
            text: "啊".to_owned(),
            weight: -1.0,
        };
        let mut scratch = Vec::new();
        assert!(matches!(
            write_section_hotwords(&mut scratch, &[bad_entry]),
            Err(ModelError::InvalidSection)
        ));
    }
}
