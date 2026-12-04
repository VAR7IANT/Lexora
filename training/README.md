# Lexora 智能输入算法训练工程

本目录为独立训练工程，负责合规数据准备、传统算法基线训练、Google Colab Pro GPU 调度训练、预算控制、断点续训、消融评估以及 `LXMD v1` 量化模型导出。正式输入法客户端**不依赖**本目录或任何 Python/PyTorch 环境。

## 目录结构

- `datasets/`：数据源清单（`manifest.json`）与许可证合规审查记录（`LICENSES.md`）。原始与预处理数据存放在 `.gitignore` 忽略的 `raw/` 与 `processed/` 中。
- `configs/`：JSON 训练配置文件（首次 5 CU 试跑、GRU 上下文 LM、Transformer 上下文 LM、候选重排序）。
- `scripts/`：
  - `budget_guard.py`：Colab CU 实时查询、硬预算上限（保留 ≥ 20 CU，安全缓冲 ≥ 25 CU）与运行状态持久化。
  - `prepare_data.py`：合规语料下载、SHA-256 核验、PII 脱敏、来源级划分（防止同源泄漏）与基准零重叠检查。
  - `train_baselines.py`：本地 CPU N-gram + 线性 / LightGBM LambdaRank 排序基线训练（0 CU）。
  - `train_context_lm.py`：PyTorch 混合精度（AMP）上下文语言模型训练（支持 Tiny GRU 与 Tiny Causal Transformer、Early Stopping、Checkpoint 续训）。
  - `train_reranker.py`：多特征候选重排序模型训练与评估。
  - `export_lxmd.py`：FP32 / FP16 / INT8 逐行量化对比、LXMD v1 二进制导出与 SHA-256 清单生成。
  - `run_colab_job.py`：Google Colab CLI 自动化任务编排器（预算校验 → 上传 → 执行 → 产物下载 → 强制释放实例 → 复核账单）。
- `notebooks/lexora_colab_training.ipynb`：当 CLI 不可用时的免改代码备用 Colab Notebook。
- `runs/`、`reports/`、`state/`：任务运行记录、评估报告与断点恢复状态。
- `tests/`：数据清洗、泄漏检测、预算保护与 LXMD 序列化自动化测试。

## 快捷用法

```bash
# 1. 准备合规语料与划分（本地 CPU，0 CU）
python training/scripts/prepare_data.py

# 2. 训练传统 N-gram 与学习排序基线（本地 CPU，0 CU）
python training/scripts/train_baselines.py

# 3. 通过 Google Colab CLI 执行 GPU 训练（自动预算控制与资源释放）
python training/scripts/run_colab_job.py --config training/configs/pilot_l4.json --max-cu 5.0
```
