"""Automated unit tests for Lexora training pipeline:
- PII scrubbing & zero-leakage filtering
- Source-level deterministic train/val/test isolation
- Colab CU budget guard & safety floor enforcement
- LXMD v1 binary format export & INT8 quantization accuracy
"""

from __future__ import annotations

import hashlib
import struct
import sys
from pathlib import Path

import numpy as np

SCRIPTS_DIR = Path(__file__).resolve().parents[1] / "scripts"
sys.path.insert(0, str(SCRIPTS_DIR))

from budget_guard import ColabTelemetry, check_budget_before_launch, parse_colab_usage
from export_lxmd import MAGIC, MODEL_TYPE_GRU, VERSION, quantize_row_i8, write_lxmd_bundle
from prepare_data import clean_text, has_benchmark_leak, split_bucket


def test_pii_scrubbing_and_leakage_guard() -> None:
    fake_secret = "sk-" + "abcdef1234567890"
    dirty = f"请联系 user@example.com 或访问 https://secret.example 手机 13812345678 密钥 {fake_secret}"
    cleaned = clean_text(dirty)
    assert "user@example.com" not in cleaned
    assert "https://secret.example" not in cleaned
    assert "13812345678" not in cleaned
    assert fake_secret not in cleaned

    holdout = {"我明天要去北京", "今天天气很好"}
    assert has_benchmark_leak("测试文本：我明天要去北京出差。", holdout)
    assert not has_benchmark_leak("我们在本地完成了离线编译验证。", holdout)


def test_source_split_is_deterministic_and_balanced() -> None:
    buckets = [split_bucket(f"doc_{i}") for i in range(1000)]
    assert split_bucket("doc_42") == split_bucket("doc_42")
    assert 900 <= buckets.count("train") <= 975
    assert 10 <= buckets.count("val") <= 60
    assert 10 <= buckets.count("test") <= 60


def test_budget_guard_enforces_reserve_and_caps() -> None:
    bal, rate, act = parse_colab_usage("Current balance: 199.99 compute units\nUsage rate: 0.00/hr\nActive assignments: 0")
    assert bal == 199.99 and rate == 0.0 and act == 0

    ok_tel = ColabTelemetry("2026-12-05T00:00:00Z", 199.99, 0.0, 0, "ok", True)
    ok, _ = check_budget_before_launch(3.0, 5.0, ok_tel, spent_so_far=0.0)
    assert ok

    # Exceeds stage cap
    ok2, _ = check_budget_before_launch(6.0, 5.0, ok_tel, spent_so_far=0.0)
    assert not ok2

    # Below safety floor (25.0 CU = 20 reserve + 5 buffer)
    low_tel = ColabTelemetry("2026-12-05T00:00:00Z", 24.5, 0.0, 0, "low", True)
    ok3, _ = check_budget_before_launch(1.0, 5.0, low_tel, spent_so_far=170.0)
    assert not ok3

    # Failed telemetry query must block paid runs
    bad_tel = ColabTelemetry("2026-12-05T00:00:00Z", None, None, None, "err", False)
    ok4, _ = check_budget_before_launch(1.0, 5.0, bad_tel, spent_so_far=0.0)
    assert not ok4


def test_lxmd_export_and_int8_quantization(tmp_path: Path) -> None:
    rng = np.random.default_rng(0)
    w = rng.normal(0.0, 0.25, size=(16, 32)).astype(np.float32)
    scales, q = quantize_row_i8(w)
    deq = q.astype(np.float32) * scales[:, None]
    assert np.max(np.abs(w - deq)) < 0.015

    out = tmp_path / "test_model.lxmd"
    info = write_lxmd_bundle(
        output_path=out,
        model_type=MODEL_TYPE_GRU,
        vocab=["<pad>", "<unk>", "<bos>", "<eos>", "你", "好"],
        hidden_dim=8,
        num_layers=1,
        extra=0,
        tensors_i8={"embed": rng.normal(0, 0.1, (6, 8)).astype(np.float32)},
        tensors_f32={"out_bias": np.zeros(6, dtype=np.float32)},
        unigrams={"你好": -3.5},
        bigrams=[("服务器", "部署", 2.1)],
        metadata={"test": True},
    )
    raw = out.read_bytes()
    assert raw[:4] == MAGIC
    assert struct.unpack("<I", raw[4:8])[0] == VERSION
    assert hashlib.sha256(raw).hexdigest() == info["sha256"]


if __name__ == "__main__":
    import tempfile

    test_pii_scrubbing_and_leakage_guard()
    test_source_split_is_deterministic_and_balanced()
    test_budget_guard_enforces_reserve_and_caps()
    with tempfile.TemporaryDirectory() as td:
        test_lxmd_export_and_int8_quantization(Path(td))
    print("PASS: all 4 training pipeline tests succeeded.")
