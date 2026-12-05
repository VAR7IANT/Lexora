#!/usr/bin/env python3
"""Autonomous Google Colab CLI GPU job orchestrator for Lexora.

Workflow:
1. Queries real `colab usage` and `colab sessions` via budget_guard.
2. Enforces strict CU reserve (never below 25.0 CU hard floor / 20.0 CU reserve) & stage cap.
3. Exports benchmark holdout strings (never training data) to enforce zero-leakage filtering on VM.
4. Creates an isolated named Colab GPU session (`lexora-<stage>-<ts>`).
5. Uploads training scripts & holdout guard, runs PyTorch AMP training with timeout protection.
6. Downloads trained LXMD model bundle, report JSON, and best checkpoint metadata.
7. ALWAYS terminates ONLY the session it created in a `finally` block and re-verifies `colab sessions` & `colab usage`.
8. Persists full run record & CU ledger to training/runs/ and training/state/.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

from budget_guard import (
    REPO_ROOT,
    RunRecord,
    check_budget_before_launch,
    get_git_sha,
    load_ledger,
    query_colab_sessions,
    query_colab_usage,
    save_run_record,
    utc_now,
)


def run_cmd(cmd: list[str], timeout: int = 180, check: bool = True) -> subprocess.CompletedProcess[str]:
    print(f"[colab-job] $ {' '.join(cmd)}", flush=True)
    proc = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, check=False)
    if proc.stdout:
        print(proc.stdout.rstrip(), flush=True)
    if proc.stderr:
        print(proc.stderr.rstrip(), file=sys.stderr, flush=True)
    if check and proc.returncode != 0:
        raise RuntimeError(f"Command failed (rc={proc.returncode}): {' '.join(cmd)}")
    return proc


def build_holdout_file(dest: Path) -> Path:
    bench_dir = REPO_ROOT / "benchmarks" / "quality"
    lines: set[str] = set()
    for tsv in bench_dir.glob("*.tsv"):
        for raw in tsv.read_text(encoding="utf-8").splitlines():
            if not raw or raw.startswith("#"):
                continue
            for col in raw.split("\t"):
                col = col.strip()
                if len(col) >= 6 and any("\u4e00" <= ch <= "\u9fff" for ch in col):
                    lines.add(col)
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_text("\n".join(sorted(lines)) + "\n", encoding="utf-8")
    return dest


def main() -> int:
    parser = argparse.ArgumentParser(description="Run a budgeted GPU training job on Google Colab")
    parser.add_argument("--config", required=True, help="Path to JSON training config")
    parser.add_argument("--max-cu", type=float, default=None, help="Override stage max CU cap")
    args = parser.parse_args()

    cfg_path = Path(args.config)
    cfg = json.loads(cfg_path.read_text(encoding="utf-8"))
    stage = cfg["stage"]
    gpu = cfg.get("gpu", "L4")
    stage_max_cu = float(args.max_cu if args.max_cu is not None else cfg.get("stage_max_cu", 5.0))
    est_cost_cu = float(cfg.get("estimated_cost_cu", 1.0))
    max_dur = int(cfg.get("max_duration_sec", 1200))

    ts = datetime.now(timezone.utc).strftime("%Y%m%d_%H%M%S")
    run_id = f"{stage}_{ts}"
    session_name = f"lexora-{stage.replace('_', '-')}-{ts[-6:]}"

    # 1. Pre-flight budget & session check
    pre_usage = query_colab_usage()
    ok_sess, pre_sess_out = query_colab_sessions()
    ledger = load_ledger()
    spent_so_far = sum(
        max(0.0, float(r.get("observed_cu_delta") or 0.0))
        for r in ledger.get("runs", [])
    )
    approved, msg = check_budget_before_launch(est_cost_cu, stage_max_cu, pre_usage, spent_so_far)
    print(f"[budget] {msg}", flush=True)
    if not approved:
        return 2

    record = RunRecord(
        run_id=run_id,
        stage=stage,
        git_sha=get_git_sha(),
        dataset_version="lexora-corpus-v1.0",
        model_config=cfg,
        gpu_type=gpu,
        max_budget_cu=stage_max_cu,
        estimated_cost_cu=est_cost_cu,
        max_duration_sec=max_dur,
        start_time_utc=utc_now(),
        start_balance_cu=pre_usage.balance_cu,
        start_rate_per_hr=pre_usage.usage_rate_per_hr,
        status="launching",
        session_name=session_name,
        next_stage=cfg.get("next_stage"),
    )
    save_run_record(record)

    art_dir = REPO_ROOT / "training" / "runs" / run_id / "artifacts"
    art_dir.mkdir(parents=True, exist_ok=True)
    holdout_local = build_holdout_file(art_dir / "holdout.txt")
    weights_dir = REPO_ROOT / "models" / "weights"
    weights_dir.mkdir(parents=True, exist_ok=True)
    reports_dir = REPO_ROOT / "training" / "reports"
    reports_dir.mkdir(parents=True, exist_ok=True)

    session_created = False
    gpu_candidates = cfg.get("gpu_fallback", [gpu, "T4", "A100"])
    # Deduplicate preserving order
    gpu_chain: list[str] = []
    for g in gpu_candidates:
        if g not in gpu_chain:
            gpu_chain.append(g)

    try:
        # 2. Allocate isolated GPU session with automatic fallback if a GPU pool returns 503
        allocated_gpu = None
        last_err: Exception | None = None
        for cand_gpu in gpu_chain:
            try:
                print(f"[colab-job] Requesting GPU={cand_gpu} (session={session_name})...", flush=True)
                run_cmd(["colab", "new", "-s", session_name, "--gpu", cand_gpu], timeout=75)
                allocated_gpu = cand_gpu
                session_created = True
                break
            except Exception as exc:
                last_err = exc
                print(f"[colab-job] GPU={cand_gpu} unavailable ({exc}); cleaning up and trying next...", flush=True)
                run_cmd(["colab", "stop", "-s", session_name], timeout=30, check=False)
        if not session_created or allocated_gpu is None:
            raise RuntimeError(f"All requested GPUs failed {gpu_chain}: {last_err}")

        record.gpu_type = allocated_gpu
        record.status = "running"
        save_run_record(record)

        # 3. Inspect remote GPU & upload scripts
        run_cmd(["colab", "status", "-s", session_name], timeout=60, check=False)
        run_cmd(
            ["colab", "upload", "-s", session_name, str(REPO_ROOT / "training" / "scripts" / "export_lxmd.py"), "/content/export_lxmd.py"],
            timeout=120,
        )
        run_cmd(
            ["colab", "upload", "-s", session_name, str(REPO_ROOT / "training" / "scripts" / "train_context_lm.py"), "/content/train_context_lm.py"],
            timeout=120,
        )
        run_cmd(
            ["colab", "upload", "-s", session_name, str(holdout_local), "/content/holdout.txt"],
            timeout=120,
        )

        # 4. Launch training script detached on remote VM so transient WebSocket drops never kill training
        cmd_list = [
            "python3",
            "/content/train_context_lm.py",
            "--arch", str(cfg["arch"]),
            "--vocab-size", str(cfg["vocab_size"]),
            "--hidden-dim", str(cfg["hidden_dim"]),
            "--num-layers", str(cfg["num_layers"]),
            "--num-heads", str(cfg.get("num_heads", 4)),
            "--seq-len", str(cfg.get("seq_len", 64)),
            "--batch-size", str(cfg.get("batch_size", 256)),
            "--max-steps", str(cfg["max_steps"]),
            "--eval-every", str(cfg.get("eval_every", 500)),
            "--patience", str(cfg.get("patience", 4)),
            "--lr", str(cfg.get("lr", 0.002)),
            "--wiki-max-docs", str(cfg.get("wiki_max_docs", 250000)),
            "--seed", str(cfg.get("seed", 42)),
            "--holdout", "/content/holdout.txt",
            "--git-sha", str(record.git_sha),
            "--run-id", str(run_id),
        ]
        launch_py = (
            "import subprocess, json, pathlib\n"
            f"cmd = {cmd_list!r}\n"
            "log_f = open('/content/train.log', 'w', encoding='utf-8')\n"
            "p = subprocess.Popen(cmd, stdout=log_f, stderr=subprocess.STDOUT, start_new_session=True)\n"
            "pathlib.Path('/content/train.pid').write_text(str(p.pid))\n"
            "print(f'LAUNCHED pid={p.pid}', flush=True)\n"
        )
        runner_local = art_dir / "remote_launch.py"
        runner_local.write_text(launch_py, encoding="utf-8")
        run_cmd(
            ["colab", "exec", "-s", session_name, "--timeout", "120", "-f", str(runner_local)],
            timeout=150,
        )

        # Poll remote job cleanly every 30s (immune to WebSocket disconnects!)
        poll_py = (
            "import os, pathlib\n"
            "pid = int(pathlib.Path('/content/train.pid').read_text().strip())\n"
            "alive = pathlib.Path(f'/proc/{pid}').exists()\n"
            f"done = pathlib.Path('/content/lexora_out/{run_id}_report.json').exists()\n"
            "lines = pathlib.Path('/content/train.log').read_text(encoding='utf-8', errors='replace').splitlines()\n"
            "tail = '\\n'.join(lines[-8:])\n"
            "print(f'STATUS alive={alive} done={done} lines={len(lines)}')\n"
            "print(tail, flush=True)\n"
        )
        poll_local = art_dir / "remote_poll.py"
        poll_local.write_text(poll_py, encoding="utf-8")

        t_start = time.time()
        while True:
            time.sleep(30)
            elapsed = time.time() - t_start
            if elapsed > max_dur:
                raise TimeoutError(f"Remote training exceeded max_duration_sec={max_dur}s")
            try:
                proc = run_cmd(
                    ["colab", "exec", "-s", session_name, "--timeout", "60", "-f", str(poll_local)],
                    timeout=90,
                    check=False,
                )
                out = proc.stdout or ""
                if "done=True" in out:
                    print(f"[colab-job] Remote training completed in {elapsed:.1f}s!", flush=True)
                    break
                if "alive=False" in out and "done=False" in out:
                    raise RuntimeError(f"Remote training process exited without producing report:\n{out}")
            except subprocess.TimeoutExpired:
                print("[colab-job] Poll timed out; retrying next cycle...", flush=True)

        # 5. Download exported LXMD model & report JSON
        local_lxmd = weights_dir / f"{run_id}.lxmd"
        local_report = reports_dir / f"{run_id}_report.json"
        run_cmd(
            ["colab", "download", "-s", session_name, f"/content/lexora_out/{run_id}.lxmd", str(local_lxmd)],
            timeout=300,
        )
        run_cmd(
            ["colab", "download", "-s", session_name, f"/content/lexora_out/{run_id}_report.json", str(local_report)],
            timeout=120,
        )

        report_data = json.loads(local_report.read_text(encoding="utf-8"))
        record.status = "completed"
        record.best_model_path = str(local_lxmd)
        record.checkpoint_path = f"/content/lexora_out/{run_id}_best.pt (ephemeral, exported to {local_lxmd.name})"
        record.metrics = {
            "gpu_name": report_data.get("gpu_name"),
            "param_count": report_data.get("param_count"),
            "best_val_ppl": report_data.get("best_val_ppl"),
            "test_ppl_fp32": report_data.get("test_ppl_fp32"),
            "test_ppl_int8": report_data.get("test_ppl_int8"),
            "train_seconds": report_data.get("train_seconds"),
            "avg_tokens_per_sec": report_data.get("avg_tokens_per_sec"),
            "vram_peak_mb": report_data.get("vram_peak_mb"),
            "file_bytes": report_data.get("export", {}).get("file_bytes"),
            "sha256": report_data.get("export", {}).get("sha256"),
        }
    except Exception as exc:
        record.status = f"failed: {exc}"
        print(f"[colab-job] ERROR: {exc}", file=sys.stderr, flush=True)
        raise
    finally:
        # 6. Mandatory cleanup of ONLY our own session
        if session_created:
            try:
                run_cmd(["colab", "stop", "-s", session_name], timeout=90, check=False)
                record.session_cleaned = True
            except Exception as stop_exc:
                print(f"[colab-job] WARNING: failed to stop {session_name}: {stop_exc}", file=sys.stderr)
        time.sleep(2)
        post_usage = query_colab_usage()
        _, post_sess = query_colab_sessions()
        print(f"[colab-job] Post-run sessions:\n{post_sess}", flush=True)
        record.end_time_utc = utc_now()
        record.end_balance_cu = post_usage.balance_cu
        record.end_rate_per_hr = post_usage.usage_rate_per_hr
        if record.start_balance_cu is not None and record.end_balance_cu is not None:
            delta = round(record.start_balance_cu - record.end_balance_cu, 4)
            record.observed_cu_delta = delta
            if pre_usage.active_assignments and pre_usage.active_assignments > 0:
                record.unattributed_drift_note = "Other account sessions were active during this run; CU delta includes account-wide billing."
            elif delta == 0.0:
                record.unattributed_drift_note = "Colab billing balance updates with a short delay; re-check later for settled delta."
        save_run_record(record)
        print(
            f"[budget] Post-run balance={record.end_balance_cu} CU (delta={record.observed_cu_delta} CU), cleaned={record.session_cleaned}",
            flush=True,
        )

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
