#!/usr/bin/env python3
"""LXMD v1 binary model exporter, row-wise INT8 quantizer, and SHA-256 manifest writer.

Matches core/intelligence/src/model.rs bit-for-bit.
Zero arbitrary code execution, fixed operators, strict bounds.
"""

from __future__ import annotations

import hashlib
import json
import struct
from pathlib import Path
from typing import Any

import numpy as np

MAGIC = b"LXMD"
VERSION = 1

MODEL_TYPE_GRU = 1
MODEL_TYPE_TRANSFORMER = 2
MODEL_TYPE_RERANKER = 3
MODEL_TYPE_BIGRAM = 4
MODEL_TYPE_BUNDLE = 5

SEC_VOCAB = 1
SEC_TENSOR_F32 = 2
SEC_TENSOR_I8_ROW = 3
SEC_BIGRAM_TABLE = 4
SEC_RERANKER_PARAMS = 5
SEC_METADATA_JSON = 6


def quantize_row_i8(arr: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """Symmetric per-row INT8 quantization: W[r, c] ≈ scales[r] * q[r, c]."""
    w = np.asarray(arr, dtype=np.float32)
    assert w.ndim == 2, f"Expected 2D matrix, got {w.shape}"
    if not np.all(np.isfinite(w)):
        raise ValueError("Non-finite weight detected before quantization")
    max_abs = np.max(np.abs(w), axis=1)
    scales = np.where(max_abs > 1e-12, max_abs / 127.0, 1.0).astype(np.float32)
    q = np.clip(np.round(w / scales[:, None]), -127, 127).astype(np.int8)
    return scales, q


def quantization_mse(arr: np.ndarray) -> dict[str, float]:
    w = np.asarray(arr, dtype=np.float32)
    scales, q = quantize_row_i8(w)
    deq = q.astype(np.float32) * scales[:, None]
    diff = w - deq
    mse = float(np.mean(diff * diff))
    rel = float(np.linalg.norm(diff) / max(np.linalg.norm(w), 1e-12))
    return {"mse": mse, "relative_l2_error": rel}


def pack_section(sec_id: int, payload: bytes) -> bytes:
    return struct.pack("<IQ", sec_id, len(payload)) + payload


def encode_vocab(vocab: list[str]) -> bytes:
    parts = [struct.pack("<I", len(vocab))]
    for tok in vocab:
        b = tok.encode("utf-8")
        parts.append(struct.pack("<H", len(b)) + b)
    return b"".join(parts)


def encode_tensor_f32(name: str, arr: np.ndarray) -> bytes:
    w = np.ascontiguousarray(arr, dtype=np.float32)
    if not np.all(np.isfinite(w)):
        raise ValueError(f"Non-finite values in tensor {name}")
    nb = name.encode("utf-8")
    header = struct.pack("<H", len(nb)) + nb + struct.pack("<B", w.ndim)
    dims = b"".join(struct.pack("<I", d) for d in w.shape)
    return header + dims + w.tobytes()


def encode_tensor_i8(name: str, arr: np.ndarray) -> bytes:
    w = np.ascontiguousarray(arr, dtype=np.float32)
    scales, q = quantize_row_i8(w)
    nb = name.encode("utf-8")
    header = struct.pack("<H", len(nb)) + nb + struct.pack("<II", w.shape[0], w.shape[1])
    return header + scales.tobytes() + q.tobytes()


def encode_bigram_table(
    unigrams: dict[str, float],
    bigrams: list[tuple[str, str, float]],
) -> bytes:
    parts = [struct.pack("<II", len(unigrams), len(bigrams))]
    for w, lp in unigrams.items():
        wb = w.encode("utf-8")
        parts.append(struct.pack("<H", len(wb)) + wb + struct.pack("<f", float(lp)))
    for prev, nxt, sc in bigrams:
        pb = prev.encode("utf-8")
        nb = nxt.encode("utf-8")
        parts.append(
            struct.pack("<H", len(pb))
            + pb
            + struct.pack("<H", len(nb))
            + nb
            + struct.pack("<f", float(sc))
        )
    return b"".join(parts)


def encode_reranker(
    mean: np.ndarray,
    std: np.ndarray,
    w1: np.ndarray,
    b1: np.ndarray,
    w2: np.ndarray,
    b2: float,
) -> bytes:
    mean = np.ascontiguousarray(mean, dtype=np.float32).reshape(-1)
    std = np.ascontiguousarray(std, dtype=np.float32).reshape(-1)
    w1 = np.ascontiguousarray(w1, dtype=np.float32)
    b1 = np.ascontiguousarray(b1, dtype=np.float32).reshape(-1)
    w2 = np.ascontiguousarray(w2, dtype=np.float32).reshape(-1)
    num_features = int(mean.shape[0])
    hidden = int(b1.shape[0])
    assert w1.shape == (hidden, num_features), f"w1 shape mismatch: {w1.shape}"
    assert w2.shape == (hidden,), f"w2 shape mismatch: {w2.shape}"
    return (
        struct.pack("<II", num_features, hidden)
        + mean.tobytes()
        + std.tobytes()
        + w1.tobytes()
        + b1.tobytes()
        + w2.tobytes()
        + struct.pack("<f", float(b2))
    )


def write_lxmd_bundle(
    output_path: Path,
    model_type: int,
    vocab: list[str],
    hidden_dim: int,
    num_layers: int,
    extra: int,
    tensors_i8: dict[str, np.ndarray],
    tensors_f32: dict[str, np.ndarray],
    unigrams: dict[str, float] | None = None,
    bigrams: list[tuple[str, str, float]] | None = None,
    reranker: dict[str, Any] | None = None,
    metadata: dict[str, Any] | None = None,
) -> dict[str, Any]:
    output_path.parent.mkdir(parents=True, exist_ok=True)
    header = struct.pack(
        "<4sIIIIIII",
        MAGIC,
        VERSION,
        model_type,
        1,  # bit 0: INT8 per-row quantization
        len(vocab),
        hidden_dim,
        num_layers,
        extra,
    )
    sections: list[bytes] = []
    if vocab:
        sections.append(pack_section(SEC_VOCAB, encode_vocab(vocab)))
    for name, arr in tensors_i8.items():
        sections.append(pack_section(SEC_TENSOR_I8_ROW, encode_tensor_i8(name, arr)))
    for name, arr in tensors_f32.items():
        sections.append(pack_section(SEC_TENSOR_F32, encode_tensor_f32(name, arr)))
    if unigrams is not None or bigrams is not None:
        sections.append(
            pack_section(
                SEC_BIGRAM_TABLE,
                encode_bigram_table(unigrams or {}, bigrams or []),
            )
        )
    if reranker is not None:
        sections.append(
            pack_section(
                SEC_RERANKER_PARAMS,
                encode_reranker(
                    reranker["mean"],
                    reranker["std"],
                    reranker["w1"],
                    reranker["b1"],
                    reranker["w2"],
                    reranker["b2"],
                ),
            )
        )
    if metadata is not None:
        sections.append(
            pack_section(
                SEC_METADATA_JSON,
                json.dumps(metadata, ensure_ascii=False).encode("utf-8"),
            )
        )

    blob = header + b"".join(sections)
    output_path.write_bytes(blob)
    sha = hashlib.sha256(blob).hexdigest()
    return {"path": str(output_path), "file_bytes": len(blob), "sha256": sha}
