//! SQLite WAL personal habit archiver with privacy filtering, deduplication,
//! time-decayed sampling weights, rolling capacity limits, and frozen-base `h_norm` caching.

use std::collections::HashMap;
use std::path::Path;

use lexora_intelligence::ContextGruModel;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::privacy::{sanitize_committed, sanitize_prefix, MAX_CODE_CHARS};
use crate::signing::sha256_hex;

#[derive(Debug, Error)]
pub enum ArchiveError {
    #[error("SQLite error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid JSONL event on line {0}: {1}")]
    Json(usize, serde_json::Error),
}

/// One confirmed typing habit event exported by the user's client.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HabitEventInput {
    #[serde(default)]
    pub prefix: String,
    pub committed: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub prev_word: Option<String>,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub was_correction: bool,
    pub timestamp_sec: u64,
}

/// Summary returned after ingesting a batch of events.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct IngestReport {
    pub total_lines: usize,
    pub accepted: usize,
    pub rejected_sensitive_or_invalid: usize,
    pub pruned_stale: usize,
    pub pruned_capacity: usize,
}

/// Archival retention and time-decay configuration tailored for 1C2G VPS limits.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchivePolicy {
    /// Maximum deduplicated habit rows retained in SQLite (default 100,000).
    pub max_events: usize,
    /// Single-occurrence non-correction events older than this many days are pruned as noise.
    pub stale_single_days: u64,
    /// Half-life (days) for temporal decay of habit importance.
    pub half_life_days: f32,
    /// Minimum asymptotic floor weight for long-standing habits so old habits fade gently.
    pub long_term_floor: f32,
    /// Extra multiplier for user non-Top1 manual correction events.
    pub correction_bonus: f32,
}

impl Default for ArchivePolicy {
    fn default() -> Self {
        Self {
            max_events: 100_000,
            stale_single_days: 14,
            half_life_days: 30.0,
            long_term_floor: 0.25,
            correction_bonus: 1.5,
        }
    }
}

/// One archived deduplicated habit row loaded from SQLite.
#[derive(Clone, Debug)]
pub struct ArchivedHabit {
    pub id: i64,
    pub prefix: String,
    pub committed: String,
    pub code: String,
    pub prev_word: String,
    pub domain: String,
    pub count: u64,
    pub correction_count: u64,
    pub first_seen_sec: u64,
    pub last_seen_sec: u64,
    pub is_holdout: bool,
}

impl ArchivedHabit {
    /// Computes the time-decayed, frequency- and correction-weighted training importance.
    pub fn sampling_weight(&self, now_sec: u64, policy: &ArchivePolicy) -> f32 {
        let age_secs = now_sec.saturating_sub(self.last_seen_sec) as f32;
        let age_days = age_secs / 86_400.0;
        let hl = policy.half_life_days.max(1.0);
        let floor = policy.long_term_floor.clamp(0.0, 1.0);
        let decay = floor + (1.0 - floor) * 0.5_f32.powf(age_days / hl);
        let freq = (1.0 + self.count as f32).ln().max(0.5);
        let corr_ratio = (self.correction_count as f32) / (self.count.max(1) as f32);
        let corr = 1.0 + policy.correction_bonus * corr_ratio.min(1.0);
        (decay * freq * corr).max(0.05)
    }
}

/// Compact quantized cached `(target_id, h_norm)` token sample for frozen-base training.
#[derive(Clone, Debug)]
pub struct CachedTokenFeature {
    pub target_id: usize,
    pub h_norm: Vec<f32>,
    pub weight: f32,
}

/// Pair of `(unigrams, bigrams)` extracted from confirmed personal habits for LXMD bundling.
pub type PersonalNgramTables = (Vec<(String, f32)>, Vec<(String, String, f32)>);

/// Audit record stored in `adapter_versions` for every training attempt.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdapterVersionRecord {
    pub version: String,
    pub created_unix_sec: u64,
    pub base_sha256: String,
    pub adapter_sha256: String,
    pub archived_samples: u64,
    pub train_steps: u64,
    pub personal_ppl_base: f64,
    pub personal_ppl_adapted: f64,
    pub general_top1_base: f64,
    pub general_top1_adapted: f64,
    pub gate_passed: bool,
    pub artifact_path: String,
}

/// Aggregate database health snapshot printed by `status`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchiveStats {
    pub total_habits: u64,
    pub train_habits: u64,
    pub holdout_habits: u64,
    pub total_occurrences: u64,
    pub total_corrections: u64,
    pub cached_feature_rows: u64,
    pub promoted_versions: u64,
    pub latest_version: Option<String>,
}

#[derive(Debug)]
pub struct HabitArchive {
    conn: Connection,
}

impl HabitArchive {
    /// Opens or creates the SQLite WAL archive database with 1C2G-safe memory pragmas.
    pub fn open(path: &Path) -> Result<Self, ArchiveError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -8000;
             PRAGMA busy_timeout = 5000;",
        )?;
        let archive = Self { conn };
        archive.init_schema()?;
        Ok(archive)
    }

    fn init_schema(&self) -> Result<(), ArchiveError> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS habit_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                event_hash TEXT UNIQUE NOT NULL,
                prefix TEXT NOT NULL,
                committed TEXT NOT NULL,
                code TEXT NOT NULL,
                prev_word TEXT NOT NULL,
                domain TEXT NOT NULL,
                count INTEGER NOT NULL,
                correction_count INTEGER NOT NULL,
                first_seen_sec INTEGER NOT NULL,
                last_seen_sec INTEGER NOT NULL,
                is_holdout INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_habit_last_seen ON habit_events(last_seen_sec);
            CREATE INDEX IF NOT EXISTS idx_habit_holdout ON habit_events(is_holdout);

            CREATE TABLE IF NOT EXISTS hidden_cache (
                base_sha256 TEXT NOT NULL,
                event_id INTEGER NOT NULL,
                hidden_dim INTEGER NOT NULL,
                payload BLOB NOT NULL,
                PRIMARY KEY (base_sha256, event_id),
                FOREIGN KEY (event_id) REFERENCES habit_events(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS adapter_versions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                version TEXT UNIQUE NOT NULL,
                created_unix_sec INTEGER NOT NULL,
                base_sha256 TEXT NOT NULL,
                adapter_sha256 TEXT NOT NULL,
                archived_samples INTEGER NOT NULL,
                train_steps INTEGER NOT NULL,
                personal_ppl_base REAL NOT NULL,
                personal_ppl_adapted REAL NOT NULL,
                general_top1_base REAL NOT NULL,
                general_top1_adapted REAL NOT NULL,
                gate_passed INTEGER NOT NULL,
                artifact_path TEXT NOT NULL
            );",
        )?;
        Ok(())
    }

    /// Ingests a slice of habit events inside a single transaction, applying privacy filtering,
    /// deduplication, deterministic 10% holdout assignment, and rolling retention pruning.
    pub fn ingest_events(
        &mut self,
        events: &[HabitEventInput],
        now_sec: u64,
        policy: &ArchivePolicy,
    ) -> Result<IngestReport, ArchiveError> {
        let mut report = IngestReport {
            total_lines: events.len(),
            ..Default::default()
        };
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO habit_events
                    (event_hash, prefix, committed, code, prev_word, domain, count, correction_count, first_seen_sec, last_seen_sec, is_holdout)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, ?8, ?9)
                 ON CONFLICT(event_hash) DO UPDATE SET
                    count = count + 1,
                    correction_count = correction_count + excluded.correction_count,
                    last_seen_sec = MAX(last_seen_sec, excluded.last_seen_sec)",
            )?;

            for ev in events {
                let Some(committed) = sanitize_committed(&ev.committed) else {
                    report.rejected_sensitive_or_invalid += 1;
                    continue;
                };
                let Some(prefix) = sanitize_prefix(&ev.prefix) else {
                    report.rejected_sensitive_or_invalid += 1;
                    continue;
                };
                let prev_word = match &ev.prev_word {
                    Some(p) if !p.trim().is_empty() => match sanitize_committed(p) {
                        Some(clean) => clean,
                        None => {
                            report.rejected_sensitive_or_invalid += 1;
                            continue;
                        }
                    },
                    _ => String::new(),
                };
                let code: String = ev
                    .code
                    .trim()
                    .chars()
                    .take(MAX_CODE_CHARS)
                    .filter(|c| !c.is_control())
                    .collect();
                let domain: String = ev
                    .domain
                    .as_deref()
                    .unwrap_or("")
                    .trim()
                    .chars()
                    .take(32)
                    .filter(|c| !c.is_control())
                    .collect();

                let key_material = format!("{prefix}\0{committed}\0{code}\0{prev_word}\0{domain}");
                let event_hash = sha256_hex(key_material.as_bytes());
                // Deterministic 10% holdout split keyed on the immutable hash
                let first_byte = u8::from_str_radix(&event_hash[0..2], 16).unwrap_or(1);
                let is_holdout: i64 = if first_byte.is_multiple_of(10) { 1 } else { 0 };
                let corr_inc: i64 = if ev.was_correction { 1 } else { 0 };
                let ts = ev.timestamp_sec.min(now_sec.saturating_add(86_400)) as i64;

                stmt.execute(params![
                    event_hash, prefix, committed, code, prev_word, domain, corr_inc, ts,
                    is_holdout
                ])?;
                report.accepted += 1;
            }
        }
        tx.commit()?;

        let (stale, cap) = self.prune(now_sec, policy)?;
        report.pruned_stale = stale;
        report.pruned_capacity = cap;
        Ok(report)
    }

    /// Reads and ingests a JSONL file where each non-empty line is a `HabitEventInput`.
    pub fn ingest_jsonl_file(
        &mut self,
        path: &Path,
        now_sec: u64,
        policy: &ArchivePolicy,
    ) -> Result<IngestReport, ArchiveError> {
        let content = std::fs::read_to_string(path)?;
        let mut events = Vec::new();
        for (idx, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let ev: HabitEventInput =
                serde_json::from_str(trimmed).map_err(|e| ArchiveError::Json(idx + 1, e))?;
            events.push(ev);
        }
        self.ingest_events(&events, now_sec, policy)
    }

    /// Prunes stale one-off noise and enforces the rolling `policy.max_events` capacity limit.
    pub fn prune(
        &mut self,
        now_sec: u64,
        policy: &ArchivePolicy,
    ) -> Result<(usize, usize), ArchiveError> {
        let cutoff = now_sec.saturating_sub(policy.stale_single_days.saturating_mul(86_400)) as i64;
        let pruned_stale = self.conn.execute(
            "DELETE FROM habit_events
             WHERE count <= 1 AND correction_count = 0 AND last_seen_sec < ?1",
            params![cutoff],
        )?;

        let total: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM habit_events", [], |r| r.get(0))?;
        let mut pruned_cap = 0usize;
        if (total as usize) > policy.max_events {
            let excess = (total as usize) - policy.max_events;
            let all = self.load_habits(None)?;
            let mut scored: Vec<(i64, f32)> = all
                .iter()
                .map(|h| (h.id, h.sampling_weight(now_sec, policy)))
                .collect();
            scored.sort_by(|a, b| a.1.total_cmp(&b.1));
            let tx = self.conn.transaction()?;
            {
                let mut del = tx.prepare("DELETE FROM habit_events WHERE id = ?1")?;
                for &(id, _) in scored.iter().take(excess) {
                    del.execute(params![id])?;
                    pruned_cap += 1;
                }
            }
            tx.commit()?;
        }
        // Clean orphaned cache rows if foreign_keys pragma wasn't active
        self.conn.execute(
            "DELETE FROM hidden_cache WHERE event_id NOT IN (SELECT id FROM habit_events)",
            [],
        )?;
        Ok((pruned_stale, pruned_cap))
    }

    /// Loads archived habits filtered by optional `is_holdout`.
    pub fn load_habits(
        &self,
        holdout_filter: Option<bool>,
    ) -> Result<Vec<ArchivedHabit>, ArchiveError> {
        let sql = match holdout_filter {
            Some(true) => "SELECT id, prefix, committed, code, prev_word, domain, count, correction_count, first_seen_sec, last_seen_sec, is_holdout FROM habit_events WHERE is_holdout = 1 ORDER BY last_seen_sec DESC",
            Some(false) => "SELECT id, prefix, committed, code, prev_word, domain, count, correction_count, first_seen_sec, last_seen_sec, is_holdout FROM habit_events WHERE is_holdout = 0 ORDER BY last_seen_sec DESC",
            None => "SELECT id, prefix, committed, code, prev_word, domain, count, correction_count, first_seen_sec, last_seen_sec, is_holdout FROM habit_events ORDER BY last_seen_sec DESC",
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([], |r| {
            Ok(ArchivedHabit {
                id: r.get(0)?,
                prefix: r.get(1)?,
                committed: r.get(2)?,
                code: r.get(3)?,
                prev_word: r.get(4)?,
                domain: r.get(5)?,
                count: r.get::<_, i64>(6)?.max(0) as u64,
                correction_count: r.get::<_, i64>(7)?.max(0) as u64,
                first_seen_sec: r.get::<_, i64>(8)?.max(0) as u64,
                last_seen_sec: r.get::<_, i64>(9)?.max(0) as u64,
                is_holdout: r.get::<_, i64>(10)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Populates `hidden_cache` lazily for any habit rows missing cached frozen-base `h_norm`
    /// features for `base_sha256`. Returns the number of newly encoded habit rows.
    pub fn ensure_hidden_cache(
        &mut self,
        base_model: &ContextGruModel,
        base_sha256: &str,
    ) -> Result<usize, ArchiveError> {
        // Evict stale caches from older base models so disk stays compact
        self.conn.execute(
            "DELETE FROM hidden_cache WHERE base_sha256 != ?1",
            params![base_sha256],
        )?;

        let uncached: Vec<(i64, String, String)> = {
            let mut stmt = self.conn.prepare(
                "SELECT h.id, h.prefix, h.committed
                 FROM habit_events h
                 LEFT JOIN hidden_cache c
                   ON c.event_id = h.id AND c.base_sha256 = ?1
                 WHERE c.event_id IS NULL",
            )?;
            let rows = stmt.query_map(params![base_sha256], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
            let mut v = Vec::new();
            for r in rows {
                v.push(r?);
            }
            v
        };

        if uncached.is_empty() {
            return Ok(0);
        }

        let hidden_dim = base_model.hidden_dim();
        let tx = self.conn.transaction()?;
        {
            let mut ins = tx.prepare(
                "INSERT OR REPLACE INTO hidden_cache (base_sha256, event_id, hidden_dim, payload)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;
            for (event_id, prefix, committed) in &uncached {
                let encoded = encode_habit_features(base_model, prefix, committed);
                ins.execute(params![base_sha256, event_id, hidden_dim as i64, encoded])?;
            }
        }
        tx.commit()?;
        Ok(uncached.len())
    }

    /// Loads cached `(target_id, h_norm, weight)` token features for either training (`is_holdout=false`)
    /// or personal holdout validation (`is_holdout=true`), capped at `max_tokens` for 1C2G RAM safety.
    pub fn load_cached_features(
        &self,
        base_sha256: &str,
        holdout: bool,
        now_sec: u64,
        policy: &ArchivePolicy,
        max_tokens: usize,
    ) -> Result<Vec<CachedTokenFeature>, ArchiveError> {
        let mut habits = self.load_habits(Some(holdout))?;
        habits.sort_by(|a, b| {
            b.sampling_weight(now_sec, policy)
                .total_cmp(&a.sampling_weight(now_sec, policy))
        });

        let mut stmt = self.conn.prepare(
            "SELECT hidden_dim, payload FROM hidden_cache
             WHERE base_sha256 = ?1 AND event_id = ?2",
        )?;
        let mut out = Vec::new();
        for h in habits {
            if out.len() >= max_tokens {
                break;
            }
            let row: Option<(i64, Vec<u8>)> = stmt
                .query_row(params![base_sha256, h.id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            let Some((dim_i64, payload)) = row else {
                continue;
            };
            let weight = h.sampling_weight(now_sec, policy);
            let decoded = decode_habit_features(dim_i64 as usize, &payload, weight);
            for feat in decoded {
                out.push(feat);
                if out.len() >= max_tokens {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Extracts personal archived unigram & bigram tables from confirmed non-holdout habits.
    /// Captures OOV terms, English/technical phrases, and personal word-to-word collocations.
    pub fn extract_personal_bigrams(
        &self,
        now_sec: u64,
        policy: &ArchivePolicy,
        max_bigrams: usize,
    ) -> Result<PersonalNgramTables, ArchiveError> {
        let habits = self.load_habits(Some(false))?;
        let mut uni_scores: HashMap<String, f32> = HashMap::new();
        let mut bi_scores: HashMap<(String, String), f32> = HashMap::new();

        for h in &habits {
            if h.count < 2 && h.correction_count == 0 {
                continue;
            }
            let w = h.sampling_weight(now_sec, policy);
            *uni_scores.entry(h.committed.clone()).or_insert(0.0) += w;
            if !h.prev_word.is_empty() {
                *bi_scores
                    .entry((h.prev_word.clone(), h.committed.clone()))
                    .or_insert(0.0) += w;
            }
        }

        let mut unigrams: Vec<(String, f32)> = uni_scores
            .into_iter()
            .map(|(word, w)| (word, (1.0 + w).ln().clamp(0.1, 4.0)))
            .collect();
        unigrams.sort_by(|a, b| b.1.total_cmp(&a.1));
        unigrams.truncate(max_bigrams);

        let mut bigrams: Vec<(String, String, f32)> = bi_scores
            .into_iter()
            .map(|((prev, next), w)| (prev, next, (0.6 + (1.0 + w).ln()).clamp(0.6, 3.5)))
            .collect();
        bigrams.sort_by(|a, b| b.2.total_cmp(&a.2));
        bigrams.truncate(max_bigrams);

        Ok((unigrams, bigrams))
    }

    pub fn record_version(&self, rec: &AdapterVersionRecord) -> Result<(), ArchiveError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO adapter_versions
                (version, created_unix_sec, base_sha256, adapter_sha256, archived_samples,
                 train_steps, personal_ppl_base, personal_ppl_adapted, general_top1_base,
                 general_top1_adapted, gate_passed, artifact_path)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                rec.version,
                rec.created_unix_sec as i64,
                rec.base_sha256,
                rec.adapter_sha256,
                rec.archived_samples as i64,
                rec.train_steps as i64,
                rec.personal_ppl_base,
                rec.personal_ppl_adapted,
                rec.general_top1_base,
                rec.general_top1_adapted,
                if rec.gate_passed { 1i64 } else { 0i64 },
                rec.artifact_path,
            ],
        )?;
        Ok(())
    }

    pub fn stats(&self) -> Result<ArchiveStats, ArchiveError> {
        let (total_habits, train_habits, holdout_habits, total_occ, total_corr): (
            i64,
            i64,
            i64,
            i64,
            i64,
        ) = self.conn.query_row(
            "SELECT
                COUNT(*),
                COALESCE(SUM(CASE WHEN is_holdout = 0 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN is_holdout = 1 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(count), 0),
                COALESCE(SUM(correction_count), 0)
             FROM habit_events",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        let cached_feature_rows: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM hidden_cache", [], |r| r.get(0))?;
        let promoted_versions: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM adapter_versions WHERE gate_passed = 1",
            [],
            |r| r.get(0),
        )?;
        let latest_version: Option<String> = self
            .conn
            .query_row(
                "SELECT version FROM adapter_versions WHERE gate_passed = 1 ORDER BY id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(ArchiveStats {
            total_habits: total_habits.max(0) as u64,
            train_habits: train_habits.max(0) as u64,
            holdout_habits: holdout_habits.max(0) as u64,
            total_occurrences: total_occ.max(0) as u64,
            total_corrections: total_corr.max(0) as u64,
            cached_feature_rows: cached_feature_rows.max(0) as u64,
            promoted_versions: promoted_versions.max(0) as u64,
            latest_version,
        })
    }
}

/// Encodes all predicted character positions of `committed` given `prefix` using the frozen base
/// GRU into compact symmetric `i16`-quantized binary records (`<0.003%` quantization error).
pub fn encode_habit_features(
    base_model: &ContextGruModel,
    prefix: &str,
    committed: &str,
) -> Vec<u8> {
    let prefix_chars: Vec<char> = prefix.chars().collect();
    let comm_chars: Vec<char> = committed.chars().collect();
    let mut seq = Vec::with_capacity(prefix_chars.len() + comm_chars.len());
    seq.extend_from_slice(&prefix_chars);
    seq.extend_from_slice(&comm_chars);

    let h_norms = base_model.encode_sequence_hidden_norms(&seq);
    let d = base_model.hidden_dim();
    let start_pos = prefix_chars.len();

    // Only keep in-vocab characters (skip <unk>=1 so OOV English terms don't push <unk> logit)
    let mut kept: Vec<(u32, &[f32])> = Vec::with_capacity(comm_chars.len());
    for (i, &ch) in comm_chars.iter().enumerate() {
        let tid = base_model.token_id_for_char(ch);
        if tid >= 4 {
            kept.push((tid as u32, &h_norms[start_pos + i]));
        }
    }

    let mut out = Vec::with_capacity(4 + kept.len() * (8 + d * 2));
    out.extend_from_slice(&(kept.len() as u32).to_le_bytes());
    for (tid, h) in kept {
        out.extend_from_slice(&tid.to_le_bytes());
        let mut max_abs = 0.0f32;
        for &v in h {
            if v.is_finite() {
                max_abs = max_abs.max(v.abs());
            }
        }
        let scale = if max_abs > 1e-12 {
            max_abs / 32_767.0
        } else {
            1.0
        };
        out.extend_from_slice(&scale.to_le_bytes());
        let inv = 1.0 / scale;
        for &v in h {
            let q = (v * inv).round().clamp(-32_767.0, 32_767.0) as i16;
            out.extend_from_slice(&q.to_le_bytes());
        }
    }
    out
}

fn decode_habit_features(dim: usize, payload: &[u8], weight: f32) -> Vec<CachedTokenFeature> {
    if payload.len() < 4 || dim == 0 {
        return Vec::new();
    }
    let count = u32::from_le_bytes(payload[0..4].try_into().unwrap()) as usize;
    let stride = 8 + dim * 2;
    if payload.len() < 4 + count.saturating_mul(stride) {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(count);
    let mut off = 4usize;
    for _ in 0..count {
        let tid = u32::from_le_bytes(payload[off..off + 4].try_into().unwrap()) as usize;
        let scale = f32::from_le_bytes(payload[off + 4..off + 8].try_into().unwrap());
        off += 8;
        let mut h = Vec::with_capacity(dim);
        for _ in 0..dim {
            let q = i16::from_le_bytes(payload[off..off + 2].try_into().unwrap());
            h.push((q as f32) * scale);
            off += 2;
        }
        out.push(CachedTokenFeature {
            target_id: tid,
            h_norm: h,
            weight,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archives_deduplicates_filters_secrets_and_prunes_noise() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("habits.sqlite3");
        let mut archive = HabitArchive::open(&db_path).unwrap();
        let policy = ArchivePolicy {
            max_events: 100,
            stale_single_days: 7,
            ..Default::default()
        };

        let now = 1_750_000_000u64;
        let events = vec![
            HabitEventInput {
                prefix: "请帮我部署一下这台".to_owned(),
                committed: "服务器".to_owned(),
                code: "fuwuqi".to_owned(),
                prev_word: Some("部署".to_owned()),
                domain: Some("devops".to_owned()),
                was_correction: true,
                timestamp_sec: now - 60,
            },
            HabitEventInput {
                prefix: "请帮我部署一下这台".to_owned(),
                committed: "服务器".to_owned(),
                code: "fuwuqi".to_owned(),
                prev_word: Some("部署".to_owned()),
                domain: Some("devops".to_owned()),
                was_correction: false,
                timestamp_sec: now - 10,
            },
            HabitEventInput {
                prefix: "token是".to_owned(),
                committed: "sk-proj-secret1234567890abcdef".to_owned(),
                code: "sk".to_owned(),
                prev_word: None,
                domain: None,
                was_correction: false,
                timestamp_sec: now - 5,
            },
            HabitEventInput {
                prefix: "很久以前的偶发误触".to_owned(),
                committed: "误触词".to_owned(),
                code: "wuchuci".to_owned(),
                prev_word: None,
                domain: None,
                was_correction: false,
                timestamp_sec: now - 30 * 86_400,
            },
        ];

        let report = archive.ingest_events(&events, now, &policy).unwrap();
        assert_eq!(report.accepted, 3);
        assert_eq!(report.rejected_sensitive_or_invalid, 1);
        assert_eq!(report.pruned_stale, 1);

        let stats = archive.stats().unwrap();
        assert_eq!(stats.total_habits, 1);
        assert_eq!(stats.total_occurrences, 2);
        assert_eq!(stats.total_corrections, 1);

        let (_, bigrams) = archive.extract_personal_bigrams(now, &policy, 100).unwrap();
        assert!(bigrams.iter().any(|(p, n, _)| p == "部署" && n == "服务器"));
    }
}
