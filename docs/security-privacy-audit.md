# Lexora 智能输入算法安全与隐私审计报告

审计分支：`feature/intelligence-enhancement`  
审计日期：2026-12-05

## 1. 核心安全与隐私核查矩阵

| 审计项 | 检查方法 | 结果 | 证据与代码位置 |
| --- | --- | --- | --- |
| 1. 训练数据隐私合规 | 源码审查 + 自动化单元测试 | ✅ 通过 | `training/scripts/prepare_data.py` 与 `train_context_lm.py` 仅使用 CC BY-SA 4.0 公开中文维基百科与 MIT 公开词表；预处理阶段强制正则清洗邮箱、URL、手机号、身份证号、银行卡号与 API 密钥样式，并通过 `holdout.txt` 剔除与测试集重叠文本。 |
| 2. 模型记忆敏感数据风险 | 数据源隔离审查 | ✅ 通过 | 训练语料不含任何真实用户记录、聊天或私人词库；模型仅学习字符级中文统计规律与公开高频词对。 |
| 3. 模型文件任意代码执行 | 架构审查 + 畸形文件测试 | ✅ 通过 | 采用纯 Rust `#![forbid(unsafe_code)]` 固定算子 `LXMD v1` 二进制格式（[lxmd-v1.md](../models/schemas/lxmd-v1.md)）；不加载 Python、pickle 或可执行图；严格限制文件 ≤ 64 MiB、词表 ≤ 65,536、隐藏维 ≤ 1,024、层数 ≤ 12，并校验所有浮点 `is_finite()`。 |
| 4. Rust 依赖供应链与网络隔离 | `Cargo.toml` / `Cargo.lock` 依赖图审计 | ✅ 通过 | `core/intelligence` **未引入任何新增外部第三方 crate**，仅复用 workspace 已锁定并经 `deny.toml` 允许的 `serde`/`serde_json`/`sha2`/`thiserror`/`unicode-normalization`，**零 HTTP/socket/网络依赖**。 |
| 5. 凭据泄露与密钥扫描 | 凭据正则扫描 + 脚本审查 | ✅ 通过 | Google Colab OAuth2 凭据完全由用户在本地终端交互授权并保存在系统 `keyring`（Windows 凭据管理器），从未出现在命令行参数、Notebook 输出、日志、Git 提交或模型产物中；全仓库凭据扫描 0 命中。 |
| 6. 模型真实性与完整性校验 | 单元测试 + C ABI 集成测试 | ✅ 通过 | `LoadedModelBundle::load_file` / `lexora_load_model` 支持强制 SHA-256 校验；哈希不匹配或文件损坏立即拒绝加载（`ModelError::HashMismatch` / `InvalidHeader`）。 |
| 7. 输入法离线运行与零外联 | 依赖图 + 运行时验证 | ✅ 通过 | `core/intelligence`、`core/desktop`、`core/rime` 全部纯离线执行，推理完全在本地 CPU 完成，不连接 Colab 或任何云端 API。 |
| 8. 隐私模式与密码框隔离 | 单元与 C ABI 集成测试 + `suite_eval` | ✅ 通过 | `InputContext::may_learn()` 与 `may_keep_context()` 在 `FieldKind::Password`/`Payment`/`OneTimeCode`/`Private` 及 `privacy_mode=true` 时全面阻断学习、短期上下文保留与下一词联想；切换至隐私模式或敏感字段立即清空 `short_context` 与 `prefix_cache`。 |
| 9. 个人词库上传与同步加密兼容 | 架构审查 | ✅ 通过 | 禁止将私人词库或个人学习数据上传至 Colab；`PersonalLearner` 仅保存词条计数与时间戳（带时间衰减与误选撤销保护），不保存完整输入历史，不削弱现有 `core/crypto`（XChaCha20-Poly1305）与 `core/sync` 端到端加密协议。 |
| 10. 日志脱敏 | 代码审查 + `core/engine` 测试 | ✅ 通过 | 新增模块无明文输入日志打印；保留 `Query`/`Candidate`/`Commit` 的脱敏 `Debug` 契约。 |
| 11. 模型异常回退与稳定性 | C ABI 集成测试 | ✅ 通过 | 模型缺失、损坏、SHA-256 不匹配、版本不兼容或单次推理超过 `inference_budget_us` 时，自动静默回退至传统规则与原生 librime，绝不 panic 或阻断输入。 |
| 12. 内存与计算资源边界 | 代码审查 + 压测验证 | ✅ 通过 | `MAX_MODEL_BYTES = 64 MiB`，实际导出模型仅 3–7 MB；`short_context` 限长 32 字符；`PersonalLearner` 限 4,096 词条 + 2,048 词对；神经打分仅作用于前 6 个等长同音候选并受 `inference_budget_us` 硬约束。 |

## 2. 仍需项目所有者或真机完成的发布前安全事项

- **发布签名密钥（Ed25519）**：正式发布模型清单 `models/manifests/*.json` 时，应由项目所有者离线签名并由客户端验签（私钥绝不入库或进 CI）。
- **Windows 宿主抓包实测**：在真实 Windows 10/11 记事本/Edge 宿主进程中执行断网与 Wireshark 抓包验收，见 [windows-acceptance-checklist.md](windows-acceptance-checklist.md)。
