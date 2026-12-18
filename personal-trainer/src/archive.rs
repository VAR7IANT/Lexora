//! SQLite WAL personal habit archiver with privacy filtering, deduplication,
//! time-decayed sampling weights, rolling capacity limits, and frozen-base `h_norm` caching.

use std::collections::HashMap;
use std::path::Path;

use lexora_intelligence::{ContextGruModel, HotwordLexiconEntry};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::hotwords::{ExtractedHotword, HotwordPolicy};
use crate::pinyin_gen::phrase_to_pinyin;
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
        if self.domain == "hotword" {
            let decay = 0.5_f32.powf(age_days / 14.0);
            let freq = (1.0 + self.count as f32).ln().max(0.5);
            return (decay * freq).clamp(0.05, 0.65);
        }
        let hl = policy.half_life_days.max(1.0);
        let floor = policy.long_term_floor.clamp(0.0, 1.0);
        let decay = floor + (1.0 - floor) * 0.5_f32.powf(age_days / hl);
        let freq = (1.0 + self.count as f32).ln().max(0.5);
        let corr_ratio = (self.correction_count as f32) / (self.count.max(1) as f32);
        let corr = 1.0 + policy.correction_bonus * corr_ratio.min(1.0);
        (decay * freq * corr).max(0.05)
    }
}

/// Summary returned after upserting a batch of cloud-harvested hotwords.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HotwordIngestReport {
    pub inserted: usize,
    pub updated: usize,
    pub collocations_ingested: usize,
    pub pruned: usize,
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
    pub active_hotwords: usize,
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
            );

            CREATE TABLE IF NOT EXISTS hotwords (
                text           TEXT PRIMARY KEY,
                pinyin         TEXT NOT NULL,
                score          REAL NOT NULL,
                seen_count     INTEGER NOT NULL DEFAULT 1,
                first_seen_sec INTEGER NOT NULL,
                last_seen_sec  INTEGER NOT NULL,
                sources        TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX IF NOT EXISTS idx_hotwords_last_seen ON hotwords(last_seen_sec);",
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
                let is_holdout: i64 = if domain != "hotword" && first_byte.is_multiple_of(10) {
                    1
                } else {
                    0
                };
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

    /// Upserts cleaned cloud hotwords into `hotwords`, ingests their `(prev, next)` collocations
    /// into `habit_events` (`domain = "hotword"`), and prunes stale / overflowing hotwords.
    pub fn upsert_hotwords(
        &mut self,
        items: &[ExtractedHotword],
        now_sec: u64,
        policy: &HotwordPolicy,
        archive_policy: &ArchivePolicy,
    ) -> Result<HotwordIngestReport, ArchiveError> {
        let mut rep = HotwordIngestReport::default();
        let half_life = policy.half_life_days.max(1.0);
        let mut collocation_events: Vec<HabitEventInput> = Vec::new();

        {
            let tx = self.conn.transaction()?;
            let mut select_stmt = tx.prepare(
                "SELECT score, seen_count, first_seen_sec, last_seen_sec, sources
                 FROM hotwords WHERE text = ?1",
            )?;
            let mut upsert_stmt = tx.prepare(
                "INSERT INTO hotwords
                    (text, pinyin, score, seen_count, first_seen_sec, last_seen_sec, sources)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(text) DO UPDATE SET
                    pinyin = excluded.pinyin,
                    score = excluded.score,
                    seen_count = excluded.seen_count,
                    last_seen_sec = excluded.last_seen_sec,
                    sources = excluded.sources",
            )?;

            for item in items {
                let Some(clean_text) = sanitize_committed(&item.text) else {
                    continue;
                };
                if item.pinyin.trim().is_empty() || !item.score.is_finite() || item.score <= 0.0 {
                    continue;
                }
                let existing: Option<(f64, i64, i64, i64, String)> = select_stmt
                    .query_row(params![&clean_text], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                    })
                    .optional()?;

                let (new_score, seen_count, first_seen, merged_sources) = match existing {
                    Some((prev_score, prev_count, first_seen, prev_last, prev_sources)) => {
                        rep.updated += 1;
                        let age_days =
                            now_sec.saturating_sub(prev_last.max(0) as u64) as f64 / 86_400.0;
                        let decayed = prev_score * 0.5_f64.powf(age_days / half_life);
                        let combined = (decayed * 0.7 + item.score as f64).min(6.0);
                        let mut src_list: Vec<String> = prev_sources
                            .split(',')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToOwned::to_owned)
                            .collect();
                        for s in item.source.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                            if !src_list.iter().any(|x| x == s) {
                                src_list.push(s.to_owned());
                            }
                        }
                        (
                            combined,
                            prev_count.saturating_add(1),
                            first_seen,
                            src_list.join(","),
                        )
                    }
                    None => {
                        rep.inserted += 1;
                        (
                            (item.score as f64).clamp(0.1, 6.0),
                            1i64,
                            now_sec as i64,
                            item.source.clone(),
                        )
                    }
                };

                upsert_stmt.execute(params![
                    clean_text,
                    item.pinyin.trim(),
                    new_score,
                    seen_count,
                    first_seen,
                    now_sec as i64,
                    merged_sources,
                ])?;

                for (prev, next) in &item.collocations {
                    let Some(clean_prev) = sanitize_committed(prev) else {
                        continue;
                    };
                    let Some(clean_next) = sanitize_committed(next) else {
                        continue;
                    };
                    let code = phrase_to_pinyin(&clean_next)
                        .unwrap_or_default()
                        .replace(' ', "");
                    collocation_events.push(HabitEventInput {
                        prefix: clean_prev.clone(),
                        committed: clean_next,
                        code,
                        prev_word: Some(clean_prev),
                        domain: Some("hotword".to_owned()),
                        was_correction: false,
                        timestamp_sec: now_sec,
                    });
                }
            }
            drop(select_stmt);
            drop(upsert_stmt);
            tx.commit()?;
        }

        if !collocation_events.is_empty() {
            let ingest_rep =
                self.ingest_events(&collocation_events, now_sec, archive_policy)?;
            rep.collocations_ingested = ingest_rep.accepted;
        }

        // Decay & prune hotwords below min_score or above max_hotwords cap
        let all_rows: Vec<(String, f64, i64)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT text, score, last_seen_sec FROM hotwords")?;
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            rows
        };

        let mut scored_rows: Vec<(String, f64)> = Vec::with_capacity(all_rows.len());
        let mut to_delete: Vec<String> = Vec::new();
        for (text, score, last_seen) in all_rows {
            let age_days = now_sec.saturating_sub(last_seen.max(0) as u64) as f64 / 86_400.0;
            let eff = score * 0.5_f64.powf(age_days / half_life);
            if eff < policy.min_score as f64 {
                to_delete.push(text);
            } else {
                scored_rows.push((text, eff));
            }
        }
        if scored_rows.len() > policy.max_hotwords {
            scored_rows.sort_by(|a, b| b.1.total_cmp(&a.1));
            for (text, _) in scored_rows.drain(policy.max_hotwords..) {
                to_delete.push(text);
            }
        }
        if !to_delete.is_empty() {
            let tx = self.conn.transaction()?;
            {
                let mut del_stmt = tx.prepare("DELETE FROM hotwords WHERE text = ?1")?;
                for text in &to_delete {
                    rep.pruned += del_stmt.execute(params![text])?;
                }
            }
            tx.commit()?;
        }

        Ok(rep)
    }

    /// Exports active time-decayed cloud hotwords ordered by importance up to `limit`.
    pub fn export_hotword_lexicon(
        &self,
        now_sec: u64,
        policy: &HotwordPolicy,
        limit: usize,
    ) -> Result<Vec<HotwordLexiconEntry>, ArchiveError> {
        let cap = limit.min(policy.max_hotwords);
        if cap == 0 {
            return Ok(Vec::new());
        }
        let half_life = policy.half_life_days.max(1.0);
        let mut stmt = self
            .conn
            .prepare("SELECT text, pinyin, score, last_seen_sec FROM hotwords")?;
        let mut rows: Vec<HotwordLexiconEntry> = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, f64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })?
            .filter_map(|res| res.ok())
            .filter_map(|(text, pinyin, score, last_seen)| {
                let age_days =
                    now_sec.saturating_sub(last_seen.max(0) as u64) as f64 / 86_400.0;
                let eff = (score * 0.5_f64.powf(age_days / half_life)) as f32;
                if eff.is_finite() && eff >= policy.min_score {
                    Some(HotwordLexiconEntry {
                        pinyin,
                        text,
                        weight: eff.clamp(policy.min_score, 6.0),
                    })
                } else {
                    None
                }
            })
            .collect();

        rows.sort_by(|a, b| {
            b.weight
                .total_cmp(&a.weight)
                .then_with(|| a.text.cmp(&b.text))
        });
        rows.truncate(cap);
        Ok(rows)
    }

    /// Extracts personal archived unigram & bigram tables from confirmed non-holdout habits
    /// and active internet hotwords (with hotword weights bounded so personal habits stay supreme).
    pub fn extract_personal_bigrams(
        &self,
        now_sec: u64,
        policy: &ArchivePolicy,
        max_bigrams: usize,
    ) -> Result<PersonalNgramTables, ArchiveError> {
        let habits = self.load_habits(Some(false))?;
        let mut personal_uni: HashMap<String, f32> = HashMap::new();
        let mut hotword_uni: HashMap<String, f32> = HashMap::new();
        let mut personal_bi: HashMap<(String, String), f32> = HashMap::new();
        let mut hotword_bi: HashMap<(String, String), f32> = HashMap::new();

        for h in &habits {
            let is_hotword = h.domain == "hotword";
            if !is_hotword && h.count < 2 && h.correction_count == 0 {
                continue;
            }
            let w = h.sampling_weight(now_sec, policy);
            if is_hotword {
                *hotword_uni.entry(h.committed.clone()).or_insert(0.0) += w;
                if !h.prev_word.is_empty() {
                    *hotword_bi
                        .entry((h.prev_word.clone(), h.committed.clone()))
                        .or_insert(0.0) += w;
                }
            } else {
                *personal_uni.entry(h.committed.clone()).or_insert(0.0) += w;
                if !h.prev_word.is_empty() {
                    *personal_bi
                        .entry((h.prev_word.clone(), h.committed.clone()))
                        .or_insert(0.0) += w;
                }
            }
        }

        // Include active hotwords in unigram_logp so predict_next_words permits ASCII+CJK / hotword outputs.
        for hw in self.export_hotword_lexicon(now_sec, &HotwordPolicy::default(), max_bigrams)? {
            let cur = hotword_uni.entry(hw.text).or_insert(0.0);
            if hw.weight > *cur {
                *cur = hw.weight;
            }
        }

        let mut uni_merged: HashMap<String, f32> = HashMap::new();
        for (word, w) in hotword_uni {
            uni_merged.insert(word, (1.0 + w).ln().clamp(0.8, 2.6));
        }
        for (word, w) in personal_uni {
            let score = (1.0 + w).ln().clamp(0.1, 4.0);
            let cur = uni_merged.entry(word).or_insert(0.0);
            if score > *cur {
                *cur = score;
            }
        }

        let mut unigrams: Vec<(String, f32)> = uni_merged.into_iter().collect();
        unigrams.sort_by(|a, b| b.1.total_cmp(&a.1));
        unigrams.truncate(max_bigrams);

        let mut bi_merged: HashMap<(String, String), f32> = HashMap::new();
        for (pair, w) in hotword_bi {
            bi_merged.insert(pair, (1.4 + (1.0 + w).ln()).clamp(1.4, 2.6));
        }
        for (pair, w) in personal_bi {
            let score = (0.6 + (1.0 + w).ln()).clamp(0.6, 3.5);
            let cur = bi_merged.entry(pair).or_insert(0.0);
            if score > *cur {
                *cur = score;
            }
        }

        let mut bigrams: Vec<(String, String, f32)> = bi_merged
            .into_iter()
            .map(|((prev, next), score)| (prev, next, score))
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
        let active_hotwords: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM hotwords", [], |r| r.get(0))?;
        Ok(ArchiveStats {
            total_habits: total_habits.max(0) as u64,
            train_habits: train_habits.max(0) as u64,
            holdout_habits: holdout_habits.max(0) as u64,
            total_occurrences: total_occ.max(0) as u64,
            total_corrections: total_corr.max(0) as u64,
            cached_feature_rows: cached_feature_rows.max(0) as u64,
            promoted_versions: promoted_versions.max(0) as u64,
            latest_version,
            active_hotwords: active_hotwords.max(0) as usize,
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

    #[test]
    fn hotword_upsert_decay_cap_and_bigram_priority() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("hotwords.sqlite3");
        let mut archive = HabitArchive::open(&db_path).unwrap();
        let archive_policy = ArchivePolicy::default();
        let hw_policy = HotwordPolicy {
            max_hotwords: 2,
            half_life_days: 7.0,
            min_score: 0.25,
            ..Default::default()
        };
        let now = 1_780_000_000u64;

        let items = vec![
            ExtractedHotword {
                text: "具身智能".to_owned(),
                pinyin: "ju shen zhi neng".to_owned(),
                score: 4.5,
                source: "baidu".to_owned(),
                collocations: vec![("具身".to_owned(), "智能".to_owned())],
            },
            ExtractedHotword {
                text: "低空经济".to_owned(),
                pinyin: "di kong jing ji".to_owned(),
                score: 3.5,
                source: "zhihu".to_owned(),
                collocations: vec![("低空".to_owned(), "经济".to_owned())],
            },
            ExtractedHotword {
                text: "弱热词条".to_owned(),
                pinyin: "ruo re ci tiao".to_owned(),
                score: 1.1,
                source: "toutiao".to_owned(),
                collocations: Vec::new(),
            },
        ];

        let rep = archive
            .upsert_hotwords(&items, now, &hw_policy, &archive_policy)
            .unwrap();
        assert_eq!(rep.inserted, 3);
        assert_eq!(rep.pruned, 1); // capped to 2
        assert_eq!(archive.stats().unwrap().active_hotwords, 2);

        let exported = archive
            .export_hotword_lexicon(now, &hw_policy, 10)
            .unwrap();
        assert_eq!(exported.len(), 2);
        assert_eq!(exported[0].text, "具身智能");
        assert_eq!(exported[1].text, "低空经济");

        // Personal bigram with high frequency outweighs capped hotword bigram on conflict.
        let mut personal_events = Vec::new();
        for i in 0..8u64 {
            personal_events.push(HabitEventInput {
                prefix: "具身".to_owned(),
                committed: "机器人".to_owned(),
                code: "jiqiren".to_owned(),
                prev_word: Some("具身".to_owned()),
                domain: Some("robotics".to_owned()),
                was_correction: true,
                timestamp_sec: now - i,
            });
        }
        archive
            .ingest_events(&personal_events, now, &archive_policy)
            .unwrap();

        let (unigrams, bigrams) = archive
            .extract_personal_bigrams(now, &archive_policy, 50)
            .unwrap();
        assert!(unigrams.iter().any(|(w, _)| w == "具身智能"));
        let hw_bi = bigrams
            .iter()
            .find(|(p, n, _)| p == "具身" && n == "智能")
            .map(|x| x.2)
            .unwrap();
        let p_bi = bigrams
            .iter()
            .find(|(p, n, _)| p == "具身" && n == "机器人")
            .map(|x| x.2)
            .unwrap();
        assert!(hw_bi <= 2.6 + 1e-4);
        assert!(p_bi > hw_bi);

        // After 60 days (>8 half-lives), hotwords decay below min_score and prune cleanly.
        let later = now + 60 * 86_400;
        let stale_rep = archive
            .upsert_hotwords(&[], later, &hw_policy, &archive_policy)
            .unwrap();
        assert_eq!(stale_rep.pruned, 2);
        assert_eq!(archive.stats().unwrap().active_hotwords, 0);
    }
}
