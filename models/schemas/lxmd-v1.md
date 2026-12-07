# LXMD v1 二进制模型与清单规范

Lexora 使用确定性、固定算子、零任意代码执行的 `LXMD v1` 二进制格式在客户端离线部署轻量级模型。Rust 推理层（`core/intelligence`）以 `#![forbid(unsafe_code)]` 纯 Rust 解析并推理，不依赖 Python、PyTorch 或大型第三方 C++ 推理运行时。

## 1. 二进制文件布局（Little-Endian）

### 文件头（32 字节）
| 偏移 | 类型 | 字段 | 说明 |
| ---: | --- | --- | --- |
| 0 | `[u8; 4]` | `magic` | 固定为 `"LXMD"` |
| 4 | `u32` | `version` | 固定为 `1` |
| 8 | `u32` | `model_type` | `1=ContextGru`, `2=ContextTransformer`, `3=RerankerMlp`, `4=BigramLm`, `5=CombinedBundle`, `6=PersonalAdapter` |
| 12 | `u32` | `flags` | Bit 0: 矩阵使用逐行对称 INT8 量化 (`scale[r] * i8`) |
| 16 | `u32` | `vocab_size` | 词表大小（上限 `65536`） |
| 20 | `u32` | `hidden_dim` | 隐藏维度（上限 `1024`） |
| 24 | `u32` | `num_layers` | 层数（上限 `12`） |
| 28 | `u32` | `extra` | Transformer 头数 / Reranker 特征维 / Bundle 子节数 / PersonalAdapter 瓶颈维 `bottleneck_dim`（上限 `256`） |

### 段序列（Section Stream）
紧随文件头之后为若干段，每段格式：
- `section_id: u32`
- `byte_len: u64`（严格校验 `offset + byte_len <= file_len` 且总文件大小 ≤ 64 MiB）
- `payload: [u8; byte_len]`

标准 `section_id` 定义：
- `1 (VOCAB)`：`count: u32`，随后 `count` 个 `(len: u16, utf8_bytes)`。
- `2 (TENSOR_F32)`：`name_len: u16`, `name_utf8`, `ndim: u8`, `dims: [u32; ndim]`, `data: [f32]`。
- `3 (TENSOR_I8_ROW)`：`name_len: u16`, `name_utf8`, `rows: u32`, `cols: u32`, `scales: [f32; rows]`, `data: [i8; rows * cols]`。
- `4 (BIGRAM_TABLE)`：紧凑词对统计与联想表（`unigram_count: u32`, `bigram_count: u32`, 排序词表 + log 概率）。
- `5 (RERANKER_PARAMS)`：线性/MLP 候选重排权重与特征归一化均值/标准差。
- `6 (METADATA_JSON)`：UTF-8 JSON 元数据（训练配置、数据集版本、随机种子、提交 SHA、许可证）。

## 2. 完整性与安全校验

1. **哈希校验**：通过 `models/manifests/*.json` 中的 `sha256` 核对文件完整性，校验失败拒绝加载。
2. **严格边界校验**：加载前验证魔数、版本、维度上限与段长度，防止畸形文件触发 OOM 或越界。
3. **数值安全**：所有浮点参数与推理输出均检查 `is_finite()`；出现异常或超时立即自动回退至传统规则与原生 librime。
4. **零代码执行**：不包含任何脚本、字节码、pickle 或动态算子图。

## 3. `PersonalAdapter` (`model_type = 6`) 约定

用于在冻结通用基座（如 `lexora-context-lm-v3`）之上叠加低秩个性化残差，体积极小（通常 100–200 KiB）且推理增耗低于 0.05 ms：

- **必选张量**：
  - `SEC_TENSOR_I8_ROW`: `"adapter.w_down"` `[bottleneck_dim, hidden_dim]`、`"adapter.w_up"` `[hidden_dim, bottleneck_dim]`
  - `SEC_TENSOR_F32`: `"adapter.b_down"` `[bottleneck_dim]`、`"adapter.b_up"` `[hidden_dim]`
- **可选张量 / 段**：
  - `SEC_TENSOR_F32`: `"adapter.delta_bias"` `[vocab_size]`（加载时合并入基座 `out_bias`，运行期零开销）
  - `SEC_BIGRAM_TABLE`: 个人归档高频搭配与 OOV 词对
- **必选元数据 (`SEC_METADATA_JSON`)**：必须包含 `base_model_sha256`（64 位小写 hex）与缩放系数 `alpha`（`0.0..=2.0`）。客户端挂接时强制执行常量时间 `base_model_sha256` 一致性核对，基座不匹配即拒绝加载并回退纯基座。
