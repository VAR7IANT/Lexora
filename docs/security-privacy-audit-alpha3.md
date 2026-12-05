# Lexora v0.1.0-alpha.3 安全、隐私与稳定性审计报告

- **目标版本**：`v0.1.0-alpha.3`
- **审计分支**：`feat/v0.1.0-alpha.3`（基线整合 PR #22 安全修复提交 `23e8b7c` + PR #20 `codex/alpha2-privacy-hardening`）
- **审计日期**：2026-12-05
- **审计结论**：**未发现未解决的 P0 / P1 安全或隐私漏洞**；所有自动化安全/隐私/加密/并发/稳定性测试全部通过；涉及真实桌面交互宿主 UI 与抓包的项目在文末诚实标记为 **待真机交互验收**。

---

## 1. Phase A（PR #22 接管）发现并实际修复的安全与稳定性问题

在全面逐模块审查 PR #22 新增的 63 个文件后，定位并修复了以下 **6 项 P0/P1 缺陷**，全部补齐了自动化回归测试：

| 严重级别 | 位置 | 问题描述 | 修复措施 | 回归验证 |
| --- | --- | --- | --- | --- |
| **P0** | `core/intelligence/src/model.rs` | `parse_vocab`、`parse_tensor_f32`、`parse_tensor_i8`、`parse_bigram_table`、`parse_reranker` 在读取恶意二进制头时直接调用 `Vec::with_capacity(count)`，攻击者可通过畸形大计数触发 OOM 分配炸弹或整数溢出。 | 全部改用 `checked_mul` / `checked_add` 并在分配前严格校验剩余字节长度；校验负/非有限量化缩放因子 `scale > 0.0 && scale.is_finite()`；对 GRU 与 Transformer 全部权重矩阵尺寸进行完整维度校验。 | `model::tests::rejects_oom_allocation_bombs_and_overflow_sections` ✅ |
| **P0** | `core/desktop/src/abi.rs`、`core/desktop/include/lexora.h` | C ABI `lexora_load_model` 此前允许传入 `NULL` 或空 SHA-256 跳过完整性校验。 | 强制要求严格的 64 位十六进制 SHA-256（常量时间比较）；传入 `NULL`、空字符串、长度非法或哈希不匹配一律返回 `LEXORA_INVALID` 并拒绝加载。 | `c_abi::intelligence_features_toggles_context_and_corrupt_model_fallback` ✅ |
| **P1** | `core/intelligence/src/model.rs` | `MAX_DIM = 1024` 导致较大 Transformer FFN 矩阵（`cols > 1024`）加载或推理异常。 | 提升维度边界至 `MAX_DIM = 4096`，同时维持单模型 `MAX_MODEL_BYTES = 64 MiB` 与张量元素总数硬上限。 | `model::tests::transformer_kv_cache_scores_and_predicts_deterministically` ✅ |
| **P1** | `core/desktop/src/abi.rs` | `lexora_open` 在持有全局 `SESSIONS` 互斥锁期间构造 `RimeEngine`，存在锁序反转和阻塞其他会话的风险。 | 将 `RimeEngine` 初始化移出 `SESSIONS` 锁临界区，仅在插入句柄表时短时间加锁。 | `c_abi::abi_composes_and_applies_learning_only_after_opt_in_and_insertion` ✅ |
| **P1** | `core/desktop/src/session.rs` | 翻页（`Previous` / `Next`）重复触发候选重排可能导致翻页漂移和重复推理；`select()` 缺少越界保护；`finish_commit()` 存在学习计数重复累加。 | 引入翻页期间稳定的 `cached_ranked` 缓存；对 `self.candidates.get(index)` 做安全边界检查；修复 `finish_commit()` 单次提交计数逻辑。 | `c_abi` 全量集成测试 ✅ |
| **P1** | `core/intelligence/src/lib.rs` | 180+ 字节对抗性超长输入触发混合/错拼/长句全量扫描耗时飙升；局部前缀双字词（如 `yuanshen` 中的 `预案`）可能混入等长同音重排池。 | 增加输入长度硬上限（混合 `≤ 40`、错拼 `≤ 22`、长句精修 `≤ 72`）、64 项 `RankCache`（隐私/敏感态严禁启用并自动清空）、低配 CPU 自适应 EMA 熔断与音节前缀词过滤。 | `v3_eval` 250 条对抗性样本 100% 存活 + 10,088 评测 ✅ |

---

## 2. Phase H 全面安全、隐私与供应链核查矩阵

| # | 审计维度 | 验证方法 | 结果 | 证据与说明 |
| --- | --- | --- | --- | --- |
| 1 | **密码框与敏感输入隔离** | Rust 单元测试 + C ABI 集成测试 + Windows MSVC DPAPI 测试 | ✅ 通过 | `Scope::Sensitive`（密码/PIN/一次性验证码框）按键透传不拦截（`flags & 3 == 0`），立即清空 `short_context` / `next_predictions` / `rank_cache`，永不写入学习数据。 |
| 2 | **隐私模式隔离** | `personal.rs` + `c_abi.rs` + `suite_eval` | ✅ 通过 | 开启隐私模式立即清空短上下文、联想候选与重排缓存；`PersonalLearner::record_direct` 与 `score` 返回 `false` / `0.0`，零持久化。 |
| 3 | **跨应用切换上下文防泄漏** | `clients/windows/src/tip.cpp` 审查 | ✅ 通过 | `cancel_focus()` 显式调用 `lexora_set_context(session, nullptr, 0)` 清空跨窗口短上下文。 |
| 4 | **模型完整性校验与防篡改** | `model.rs` + `c_abi.rs` + `runtime.h` | ✅ 通过 | Rust 核心与 C ABI 均强制 64 位十六进制 SHA-256 校验；Windows 客户端从 `models\lexora-context-lm.sha256` 读取哈希后调用 `lexora_load_model`，任何缺失或篡改静默回退至传统/原生 Rime，绝不崩溃。 |
| 5 | **恶意/畸形模型二进制防护** | `model.rs` 对抗性单元测试 | ✅ 通过 | 纯 Rust `#![forbid(unsafe_code)]` 固定算子 `LXMD v1` 解析器，无 pickle/脚本执行；OOM 分配炸弹、截断文件、非有限浮点、维度失配、错误魔数全部安全拒绝。 |
| 6 | **加密 SQLite 存储与损坏/并发保护** | `core/storage/tests/encrypted.rs`（11/11 通过） | ✅ 通过 | `XChaChaCodec`（XChaCha20-Poly1305）隐藏磁盘明文；4 线程并发 WAL 写入零丢失；损坏数据库头/记录被明确检测且**绝不静默覆盖原始文件**；清除学习词条写入墓碑并保留手动自定义词。 |
| 7 | **Windows DPAPI 学习日志保护** | `clients/windows/test-privacy.ps1`（MSVC `/W4 /WX`） | ✅ 通过 | 实测 `PASS learning privacy`：普通文本域内按确认后的编辑学习中文和 3–24 位小写英文词（含自定义词），排除邮箱/带数字标识符/混合大小写串；隐私模式暂停学习，经 Windows DPAPI 加密保护。小写字母形态本身不能区分普通词和秘密。 |
| 8 | **Windows DLL 加载路径与劫持防护** | 全量 `clients/windows/` `LoadLibrary` 静态审计 | ✅ 通过 | 全部 9 处 `LoadLibraryExW` 调用均严格限定：`dwmapi.dll`/`shcore.dll`/`crypt32.dll`/`winhttp.dll`/`bcrypt.dll`/`shell32.dll`/`uxtheme.dll` 使用 `LOAD_LIBRARY_SEARCH_SYSTEM32`；`lexora_desktop.dll` 使用完整安装目录绝对路径与安全目录标志，**0 DLL 劫持路径**。 |
| 9 | **核心零网络外联与依赖审计** | 静态符号扫描 + `Cargo.lock` 对比 | ✅ 通过 | `core/`（除显式同步库 `core/sync`）零 HTTP/TCP/UDP/Socket 依赖；相较 `origin/main` **未引入任何新的外部第三方 crate**（`Cargo.lock` 仅含 `lexora-intelligence` 工作区成员声明）。 |
| 10 | **敏感凭据与密钥扫描** | 全仓库 Git 跟踪文件正则扫描 | ✅ 通过 | `ghp_` / `hf_` / `sk-` / `AKIA` / `PRIVATE KEY` 全部 **0 命中**；Colab 凭据仅存于系统凭据管理器，从未进入仓库、脚本或日志。 |
| 11 | **训练语料合规与零隐私上传** | 数据清单审查 + `holdout_v3.txt` 去重日志 | ✅ 通过 | 仅使用 CC BY-SA 4.0 / Apache-2.0 / MIT 开源公开语料（见 `training/datasets/LICENSES.md`）；预处理清洗 PII，并按 `blake2b` 剔除 `143,741` 条与基准重叠的段落；严禁上传任何用户真实输入或私人词库。 |
| 12 | **长跑稳定性与内存界限** | `c_abi::long_running_stability_and_isolation_stress_test` + 250 条对抗性超长输入压测 | ✅ 通过 | 连续多轮高频输入、翻页、重置、密码框/隐私模式反复切换及超长乱序输入 100% 存活，无崩溃、无死锁、无状态污染。 |

---

## 3. 诚实披露：待真机交互验收与后续加固项

1. **真实 Windows 桌面交互验收（标记为 `待真机交互验收`）**：
   - 在真实 Windows 10/11 桌面会话中对记事本、Edge、Chrome、VS Code、Office、微信/QQ 进行交互式焦点测试、浏览器真实密码框验证、多显示器高 DPI 候选窗跟随以及断网 Wireshark 抓包验收（见 [windows-acceptance-checklist.md](windows-acceptance-checklist.md)）。
2. **代码签名与 Manifest 离线签名**：
   - 当前 Alpha.3 为内测 Pre-release，尚未配置 Authenticode 证书与项目所有者离线 Ed25519 Manifest 签名密钥，建议用户在安装前对照 `SHA256SUMS.txt` 校验安装包。
3. **Windows C++ 客户端统一加密 SQLite 后端**：
   - Rust 核心已完成 `PersonalLearner` ↔ `UserDictionary` ↔ `SqliteStore(XChaChaCodec)` 集成与并发/损坏/重启验证；Windows C++ TSF 端将在后续版本把 DPAPI 学习日志进一步迁移至统一加密 SQLite 后端以支持多端 E2EE 同步。
