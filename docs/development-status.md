# 开发进度与已知问题

最后更新：2026-12-06

图例：✅ 已完成并有自动化测试 · 🟡 部分完成 · ⬜ 未开始 · ❓ 已编写但**未验证**（缺少真实设备、证书或运行环境）

## 2026-12-06 多规模神经模型消融与简拼管线修复（分支 `feat/neural-multiscale-v3`）

- ✅ **5 组多规模 Colab Pro 训练全部收官**：完成 `v3_gru_6m`（5.11M）、`v3_gru_10m`（7.81M）、`v3_gru_15m`（11.23M 教师）、`v3_gru_6m_kd`（5.11M 知识蒸馏学生）与 `v3_transformer_10m`（11.19M）全套 INT8 训练与导出，全部 GPU 会话已释放（结余 `192.85 CU`，阶段总耗 `5.34 CU` / 上限 `20 CU`）。
- ✅ **9 组同条件消融与帕累托最优模型 `lexora-context-lm-v3`（`v3_gru_6m_kd`，6.08 MiB INT8）**：10,569 条全量评测中，困难同音对 `homophone_context.tsv` 从 `57.9%` 跃升至 **`70.2%` (`40/57`, MRR `0.813`)**，1,200 同音词 **`94.4%`**，10k 总首选率 **`66.0%`**，同时成为唯一兼顾 `70.2%` 同音消歧与 10k 热态 **`P95 ≤ 10 ms`（`9.87 ms`）** 的模型，低配单 E-core P95 **`12.64 ms`**（全系列最快），峰值内存 **`31.77 MiB`**（详见 [models/manifests/lexora-context-lm-v3.json](../models/manifests/lexora-context-lm-v3.json) 与 [training/reports/v3-ablation-report.md](../training/reports/v3-ablation-report.md)）。
- ✅ **简拼与混合简拼排序管线修复**：修复 `core/intelligence/src/pinyin.rs` 尾声母混合简拼切分与 `lib.rs` 死代码分支并移除破坏词边界的 2 字盲拼接器，`简拼与混合简拼`（800 条）Top-1 由 `22.9%` 升至 **`53.9%`**（Top-5 `87.8%`），不回归 Codex Alpha.4–Alpha.7 英文学习与 `c_abi.rs` 全部测试。

## 2026-12-05 v0.1.0-alpha.3 第三版内测交付（分支 `feat/v0.1.0-alpha.3`）

- ✅ **PR #22 安全加固与 Alpha.2 隐私合并**：修复 6 项 P0/P1 安全与稳定性问题（OOM 分配炸弹/整数溢出防护、强制 64 位 SHA-256 校验、锁序修复、翻页缓存与选词越界保护），并合并 PR #20（Windows DPAPI 隐私学习日志加固）。
- ✅ **10,088 条零泄漏独立大评测集**：在 `benchmarks/quality/v3_large/` 建成 14 类独立评测集（叠加历史 481 条共计 10,569 条），提供按类别 95% Wilson 置信区间与召回/排序误差拆解（详见 [training/reports/v3-ablation-report.md](../training/reports/v3-ablation-report.md)）。
- ✅ **全新离线模型 `lexora-context-lm-v2`（6.08 MiB INT8 GRU）**：在 Colab Pro L4 GPU 上基于开源口语+百科+同音词对比语料训练（val PPL `11.740`，val 同音词 `97.87%`）；10,088 独立评测同音词及多音字 Top-1 达 **94.2%**（较传统 +13.7%，较 v1 +4.6%），历史下一词恢复 **100%**，开放域下一词较 v1 提升 3 倍，高性能核热态 P50 **0.53–0.74 ms** / P95 **6.37–6.62 ms**，单 E-core 低配核自适应熔断后 P95 **22.85 ms**，峰值内存 **30.26 MiB**。
- ✅ **双拼与加密存储测试**：新增小鹤双拼与微软双拼（`core/intelligence/src/shuangpin.rs`）；补齐 `PersonalLearner` ↔ `UserDictionary` 同步/落盘/清除桥接与加密 SQLite 并发/损坏/墓碑 11 项集成测试。
- ✅ **Windows x64 离线安装包与探测验证**：完成 `LexoraTip.dll`、`LexoraSettings.exe`（全部 7 项独立算法开关 + 双拼 + 单按 Shift 切换）、`LexoraProbe.exe` `/W4 /WX` 编译与 Inno Setup 7 离线安装包构建（内置验签模型 + 升级保留用户数据 + 卸载确认对话框）。
- ❓ **待真机交互验收**：真实 Windows 10/11 宿主应用（记事本/Edge/Chrome/VS Code/Office/微信）交互焦点、高 DPI 多屏光标跟随与 Wireshark 断网抓包验收（详见 [docs/windows-acceptance-checklist.md](windows-acceptance-checklist.md) 与 [docs/security-privacy-audit-alpha3.md](security-privacy-audit-alpha3.md)）。

## 2026-12-05 主线接管

main `90b861d` 已包含 PR #19 和 Alpha.2：英文词频学习、退格/撤销保护、Caps Lock 和设置进程中的手动更新器。此前“学习仅会话内存”的描述仅适用于 Alpha.1；Windows 已有 DPAPI 加密学习文件和恢复载入，尚未接通通用个人词库的 SQLite/系统密钥库管理界面。

本轮修复英文自动学习过滤、TSF 暂存确认和损坏文件覆盖风险，并加入隔离 DPAPI 回归；范围、验证边界、PR #14 审查及未完成事项见 [Alpha.2 审计](../security/audits/2026-12-05-alpha2.md)。PR #14 未合并，不能将其代理/e2e 描述为当前 main 已交付功能。更新器仍缺独立可信发布签名。

## Phase 0：仓库接管与验收

接管时默认分支 `main` 位于 `919efb0`。四个远端分支为 `main`、`phase0/foundation`、`core/m1-types`、`core/m2-storage`。PR #1、#2 已合并。PR #3 初次接管时开放，原始头提交 `3bf264c` 后续合入 `05cf21b`。接管修复通过 [PR #5](https://github.com/VAR7IANT/Lexora/pull/5) 合入 `0b0c953`。

Linux x86_64 上复现了 `919efb0` 的 30 项测试和 `3bf264c` 的 56 项测试。两者均通过格式、Clippy、Release 构建和凭据扫描。PR #3 原始头的 [CI](https://github.com/VAR7IANT/Lexora/actions/runs/46857539751) 还通过 Rust 依赖审计，Go 步骤因没有模块而跳过。复审修复了 SQLite 初始化原子性、跨表读取一致性、记录标识校验、错误脱敏和重复导入增加词频的问题。

| 项目 | 状态 | 备注 |
| --- | --- | --- |
| 可行性与风险分析 | ✅ | `docs/feasibility.md` |
| 技术栈与平台矩阵 | ✅ | `docs/architecture.md` |
| 威胁模型 | ✅ | `docs/threat-model.md` v0.1 |
| 个人词库数据模型 | ✅ | `docs/dictionary-model.md` |
| 同步协议 | ✅ | `docs/sync-protocol.md` 草案 v1 |
| 路线图与验收标准 | ✅ | `ROADMAP.md` |
| ADR | ✅ | 0001–0006 |
| Monorepo 与 CI | ✅ | Rust workspace 已加入；Go 代码在模块 7 加入 |

## 模块开发进度

按项目所有者确定的顺序逐个模块开发，每个模块独立 PR、独立测试。

| # | 模块 | 状态 | 备注 |
| --- | --- | --- | --- |
| 1 | Rust 核心接口与数据结构 | ✅ | `core/dictionary`（词条、HLC、LWW、G-Counter、分类、设置、存储接口）与 `core/engine`（引擎 trait、候选词、输入上下文与隐私策略） |
| 2 | 本地词库与 SQLite 持久化 | ✅ | `UserDictionary`（内存索引、编辑、合并、批量写盘）、导入导出（TXT / CSV / JSON / Rime，含预览）、`core/storage`（SQLite WAL、`secure_delete`、架构版本、损坏检测）。**此阶段记录以明文编码**，加密编解码器在模块 5 加入 |
| 3 | 拼音解析、候选排序、用户词频学习 | ✅ | 新增纯 Rust `#![forbid(unsafe_code)]` 模块 `core/intelligence`（零新增外部依赖）：411 音节 DP 切分、键盘距离错拼纠错、可配置模糊音、简拼扩展、中英文混输 DP 切分、受保护实体识别（URL/IP/路径/命令/代码）、简繁转换、12 特征候选重排序、时间衰减防误选本地学习、共享上下文 LM 下一词联想，以及纯 Rust `LXMD v1` INT8 GRU / KV-Cache Transformer 离线推理。双拼方案与持久化加密学习同步联调待后续迭代 |
| 4 | librime 引擎集成 | 🟡 | Linux x86_64 与 Windows x64（librime 1.13.1）均已完成原生构建、C ABI 集成测试与 481 条离线质量/延迟/内存基准测试（保持 C ABI v1 100% 向后兼容）。真实桌面应用 TSF/IMK 交互与发布签名包仍待真机验收 |
| 5 | 本地词库加密与密钥管理 | 🟡 | [PR #4](https://github.com/VAR7IANT/Lexora/pull/4) 实现记录加密（XChaCha20-Poly1305）、HKDF 派生、Argon2id 口令密钥存储和数据库密钥轮换，并已对齐 SQLite 加固。系统密钥库与实机验收待完成 |
| 6 | 多端词库同步协议 | ✅ | `lexora-sync`：设备身份（Ed25519 / X25519，dalek 3）、信封格式（签名 + XChaCha20-Poly1305 + 256 字节填充）、纪元密钥封装（设备 / 恢复）、设备日志（哈希链、签发者验证、回滚与分叉检测）、恢复密钥（Crockford Base32）、配对（二维码 HMAC、带承诺的 SAS）、客户端状态机（乱序缓存、幂等、分叉 / 回滚 / 冻结检测、撤销冻结、纪元轮换）。ID 与公钥的 JSON 为小写十六进制，与 Go 服务器一致。载荷只含词库与允许同步的设置。尚未接入 HTTP 传输与端到端联调
| 7 | Go 自托管同步服务器 | ✅ | `server/`：纯 Go SQLite（WAL、secure_delete）；设备日志与信封签名验证、`seq`/`prev_hash` 连续性、409 冲突；挑战-签名认证与令牌哈希存储；恢复身份受限令牌；二维码与 SAS 配对顺序强制与承诺核对；按 IP 限速；独立管理接口与邀请码命令。尚未与 Rust 客户端做端到端联调 |
| 8 | Windows / macOS / Linux / Android / iOS 客户端适配 | 🟡 | `lexora-keystore` 已接入系统密钥库（macOS Keychain、iOS 数据保护钥匙串、Windows 凭据管理器、Linux Secret Service，跨进程原子初始化；Android Keystore 由客户端经 FFI 提供）。[PR #9](https://github.com/VAR7IANT/Lexora/pull/9) 提供 Windows TSF、macOS IMK 与桌面 Alpha 打包流程；Windows 和 macOS 独立验收，其余平台待接入 |

详细阶段规划见 [ROADMAP.md](../ROADMAP.md)。

本轮在 Debian 13 上通过 61 项 Rust 单元与集成测试（包含原生 librime）。合成数据和本地 Luna Pinyin 数据的查询指标见 [基准记录](benchmark.md)。加密集成后共 81 项 Rust 测试通过。Windows、macOS 和移动端输入法尚未实机验收。

## v0.1.0-alpha.1

- `core/desktop` 提供连续组字、分段选词、候选翻页、会话词频重排与 C ABI v1。Linux 原生 ABI 测试涵盖隐私切换、允许学习、安全输入范围、成功上屏后学习和清除统计。
- 用户学习仅在当前会话内存生效，默认关闭。系统密钥库、持久词库与桌面同步尚待接入。桌面构建不依赖 Go 服务或同步网络。
- 以 54 条自编样例进行第二轮组字测量。全拼、简拼、长句、错拼、专业词和中英文混输分组结果见 [基准记录](benchmark.md)。
- Windows 安装、TSF 注册、离线选词、卸载及设置均有对应构建与冒烟步骤。真实 Notepad/Edge、Windows 10/11、密码框及混合 DPI 验收见 [测试清单](../clients/windows/README.md)。macOS InputMethodKit 测试包采用 ad-hoc 签名，实际系统输入源验收见 [macOS 安装说明](../clients/macos/README.md)。

## 智能输入算法强化（`feature/intelligence-enhancement`）

- 新增纯 Rust 离线算法引擎 `core/intelligence`（`lexora-intelligence`，`#![forbid(unsafe_code)]`，零新增外部 Cargo 依赖，零网络代码）并接入 `core/desktop`，保持 `lexora_abi_version() == 1` 完全向后兼容，新增独立算法开关（`lexora_option` 3..7）、离线模型加载与 SHA-256 校验（`lexora_load_model`）、短上下文设置（`lexora_set_context`）及下一词联想读取（`LEXORA_PREDICTION=4`）。任何模型缺失、损坏或超时均自动回退至原生 Rime，绝不崩溃。
- 在 Google Colab Pro 上完成合规公开语料（25 万篇中文维基百科 CC BY-SA 4.0 + Jieba MIT，零泄漏隔离）训练与 INT8 量化导出，选定 **4.69 MB** 2 层 INT8 GRU 上下文语言模型（`lexora-context-lm-gru-v1`，详见 [模型清单](../models/manifests/lexora-context-lm-v1.json) 与 [消融选型报告](../training/reports/ablation-and-model-selection.md)），并保留 KV-Cache Causal Transformer 离线推理实现作为实验对照。
- Windows x64 Release 离线基准实测：`alpha.tsv` Top-1 **64.8% → 92.6%**、`comprehensive.tsv`（315 条）Top-1 **67.6% → 95.6%** / Top-5 **74.9% → 98.7%** / CER **0.308 → 0.033**、`homophone_context.tsv`（57 条纯同音词）Top-1 **36.8% → 61.4%**、中英文混输 **0% → 100%**、受保护实体 35/35 通过、热态 P95 延迟 **16.47 ms**、峰值进程 Working Set **25.50 MB**（详细数据见 [基准记录](benchmark.md)）。
- 自动化测试：Windows x64 全工作区 `cargo test --workspace --locked` 通过 **133 项**，`cargo test --workspace --all-features --locked`（含原生 librime 与 C ABI）通过 **136 项**，`cargo fmt` 与 `cargo clippy --all-targets --all-features -- -D warnings` 0 警告，Python 训练流水线单元测试通过 **4 项**，安全与隐私专项审计见 [security-privacy-audit.md](security-privacy-audit.md)。
- Windows 真机交互验收与微软拼音同设备对照表见 [windows-acceptance-checklist.md](windows-acceptance-checklist.md) 与 [windows-comparison-worksheet.md](../training/reports/windows-comparison-worksheet.md)（标记为 **待真机验证**）。

## 需要项目所有者或真实环境才能完成的事项

| 事项 | 原因 |
| --- | --- |
| Windows TSF 输入法注册与真实应用测试 | 需要 Windows 10/11 设备（x64 与 ARM64） |
| Windows 代码签名 | 需要 Authenticode 证书 |
| macOS 输入法安装、签名与公证 | 需要 Mac 设备与 Apple Developer ID |
| iOS / Android 真机测试与分发 | 需要真机与开发者账号 |
| 同步服务器在 1 核、512 MB 至 1 GB VPS 上的资源实测 | 需要真实 VPS |
| 与微软拼音的对比测试 | 需要 Windows 设备与人工/UI 自动化测试 |
| 发布签名密钥 | 应由项目所有者离线生成和保管，不能放在 CI 中 |

## 已知问题

- SQLite 提供开发用 `PlainCodec` 和 `XChaChaCodec`。正式客户端的系统安全密钥存储、密钥恢复流程和清除学习数据仍待实现。
- TXT/Rime 导出省略以 `#` 起始的普通词。此类词条可以通过 CSV 或 JSON 导出。使用电子表格打开 CSV 时应将词库字段作为纯文本导入。
- SQLite 由单个词库实例串行写入。跨进程写入协调、导入峰值内存、平台隐私检测和产品日志行为仍待验收。
