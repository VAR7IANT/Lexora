#!/usr/bin/env python3
"""Colab Compute Unit (CU) budget guard, telemetry logger, and state persistence.

Enforces hard budget constraints:
- Never drop below MIN_RESERVE_CU (20.0 CU) + SAFETY_BUFFER_CU (5.0 CU) = 25.0 CU floor
- Never exceed MAX_TOTAL_SPEND_CU (179.99 CU)
- Tracks pre/post CU balance and attributes unaccounted external drift transparently
- Persists run state under training/runs/ and training/state/latest.json
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
from dataclasses import asdict, dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[2]
RUNS_DIR = REPO_ROOT / "training" / "runs"
STATE_DIR = REPO_ROOT / "training" / "state"
LEDGER_PATH = STATE_DIR / "cu_ledger.json"
LATEST_STATE_PATH = STATE_DIR / "latest.json"

INITIAL_REFERENCE_CU = 199.99
MAX_TOTAL_SPEND_CU = 179.99
MIN_RESERVE_CU = 20.00
SAFETY_BUFFER_CU = 5.00
HARD_FLOOR_CU = MIN_RESERVE_CU + SAFETY_BUFFER_CU  # 25.00 CU safe stop threshold


@dataclass
class ColabTelemetry:
    queried_at_utc: str
    balance_cu: float | None
    usage_rate_per_hr: float | None
    active_assignments: int | None
    raw_output: str
    query_ok: bool


@dataclass
class RunRecord:
    run_id: str
    stage: str
    git_sha: str
    dataset_version: str
    model_config: dict[str, Any]
    gpu_type: str
    max_budget_cu: float
    estimated_cost_cu: float
    max_duration_sec: int
    start_time_utc: str
    end_time_utc: str | None = None
    start_balance_cu: float | None = None
    end_balance_cu: float | None = None
    start_rate_per_hr: float | None = None
    end_rate_per_hr: float | None = None
    observed_cu_delta: float | None = None
    unattributed_drift_note: str | None = None
    status: str = "initialized"
    session_name: str | None = None
    session_cleaned: bool = False
    checkpoint_path: str | None = None
    best_model_path: str | None = None
    metrics: dict[str, Any] = field(default_factory=dict)
    next_stage: str | None = None


def utc_now() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def get_git_sha() -> str:
    try:
        out = subprocess.check_output(
            ["git", "rev-parse", "--short", "HEAD"],
            cwd=str(REPO_ROOT),
            text=True,
            timeout=10,
        ).strip()
        return out
    except Exception:
        return "unknown"


def parse_colab_usage(output: str) -> tuple[float | None, float | None, int | None]:
    bal_m = re.search(r"Current balance:\s*([0-9]+(?:\.[0-9]+)?)\s*compute units", output, re.I)
    rate_m = re.search(r"Usage rate:\s*([0-9]+(?:\.[0-9]+)?)\s*/hr", output, re.I)
    act_m = re.search(r"Active assignments:\s*([0-9]+)", output, re.I)
    bal = float(bal_m.group(1)) if bal_m else None
    rate = float(rate_m.group(1)) if rate_m else None
    act = int(act_m.group(1)) if act_m else None
    return bal, rate, act


def query_colab_usage(timeout: int = 30) -> ColabTelemetry:
    try:
        proc = subprocess.run(
            ["colab", "usage"],
            capture_output=True,
            text=True,
            timeout=timeout,
            check=False,
        )
        out = (proc.stdout or "") + ("\n" + proc.stderr if proc.stderr else "")
        bal, rate, act = parse_colab_usage(out)
        return ColabTelemetry(
            queried_at_utc=utc_now(),
            balance_cu=bal,
            usage_rate_per_hr=rate,
            active_assignments=act,
            raw_output=out.strip(),
            query_ok=(proc.returncode == 0 and bal is not None),
        )
    except Exception as exc:
        return ColabTelemetry(
            queried_at_utc=utc_now(),
            balance_cu=None,
            usage_rate_per_hr=None,
            active_assignments=None,
            raw_output=str(exc),
            query_ok=False,
        )


def query_colab_sessions(timeout: int = 30) -> tuple[bool, str]:
    try:
        proc = subprocess.run(
            ["colab", "sessions"],
            capture_output=True,
            text=True,
            timeout=timeout,
            check=False,
        )
        out = ((proc.stdout or "") + ("\n" + proc.stderr if proc.stderr else "")).strip()
        return proc.returncode == 0, out
    except Exception as exc:
        return False, str(exc)


def allowed_remaining_cu(current_balance: float, spent_so_far: float = 0.0) -> float:
    by_cap = max(0.0, MAX_TOTAL_SPEND_CU - spent_so_far)
    by_reserve = max(0.0, current_balance - HARD_FLOOR_CU)
    return min(by_cap, by_reserve)


def check_budget_before_launch(
    estimated_cost_cu: float,
    stage_max_cu: float,
    telemetry: ColabTelemetry,
    spent_so_far: float = 0.0,
) -> tuple[bool, str]:
    if not telemetry.query_ok or telemetry.balance_cu is None:
        return False, "BLOCKED: Unable to reliably query Colab CU balance; refusing paid GPU launch."
    if telemetry.balance_cu <= HARD_FLOOR_CU:
        return (
            False,
            f"BLOCKED: Current balance {telemetry.balance_cu:.2f} CU <= hard safety floor {HARD_FLOOR_CU:.2f} CU (20 CU reserve + 5 CU buffer).",
        )
    if estimated_cost_cu > stage_max_cu:
        return (
            False,
            f"BLOCKED: Estimated cost {estimated_cost_cu:.2f} CU exceeds stage cap {stage_max_cu:.2f} CU.",
        )
    avail = allowed_remaining_cu(telemetry.balance_cu, spent_so_far)
    if estimated_cost_cu > avail:
        return (
            False,
            f"BLOCKED: Estimated cost {estimated_cost_cu:.2f} CU exceeds allowed remaining budget {avail:.2f} CU.",
        )
    return (
        True,
        f"APPROVED: Balance={telemetry.balance_cu:.2f} CU, allowed={avail:.2f} CU, est={estimated_cost_cu:.2f} CU, cap={stage_max_cu:.2f} CU.",
    )


def load_ledger() -> dict[str, Any]:
    STATE_DIR.mkdir(parents=True, exist_ok=True)
    if LEDGER_PATH.exists():
        return json.loads(LEDGER_PATH.read_text(encoding="utf-8"))
    return {
        "initial_balance_cu": INITIAL_REFERENCE_CU,
        "max_total_spend_cu": MAX_TOTAL_SPEND_CU,
        "min_reserve_cu": MIN_RESERVE_CU,
        "hard_floor_cu": HARD_FLOOR_CU,
        "runs": [],
    }


def save_run_record(record: RunRecord) -> Path:
    RUNS_DIR.mkdir(parents=True, exist_ok=True)
    STATE_DIR.mkdir(parents=True, exist_ok=True)
    run_path = RUNS_DIR / f"{record.run_id}.json"
    data = asdict(record)
    run_path.write_text(json.dumps(data, indent=2, ensure_ascii=False), encoding="utf-8")
    LATEST_STATE_PATH.write_text(json.dumps(data, indent=2, ensure_ascii=False), encoding="utf-8")

    ledger = load_ledger()
    existing = [r for r in ledger["runs"] if r.get("run_id") != record.run_id]
    existing.append(
        {
            "run_id": record.run_id,
            "stage": record.stage,
            "gpu_type": record.gpu_type,
            "status": record.status,
            "start_time_utc": record.start_time_utc,
            "end_time_utc": record.end_time_utc,
            "start_balance_cu": record.start_balance_cu,
            "end_balance_cu": record.end_balance_cu,
            "observed_cu_delta": record.observed_cu_delta,
            "session_cleaned": record.session_cleaned,
            "unattributed_drift_note": record.unattributed_drift_note,
        }
    )
    ledger["runs"] = existing
    ledger["updated_at_utc"] = utc_now()
    LEDGER_PATH.write_text(json.dumps(ledger, indent=2, ensure_ascii=False), encoding="utf-8")
    return run_path


def main() -> int:
    t = query_colab_usage()
    ok_s, sessions = query_colab_sessions()
    print(json.dumps({"usage": asdict(t), "sessions_ok": ok_s, "sessions": sessions}, indent=2, ensure_ascii=False))
    return 0 if t.query_ok else 1


if __name__ == "__main__":
    sys.exit(main())
