#!/usr/bin/env python3
"""Trains and evaluates a lightweight 2-layer MLP Candidate Reranker (12 features -> 24 hidden -> 1)
on source-isolated ranking groups and compares against Linear Pairwise LTR.
Saves metrics to training/reports/reranker_mlp_report.json.
"""

from __future__ import annotations

import json
import math
import time
from pathlib import Path
from typing import Any

import numpy as np

from train_baselines import eval_ranking, load_rerank_split, train_linear_pairwise

REPO_ROOT = Path(__file__).resolve().parents[2]
PROC_DIR = REPO_ROOT / "training" / "datasets" / "processed"
REPORTS_DIR = REPO_ROOT / "training" / "reports"


def train_mlp_pairwise(
    X_tr: np.ndarray,
    y_tr: np.ndarray,
    g_tr: list[int],
    hidden: int = 24,
    epochs: int = 12,
    lr: float = 0.015,
    seed: int = 42,
) -> dict[str, Any]:
    rng = np.random.default_rng(seed)
    mean = X_tr.mean(axis=0).astype(np.float32)
    std = np.maximum(X_tr.std(axis=0), 1e-6).astype(np.float32)
    Xn = (X_tr - mean) / std
    d = Xn.shape[1]

    w1 = rng.normal(0.0, 0.2, size=(hidden, d)).astype(np.float32)
    b1 = np.zeros(hidden, dtype=np.float32)
    w2 = rng.normal(0.0, 0.2, size=(hidden,)).astype(np.float32)
    b2 = np.float32(0.0)

    def forward(x: np.ndarray) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
        z1 = x @ w1.T + b1
        h1 = np.maximum(z1, 0.0)
        out = h1 @ w2 + b2
        return z1, h1, out

    for _ in range(epochs):
        off = 0
        for g in g_tr:
            xg = Xn[off : off + g]
            yg = y_tr[off : off + g]
            off += g
            pos_idx = np.where(yg == 1)[0]
            neg_idx = np.where(yg == 0)[0]
            if len(pos_idx) == 0 or len(neg_idx) == 0:
                continue
            xp = xg[pos_idx[0]]
            z1p, h1p, sp = forward(xp[None, :])
            for ni in neg_idx[:3]:
                xn = xg[ni]
                z1n, h1n, sn = forward(xn[None, :])
                diff = float(sp[0] - sn[0])
                if diff < 1.0:
                    coeff = 1.0 / (1.0 + math.exp(max(min(diff, 20.0), -20.0)))
                    # Gradient of log(1 + exp(-(sp - sn)))
                    dw2 = coeff * (h1p[0] - h1n[0])
                    dhp = coeff * w2 * (z1p[0] > 0).astype(np.float32)
                    dhn = -coeff * w2 * (z1n[0] > 0).astype(np.float32)
                    w2 += lr * dw2 - 1e-4 * w2
                    w1 += lr * (np.outer(dhp, xp) + np.outer(dhn, xn)) - 1e-4 * w1
                    b1 += lr * (dhp + dhn)

    return {"mean": mean, "std": std, "w1": w1, "b1": b1, "w2": w2, "b2": float(b2)}


def predict_mlp(params: dict[str, Any], X: np.ndarray) -> np.ndarray:
    xn = (X - params["mean"]) / params["std"]
    h1 = np.maximum(xn @ params["w1"].T + params["b1"], 0.0)
    return h1 @ params["w2"] + params["b2"]


def main() -> int:
    t0 = time.time()
    X_tr, y_tr, g_tr = load_rerank_split(PROC_DIR / "rerank_train.jsonl", max_groups=12000)
    X_va, y_va, g_va = load_rerank_split(PROC_DIR / "rerank_val.jsonl", max_groups=2000)
    X_te, y_te, g_te = load_rerank_split(PROC_DIR / "rerank_test.jsonl", max_groups=2000)

    w_lin, m_lin, s_lin = train_linear_pairwise(X_tr, y_tr, g_tr)
    lin_val = eval_ranking(((X_va - m_lin) / s_lin) @ w_lin, y_va, g_va)
    lin_test = eval_ranking(((X_te - m_lin) / s_lin) @ w_lin, y_te, g_te)

    mlp = train_mlp_pairwise(X_tr, y_tr, g_tr, hidden=24, epochs=10)
    mlp_val = eval_ranking(predict_mlp(mlp, X_va), y_va, g_va)
    mlp_test = eval_ranking(predict_mlp(mlp, X_te), y_te, g_te)

    report = {
        "dataset_version": "lexora-corpus-v1.0",
        "cu_cost": 0.0,
        "elapsed_sec": round(time.time() - t0, 2),
        "linear_pairwise": {"val": lin_val, "test": lin_test},
        "mlp_24h_pairwise": {
            "val": mlp_val,
            "test": mlp_test,
            "param_count": int(mlp["w1"].size + mlp["b1"].size + mlp["w2"].size + 1),
        },
    }
    REPORTS_DIR.mkdir(parents=True, exist_ok=True)
    out = REPORTS_DIR / "reranker_mlp_report.json"
    out.write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")
    print(json.dumps(report, indent=2, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
