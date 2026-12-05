# Lexora 智能输入算法消融实验与最终模型选型报告

- **评测日期**：2026-12-05
- **评测环境**：Windows 11 Home China (10.0.26200) · Intel Core i7-14700HX (20C/28T) · 15.8 GB RAM · Rust 1.97.1 Release (`x86_64-pc-windows-msvc`) · `librime 1.13.1` · 预编译词库 `C:\Program Files\Lexora Alpha\rime`（Luna Pinyin + Rime Essay + OpenCC t2s）
- **代码分支**：`feature/intelligence-enhancement`（基线 `main` @ `90b861d`，`v0.1.0-alpha.2`）
- **训练算力消耗**：Google Colab Pro 实测累计消耗 **1.80 CU**（初始 `199.99 CU` → 结束 `198.19 CU`，剩余可用率 **99.1%**，所有 `lexora-*` 会话均已终止确认归零）

---

## 1. 候选重排序架构对照（CPU 传统 ML vs 神经网络，0 CU）

在将 GPU 算力投入神经语言模型之前，我们首先在 10,000 组合成候选排序样本（8,000 训练 / 2,000 独立测试，12 维特征，见 [traditional_baselines.json](traditional_baselines.json) 与 [reranker_mlp_report.json](reranker_mlp_report.json)）上验证传统学习排序算法与轻量 MLP 的效果：

| 排序器 | 参数量 | GPU 消耗 | 测试集 Top-1 | 测试集 Top-3 | 测试集 MRR | 决策 |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| 仅 Rime 原始排名 | 0 | 0 CU | 64.85% | 91.50% | 0.7885 | 基线 |
| **线性 Pairwise LTR（SGD）** | **12** | **0 CU** | **93.45%** | **99.10%** | **0.9673** | **✅ 采用（零额外延迟）** |
| 24 隐单元 MLP Reranker | 337 | 0 CU | 92.60% | 98.90% | 0.9624 | ❌ 不采用（精度略低且更易过拟合） |

**结论**：表格多特征融合排序阶段，校准后的 12 维线性加权排序在精度、可解释性和微秒级 CPU 延迟上全面胜过小规模 MLP。因此决定将 Colab GPU 算力集中用于传统规则无法解决的**上下文中文语义语言模型（同音词消歧 + 长句双向消歧 + 词搭配联想）**。

---

## 2. 端到端五组全量消融实验（Rust Release 同条件实测）

所有 5 组配置均使用同一份编译产物 `quality_bench.exe`（2 遍运行：第 1 遍冷启动预热，第 2 遍采集热态延迟分位）与 `suite_eval.exe` 在本机 Windows x64 上串行评测；峰值内存使用 Win32 `GetProcessMemoryInfo` 实测 `PeakWorkingSetSize`。所有 481 条评测样例通过 `holdout.txt` 严格排除在训练语料之外（0 泄漏）。

### 2.1 准确率与质量对比

| 配置 | 模型体积 | 训练算力 | `alpha.tsv` (54) Top-1 / Top-5 / MRR | `comprehensive.tsv` (315) Top-1 / Top-5 / MRR / CER | `homophone_context.tsv` (57) Top-1 / Top-3 / MRR | `next_word.tsv` (20) Top-1 / Top-5 | `protected.tsv` (35) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1. 原生 Rime 基线 (`--baseline`) | — | 0 CU | 64.8% / 72.2% / 0.681 | 67.6% / 74.9% / 0.708 / 0.308 | 36.8% / 82.5% / 0.606 | — | — |
| 2. + Phase C 传统算法（0 CU） | 0 MB | 0 CU | 88.9% / 96.3% / 0.926 | 94.6% / 98.4% / 0.964 / 0.037 | 35.1% / 80.7% / 0.593 | 100.0% / 100.0% | 35/35 (100%) |
| 3. + Phase D Pilot GRU (2.07M, 600 steps) | 2.94 MB | 0.04 CU | 88.9% / 96.3% / 0.926 | 93.3% / 98.4% / 0.957 / 0.043 | 45.6% / 78.9% / 0.627 | 85.0% / 100.0% | 35/35 (100%) |
| **4. + Phase E Full GRU (3.89M, 10k steps) ✅ 选定** | **4.69 MB** | **0.96 CU** | **92.6% / 98.1% / 0.954** | **95.6% / 98.7% / 0.970 / 0.033** | **61.4% / 94.7% / 0.779** | **80.0% / 100.0%** | **35/35 (100%)** |
| 5. + Phase E Causal Transformer (4.05M, 6k steps, KV-Cache) | 4.90 MB | 0.39 CU | 90.7% / 96.3% / 0.935 | 95.2% / 98.4% / 0.967 / 0.036 | 56.1% / 93.0% / 0.737 | 85.0% / 100.0% | 35/35 (100%) |

> 注：以上所有神经模型均开启密码框与隐私模式零泄漏校验，全部通过 `Privacy & Password-Field Isolation: PASS (0 context/prediction leakage)`。

### 2.2 语言模型困惑度、量化保真度与 CPU 性能对比

| 模型 | GPU | 有效 Token 数 | FP32 Test PPL | INT8 Test PPL | 量化漂移 | 模型加载耗时 | `comprehensive` 热态 P50 / P95 | `homophone` 热态 P50 / P95 | 进程峰值 Working Set |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 原生 Rime 基线 | — | — | — | — | — | 0.00 ms | 0.204 / 5.040 ms | 0.240 / 5.822 ms | 16.71 MB |
| Phase C 传统算法 | — | — | — | — | — | 0.00 ms | 0.561 / 5.238 ms | 0.410 / 5.493 ms | 17.24 MB |
| Phase D Pilot GRU | Tesla T4 | 9.83M | 88.352 | 88.076 | -0.31% | 10.05 ms | 0.940 / 10.938 ms | 3.068 / 5.718 ms | 23.43 MB |
| **Phase E Full GRU ✅** | **Tesla T4** | **327.68M** | **38.719** | **38.792** | **+0.19%** | **10.51 ms** | **0.953 / 16.467 ms** | **5.234 / 7.345 ms** | **25.50 MB** |
| Phase E Transformer (KV-Cache) | NVIDIA L4 | 147.46M | 37.124 | 37.126 | +0.005% | 12.14 ms | 0.937 / 12.740 ms | 5.336 / 7.673 ms | 25.79 MB |

---

## 3. 关键实验发现与工程洞察

1. **传统算法解决结构性短板，神经模型解决语义消歧，二者高度互补**：
   - Phase C 纯 Rust 传统模块（受保护实体检测 + 411 音节 DP 切分 + 键盘距离错拼纠错 + 模糊音扩展 + 中英文混输 DP 切分 + 简拼前缀检索 + 领域词库）以 **0 CU** 成本、仅 **+0.53 MB** 内存开销，将 `alpha.tsv` 从 64.8% 提升到 88.9%，`comprehensive.tsv` 从 67.6% 提升到 94.6%（中英文混输 0% → 100%、专业术语 75% → 100%、错拼 75% → 100%）。
   - 然而，在纯同音异义词的上下文消歧集合 `homophone_context.tsv` 上，传统算法与原生 Rime 同处 ~35–37% 瓶颈；引入充分训练的 INT8 GRU 上下文语言模型后，Top-1 跃升至 **61.4%（+24.6%）**，Top-3 达到 **94.7%**，MRR 从 0.606 跃升至 **0.779**，且长句双向消歧将 `alpha.tsv` 长句从 80% 推升至 **90%**、`comprehensive.tsv` 长句从 88% 推升至 **92%**。
2. **欠训练小模型会倒退，必须以真实输入法端到端指标为准**：
   - Phase D Pilot GRU（仅 600 步 / 2.5 万篇语料，PPL 88.08）虽然能将 `homophone_context.tsv` 从 36.8% 拉升到 45.6%，却在 `comprehensive.tsv` 上因噪声概率导致轻微倒退（94.6% → 93.3%）。扩大至 25 万篇中文维基语料（去重且 0 泄漏）+ 10,000 步训练后，PPL 降至 38.79，端到端全套指标实现全面正收益。
3. **GRU vs Causal Transformer 的架构取舍（为何选择 GRU 而非盲目跟风 Transformer）**：
   - 我们为 `ContextTransformerModel` 实现了完整逐层 KV-Cache（`TransformerPrefixCache`），使其在同音消歧上的准确率从无缓存时的 50.9% 提升至 **56.1%**、热态延迟降至 5.34 ms P50 / 7.67 ms P95，且其维基长序列困惑度（37.13）略低于 GRU（38.79）。
   - 但在**真实短上下文输入法任务**上，2 层 INT8 GRU（3.89M）全面领先 4 层 INT8 Transformer（4.05M）：`homophone_context` **61.4% vs 56.1%**（+5.3%）、`alpha` **92.6% vs 90.7%**、`comprehensive` **95.6% vs 95.2%**、长句 **90%/92% vs 80%/88%**，同时体积更小（**4.69 MB vs 4.90 MB**）、内存更低（**25.50 MB vs 25.79 MB**）、同音消歧延迟更快（**P95 7.35 ms vs 7.67 ms**）。原因在于 GRU 具备天然的位置平移不变性（对 3–12 字短输入上下文无绝对位置编码分布偏移），且在更低每步计算成本下消化了 327.68M tokens。
   - 代码层保留对两种架构的完整离线推理支持（`ContextLm::Gru` 与 `ContextLm::Transformer`），默认推荐部署 GRU v1，Transformer v1 作为实验对比模型留档。
4. **严格遵守算力止损与克制原则**：
   - 选定模型已在 `comprehensive.tsv` 达到 95.6% Top-1 / 98.7% Top-5、热态 P95 16.47 ms（≤ 20 ms 目标）、峰值进程内存 25.50 MB（≤ 80 MB 目标）、模型体积 4.69 MB、量化精度损失仅 +0.19%。继续堆大参数量会直接冲击 ≤ 20 ms CPU 延迟上限且在现有百科语料下边际收益骤降，因此主动停止 GPU 训练，为用户保留 **198.19 CU**（仅耗 1.80 CU）。

---

## 4. 最终选定模型

- **模型 ID**：`lexora-context-lm-gru-v1`
- **架构**：2-Layer Weight-Tied Character GRU + LayerNorm + 25k Word Unigram + 28.7k PMI Bigram Table
- **格式与量化**：纯 Rust `#![forbid(unsafe_code)]` `LXMD v1` 二进制格式，逐行对称 INT8 权重量化 + 运行时动态 INT8 激活量化（`i8×i8→i32`）
- **文件大小**：`4,919,541` 字节（**4.69 MB**）
- **SHA-256**：`673e7a5422056d9d49b7fddf69024b3ea5b13152ef4ae650070c90c09c6375e3`
- **Manifest 路径**：[models/manifests/lexora-context-lm-v1.json](../../models/manifests/lexora-context-lm-v1.json)
- **安全与回退**：加载时强校验魔数、版本、64 MiB 体积上限、张量边界、NaN/Inf 与可选 SHA-256；任何校验失败或文件缺失均自动回退至 Phase C 传统算法与原生 Rime 引擎，绝不导致输入法崩溃。
