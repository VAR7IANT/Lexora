//! CLI & lightweight 1C2G VPS daemon for `lexora-personal-trainer`.

#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use lexora_intelligence::LoadedModelBundle;
use lexora_personal_trainer::adapter_train::AdapterTrainConfig;
use lexora_personal_trainer::archive::{ArchivePolicy, HabitArchive};
use lexora_personal_trainer::gate::GateConfig;
use lexora_personal_trainer::hotwords::{fetch_hotwords, HotwordPolicy};
use lexora_personal_trainer::signing::{
    generate_keypair_files, verify_adapter_bytes, AdapterSignatureManifest,
};
use lexora_personal_trainer::{run_incremental_cycle, unix_now_sec, RunCycleOptions};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print_usage();
        return ExitCode::SUCCESS;
    }

    let res = match args[0].as_str() {
        "keygen" => cmd_keygen(&args[1..]),
        "ingest" => cmd_ingest(&args[1..]),
        "fetch-hotwords" => cmd_fetch_hotwords(&args[1..]),
        "train" => cmd_train(&args[1..]),
        "verify" => cmd_verify(&args[1..]),
        "status" => cmd_status(&args[1..]),
        "daemon" => cmd_daemon(&args[1..]),
        other => Err(format!("unknown subcommand `{other}` (run `--help`)")),
    };

    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_keygen(args: &[String]) -> Result<(), String> {
    let out_dir = PathBuf::from(req_flag(args, "--out-dir")?);
    let (priv_path, pub_hex) = generate_keypair_files(&out_dir).map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::json!({
            "private_key_path": priv_path,
            "public_key_hex": pub_hex,
        })
    );
    Ok(())
}

fn cmd_ingest(args: &[String]) -> Result<(), String> {
    let db = PathBuf::from(req_flag(args, "--db")?);
    let input = PathBuf::from(req_flag(args, "--input")?);
    let mut policy = ArchivePolicy::default();
    if let Some(v) = opt_flag(args, "--max-events") {
        policy.max_events = v.parse().map_err(|_| "invalid --max-events")?;
    }
    let mut archive = HabitArchive::open(&db).map_err(|e| e.to_string())?;
    let report = archive
        .ingest_jsonl_file(&input, unix_now_sec(), &policy)
        .map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn cmd_fetch_hotwords(args: &[String]) -> Result<(), String> {
    let db = PathBuf::from(req_flag(args, "--db")?);
    let mut policy = HotwordPolicy::default();
    if let Some(sources) = opt_flag(args, "--sources") {
        policy.sources = parse_csv_list(sources);
    }
    if let Some(v) = opt_flag(args, "--max-hotwords") {
        policy.max_hotwords = v.parse().map_err(|_| "invalid --max-hotwords")?;
    }
    let now = unix_now_sec();
    let fetch_rep = fetch_hotwords(&policy);
    let mut archive = HabitArchive::open(&db).map_err(|e| e.to_string())?;
    let ingest_rep = archive
        .upsert_hotwords(&fetch_rep.accepted, now, &policy, &ArchivePolicy::default())
        .map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "fetched_sources": fetch_rep.fetched_sources,
            "failed_sources": fetch_rep.failed_sources,
            "raw_items": fetch_rep.raw_items,
            "accepted": fetch_rep.accepted.len(),
            "rejected": fetch_rep.rejected,
            "db_inserted": ingest_rep.inserted,
            "db_updated": ingest_rep.updated,
            "collocations_ingested": ingest_rep.collocations_ingested,
            "db_pruned": ingest_rep.pruned,
        }))
        .map_err(|e| e.to_string())?
    );
    Ok(())
}

fn cmd_train(args: &[String]) -> Result<(), String> {
    let opts = parse_cycle_options(args)?;
    let report = run_incremental_cycle(&opts).map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn cmd_verify(args: &[String]) -> Result<(), String> {
    let adapter_path = PathBuf::from(req_flag(args, "--adapter")?);
    let sig_path = PathBuf::from(req_flag(args, "--sig")?);
    let pubkey_hex = req_flag(args, "--pubkey")?;
    let base_path = PathBuf::from(req_flag(args, "--base-model")?);

    let adapter_bytes = fs::read(&adapter_path).map_err(|e| e.to_string())?;
    let sig_text = fs::read_to_string(&sig_path).map_err(|e| e.to_string())?;
    let manifest: AdapterSignatureManifest =
        serde_json::from_str(&sig_text).map_err(|e| e.to_string())?;

    let mut base_bundle =
        LoadedModelBundle::load_file(&base_path, None).map_err(|e| e.to_string())?;
    verify_adapter_bytes(
        &adapter_bytes,
        &manifest,
        pubkey_hex,
        &base_bundle.sha256_hex,
    )
    .map_err(|e| e.to_string())?;

    let adapter_bundle =
        LoadedModelBundle::from_bytes(&adapter_bytes, Some(&manifest.adapter_sha256))
            .map_err(|e| e.to_string())?;
    base_bundle
        .attach_personal_adapter(adapter_bundle)
        .map_err(|e| e.to_string())?;

    println!(
        "{}",
        serde_json::json!({
            "verified": true,
            "version": manifest.version,
            "adapter_sha256": manifest.adapter_sha256,
            "base_model_sha256": base_bundle.sha256_hex,
            "bytes": adapter_bytes.len(),
        })
    );
    Ok(())
}

fn cmd_status(args: &[String]) -> Result<(), String> {
    let db = PathBuf::from(req_flag(args, "--db")?);
    let archive = HabitArchive::open(&db).map_err(|e| e.to_string())?;
    let stats = archive.stats().map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&stats).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn cmd_daemon(args: &[String]) -> Result<(), String> {
    let inbox = PathBuf::from(req_flag(args, "--inbox")?);
    let interval_secs: u64 = opt_flag(args, "--interval-secs")
        .map(|s| s.parse().map_err(|_| "invalid --interval-secs"))
        .transpose()?
        .unwrap_or(3600);
    let min_new_events: usize = opt_flag(args, "--min-new-events")
        .map(|s| s.parse().map_err(|_| "invalid --min-new-events"))
        .transpose()?
        .unwrap_or(20);
    let hotwords_enabled = has_flag(args, "--hotwords");
    let hotwords_interval_secs: u64 = opt_flag(args, "--hotwords-interval-secs")
        .map(|s| s.parse().map_err(|_| "invalid --hotwords-interval-secs"))
        .transpose()?
        .unwrap_or(14_400);
    let min_new_hotwords: usize = opt_flag(args, "--min-new-hotwords")
        .map(|s| s.parse().map_err(|_| "invalid --min-new-hotwords"))
        .transpose()?
        .unwrap_or(1);
    let mut opts = parse_cycle_options(args)?;
    if let Some(sources) = opt_flag(args, "--hotwords-sources") {
        opts.hotword_policy.sources = parse_csv_list(sources);
    }

    fs::create_dir_all(&inbox).map_err(|e| e.to_string())?;
    let processed_dir = inbox.join("processed");
    fs::create_dir_all(&processed_dir).map_err(|e| e.to_string())?;

    let mut pending_new_events = 0usize;
    let mut pending_new_hotwords = 0usize;
    let mut last_hotword_fetch = 0u64;
    loop {
        let now = unix_now_sec();
        let ingested = drain_inbox(
            &opts.db_path,
            &inbox,
            &processed_dir,
            now,
            &opts.archive_policy,
        )?;
        pending_new_events += ingested;

        if hotwords_enabled && now.saturating_sub(last_hotword_fetch) >= hotwords_interval_secs {
            last_hotword_fetch = now;
            let fetch_rep = fetch_hotwords(&opts.hotword_policy);
            for (src, err) in &fetch_rep.failed_sources {
                eprintln!("[lexora-personal-trainer] hotword source `{src}` skipped: {err}");
            }
            if !fetch_rep.accepted.is_empty() {
                match HabitArchive::open(&opts.db_path).and_then(|mut arch| {
                    arch.upsert_hotwords(&fetch_rep.accepted, now, &opts.hotword_policy, &opts.archive_policy)
                }) {
                    Ok(hw_rep) => {
                        let touched = hw_rep.inserted + hw_rep.updated;
                        pending_new_hotwords += touched;
                        eprintln!(
                            "[lexora-personal-trainer] hotwords fetched={} accepted={} inserted={} updated={} collocations={} pruned={}",
                            fetch_rep.fetched_sources.join(","),
                            fetch_rep.accepted.len(),
                            hw_rep.inserted,
                            hw_rep.updated,
                            hw_rep.collocations_ingested,
                            hw_rep.pruned
                        );
                    }
                    Err(e) => {
                        eprintln!("[lexora-personal-trainer] hotword upsert failed (non-fatal): {e}");
                    }
                }
            }
        }

        if pending_new_events >= min_new_events
            || (hotwords_enabled && pending_new_hotwords >= min_new_hotwords)
        {
            match run_incremental_cycle(&opts) {
                Ok(report) => {
                    eprintln!(
                        "[lexora-personal-trainer] cycle={} promoted={} hotwords={} ppl={:.3}->{:.3} general={:.1}%->{:.1}% ({:.1}s)",
                        report.version,
                        report.promoted,
                        report.hotwords_exported,
                        report.gate_report.personal_ppl_base,
                        report.gate_report.personal_ppl_adapted,
                        report.gate_report.general_top1_base_pct,
                        report.gate_report.general_top1_adapted_pct,
                        report.train_summary.elapsed_secs
                    );
                    pending_new_events = 0;
                    pending_new_hotwords = 0;
                }
                Err(e) => {
                    eprintln!("[lexora-personal-trainer] cycle skipped/failed: {e}");
                }
            }
        }
        thread::sleep(Duration::from_secs(interval_secs.max(10)));
    }
}

fn drain_inbox(
    db_path: &Path,
    inbox: &Path,
    processed_dir: &Path,
    now_sec: u64,
    policy: &ArchivePolicy,
) -> Result<usize, String> {
    let mut files: Vec<PathBuf> = fs::read_dir(inbox)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "jsonl"))
        .collect();
    files.sort();
    if files.is_empty() {
        return Ok(0);
    }
    let mut archive = HabitArchive::open(db_path).map_err(|e| e.to_string())?;
    let mut accepted = 0usize;
    for file in files {
        match archive.ingest_jsonl_file(&file, now_sec, policy) {
            Ok(rep) => {
                accepted += rep.accepted;
                if let Some(name) = file.file_name() {
                    let dst = processed_dir.join(format!("{now_sec}-{}", name.to_string_lossy()));
                    let _ = fs::rename(&file, dst);
                }
            }
            Err(e) => {
                eprintln!(
                    "[lexora-personal-trainer] failed to ingest {}: {e}",
                    file.display()
                );
            }
        }
    }
    Ok(accepted)
}

fn parse_cycle_options(args: &[String]) -> Result<RunCycleOptions, String> {
    let db_path = PathBuf::from(req_flag(args, "--db")?);
    let base_model_path = PathBuf::from(req_flag(args, "--base-model")?);
    let out_dir = PathBuf::from(req_flag(args, "--out-dir")?);

    let mut train_config = AdapterTrainConfig::default();
    if let Some(v) = opt_flag(args, "--steps") {
        train_config.steps = v.parse().map_err(|_| "invalid --steps")?;
    }
    if let Some(v) = opt_flag(args, "--batch-size") {
        train_config.batch_size = v.parse().map_err(|_| "invalid --batch-size")?;
    }
    if let Some(v) = opt_flag(args, "--bottleneck") {
        train_config.bottleneck_dim = v.parse().map_err(|_| "invalid --bottleneck")?;
    }
    if let Some(v) = opt_flag(args, "--lr") {
        train_config.learning_rate = v.parse().map_err(|_| "invalid --lr")?;
    }
    if let Some(v) = opt_flag(args, "--lambda-kl") {
        train_config.lambda_kl = v.parse().map_err(|_| "invalid --lambda-kl")?;
    }
    if let Some(v) = opt_flag(args, "--ema-decay") {
        train_config.ema_decay = v.parse().map_err(|_| "invalid --ema-decay")?;
    }
    if let Some(v) = opt_flag(args, "--max-seconds") {
        train_config.max_train_secs = v.parse().map_err(|_| "invalid --max-seconds")?;
    }

    let mut gate_config = GateConfig::default();
    if let Some(v) = opt_flag(args, "--max-general-drop") {
        gate_config.max_general_drop_pct = v.parse().map_err(|_| "invalid --max-general-drop")?;
    }
    if let Some(v) = opt_flag(args, "--min-personal-gain") {
        gate_config.min_personal_ppl_gain = v.parse().map_err(|_| "invalid --min-personal-gain")?;
    }

    let max_hotwords: usize = opt_flag(args, "--max-hotwords")
        .map(|s| s.parse().map_err(|_| "invalid --max-hotwords"))
        .transpose()?
        .unwrap_or(3_000);
    let mut hotword_policy = HotwordPolicy::default();
    hotword_policy.max_hotwords = max_hotwords;

    Ok(RunCycleOptions {
        db_path,
        base_model_path,
        expected_base_sha256: opt_flag(args, "--base-sha256").map(ToOwned::to_owned),
        out_dir,
        replay_corpus_path: opt_flag(args, "--replay").map(PathBuf::from),
        homophone_gate_tsv: opt_flag(args, "--gate-tsv").map(PathBuf::from),
        signing_key_path: opt_flag(args, "--signing-key").map(PathBuf::from),
        archive_policy: ArchivePolicy::default(),
        train_config,
        gate_config,
        max_personal_tokens: opt_flag(args, "--max-personal-tokens")
            .map(|s| s.parse().map_err(|_| "invalid --max-personal-tokens"))
            .transpose()?
            .unwrap_or(20_000),
        max_replay_tokens: opt_flag(args, "--max-replay-tokens")
            .map(|s| s.parse().map_err(|_| "invalid --max-replay-tokens"))
            .transpose()?
            .unwrap_or(4_000),
        max_personal_bigrams: 4_000,
        hotword_policy,
        max_hotwords,
        now_unix_sec: None,
    })
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn parse_csv_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn opt_flag<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let mut i = 0;
    while i + 1 < args.len() {
        if args[i] == flag {
            return Some(&args[i + 1]);
        }
        i += 1;
    }
    None
}

fn req_flag<'a>(args: &'a [String], flag: &str) -> Result<&'a str, String> {
    opt_flag(args, flag).ok_or_else(|| format!("missing required argument `{flag}`"))
}

fn print_usage() {
    println!(
        "lexora-personal-trainer — 1C2G VPS Personal Habit Archiver & Frozen-Base Adapter Trainer

USAGE:
  lexora-personal-trainer keygen         --out-dir <dir>
  lexora-personal-trainer ingest         --db <sqlite> --input <events.jsonl> [--max-events 100000]
  lexora-personal-trainer fetch-hotwords --db <sqlite> [--sources baidu,bilibili,zhihu,toutiao] [--max-hotwords 3000]
  lexora-personal-trainer train          --db <sqlite> --base-model <v3.lxmd> --out-dir <dir>
                                         [--base-sha256 <64-hex>] [--replay <corpus.txt>]
                                         [--gate-tsv <homophone_context.tsv>] [--signing-key <key>]
                                         [--max-hotwords 3000] [--steps 200] [--batch-size 16]
                                         [--bottleneck 64] [--lr 0.0015] [--lambda-kl 0.35]
                                         [--ema-decay 0.7] [--max-seconds 600]
  lexora-personal-trainer verify         --adapter <file.lxmd> --sig <file.sig.json>
                                         --pubkey <hex> --base-model <v3.lxmd>
  lexora-personal-trainer status         --db <sqlite>
  lexora-personal-trainer daemon         --inbox <dir> --db <sqlite> --base-model <v3.lxmd>
                                         --out-dir <dir> [--interval-secs 3600] [--min-new-events 20]
                                         [--hotwords] [--hotwords-sources baidu,bilibili,zhihu,toutiao]
                                         [--hotwords-interval-secs 14400] [--min-new-hotwords 1]"
    );
}
