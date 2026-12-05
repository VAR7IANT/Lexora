#!/usr/bin/env python3
"""Attaches to an already-running detached Lexora Colab GPU session, waits for completion
(up to --max-duration-sec), downloads the exported LXMD model & report JSON,
ALWAYS stops that session in `finally`, and records the final run & CU telemetry.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import time
from pathlib import Path

from budget_guard import (
    REPO_ROOT,
    RunRecord,
    query_colab_sessions,
    query_colab_usage,
    save_run_record,
    utc_now,
)


def run_cmd(cmd: list[str], timeout: int = 180, check: bool = True) -> subprocess.CompletedProcess[str]:
    print(f"[attach] $ {' '.join(cmd)}", flush=True)
    proc = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, check=False)
    if proc.stdout:
        print(proc.stdout.rstrip(), flush=True)
    if proc.stderr:
        print(proc.stderr.rstrip(), file=sys.stderr, flush=True)
    if check and proc.returncode != 0:
        raise RuntimeError(f"Command failed (rc={proc.returncode}): {' '.join(cmd)}")
    return proc


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--session", required=True)
    parser.add_argument("--run-id", required=True)
    parser.add_argument("--max-duration-sec", type=int, default=3600)
    args = parser.parse_args()

    run_json_path = REPO_ROOT / "training" / "runs" / f"{args.run_id}.json"
    raw = json.loads(run_json_path.read_text(encoding="utf-8"))
    record = RunRecord(**raw)
    record.max_duration_sec = args.max_duration_sec

    poll_local = REPO_ROOT / "training" / "runs" / args.run_id / "artifacts" / "remote_poll.py"
    weights_dir = REPO_ROOT / "models" / "weights"
    reports_dir = REPO_ROOT / "training" / "reports"
    weights_dir.mkdir(parents=True, exist_ok=True)
    reports_dir.mkdir(parents=True, exist_ok=True)

    t_start = time.time()
    try:
        while True:
            elapsed = time.time() - t_start
            if elapsed > args.max_duration_sec:
                raise TimeoutError(f"Exceeded max_duration_sec={args.max_duration_sec}")
            try:
                proc = run_cmd(
                    ["colab", "exec", "-s", args.session, "--timeout", "60", "-f", str(poll_local)],
                    timeout=90,
                    check=False,
                )
                out = proc.stdout or ""
                if "done=True" in out:
                    print(f"[attach] Training complete after {elapsed:.1f}s attach wait!", flush=True)
                    break
                if "alive=False" in out and "done=False" in out:
                    raise RuntimeError(f"Remote training exited without report:\n{out}")
            except subprocess.TimeoutExpired:
                print("[attach] Poll timed out; retrying in 30s...", flush=True)
            time.sleep(30)

        local_lxmd = weights_dir / f"{args.run_id}.lxmd"
        local_report = reports_dir / f"{args.run_id}_report.json"
        run_cmd(
            ["colab", "download", "-s", args.session, f"/content/lexora_out/{args.run_id}.lxmd", str(local_lxmd)],
            timeout=300,
        )
        run_cmd(
            ["colab", "download", "-s", args.session, f"/content/lexora_out/{args.run_id}_report.json", str(local_report)],
            timeout=120,
        )
        report_data = json.loads(local_report.read_text(encoding="utf-8"))
        record.status = "completed"
        record.best_model_path = str(local_lxmd)
        record.checkpoint_path = f"/content/lexora_out/{args.run_id}_best.pt (exported to {local_lxmd.name})"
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
        raise
    finally:
        run_cmd(["colab", "stop", "-s", args.session], timeout=90, check=False)
        record.session_cleaned = True
        time.sleep(2)
        post_usage = query_colab_usage()
        _, post_sess = query_colab_sessions()
        print(f"[attach] Post-run sessions:\n{post_sess}", flush=True)
        record.end_time_utc = utc_now()
        record.end_balance_cu = post_usage.balance_cu
        record.end_rate_per_hr = post_usage.usage_rate_per_hr
        if record.start_balance_cu is not None and record.end_balance_cu is not None:
            record.observed_cu_delta = round(record.start_balance_cu - record.end_balance_cu, 4)
        save_run_record(record)
        print(
            f"[budget] Post-run balance={record.end_balance_cu} CU (delta={record.observed_cu_delta} CU), cleaned={record.session_cleaned}",
            flush=True,
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
