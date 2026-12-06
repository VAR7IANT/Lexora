# 基准测试

本文档记录性能与输入质量的测试方法和**真实结果**。没有实测数据的项目一律写“未测量”，不写估计值。

## 1. 性能目标（待验证）

| 指标 | 目标 | 当前结果 |
| --- | --- | --- |
| 热状态单次按键候选响应 P95 | ≤ 10 ms（Alpha.3 目标） | **8.61 ms**（`comprehensive.tsv` 含 6.08 MiB `v3_gru_6m_kd` 模型；10,088 条 `v3_large` 为 **9.87 ms**；低配单 E-core 节流为 **12.64 ms**；仅传统算法为 7.27 ms） |
| 常用词检索 | ≤ 2 ms（Alpha.3 P50 目标） | **0.73 ms**（`comprehensive.tsv` 热态 P50；10k `v3_large` 为 **0.94 ms**；低配单 E-core 为 **0.95 ms**） |
| 长句候选生成 P95 | ≤ 50 ms | **6.82 ms**（`alpha.tsv` 1,134 次热键，含 `v3_gru_6m_kd` + 4-row 分块 INT8 + 增量长句前缀缓存） |
| 桌面端核心进程峰值内存 | ≤ 80 MiB | 离线核心基准进程峰值 Working Set **31.77 MiB**（含 librime + 6.08 MiB `v3_gru_6m_kd` INT8 模型 + 10,088 条评测；完整桌面 TSF 宿主空闲内存待真机交互验收） |
| 同步服务空闲内存 | 尽可能低（256 MB VPS 可运行） | 未测量（待真实 VPS 实测） |

每条结果必须同时记录：CPU 型号、内存、操作系统版本、词库规模、样本集版本、测量工具与命令、日期、提交哈希。

## 2. 输入质量测试集

位于 `benchmarks/quality/`（Phase 3 建立），分类：

1. 单字输入
2. 高频词输入
3. 长句输入
4. 模糊音
5. 简拼
6. 错误拼音
7. 中英文混输
8. 网络流行语
9. 专业术语
10. 自定义词语

每条样本：`拼音输入序列 → 期望文本`。样本只使用公开、虚构或常见语料，不包含任何真实用户数据。

## 3. 与微软拼音对比方法

在同一台 Windows 设备上、相同样本集、默认设置下分别记录：

| 指标 | 定义 |
| --- | --- |
| Top-1 准确率 | 首选候选等于期望文本的比例 |
| Top-5 命中率 | 期望文本出现在前 5 个候选中的比例 |
| 平均按键数 | 完成一条样本所需按键（含选词、翻页） |
| 平均选词操作次数 | 非首选选择次数 |
| 平均纠错次数 | 退格/重新输入次数 |
| 候选响应延迟 | 按键到候选窗刷新的时间 |
| 长句成功率 | 长句样本一次上屏正确的比例 |
| 主观体验 | 记录测试者、场景与评价，单独标注为主观数据 |

对比结果在实测之前保持空白。**在拿到这份数据之前，Lexora 不声称达到或超过微软拼音。**

## 4. 结果记录

（暂无。）

## 2026-12-02 原生组字快速基准

Debian 13 x86_64、Intel Xeon Platinum 8573C、Rust 1.100.1 Release、librime 1.13.1。使用 [6 条固定测试输入](../benchmarks/quality/rime-smoke.tsv)，每条执行 100 次已预热的查询。峰值 RSS 为基准子进程的 Linux `wait4` 结果。

| 字典资源 | Top-1 | Top-5 | P50 查询延迟 | P95 查询延迟 | 峰值 RSS |
| --- | ---: | ---: | ---: | ---: | ---: |
| 仓库合成字典 | 6/6 | 6/6 | 0.004 ms | 0.005 ms | 8,448 KiB |
| Debian Luna Pinyin + Rime Essay 本地构建 | 5/6 | 6/6 | 0.009 ms | 0.056 ms | 10,636 KiB |

按 [引擎说明](../core/rime/README.md) 复现合成数据。第二次测试使用 Debian `rime-data-luna-pinyin`（`781ba52`）和 `rime-essay`（`573bbeb`），将 `luna_pinyin.dict.yaml` 和 `essay.txt` 加到构建资源，并使用如下字典头替换合成字典。外部数据未随项目分发。

```yaml
---
name: lexora_pinyin
version: "1"
sort: by_weight
use_preset_vocabulary: true
import_tables:
  - luna_pinyin
...
```

该基准衡量组字查询和基准进程的内存。完整键盘事件、客户端空闲内存、真实场景命中率及微软拼音对照待测。

## v0.1.0-alpha.1 连续组字基线

通过 `core/desktop/examples/alpha_quality.rs` 逐键调用 C ABI，关闭个性化。使用 [54 条 Lexora 自编样例](../benchmarks/quality/alpha.tsv)，按仓库 MIT OR Apache-2.0 许可分发。使用固定版本的 Luna Pinyin、Rime Essay、OpenCC 繁转简和 librime 1.13.1。在 Debian 13 x86_64 云环境使用 Release 构建，预热一遍后采样 19 遍。

| 场景 | Top‑1 | Top‑5 |
| --- | ---: | ---: |
| 全拼 | 12/12 | 12/12 |
| 长句 | 8/10 | 8/10 |
| 简拼 | 3/8 | 7/8 |
| 错拼 | 6/8 | 6/8 |
| 专业术语 | 6/8 | 6/8 |
| 中英文混输 | 0/8 | 0/8 |

10,773 次键事件的 P50 为 0.093 ms，P95 为 2.182 ms，峰值 RSS 为 19,760 KiB。加入六条保守的拼写派生规则后，错拼 Top‑5 从 2/8 提高到 6/8。中英文混输仍有明确的质量缺口。桌面 UI、完整应用输入及微软拼音的对照数据待测。

先使用 [固定的词库源](../dictionaries/rime/sources.json) 和 `dictionaries/rime/` 的 YAML 方案通过 librime 1.13.1 的 `rime_deployer --build` 生成预编译资源。把 OpenCC 的 `t2s.json`、`TSPhrases.ocd2` 和 `TSCharacters.ocd2` 放在目标资源目录的 `opencc/`。然后运行 `cargo run --release --locked -p lexora-desktop --features native --example alpha_quality -- <预编译资源目录> benchmarks/quality/alpha.tsv`。

## 2026-12-05 Alpha.2 隐私修复验证边界

本轮运行单元/集成、MSVC 编译和 DPAPI 回归，没有采集真实 TSF 按键、长句响应或空闲内存。因此 P95 ≤20ms / ≤50ms 与 ≤80MB 仍是目标，不能由测试通过推导达标。实际编辑确认需要短范围读取和加密写盘，后续应在 Windows 应用场景中专门测量该路径。

## 2026-12-05 智能输入算法强化评测（Windows x64 Release）

- **测试环境**：Windows 11 Home China (10.0.26200)、Intel Core i7-14700HX (20C/28T)、15.8 GB RAM、Rust 1.97.1 Release (`x86_64-pc-windows-msvc`)、`librime 1.13.1`。
- **词库与模型**：本地预编译 Luna Pinyin + Rime Essay + OpenCC t2s（`C:\Program Files\Lexora Alpha\rime`），可选加载 `LXMD v1` 离线量化模型 `lexora-context-lm-gru-v1`（3.89M 参数 2 层 INT8 GRU，`4,919,541` 字节 = 4.69 MB，详见 [模型清单](../models/manifests/lexora-context-lm-v1.json) 与 [消融选型报告](../training/reports/ablation-and-model-selection.md)）。
- **独立评测集（共 481 条，全部零泄漏隔离于训练语料之外）**：
  - `benchmarks/quality/alpha.tsv`（54 条历史连续组字基线）
  - `benchmarks/quality/comprehensive.tsv`（315 条 13 类全维度输入评测）
  - `benchmarks/quality/homophone_context.tsv`（57 条纯同音异义上下文消歧评测）
  - `benchmarks/quality/next_word.tsv`（20 条上下文下一词联想评测）
  - `benchmarks/quality/protected.tsv`（35 条 URL / IP / 路径 / 命令 / 代码 / 型号保护评测）
- **测量工具与命令**：`quality_bench.exe <预编译词库目录> <评测集TSV> 2 [--baseline | --fuzzy-auto] [--model <LXMD路径>]`（第 1 遍预热，第 2 遍记录热态延迟；峰值 Working Set 通过 Win32 `GetProcessMemoryInfo` 测量）与 `suite_eval.exe`。

### 端到端五组消融结果

| 配置 | 模型体积 | `alpha.tsv` (54) Top-1 / Top-5 | `comprehensive.tsv` (315) Top-1 / Top-5 / MRR / CER | `homophone_context.tsv` (57) Top-1 / Top-3 / MRR | `comprehensive` 热态 P50 / P95 | 进程峰值 WS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 原生 Rime 基线 (`--baseline`) | — | 64.8% / 72.2% | 67.6% / 74.9% / 0.708 / 0.308 | 36.8% / 82.5% / 0.606 | 0.204 / 5.040 ms | 16.71 MB |
| + Phase C 传统算法（0 CU） | 0 MB | 88.9% / 96.3% | 94.6% / 98.4% / 0.964 / 0.037 | 35.1% / 80.7% / 0.593 | 0.561 / 5.238 ms | 17.24 MB |
| + Phase D Pilot GRU (2.07M) | 2.94 MB | 88.9% / 96.3% | 93.3% / 98.4% / 0.957 / 0.043 | 45.6% / 78.9% / 0.627 | 0.940 / 10.938 ms | 23.43 MB |
| **+ Phase E Full GRU (3.89M，选定默认)** | **4.69 MB** | **92.6% / 98.1%** | **95.6% / 98.7% / 0.970 / 0.033** | **61.4% / 94.7% / 0.779** | **0.953 / 16.467 ms** | **25.50 MB** |
| + Phase E Causal Transformer (4.05M, KV-Cache) | 4.90 MB | 90.7% / 96.3% | 95.2% / 98.4% / 0.967 / 0.036 | 56.1% / 93.0% / 0.737 | 0.937 / 12.740 ms | 25.79 MB |

- **分类细项（选定默认 Full GRU 4.69 MB，`comprehensive.tsv` 315 条）**：上下文消歧 30/30（100%）、专业术语 35/35（100%）、中英文混输 30/30（100%，较基线 0% 修复）、低频词与新词 15/15（100%）、多音字 15/15（100%）、模糊音 20/20（100%）、简繁体 10/10（100%）、高频词 29/30（96.7%）、单字输入 19/20（95.0%）、日常短句 23/25（92.0%）、长句 23/25（92.0%）、错拼 27/30（90.0%）、简拼 25/30（83.3%，Top-5 100%）。
- **专项校验**：`next_word.tsv` 联想 Top-1 = 16/20（80.0%）、Top-5 = 20/20（100.0%）；`protected.tsv` 受保护实体误触发率 0%（35/35 通过）；密码框与隐私模式上下文/联想隔离 `PASS`；模型加载耗时 **10.51 ms**。
- **待真机验证项**：Windows 10/11 真实应用（Notepad / Edge / VS Code / 密码框）中的 TSF 候选窗交互体验，以及与微软拼音的同设备对照数据（已准备对比脚本 [windows-ms-pinyin-compare.ps1](../scripts/windows-ms-pinyin-compare.ps1) 与记录表 [windows-comparison-worksheet.md](../training/reports/windows-comparison-worksheet.md)，在拿到真机对照数据前不声称达到或超过微软拼音）。

## 2026-12-06 多规模离线神经模型消融与简拼管线优化（10,569 条独立评测）

- **测试环境**：Windows 11 Home China (10.0.26200)、Intel Core i7-14700HX (20C/28T)、Rust Release (`x86_64-pc-windows-msvc`)、`librime 1.13.1`，基于 `main` `c5961ad`（分支 `feat/neural-multiscale-v3`）。
- **管线修复**：修复 `core/intelligence/src/pinyin.rs` 与 `lib.rs` 中混合简拼死代码与 `refine_long_sentence` 误切分；同一 `v3_gru_6m` 下 `简拼与混合简拼`（800 条）Top-1 由 `22.9%` 提升至 **`53.9%`**（Top-5 `46.9% → 87.8%`），10k `v3_large` 总首选率由 `63.3%` 提升至 **`65.8%`**。
- **帕累托最优模型**：`lexora-context-lm-v3`（`v3_gru_6m_kd_20261206_113634.lxmd`，**6.08 MiB INT8**，由 11.23M 3 层 GRU 教师蒸馏，详见 [模型清单](../models/manifests/lexora-context-lm-v3.json) 与完整 9 组消融报告 [v3-ablation-report.md](../training/reports/v3-ablation-report.md)）。

| 模型配置 | 体积 | 10k `v3_large` Top-1 | 1.2k 同音词 | 57 困难同音对 Top-1 / MRR | 600 开放下一词 Top-1 / Top-5 | 10k P50 / P95 | 低配单 E-core P50 / P95 | 峰值 RSS |
| --- | ---: | ---: | ---: | --- | --- | ---: | ---: | ---: |
| 智能传统算法（无 LM） | 0 MB | 65.6% | 80.5% | 49.1% / — | 0.0% / 0.0% | 0.75 / 7.27 ms | — | — |
| v1 3.89M GRU | 4.69 MB | 65.4% | 89.8% | 61.4% / 0.779 | 7.0% / 14.3% | 0.91 / 8.98 ms | — | — |
| v1 3.9M Transformer | 4.90 MiB | 65.4% | 89.6% | 57.9% / 0.751 | 5.0% / 12.5% | 0.99 / 9.66 ms | 1.01 / 13.11 ms | 30.42 MiB |
| v3 6M GRU (Alpha.3) | 6.08 MiB | 65.8% | 94.2% | 57.9% / 0.744 | **20.3% / 30.2%** | 0.88 / 9.63 ms | 1.26 / 22.85 ms | **30.26 MiB** |
| **v3 6M GRU-KD（胜出）** | **6.08 MiB** | **66.0%** | **94.4%** | **70.2% / 0.813** | 19.5% / 29.2% | **0.94 / 9.87 ms** | **0.95 / 12.64 ms** | **31.77 MiB** |
| v3 10M GRU | 8.68 MiB | 66.1% | **94.7%** | 63.2% / 0.766 | 19.5% / **30.7%** | 0.97 / 12.58 ms | 0.95 / 14.39 ms | 35.14 MiB |
| v3 15M GRU (教师) | 11.96 MiB | **66.2%** | 94.4% | **70.2%** / 0.777 | 19.3% / 29.8% | 0.89 / 13.90 ms | 0.96 / 13.32 ms | 38.68 MiB |
| v3 10M Transformer | 11.99 MiB | **66.2%** | 94.2% | 56.1% / 0.698 | 18.7% / 30.2% | 0.97 / 14.04 ms | 0.96 / 12.93 ms | 38.78 MiB |
