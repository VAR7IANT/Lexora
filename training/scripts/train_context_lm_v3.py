"""Lexora v3 Multi-Scale Offline Context Language Model Trainer (PyTorch CUDA -> LXMD v1 INT8).

Upgrades over v1 (`train_context_lm.py`):
1. Multi-corpus mixture combining colloquial Chinese Q&A (`Mxode/Chinese-Instruct` CC BY-SA 4.0,
   `hfl/ruozhiba_gpt4` Apache-2.0) + encyclopedic Wikipedia-CN (CC BY-SA 3.0) + MIT Jieba/Pinyin.
2. Strict double-layer zero-leakage isolation:
   - Source-level blake2b(source:doc_id) % 100 split: train (<90), val (90..92); dev (93..94) and
     final_test (>=95) are NEVER loaded during training.
   - Exact substring holdout check against both legacy 481 cases and v3_large holdout_texts.txt.
3. Homophone Hard-Negative Contrastive Ranking Loss (`L_homo`) directly optimizing P(w+ | ctx)
   vs same-pinyin hard negatives {w-} extracted strictly from the train split!
4. Colloquial-prioritized Unigram & Next-Word PMI Bigram tables (filtering encyclopedic filler).
5. Supports multi-scale GRU (3.9M / 6M / 10M / 15M) and Causal Transformer (4M / 10M), plus
   optional logit-level Knowledge Distillation from a saved teacher checkpoint.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import re
import time
import unicodedata
import urllib.request
from collections import Counter, defaultdict
from pathlib import Path

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

from export_lxmd import (
    MODEL_TYPE_GRU,
    MODEL_TYPE_TRANSFORMER,
    quantize_row_i8,
    write_lxmd_bundle,
)

WIKI_URL = (
    "https://huggingface.co/datasets/pleisto/wikipedia-cn-20230720-filtered/"
    "resolve/4cef256a3f426ae1d3f6930c8cd59a32d785d99d/wikipedia-cn-20230720-filtered.json"
)
AFAF_URL = (
    "https://huggingface.co/datasets/Mxode/Chinese-Instruct/"
    "resolve/1576ffc1e0b2/Chinese-QA-AFAF/Chinese-QA-AFAF.jsonl"
)
RUOZHIBA_URL = (
    "https://huggingface.co/datasets/hfl/ruozhiba_gpt4/"
    "resolve/c581c5753c39/ruozhiba_qa2449_gpt4o.json"
)
JIEBA_URL = (
    "https://raw.githubusercontent.com/fxsjy/jieba/"
    "67fa2e36e72f69d9134b8a1037b83fbb070b9775/jieba/dict.txt"
)
PHRASE_PY_URL = (
    "https://raw.githubusercontent.com/mozillazg/phrase-pinyin-data/"
    "99b9fa87503f6598c94dd7c083c170b71675410b/large_pinyin.txt"
)

TONE_MAP = str.maketrans(
    "āáǎàēéěèīíǐìōóǒòūúǔùǖǘǚǜüńňǹḿ",
    "aaaaeeeeiiiioooouuuuvvvvvnnnm",
)
URL_RE = re.compile(r"https?://\S+|www\.\S+", re.IGNORECASE)
EMAIL_RE = re.compile(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}")
PHONE_RE = re.compile(r"(?<!\d)1[3-9]\d{9}(?!\d)")
SECRET_RE = re.compile(r"\b(sk-|ghp_|gho_|AIza)[A-Za-z0-9_\-]{12,}\b")

ENCYCLOPEDIC_STOP = {
    "是指", "位于", "称为", "属于", "之一", "也是", "一个", "一种", "主要", "包括",
    "通过", "进行", "使用", "以及", "其中", "可以", "具有", "通常", "一般", "因此",
    "同时", "此外", "然而", "但是", "如果", "因为", "所以", "或者", "并且", "而且",
}


def download_cached(url: str, dest: Path) -> Path:
    dest.parent.mkdir(parents=True, exist_ok=True)
    if dest.exists() and dest.stat().st_size > 10_000:
        return dest
    print(f"[data] Downloading {url} -> {dest}", flush=True)
    req = urllib.request.Request(url, headers={"User-Agent": "lexora-v3-trainer/1.0"})
    with urllib.request.urlopen(req, timeout=300) as resp, dest.open("wb") as out:
        while True:
            chunk = resp.read(1024 * 1024)
            if not chunk:
                break
            out.write(chunk)
    print(f"[data] Downloaded {dest.stat().st_size:,} bytes", flush=True)
    return dest


def split_bucket(source: str, doc_id: str) -> str:
    """Identical partition to build_v3_benchmark.py:
    train (<90), val (90..92), dev (93..94), final_test (>=95).
    Training NEVER sees dev or final_test!
    """
    h = hashlib.blake2b(f"{source}:{doc_id}".encode("utf-8"), digest_size=8).digest()
    v = int.from_bytes(h, "little") % 100
    if v < 90:
        return "train"
    if v < 93:
        return "val"
    if v < 95:
        return "dev"
    return "final_test"


def norm_py(raw_py: str) -> str:
    s = raw_py.strip().lower().translate(TONE_MAP)
    s = re.sub(r"[^a-z]", "", s)
    if len(s) >= 2 and s[0] in "jqxy" and "v" in s:
        s = s.replace("v", "u")
    return s


def clean_line(text: str) -> str:
    s = unicodedata.normalize("NFC", text)
    s = URL_RE.sub(" ", s)
    s = EMAIL_RE.sub(" ", s)
    s = PHONE_RE.sub(" ", s)
    s = SECRET_RE.sub(" ", s)
    return re.sub(r"\s+", " ", s).strip()


def load_holdout(path: Path | None) -> list[str]:
    if not path or not path.exists():
        return []
    out: list[str] = []
    for line in path.read_text(encoding="utf-8").splitlines():
        t = line.strip()
        if len(t) >= 4:
            out.append(t)
    # Build set of exact 4+ char markers for fast check
    return out


def prepare_v3_corpus(
    work_dir: Path,
    vocab_size: int,
    afaf_max_docs: int,
    wiki_max_docs: int,
    holdout_path: Path | None,
    seed: int,
):
    t0 = time.time()
    work_dir.mkdir(parents=True, exist_ok=True)
    cache_key = f"v3_v{vocab_size}_a{afaf_max_docs}_w{wiki_max_docs}_s{seed}"
    npz_cache = work_dir / f"{cache_key}.npz"
    meta_cache = work_dir / f"{cache_key}.json"
    if npz_cache.exists() and meta_cache.exists():
        print(f"[data] Loading cached prepared tensors from {npz_cache}...", flush=True)
        z = np.load(npz_cache)
        m = json.loads(meta_cache.read_text(encoding="utf-8"))
        return (
            m["vocab"],
            z["train_ids"],
            z["val_ids"],
            (z["th_ctx"], z["th_pos"], z["th_neg"]),
            (z["vh_ctx"], z["vh_pos"], z["vh_neg"]),
            m["top_unigrams"],
            [tuple(x) for x in m["top_bigrams"]],
            m["stats"],
        )
    afaf_file = download_cached(AFAF_URL, work_dir / "chinese_qa_afaf.jsonl")
    rz_file = download_cached(RUOZHIBA_URL, work_dir / "ruozhiba_qa2449_gpt4o.json")
    wiki_file = download_cached(WIKI_URL, work_dir / "wikipedia-cn-20230720-filtered.json")
    jieba_file = download_cached(JIEBA_URL, work_dir / "jieba_dict.txt")
    phrase_py_file = download_cached(PHRASE_PY_URL, work_dir / "large_pinyin.txt")

    # Load Jieba frequencies + 2-char homophone groups
    jieba_freq: Counter[str] = Counter()
    with jieba_file.open(encoding="utf-8") as f:
        for line in f:
            parts = line.strip().split()
            if len(parts) >= 2 and 2 <= len(parts[0]) <= 4 and all("\u4e00" <= c <= "\u9fff" for c in parts[0]):
                try:
                    jieba_freq[parts[0]] = int(parts[1])
                except ValueError:
                    pass

    py_to_words: dict[str, list[tuple[str, int]]] = defaultdict(list)
    with phrase_py_file.open(encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if not line or line.startswith("#") or ":" not in line:
                continue
            w, pys_s = line.split(":", 1)
            w = w.strip()
            if len(w) == 2 and w in jieba_freq and jieba_freq[w] >= 35:
                syls = [norm_py(p) for p in pys_s.strip().split() if norm_py(p)]
                if len(syls) == 2:
                    py_to_words["".join(syls)].append((w, jieba_freq[w]))

    homophone_peers: dict[str, list[str]] = {}
    for py, wlist in py_to_words.items():
        if len(wlist) >= 2:
            wlist.sort(key=lambda x: x[1], reverse=True)
            top_ws = [w for w, _ in wlist[:6]]
            for w in top_ws:
                peers = [p for p in top_ws if p != w]
                if peers:
                    homophone_peers[w] = peers

    holdout_set = set(load_holdout(holdout_path))
    # Build fast 4-gram index of holdout markers so leak checking is O(len(line))!
    holdout_4grams: dict[str, list[str]] = defaultdict(list)
    for h in holdout_set:
        holdout_4grams[h[:4]].append(h)

    def is_leaked(line: str) -> bool:
        if not holdout_4grams:
            return False
        n = len(line)
        for i in range(0, n - 3):
            key = line[i : i + 4]
            cands = holdout_4grams.get(key)
            if cands:
                for h in cands:
                    if line.startswith(h, i):
                        return True
        return False

    splits: dict[str, list[str]] = {"train": [], "val": []}
    colloquial_train: list[str] = []
    seen_sigs: set[bytes] = set()
    char_counter: Counter[str] = Counter()
    leaked = 0
    doc_counts = {"afaf_train": 0, "afaf_val": 0, "rz_train": 0, "wiki_train": 0, "wiki_val": 0}

    def ingest_text(bucket: str, text: str, is_colloquial: bool) -> None:
        nonlocal leaked
        for para in re.split(r"[\r\n]+", text):
            cleaned = clean_line(para)
            if len(cleaned) < 16:
                continue
            cjk = sum(1 for c in cleaned if "\u4e00" <= c <= "\u9fff")
            if cjk < 10 or cjk / len(cleaned) < 0.50:
                continue
            if is_leaked(cleaned):
                leaked += 1
                continue
            sig = hashlib.blake2b(cleaned.encode("utf-8"), digest_size=8).digest()
            if sig in seen_sigs:
                continue
            seen_sigs.add(sig)
            splits[bucket].append(cleaned)
            if bucket == "train":
                char_counter.update(cleaned)
                if is_colloquial:
                    colloquial_train.append(cleaned)

    # 1. Colloquial Q&A (Chinese-QA-AFAF, CC BY-SA 4.0) — strictly buckets train & val only!
    print(f"[data] Parsing Chinese-QA-AFAF (max_docs={afaf_max_docs:,})...", flush=True)
    with afaf_file.open(encoding="utf-8") as f:
        for idx, line in enumerate(f):
            if idx >= afaf_max_docs:
                break
            b = split_bucket("afaf", str(idx))
            if b not in ("train", "val"):
                continue
            try:
                obj = json.loads(line)
            except json.JSONDecodeError:
                continue
            doc_counts[f"afaf_{b}"] += 1
            p = str(obj.get("prompt") or "")
            r = str(obj.get("response") or "")
            if p:
                ingest_text(b, p, True)
            if r:
                ingest_text(b, r, True)
            if idx > 0 and idx % 40_000 == 0:
                print(f"[data] AFAF {idx:,}/{afaf_max_docs:,} (train_paras={len(splits['train']):,})", flush=True)

    # 2. Colloquial ruozhiba_gpt4 (Apache-2.0)
    rz_arr = json.loads(rz_file.read_text(encoding="utf-8"))
    for idx, obj in enumerate(rz_arr):
        b = split_bucket("ruozhiba", str(idx))
        if b not in ("train", "val"):
            continue
        if b == "train":
            doc_counts["rz_train"] += 1
        ins = str(obj.get("instruction") or "")
        out = str(obj.get("output") or "")
        if ins:
            ingest_text(b, ins, True)
        if out:
            ingest_text(b, out, True)

    # 3. Encyclopedic Wikipedia-CN (CC BY-SA 3.0)
    if wiki_max_docs > 0:
        print(f"[data] Parsing Wikipedia-CN (max_docs={wiki_max_docs:,})...", flush=True)
        raw_wiki = json.loads(wiki_file.read_text(encoding="utf-8"))[:wiki_max_docs]
        for idx, item in enumerate(raw_wiki):
            b = split_bucket("wiki", str(idx))
            if b not in ("train", "val"):
                continue
            doc_counts[f"wiki_{b}"] += 1
            txt = item.get("completion") or item.get("text") or ""
            if txt:
                ingest_text(b, txt, False)
            if idx > 0 and idx % 50_000 == 0:
                print(f"[data] Wiki {idx:,}/{len(raw_wiki):,} (train_paras={len(splits['train']):,})", flush=True)
        del raw_wiki

    rng = np.random.default_rng(seed)
    # Shuffle train paragraphs so colloquial and encyclopedic data are interleaved uniformly
    perm = rng.permutation(len(splits["train"]))
    splits["train"] = [splits["train"][i] for i in perm]

    special = ["<pad>", "<unk>", "<bos>", "<eos>"]
    top_chars = [ch for ch, _ in char_counter.most_common(vocab_size - len(special)) if ch not in special]
    vocab = special + top_chars
    c2i = {ch: i for i, ch in enumerate(vocab)}

    def encode_split(lines: list[str], max_tokens: int) -> np.ndarray:
        ids: list[int] = []
        unk, bos, eos = 1, 2, 3
        for line in lines:
            ids.append(bos)
            for ch in line:
                ids.append(c2i.get(ch, unk))
            ids.append(eos)
            if max_tokens > 0 and len(ids) >= max_tokens:
                break
        return np.array(ids, dtype=np.int32)

    train_ids = encode_split(splits["train"], max_tokens=0)
    val_ids = encode_split(splits["val"], max_tokens=1_500_000)

    # Build Homophone Hard-Negative Contrastive Dataset strictly from train & val splits!
    print("[data] Extracting homophone hard-negative contrastive examples...", flush=True)

    def extract_homo_examples(lines: list[str], max_examples: int, ctx_len: int = 16, num_neg: int = 3):
        ctxs = []
        pos_w = []
        neg_w = []
        unk, bos = 1, 2
        for line in lines:
            if len(ctxs) >= max_examples:
                break
            n = len(line)
            i = 5
            while i + 2 <= n and len(ctxs) < max_examples:
                w = line[i : i + 2]
                peers = homophone_peers.get(w)
                if peers and w[0] in c2i and w[1] in c2i:
                    valid_peers = [p for p in peers if p[0] in c2i and p[1] in c2i]
                    if valid_peers:
                        ctx_str = line[max(0, i - (ctx_len - 1)) : i]
                        c_ids = [bos] + [c2i.get(ch, unk) for ch in ctx_str]
                        # Left-pad with <pad>=0 to fixed ctx_len for batched GPU contrastive loss!
                        if len(c_ids) < ctx_len:
                            c_ids = [0] * (ctx_len - len(c_ids)) + c_ids
                        else:
                            c_ids = c_ids[-ctx_len:]
                        chosen_negs = []
                        for k in range(num_neg):
                            p = valid_peers[k % len(valid_peers)]
                            chosen_negs.append([c2i[p[0]], c2i[p[1]]])
                        ctxs.append(c_ids)
                        pos_w.append([c2i[w[0]], c2i[w[1]]])
                        neg_w.append(chosen_negs)
                        i += 4
                        continue
                i += 1
        return (
            np.array(ctxs, dtype=np.int32),
            np.array(pos_w, dtype=np.int32),
            np.array(neg_w, dtype=np.int32),
        )

    train_homo = extract_homo_examples(splits["train"], max_examples=180_000)
    val_homo = extract_homo_examples(splits["val"], max_examples=6_000)

    # Extract colloquial-prioritized unigram + next-word PMI bigram table
    print("[data] Extracting colloquial-prioritized unigrams & PMI bigrams...", flush=True)
    uni_counts: Counter[str] = Counter()
    bi_counts: dict[str, Counter[str]] = defaultdict(Counter)
    jieba_words = set(jieba_freq.keys())
    # Give colloquial text 2x priority in next-word bigrams
    bigram_source = colloquial_train[:140_000] + splits["train"][:60_000]
    for line in bigram_source:
        words: list[str] = []
        i = 0
        n = len(line)
        while i < n:
            if not ("\u4e00" <= line[i] <= "\u9fff"):
                if words:
                    words.append("")
                i += 1
                continue
            matched = None
            for wlen in (4, 3, 2):
                if i + wlen <= n and line[i : i + wlen] in jieba_words:
                    matched = line[i : i + wlen]
                    break
            if matched:
                words.append(matched)
                i += len(matched)
            else:
                i += 1
        prev = ""
        for w in words:
            if not w:
                prev = ""
                continue
            uni_counts[w] += 1
            if prev:
                bi_counts[prev][w] += 1
            prev = w

    total_uni = max(sum(uni_counts.values()), 1)
    top_unigrams = {
        w: math.log((cnt + 1.0) / (total_uni + 10000.0))
        for w, cnt in uni_counts.most_common(35_000)
    }
    top_bigrams: list[tuple[str, str, float]] = []
    for prev, _ in uni_counts.most_common(8_000):
        c_prev = uni_counts[prev]
        scored_next: list[tuple[str, float]] = []
        for nxt, c_bi in bi_counts[prev].most_common(28):
            if c_bi < 4 or nxt not in top_unigrams or nxt == prev or nxt in ENCYCLOPEDIC_STOP:
                continue
            p_cond = c_bi / max(c_prev, 1)
            p_nxt = uni_counts[nxt] / total_uni
            pmi = math.log(max(p_cond / max(p_nxt, 1e-9), 1e-6))
            score = 0.60 * math.log(c_bi + 1.0) + 0.40 * max(pmi, 0.0)
            scored_next.append((nxt, float(score)))
        scored_next.sort(key=lambda x: x[1], reverse=True)
        for nxt, sc in scored_next[:8]:
            top_bigrams.append((prev, nxt, sc))

    stats = {
        "doc_counts": doc_counts,
        "train_paragraphs": len(splits["train"]),
        "val_paragraphs": len(splits["val"]),
        "train_tokens": int(len(train_ids)),
        "val_tokens": int(len(val_ids)),
        "train_homo_examples": int(len(train_homo[0])),
        "val_homo_examples": int(len(val_homo[0])),
        "vocab_size": len(vocab),
        "leaked_dropped": leaked,
        "unigram_count": len(top_unigrams),
        "bigram_count": len(top_bigrams),
        "prep_seconds": round(time.time() - t0, 2),
    }
    print(f"[data] Ready: {json.dumps(stats, ensure_ascii=False)}", flush=True)
    np.savez(
        npz_cache,
        train_ids=train_ids,
        val_ids=val_ids,
        th_ctx=train_homo[0],
        th_pos=train_homo[1],
        th_neg=train_homo[2],
        vh_ctx=val_homo[0],
        vh_pos=val_homo[1],
        vh_neg=val_homo[2],
    )
    meta_cache.write_text(
        json.dumps(
            {
                "vocab": vocab,
                "top_unigrams": top_unigrams,
                "top_bigrams": top_bigrams,
                "stats": stats,
            },
            ensure_ascii=False,
        ),
        encoding="utf-8",
    )
    return vocab, train_ids, val_ids, train_homo, val_homo, top_unigrams, top_bigrams, stats


class TinyGruLM(nn.Module):
    def __init__(self, vocab_size: int, hidden_dim: int, num_layers: int, dropout: float = 0.1):
        super().__init__()
        self.vocab_size = vocab_size
        self.hidden_dim = hidden_dim
        self.num_layers = num_layers
        self.embed = nn.Embedding(vocab_size, hidden_dim)
        self.gru = nn.GRU(
            hidden_dim,
            hidden_dim,
            num_layers=num_layers,
            batch_first=True,
            dropout=dropout if num_layers > 1 else 0.0,
        )
        self.ln_f = nn.LayerNorm(hidden_dim)
        self.out_bias = nn.Parameter(torch.zeros(vocab_size))
        nn.init.normal_(self.embed.weight, std=0.02)

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        emb = self.embed(x)
        h, _ = self.gru(emb)
        h = self.ln_f(h)
        return F.linear(h, self.embed.weight, self.out_bias)


class RMSNorm(nn.Module):
    def __init__(self, dim: int, eps: float = 1e-5):
        super().__init__()
        self.weight = nn.Parameter(torch.ones(dim))
        self.eps = eps

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        ms = x.pow(2).mean(dim=-1, keepdim=True)
        return x * torch.rsqrt(ms + self.eps) * self.weight


class CausalTransformerBlock(nn.Module):
    def __init__(self, dim: int, num_heads: int, ff_mult: int = 3, dropout: float = 0.1):
        super().__init__()
        self.dim = dim
        self.num_heads = num_heads
        self.head_dim = dim // num_heads
        self.norm1 = RMSNorm(dim)
        self.qkv = nn.Linear(dim, 3 * dim, bias=False)
        self.o_proj = nn.Linear(dim, dim, bias=False)
        self.norm2 = RMSNorm(dim)
        self.ff_w1 = nn.Linear(dim, dim * ff_mult, bias=False)
        self.ff_w2 = nn.Linear(dim * ff_mult, dim, bias=False)
        self.drop = nn.Dropout(dropout)

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        b, t, d = x.shape
        qkv = self.qkv(self.norm1(x)).view(b, t, 3, self.num_heads, self.head_dim)
        q, k, v = qkv.unbind(dim=2)
        q = q.transpose(1, 2)
        k = k.transpose(1, 2)
        v = v.transpose(1, 2)
        attn = F.scaled_dot_product_attention(
            q, k, v, is_causal=True, dropout_p=self.drop.p if self.training else 0.0
        )
        attn = attn.transpose(1, 2).contiguous().view(b, t, d)
        x = x + self.drop(self.o_proj(attn))
        x = x + self.drop(self.ff_w2(F.gelu(self.ff_w1(self.norm2(x)), approximate="tanh")))
        return x


class TinyTransformerLM(nn.Module):
    def __init__(
        self,
        vocab_size: int,
        hidden_dim: int,
        num_layers: int,
        num_heads: int = 4,
        max_seq: int = 64,
        dropout: float = 0.1,
    ):
        super().__init__()
        self.vocab_size = vocab_size
        self.hidden_dim = hidden_dim
        self.num_layers = num_layers
        self.num_heads = num_heads
        self.max_seq = max_seq
        self.embed = nn.Embedding(vocab_size, hidden_dim)
        self.pos_embed = nn.Parameter(torch.randn(max_seq, hidden_dim) * 0.02)
        self.blocks = nn.ModuleList(
            [CausalTransformerBlock(hidden_dim, num_heads, ff_mult=3, dropout=dropout) for _ in range(num_layers)]
        )
        self.norm_f = RMSNorm(hidden_dim)
        self.out_bias = nn.Parameter(torch.zeros(vocab_size))
        nn.init.normal_(self.embed.weight, std=0.02)

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        t = x.size(1)
        h = self.embed(x) + self.pos_embed[:t].unsqueeze(0)
        for blk in self.blocks:
            h = blk(h)
        h = self.norm_f(h)
        return F.linear(h, self.embed.weight, self.out_bias)


def sample_lm_batch(data: np.ndarray, batch_size: int, seq_len: int, device: torch.device):
    max_start = len(data) - seq_len - 1
    ix = np.random.randint(0, max_start, size=batch_size)
    x = np.stack([data[i : i + seq_len] for i in ix])
    y = np.stack([data[i + 1 : i + seq_len + 1] for i in ix])
    return (
        torch.from_numpy(x).long().to(device, non_blocking=True),
        torch.from_numpy(y).long().to(device, non_blocking=True),
    )


def compute_homophone_contrastive_loss(
    model: nn.Module,
    ctx_ids: torch.Tensor,
    pos_w: torch.Tensor,
    neg_w: torch.Tensor,
) -> tuple[torch.Tensor, float]:
    """Computes InfoNCE contrastive loss over identical-pinyin 2-char homophones:
    score(c0, c1 | ctx) = logP(c0 | ctx) + logP(c1 | ctx, c0).
    """
    b, k, _ = neg_w.shape
    all_w = torch.cat([pos_w.unsqueeze(1), neg_w], dim=1)  # [B, 1+K, 2]
    # Append first char of each candidate to context and run batched forward
    # [B*(1+K), T+1]
    ctx_exp = ctx_ids.unsqueeze(1).expand(b, 1 + k, -1).reshape(b * (1 + k), -1)
    c0 = all_w[:, :, 0].reshape(b * (1 + k), 1)
    c1 = all_w[:, :, 1].reshape(b * (1 + k))
    seq = torch.cat([ctx_exp, c0], dim=1)  # [B*(1+K), T+1]
    logits = model(seq)  # [B*(1+K), T+1, V]
    logp0 = F.log_softmax(logits[:, -2, :], dim=-1)
    logp1 = F.log_softmax(logits[:, -1, :], dim=-1)
    s0 = logp0.gather(1, c0).squeeze(1)
    s1 = logp1.gather(1, c1.unsqueeze(1)).squeeze(1)
    scores = ((s0 + s1) * 0.5).view(b, 1 + k)  # [B, 1+K], index 0 is positive!
    targets = torch.zeros(b, dtype=torch.long, device=ctx_ids.device)
    loss = F.cross_entropy(scores * 2.0, targets)
    acc = float((scores.argmax(dim=1) == 0).float().mean().item())
    return loss, acc


@torch.no_grad()
def evaluate_all(
    model: nn.Module,
    val_ids: np.ndarray,
    val_homo: tuple[np.ndarray, np.ndarray, np.ndarray],
    batch_size: int,
    seq_len: int,
    device: torch.device,
) -> tuple[float, float]:
    model.eval()
    losses: list[float] = []
    max_batches = 64
    step_stride = max(1, (len(val_ids) - seq_len - 1) // (max_batches * batch_size))
    pos = 0
    for _ in range(max_batches):
        if pos + batch_size * step_stride + seq_len + 1 >= len(val_ids):
            break
        starts = [pos + k * step_stride for k in range(batch_size)]
        pos += batch_size * step_stride
        x = torch.from_numpy(np.stack([val_ids[s : s + seq_len] for s in starts])).long().to(device)
        y = torch.from_numpy(np.stack([val_ids[s + 1 : s + seq_len + 1] for s in starts])).long().to(device)
        with torch.amp.autocast("cuda", dtype=torch.bfloat16 if torch.cuda.is_bf16_supported() else torch.float16, enabled=device.type == "cuda"):
            logits = model(x)
            loss = F.cross_entropy(logits.view(-1, logits.size(-1)), y.view(-1))
        losses.append(float(loss.item()))
    ppl = float(math.exp(min(sum(losses) / max(len(losses), 1), 20.0)))

    # Evaluate held-out val homophone contrastive Top-1 accuracy!
    ctxs, pos_w, neg_w = val_homo
    correct = 0
    total = 0
    hb = 128
    for i in range(0, len(ctxs), hb):
        cx = torch.from_numpy(ctxs[i : i + hb]).long().to(device)
        pw = torch.from_numpy(pos_w[i : i + hb]).long().to(device)
        nw = torch.from_numpy(neg_w[i : i + hb]).long().to(device)
        with torch.amp.autocast("cuda", dtype=torch.bfloat16 if torch.cuda.is_bf16_supported() else torch.float16, enabled=device.type == "cuda"):
            _, acc = compute_homophone_contrastive_loss(model, cx, pw, nw)
        correct += int(round(acc * len(cx)))
        total += len(cx)
    homo_acc = correct / max(total, 1)
    model.train()
    return ppl, homo_acc


def extract_and_simulate_int8(model: nn.Module, arch: str):
    tensors_i8: dict[str, np.ndarray] = {}
    tensors_f32: dict[str, np.ndarray] = {}
    q_errors: list[float] = []

    def sim_quant_inplace(param: torch.Tensor) -> np.ndarray:
        arr = param.detach().cpu().float().numpy()
        scales, q = quantize_row_i8(arr)
        deq = q.astype(np.float32) * scales[:, None]
        err = float(np.linalg.norm(arr - deq) / (np.linalg.norm(arr) + 1e-8))
        q_errors.append(err)
        with torch.no_grad():
            param.copy_(torch.from_numpy(deq).to(param.device, dtype=param.dtype))
        return arr

    if arch == "gru":
        assert isinstance(model, TinyGruLM)
        tensors_i8["embed"] = sim_quant_inplace(model.embed.weight)
        for l in range(model.num_layers):
            tensors_i8[f"gru.{l}.w_ih"] = sim_quant_inplace(getattr(model.gru, f"weight_ih_l{l}"))
            tensors_i8[f"gru.{l}.w_hh"] = sim_quant_inplace(getattr(model.gru, f"weight_hh_l{l}"))
            tensors_f32[f"gru.{l}.b_ih"] = getattr(model.gru, f"bias_ih_l{l}").detach().cpu().float().numpy()
            tensors_f32[f"gru.{l}.b_hh"] = getattr(model.gru, f"bias_hh_l{l}").detach().cpu().float().numpy()
        tensors_f32["ln_f.weight"] = model.ln_f.weight.detach().cpu().float().numpy()
        tensors_f32["ln_f.bias"] = model.ln_f.bias.detach().cpu().float().numpy()
        tensors_f32["out_bias"] = model.out_bias.detach().cpu().float().numpy()
    else:
        assert isinstance(model, TinyTransformerLM)
        tensors_i8["embed"] = sim_quant_inplace(model.embed.weight)
        tensors_f32["pos_embed"] = model.pos_embed.detach().cpu().float().numpy()
        for l, blk in enumerate(model.blocks):
            tensors_f32[f"tf.{l}.norm1"] = blk.norm1.weight.detach().cpu().float().numpy()
            tensors_i8[f"tf.{l}.qkv"] = sim_quant_inplace(blk.qkv.weight)
            tensors_i8[f"tf.{l}.o_proj"] = sim_quant_inplace(blk.o_proj.weight)
            tensors_f32[f"tf.{l}.norm2"] = blk.norm2.weight.detach().cpu().float().numpy()
            tensors_i8[f"tf.{l}.ff_w1"] = sim_quant_inplace(blk.ff_w1.weight)
            tensors_i8[f"tf.{l}.ff_w2"] = sim_quant_inplace(blk.ff_w2.weight)
        tensors_f32["norm_f"] = model.norm_f.weight.detach().cpu().float().numpy()
        tensors_f32["out_bias"] = model.out_bias.detach().cpu().float().numpy()
    return tensors_i8, tensors_f32, {"mean_rel_l2_error": float(np.mean(q_errors))}


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--arch", choices=["gru", "transformer"], default="gru")
    parser.add_argument("--vocab-size", type=int, default=6000)
    parser.add_argument("--hidden-dim", type=int, default=448)
    parser.add_argument("--num-layers", type=int, default=2)
    parser.add_argument("--num-heads", type=int, default=8)
    parser.add_argument("--seq-len", type=int, default=64)
    parser.add_argument("--batch-size", type=int, default=384)
    parser.add_argument("--max-steps", type=int, default=8000)
    parser.add_argument("--eval-every", type=int, default=1000)
    parser.add_argument("--patience", type=int, default=4)
    parser.add_argument("--lr", type=float, default=2.2e-3)
    parser.add_argument("--homo-weight", type=float, default=0.35)
    parser.add_argument("--homo-batch", type=int, default=96)
    parser.add_argument("--afaf-max-docs", type=int, default=160000)
    parser.add_argument("--wiki-max-docs", type=int, default=150000)
    parser.add_argument("--seed", type=int, default=42)
    parser.add_argument("--work-dir", type=str, default="/content/lexora_work")
    parser.add_argument("--out-dir", type=str, default="/content/lexora_out")
    parser.add_argument("--holdout", type=str, default="")
    parser.add_argument("--git-sha", type=str, default="unknown")
    parser.add_argument("--run-id", type=str, default="v3_run")
    parser.add_argument("--save-teacher", action="store_true")
    parser.add_argument("--teacher-ckpt", type=str, default="")
    parser.add_argument("--kd-alpha", type=float, default=0.30)
    args = parser.parse_args()

    torch.manual_seed(args.seed)
    np.random.seed(args.seed)
    if torch.cuda.is_available():
        torch.cuda.manual_seed_all(args.seed)
        torch.backends.cuda.matmul.allow_tf32 = True
        torch.backends.cudnn.allow_tf32 = True

    device = torch.device("cuda" if torch.cuda.is_available() else "cpu")
    gpu_name = torch.cuda.get_device_name(0) if device.type == "cuda" else "CPU"
    print(f"[env] device={device} gpu={gpu_name} torch={torch.__version__}", flush=True)

    work_dir = Path(args.work_dir)
    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    holdout_path = Path(args.holdout) if args.holdout else None

    vocab, train_ids, val_ids, train_homo, val_homo, top_unigrams, top_bigrams, data_stats = prepare_v3_corpus(
        work_dir, args.vocab_size, args.afaf_max_docs, args.wiki_max_docs, holdout_path, args.seed
    )

    if args.arch == "gru":
        model: nn.Module = TinyGruLM(len(vocab), args.hidden_dim, args.num_layers, dropout=0.1).to(device)
    else:
        model = TinyTransformerLM(len(vocab), args.hidden_dim, args.num_layers, args.num_heads, args.seq_len, dropout=0.1).to(device)

    param_count = sum(p.numel() for p in model.parameters())
    print(f"[model] arch={args.arch} params={param_count:,} dim={args.hidden_dim} layers={args.num_layers} vocab={len(vocab)}", flush=True)

    # Optional Teacher model for Knowledge Distillation
    teacher: nn.Module | None = None
    if args.teacher_ckpt and Path(args.teacher_ckpt).exists():
        ckpt = torch.load(args.teacher_ckpt, map_location=device, weights_only=False)
        t_cfg = ckpt["cfg"]
        if t_cfg["arch"] == "gru":
            teacher = TinyGruLM(t_cfg["vocab_size"], t_cfg["hidden_dim"], t_cfg["num_layers"], dropout=0.0).to(device)
        else:
            teacher = TinyTransformerLM(t_cfg["vocab_size"], t_cfg["hidden_dim"], t_cfg["num_layers"], t_cfg["num_heads"], t_cfg["seq_len"], dropout=0.0).to(device)
        teacher.load_state_dict(ckpt["state_dict"])
        teacher.eval()
        for p in teacher.parameters():
            p.requires_grad_(False)
        print(f"[kd] Loaded teacher from {args.teacher_ckpt} ({t_cfg})", flush=True)

    optimizer = torch.optim.AdamW(model.parameters(), lr=args.lr, weight_decay=0.02, betas=(0.9, 0.95))
    amp_dtype = torch.bfloat16 if (device.type == "cuda" and torch.cuda.is_bf16_supported()) else torch.float16
    use_scaler = device.type == "cuda" and amp_dtype == torch.float16
    scaler = torch.amp.GradScaler("cuda", enabled=use_scaler)

    best_score = float("-inf")
    best_val_ppl = float("inf")
    best_val_homo = 0.0
    best_step = 0
    best_state: dict[str, torch.Tensor] | None = None
    no_improve = 0
    history: list[dict] = []
    t_train = time.time()
    tokens_done = 0
    th_ctx, th_pos, th_neg = train_homo

    for step in range(1, args.max_steps + 1):
        # Cosine LR schedule with 200-step linear warmup
        if step <= 200:
            lr_now = args.lr * (step / 200.0)
        else:
            prog = (step - 200) / max(args.max_steps - 200, 1)
            lr_now = args.lr * (0.08 + 0.92 * 0.5 * (1.0 + math.cos(math.pi * prog)))
        for pg in optimizer.param_groups:
            pg["lr"] = lr_now

        x, y = sample_lm_batch(train_ids, args.batch_size, args.seq_len, device)
        optimizer.zero_grad(set_to_none=True)

        with torch.amp.autocast("cuda", dtype=amp_dtype, enabled=device.type == "cuda"):
            logits = model(x)
            ce_loss = F.cross_entropy(logits.view(-1, logits.size(-1)), y.view(-1))
            total_loss = ce_loss

            # Optional Knowledge Distillation KL loss
            if teacher is not None and args.kd_alpha > 0.0:
                with torch.no_grad():
                    t_logits = teacher(x)
                temp = 2.0
                kd_loss = F.kl_div(
                    F.log_softmax(logits / temp, dim=-1),
                    F.softmax(t_logits / temp, dim=-1),
                    reduction="batchmean",
                ) * (temp * temp) / logits.size(1)
                total_loss = (1.0 - args.kd_alpha) * ce_loss + args.kd_alpha * kd_loss

            # Homophone hard-negative contrastive loss every 2nd step
            homo_loss_val = 0.0
            if args.homo_weight > 0.0 and len(th_ctx) >= args.homo_batch and step % 2 == 0:
                hix = np.random.randint(0, len(th_ctx), size=args.homo_batch)
                hcx = torch.from_numpy(th_ctx[hix]).long().to(device, non_blocking=True)
                hpw = torch.from_numpy(th_pos[hix]).long().to(device, non_blocking=True)
                hnw = torch.from_numpy(th_neg[hix]).long().to(device, non_blocking=True)
                h_loss, _ = compute_homophone_contrastive_loss(model, hcx, hpw, hnw)
                total_loss = total_loss + args.homo_weight * h_loss
                homo_loss_val = float(h_loss.item())

        if use_scaler:
            scaler.scale(total_loss).backward()
            scaler.unscale_(optimizer)
            torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
            scaler.step(optimizer)
            scaler.update()
        else:
            total_loss.backward()
            torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
            optimizer.step()

        tokens_done += args.batch_size * args.seq_len

        if step % 200 == 0 and step % args.eval_every != 0:
            print(
                f"[train] step={step}/{args.max_steps} ce={ce_loss.item():.4f} homo={homo_loss_val:.4f} elapsed={time.time() - t_train:.1f}s",
                flush=True,
            )

        if step % args.eval_every == 0 or step == args.max_steps:
            val_ppl, val_homo_acc = evaluate_all(model, val_ids, val_homo, min(args.batch_size, 256), args.seq_len, device)
            elapsed = time.time() - t_train
            tps = tokens_done / max(elapsed, 1e-6)
            vram_mb = torch.cuda.max_memory_allocated() / (1024 * 1024) if device.type == "cuda" else 0.0
            rec = {
                "step": step,
                "train_ce": round(float(ce_loss.item()), 4),
                "val_ppl": round(val_ppl, 3),
                "val_homo_top1": round(val_homo_acc * 100.0, 2),
                "tokens_per_sec": round(tps, 1),
                "elapsed_sec": round(elapsed, 1),
                "vram_peak_mb": round(vram_mb, 1),
            }
            history.append(rec)
            print(f"[train] {json.dumps(rec)}", flush=True)

            # Combined selection metric: lower log(PPL) + higher homophone disambiguation accuracy
            combo = val_homo_acc * 2.0 - math.log(max(val_ppl, 1.0))
            if combo > best_score + 0.002:
                best_score = combo
                best_val_ppl = val_ppl
                best_val_homo = val_homo_acc
                best_step = step
                best_state = {k: v.detach().cpu().clone() for k, v in model.state_dict().items()}
                no_improve = 0
            else:
                no_improve += 1
                if no_improve >= args.patience:
                    print(f"[train] Early stop at step={step} (best_step={best_step})", flush=True)
                    break

    if best_state is not None:
        model.load_state_dict(best_state)

    if args.save_teacher:
        tpath = out_dir / f"{args.run_id}_teacher.pt"
        torch.save(
            {
                "cfg": {
                    "arch": args.arch,
                    "vocab_size": len(vocab),
                    "hidden_dim": args.hidden_dim,
                    "num_layers": args.num_layers,
                    "num_heads": args.num_heads,
                    "seq_len": args.seq_len,
                },
                "state_dict": {k: v.detach().cpu() for k, v in model.state_dict().items()},
            },
            tpath,
        )
        print(f"[kd] Saved teacher checkpoint to {tpath}", flush=True)

    val_ppl_fp32, val_homo_fp32 = evaluate_all(model, val_ids, val_homo, min(args.batch_size, 256), args.seq_len, device)
    tensors_i8, tensors_f32, q_stats = extract_and_simulate_int8(model, args.arch)
    val_ppl_int8, val_homo_int8 = evaluate_all(model, val_ids, val_homo, min(args.batch_size, 256), args.seq_len, device)
    print(
        f"[eval] val_ppl_fp32={val_ppl_fp32:.3f} val_ppl_int8={val_ppl_int8:.3f} "
        f"val_homo_fp32={val_homo_fp32*100:.2f}% val_homo_int8={val_homo_int8*100:.2f}% q_err={q_stats}",
        flush=True,
    )

    lxmd_path = out_dir / f"{args.run_id}.lxmd"
    metadata = {
        "run_id": args.run_id,
        "git_sha": args.git_sha,
        "arch": args.arch,
        "vocab_size": len(vocab),
        "hidden_dim": args.hidden_dim,
        "num_layers": args.num_layers,
        "num_heads": args.num_heads if args.arch == "transformer" else 0,
        "param_count": param_count,
        "seed": args.seed,
        "gpu": gpu_name,
        "best_step": best_step,
        "val_ppl_fp32": round(val_ppl_fp32, 4),
        "val_ppl_int8": round(val_ppl_int8, 4),
        "val_homo_fp32_pct": round(val_homo_fp32 * 100.0, 2),
        "val_homo_int8_pct": round(val_homo_int8 * 100.0, 2),
        "distilled_from": Path(args.teacher_ckpt).name if args.teacher_ckpt else None,
        "dataset": "Chinese-QA-AFAF (CC-BY-SA-4.0) + ruozhiba_gpt4 (Apache-2.0) + wikipedia-cn (CC-BY-SA-3.0) + jieba/pinyin (MIT)",
        "license": "CC BY-SA 4.0",
    }
    export_info = write_lxmd_bundle(
        output_path=lxmd_path,
        model_type=MODEL_TYPE_GRU if args.arch == "gru" else MODEL_TYPE_TRANSFORMER,
        vocab=vocab,
        hidden_dim=args.hidden_dim,
        num_layers=args.num_layers,
        extra=args.num_heads if args.arch == "transformer" else 0,
        tensors_i8=tensors_i8,
        tensors_f32=tensors_f32,
        unigrams=top_unigrams,
        bigrams=top_bigrams,
        metadata=metadata,
    )
    report = {
        "run_id": args.run_id,
        "args": vars(args),
        "gpu_name": gpu_name,
        "param_count": param_count,
        "data_stats": data_stats,
        "best_step": best_step,
        "best_val_ppl": round(best_val_ppl, 4),
        "best_val_homo_pct": round(best_val_homo * 100.0, 2),
        "val_ppl_fp32": round(val_ppl_fp32, 4),
        "val_ppl_int8": round(val_ppl_int8, 4),
        "val_homo_fp32_pct": round(val_homo_fp32 * 100.0, 2),
        "val_homo_int8_pct": round(val_homo_int8 * 100.0, 2),
        "quantization_stats": q_stats,
        "tokens_processed": tokens_done,
        "train_seconds": round(time.time() - t_train, 2),
        "avg_tokens_per_sec": round(tokens_done / max(time.time() - t_train, 1e-6), 1),
        "vram_peak_mb": round(torch.cuda.max_memory_allocated() / (1024 * 1024), 1) if device.type == "cuda" else 0.0,
        "export": export_info,
        "history": history,
    }
    (out_dir / f"{args.run_id}_report.json").write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")
    print(f"[done] Exported {lxmd_path} ({export_info['file_bytes']:,} bytes, sha256={export_info['sha256']})", flush=True)


if __name__ == "__main__":
    main()
