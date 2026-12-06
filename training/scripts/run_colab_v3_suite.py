"""Autonomous Google Colab Pro multi-scale GPU training orchestrator for Lexora v3.

Reuses a SINGLE Colab GPU session (L4/A100/T4 fallback) and cached prepared dataset to train
and compare all required model scales sequentially:
  1. v3_gru_6m          (~6.1M GRU, D=448, L=2)
  2. v3_gru_10m         (~10.1M GRU, D=512, L=3)
  3. v3_gru_15m         (~15.2M GRU, D=640, L=3, saves teacher ckpt)
  4. v3_transformer_10m (~10.0M Causal Transformer, D=384, L=6, H=8)
  5. v3_gru_6m_kd       (~6.1M GRU Student distilled from 15M GRU Teacher)

Safety invariants:
- Queries real live Colab balance before launch AND between models.
- Enforces hard floor >= 25.0 CU and stage budget <= 20.0 CU.
- Never touches non-`lexora-*` sessions; ALWAYS terminates its own session in `finally`.
- Downloads each `.lxmd` and `_report.json` immediately after each model completes.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import subprocess
import sys
import time
from pathlib import Path

from budget_guard import (
    HARD_FLOOR_CU,
    LEDGER_PATH,
    check_budget_before_launch,
    load_ledger,
    query_colab_usage,
)


def save_ledger(ledger: dict) -> None:
    ledger["updated_at_utc"] = dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    LEDGER_PATH.parent.mkdir(parents=True, exist_ok=True)
    LEDGER_PATH.write_text(json.dumps(ledger, indent=2, ensure_ascii=False), encoding="utf-8")

ROOT = Path(__file__).resolve().parents[2]
SCRIPTS_DIR = Path(__file__).resolve().parent
WEIGHTS_DIR = ROOT / "models" / "weights"
REPORTS_DIR = ROOT / "training" / "reports"
RUNS_DIR = ROOT / "training" / "runs"

DEFAULT_MODELS = [
    {
        "name": "v3_gru_6m",
        "arch": "gru",
        "vocab_size": 6000,
        "hidden_dim": 448,
        "num_layers": 2,
        "num_heads": 8,
        "batch_size": 384,
        "max_steps": 7000,
        "eval_every": 1000,
        "lr": 0.0022,
        "homo_weight": 0.35,
    },
    {
        "name": "v3_gru_10m",
        "arch": "gru",
        "vocab_size": 6000,
        "hidden_dim": 512,
        "num_layers": 3,
        "num_heads": 8,
        "batch_size": 320,
        "max_steps": 7000,
        "eval_every": 1000,
        "lr": 0.0020,
        "homo_weight": 0.35,
    },
    {
        "name": "v3_gru_15m",
        "arch": "gru",
        "vocab_size": 6000,
        "hidden_dim": 640,
        "num_layers": 3,
        "num_heads": 8,
        "batch_size": 256,
        "max_steps": 6500,
        "eval_every": 1000,
        "lr": 0.0018,
        "homo_weight": 0.35,
        "save_teacher": True,
    },
    {
        "name": "v3_transformer_10m",
        "arch": "transformer",
        "vocab_size": 6000,
        "hidden_dim": 384,
        "num_layers": 6,
        "num_heads": 8,
        "batch_size": 256,
        "max_steps": 6000,
        "eval_every": 1000,
        "lr": 0.0016,
        "homo_weight": 0.35,
    },
    {
        "name": "v3_gru_6m_kd",
        "arch": "gru",
        "vocab_size": 6000,
        "hidden_dim": 448,
        "num_layers": 2,
        "num_heads": 8,
        "batch_size": 384,
        "max_steps": 7000,
        "eval_every": 1000,
        "lr": 0.0022,
        "homo_weight": 0.35,
        "teacher_from": "v3_gru_15m",
        "kd_alpha": 0.30,
    },
]


def run_cmd(cmd: list[str], timeout: int = 180, check: bool = True) -> subprocess.CompletedProcess[str]:
    print(f"[v3-suite] $ {' '.join(cmd)}", flush=True)
    proc = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, encoding="utf-8", errors="replace")
    if proc.stdout.strip():
        print(proc.stdout.strip(), flush=True)
    if proc.stderr.strip():
        print(proc.stderr.strip(), file=sys.stderr, flush=True)
    if check and proc.returncode != 0:
        raise RuntimeError(f"Command failed (rc={proc.returncode}): {' '.join(cmd)}")
    return proc


def git_head_sha() -> str:
    try:
        return subprocess.check_output(["git", "rev-parse", "--short", "HEAD"], cwd=ROOT, text=True).strip()
    except Exception:
        return "unknown"


def build_combined_holdout(out_path: Path) -> None:
    lines: set[str] = set()
    # 1. Legacy 481 benchmarks
    for tsv in (ROOT / "benchmarks" / "quality").glob("*.tsv"):
        for line in tsv.read_text(encoding="utf-8").splitlines():
            line = line.strip()
            if not line or line.startswith("#"):
                continue
            parts = line.split("\t")
            for p in parts[1:]:
                if len(p) >= 4 and any("\u4e00" <= c <= "\u9fff" for c in p):
                    lines.add(p)
    # 2. v3_large 10,088 holdout texts
    v3h = ROOT / "benchmarks" / "quality" / "v3_large" / "holdout_texts.txt"
    if v3h.exists():
        for line in v3h.read_text(encoding="utf-8").splitlines():
            t = line.strip()
            if len(t) >= 4:
                lines.add(t)
    out_path.write_text("\n".join(sorted(lines)) + "\n", encoding="utf-8")
    print(f"[v3-suite] Combined holdout markers: {len(lines):,}", flush=True)


def run_one_remote_model(
    session: str,
    model_cfg: dict,
    suite_ts: str,
    sha: str,
    art_dir: Path,
    teacher_remote_paths: dict[str, str],
) -> tuple[str, Path, Path]:
    run_id = f"{model_cfg['name']}_{suite_ts}"
    cli_args = [
        "--arch", model_cfg["arch"],
        "--vocab-size", str(model_cfg["vocab_size"]),
        "--hidden-dim", str(model_cfg["hidden_dim"]),
        "--num-layers", str(model_cfg["num_layers"]),
        "--num-heads", str(model_cfg["num_heads"]),
        "--seq-len", "64",
        "--batch-size", str(model_cfg["batch_size"]),
        "--max-steps", str(model_cfg["max_steps"]),
        "--eval-every", str(model_cfg["eval_every"]),
        "--patience", "4",
        "--lr", str(model_cfg["lr"]),
        "--homo-weight", str(model_cfg["homo_weight"]),
        "--afaf-max-docs", "160000",
        "--wiki-max-docs", "150000",
        "--seed", "42",
        "--holdout", "/content/holdout_v3.txt",
        "--git-sha", sha,
        "--run-id", run_id,
    ]
    if model_cfg.get("save_teacher"):
        cli_args.append("--save-teacher")
    if model_cfg.get("teacher_from"):
        tp = teacher_remote_paths.get(model_cfg["teacher_from"])
        if tp:
            cli_args.extend(["--teacher-ckpt", tp, "--kd-alpha", str(model_cfg.get("kd_alpha", 0.30))])

    log_remote = f"/content/{run_id}.log"
    pid_remote = f"/content/{run_id}.pid"
    done_remote = f"/content/lexora_out/{run_id}_report.json"

    launch_script = art_dir / f"launch_{run_id}.py"
    launch_script.write_text(
        f"import subprocess, sys, os\n"
        f"os.chdir('/content')\n"
        f"cmd = [sys.executable, '/content/train_context_lm_v3.py'] + {cli_args!r}\n"
        f"logf = open({log_remote!r}, 'w', encoding='utf-8')\n"
        f"p = subprocess.Popen(cmd, stdout=logf, stderr=subprocess.STDOUT, start_new_session=True)\n"
        f"open({pid_remote!r}, 'w').write(str(p.pid))\n"
        f"print('LAUNCHED', {run_id!r}, 'pid=' + str(p.pid), flush=True)\n",
        encoding="utf-8",
    )
    poll_script = art_dir / f"poll_{run_id}.py"
    poll_script.write_text(
        f"import os, pathlib\n"
        f"pid = int(pathlib.Path({pid_remote!r}).read_text().strip())\n"
        f"alive = False\n"
        f"try:\n"
        f"    os.kill(pid, 0)\n"
        f"    st = pathlib.Path(f'/proc/{{pid}}/status').read_text()\n"
        f"    alive = 'State:\\tZ' not in st\n"
        f"except Exception:\n"
        f"    alive = False\n"
        f"done = pathlib.Path({done_remote!r}).exists()\n"
        f"log_p = pathlib.Path({log_remote!r})\n"
        f"lines = log_p.read_text(encoding='utf-8', errors='replace').splitlines() if log_p.exists() else []\n"
        f"print(f'STATUS alive={{alive}} done={{done}} lines={{len(lines)}}')\n"
        f"for l in lines[-6:]: print(l)\n",
        encoding="utf-8",
    )

    run_cmd(["colab", "exec", "-s", session, "--timeout", "120", "-f", str(launch_script)], timeout=150)

    t0 = time.time()
    max_sec = 7200
    consec_timeouts = 0
    while True:
        time.sleep(35)
        try:
            pr = run_cmd(
                ["colab", "exec", "-s", session, "--timeout", "60", "-f", str(poll_script)],
                timeout=120,
                check=False,
            )
            consec_timeouts = 0
        except subprocess.TimeoutExpired:
            consec_timeouts += 1
            print(
                f"[v3-suite] Transient poll timeout #{consec_timeouts} for {run_id}; retrying...",
                flush=True,
            )
            if consec_timeouts >= 8:
                raise TimeoutError(f"{run_id} poll timed out {consec_timeouts} times consecutively")
            continue
        out = pr.stdout or ""
        if "done=True" in out:
            print(f"[v3-suite] {run_id} finished in {time.time() - t0:.1f}s!", flush=True)
            break
        if "alive=False" in out and "done=False" in out:
            raise RuntimeError(f"Remote training died early for {run_id}:\n{out}")
        if time.time() - t0 > max_sec:
            raise TimeoutError(f"{run_id} exceeded {max_sec}s")

    WEIGHTS_DIR.mkdir(parents=True, exist_ok=True)
    REPORTS_DIR.mkdir(parents=True, exist_ok=True)
    local_lxmd = WEIGHTS_DIR / f"{run_id}.lxmd"
    local_rep = REPORTS_DIR / f"{run_id}_report.json"
    run_cmd(["colab", "download", "-s", session, f"/content/lexora_out/{run_id}.lxmd", str(local_lxmd)], timeout=240)
    run_cmd(["colab", "download", "-s", session, done_remote, str(local_rep)], timeout=120)
    if model_cfg.get("save_teacher"):
        teacher_remote_paths[model_cfg["name"]] = f"/content/lexora_out/{run_id}_teacher.pt"
    return run_id, local_lxmd, local_rep


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--max-cu", type=float, default=20.0)
    parser.add_argument("--models", type=str, default="all", help="Comma-separated model names or 'all'")
    args = parser.parse_args()

    selected = DEFAULT_MODELS
    if args.models != "all":
        want = {m.strip() for m in args.models.split(",") if m.strip()}
        selected = [m for m in DEFAULT_MODELS if m["name"] in want]
        if not selected:
            raise ValueError(f"No models matched --models={args.models}")

    ledger = load_ledger()
    tel_start = query_colab_usage()
    est_cu = 1.2 * len(selected)
    ok, msg = check_budget_before_launch(est_cu, args.max_cu, tel_start, spent_so_far=0.0)
    print(f"[budget] {msg}", flush=True)
    if not ok:
        raise RuntimeError(f"Budget check denied: {msg}")

    suite_ts = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%d_%H%M%S")
    session = f"lexora-v3-suite-{suite_ts[-6:]}"
    art_dir = RUNS_DIR / f"v3_suite_{suite_ts}" / "artifacts"
    art_dir.mkdir(parents=True, exist_ok=True)
    holdout_file = art_dir / "holdout_v3.txt"
    build_combined_holdout(holdout_file)
    sha = git_head_sha()

    chosen_gpu = None
    for gpu in ["L4", "A100", "T4"]:
        print(f"[v3-suite] Requesting GPU={gpu} (session={session})...", flush=True)
        try:
            run_cmd(["colab", "new", "-s", session, "--gpu", gpu], timeout=150)
            chosen_gpu = gpu
            break
        except Exception as exc:
            print(f"[v3-suite] GPU={gpu} unavailable ({exc}); trying next...", flush=True)
            run_cmd(["colab", "stop", "-s", session], timeout=60, check=False)

    if not chosen_gpu:
        raise RuntimeError("No Colab GPU available in [L4, A100, T4].")

    start_bal = tel_start.balance_cu or 0.0
    teacher_remote_paths: dict[str, str] = {}
    try:
        run_cmd(["colab", "status", "-s", session], timeout=60)
        run_cmd(["colab", "upload", "-s", session, str(SCRIPTS_DIR / "export_lxmd.py"), "/content/export_lxmd.py"], timeout=90)
        run_cmd(["colab", "upload", "-s", session, str(SCRIPTS_DIR / "train_context_lm_v3.py"), "/content/train_context_lm_v3.py"], timeout=90)
        run_cmd(["colab", "upload", "-s", session, str(holdout_file), "/content/holdout_v3.txt"], timeout=120)

        for mcfg in selected:
            tel_mid = query_colab_usage()
            if tel_mid.balance_cu is not None:
                spent_now = max(0.0, start_bal - tel_mid.balance_cu)
                if tel_mid.balance_cu <= HARD_FLOOR_CU + 2.0 or spent_now >= args.max_cu - 2.0:
                    print(f"[budget] Stopping before {mcfg['name']}: bal={tel_mid.balance_cu:.2f}, spent={spent_now:.2f}", flush=True)
                    break

            m_start_utc = dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
            m_start_bal = tel_mid.balance_cu
            rec = {
                "run_id": f"{mcfg['name']}_{suite_ts}",
                "stage": mcfg["name"],
                "gpu_type": chosen_gpu,
                "status": "running",
                "start_time_utc": m_start_utc,
                "end_time_utc": None,
                "start_balance_cu": m_start_bal,
                "end_balance_cu": None,
                "observed_cu_delta": None,
                "session_cleaned": False,
            }
            ledger["runs"].append(rec)
            save_ledger(ledger)

            try:
                run_id, lxmd_p, rep_p = run_one_remote_model(
                    session, mcfg, suite_ts, sha, art_dir, teacher_remote_paths
                )
                rec["status"] = "completed"
                print(f"[v3-suite] SAVED {lxmd_p.name} + {rep_p.name}", flush=True)
            except Exception as exc:
                rec["status"] = f"failed: {exc}"
                print(f"[v3-suite] ERROR on {mcfg['name']}: {exc}", file=sys.stderr, flush=True)
            finally:
                tel_after = query_colab_usage()
                rec["end_time_utc"] = dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
                rec["end_balance_cu"] = tel_after.balance_cu
                if m_start_bal is not None and tel_after.balance_cu is not None:
                    rec["observed_cu_delta"] = round(max(0.0, m_start_bal - tel_after.balance_cu), 3)
                save_ledger(ledger)
    finally:
        print(f"[v3-suite] Cleaning up session {session}...", flush=True)
        stop_proc = run_cmd(["colab", "stop", "-s", session], timeout=90, check=False)
        sess_proc = run_cmd(["colab", "sessions"], timeout=60, check=False)
        cleaned = stop_proc.returncode == 0 or session not in (sess_proc.stdout or "")
        for r in ledger["runs"]:
            if r["run_id"].endswith(suite_ts):
                r["session_cleaned"] = cleaned
        save_ledger(ledger)
        tel_final = query_colab_usage()
        print(f"[budget] Suite complete! Final balance={tel_final.balance_cu} CU, cleaned={cleaned}", flush=True)


if __name__ == "__main__":
    main()
