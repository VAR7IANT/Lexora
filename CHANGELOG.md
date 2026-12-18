# 更新日志

格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循语义化版本。

## [未发布]

## [0.1.0-alpha.13] - 2026-12-18（内测第十三版）

### 新增与改进（常用字排序、组词/推荐优化与云端互联网热词持续学习）

- **常用字与少笔画优先排序**：引入 4,623 字简体常用度与笔画简繁先验表（`char_prior.rs`），将单音节原生召回扩至 64 候选项，自动降权繁体异体字与生僻方言字，常用少笔画汉字稳定排在复杂生僻字之前。
- **组词与前缀/简拼准确率修复**：修复全拼被部分简拼抢占（如 `suoyi`、`shiji`、`xixi`）、未输完前缀被误纠（如 `suanf`、`ruanj`）、短非核心域简拼过权以及混合简拼被误判为英文拼写纠正的问题，同时扩充 74 条现代简体高频词组。
- **推荐词语净化与扩充**：过滤单字尾缀百科噪声与神经残词片段，扩充常见口语搭配至约 130 组上下文，并在 `predict_next_words` 中优先融合个人与云端热词搭配 bigram。
- **云端 Agent 互联网热词持续学习**：`lexora-personal-trainer` 新增 `fetch-hotwords` 与守护进程 `--hotwords` 周期采集（支持 `baidu`、`bilibili`、`zhihu`、`toutiao` 与自定义源），经隐私与简体过滤生成纯 Rust 离线拼音和搭配 bigram，在 SQLite 中按 14 天半衰期衰减（上限 3,000 条、权重封顶低于个人习惯），经 `LXMD v1 SEC_HOTWORD_LEXICON` 热加载进桌面端（客户端零网络依赖）。

## [0.1.0-alpha.12] - 2026-12-07（内测第十二版）

### 新增与改进（内置可视化神经学习进度面板与实时同步遥测）

- **内置可视化神经习惯演化卡片**：在 `Lexora 设置 → 学习进度` 页内置「神经个人习惯模型 · 实时演化进度」可视化卡片，实时展示当前已热加载的 `PersonalAdapter` 版本号、文件体积、SHA-256 摘要、最近更新时间、**云端归档同步进度条**（已同步词条 / 本机总词条与百分比）、四项状态胶囊（`模型：已热加载`、`自动同步：运行中`、`累计训练步数`、`归档样本数`）以及最近一条实时同步动态，每 0.5 秒自动无感刷新。
- **左侧状态栏实时感知**：设置窗口左下角状态面板动态显示「个人模型：实时同步中 / 已热加载 / 纯通用基座」及实时绿点指示灯。
- **24/7 VPS 实时守护与 Windows 静默自动同步**：配套 `deploy/personal-trainer/lexora-personal-trainer-daemon.service`、`scripts/auto-sync-adapter.ps1` 与 `scripts/install-auto-sync.ps1`（开机静默无弹窗运行，自动 DPAPI 增量推送新习惯并自动验签热重载新版模型）。

## [0.1.0-alpha.11] - 2026-12-07（内测第十一版）

### 新增与改进（个人习惯模型 PersonalAdapter 与软件内导入热加载）

- **冻结基座个人习惯模型（`LXMD v1 model_type=6`）**：扩展 `core/intelligence` 与 `models/schemas/lxmd-v1.md`，支持在冻结的 `v3_gru_6m_kd` 通用基座之上叠加低秩瓶颈残差 `PersonalAdapter`（约 56–160 KiB INT8）与个人归档 Bigram；强制绑定 `base_model_sha256` 并零开销合并 `delta_bias`，异常或基座不匹配时自动回退纯基座。
- **Windows 设置内一键导入 / 移除与零重启热加载**：在 `Lexora 设置 → 词库与同步` 接入「个人习惯模型（PersonalAdapter）」管理与「导出本机习惯数据（JSONL）」。导入时强制校验 LXMD v1 格式、基座 SHA-256 绑定与文件哈希并原子写入 `%LOCALAPPDATA%\Lexora\models\personal-adapter.lxmd`，通过 `AdapterGen` 通知所有运行中的应用在下一次按键/切焦点时自动热切换，无需重启软件或系统。
- **纯 Rust 1C2G VPS 习惯归档与增量训练单二进制（`lexora-personal-trainer`）**：新增独立 crate 与一键部署脚本 `deploy/personal-trainer/install-vps.sh`、本地一键拉取验签脚本 `scripts/pull-personal-adapter.ps1` / `.sh`；内含 SQLite WAL 分层去重归档、二次隐私敏感内容过滤、30 天半衰期衰减、冻结基座特征缓存、LwF 通用回放防遗忘、双门禁自动质检与 Ed25519 签名校验。

## [0.1.0-alpha.10] - 2026-12-06（内测第十版）

### 新增与改进（全场景即时学习）

- **全场景学习默认即开**：合并移除「扩展学习范围」二级开关，「允许学习词频（全场景）」改为默认开启（`LearningOff=0`）；除应用标记的**密码 / PIN 框**（`IS_PASSWORD`、`*PIN*`、`KEYBOARD_DISABLED`、`TF_TMF_SECUREMODE`）与手动开启的**隐私模式**外，聊天、搜索、浏览器地址栏、无痕框（`IS_PRIVATE`）、IDE/终端、游戏及未标注/不可读类型输入框全部启用中文组字与学习（词形过滤继续排除纯数字、URL、邮箱与混合密码串）。
- **上屏即学与撤销回滚**：接入即时 DPAPI 落盘、`CachedStore` 内存快照缓存与 `UndoReceipt` 单次增量回滚（通过 `ITfTextEditSink` 仅在宿主确认移除后撤回当次增量），解决鼠标点击发送、切换窗口及 Electron/微信/浏览器中延迟确认丢词问题。
- **鼠标点选候选与实时学习日志**：候选窗支持鼠标点击选词与翻页并走同一即时学习路径；设置程序「学习进度」页自动每 0.5 秒同步最新加密词库，刚学过的词立刻置顶显示。
- **近期选中优先且防短全拼劫持**：最近一次同编码成功上屏的词条（含重启恢复后）优先浮至首位，同时保留 `ken`/`jin`/`fang`/`hen` 等合法较短全拼不被长已学词劫持的保护；新增 `LexoraCommitLearning.exe`（含真实 `lexora_desktop.dll` + Rime + `v3_gru_6m_kd` 端到端测试）与 `LexoraSettingsLearning.exe` 自动化回归。

## [0.1.0-alpha.9] - 2026-12-06（内测第九版）

> 说明：因 GitHub 已存在指向草稿 PR #30 的 `v0.1.0-alpha.8` 预发布标签，本次合并主线内测发布直接采用 `v0.1.0-alpha.9` 以保证标签不可变并支持从 Alpha.3–Alpha.8 平滑升级。

### 算法与离线神经模型

- 完成 5 组多规模离线模型（6M/10M/15M GRU、6M 知识蒸馏 GRU、10M Transformer）的 Google Colab Pro 训练、INT8 量化与 9 组同条件 10,569 条独立消融评测，切换默认离线模型为帕累托最优 `models/manifests/lexora-context-lm-v3.json`（`v3_gru_6m_kd`，6.08 MiB INT8，困难同音对 `homophone_context.tsv` `57.9% → 70.2%` / MRR `0.813`，1.2k 同音词 `94.4%`，10k 热态 P95 `9.87 ms`，低配单 E-core P95 `12.64 ms`，峰值内存 `31.77 MiB`）。
- 修复 `core/intelligence` 混合简拼死代码与尾声母切分，并移除跨词边界误改写长句的 `refine_long_sentence`：`简拼与混合简拼`（800 条）Top-1 由 `22.9%` 提升至 `53.9%`（Top-5 `87.8%`），10k `v3_large` 总首选率由 `63.3%` 提升至 `66.0%`。

### 学习与 Windows 桌面端

- 修复较长已学短语劫持合法较短全拼（如 `ken` 不再被 `kenan → 柯南` 覆盖，`jin`/`fang`/`hen`/`yang`/`wohen` 同样受保护）；近期主动纠错权重在 30 分钟后改为平滑衰减（最长延续至 12 小时）并支持 2 次纠错形成持续偏好。
- Windows TSF 在组字外按 `Enter` 发送聊天消息或提交搜索前自动确认未撤销的暂存学习；允许最多 2 字符中文标点/省略号边界；分段选词计为显式纠错；优化首次/跨进程词库快照重载与开发者模式未学习原因提示。
- Windows 离线安装包（`Lexora-0.1.0-alpha.9-windows-x64.exe`）默认内置并强制校验 `lexora-context-lm-v3` 模型权重，并保留对显式传入 `lexora-context-lm-v2.lxmd` 的向后兼容。

## [0.1.0-alpha.7] - 2026-12-06（内测第七版）

- Windows 新增「扩展学习范围」（默认关闭）。在「隐私与学习」同时开启「允许学习词频」后，聊天、搜索、未标注及无法识别类型的输入框都按普通文本框学习。
- 继续跳过应用标记的密码、PIN、私密或敏感字段。应用未正确标注的敏感输入可能被学习，隐私模式仍优先；原有本地加密词库继续使用，不需要清空。
- 新增 Windows 字段策略回归测试；聊天应用中的实际行为仍待真机验收。

## [0.1.0-alpha.6] - 2026-12-06（内测第六版）

- 统一候选评分。同码确认的近期纠错不再被旧累计词频压住；重复确认形成持续偏好，取消未确认选择不提权。
- 补回已学候选，关联可信的全拼、混合简拼和分段选词；保留手动词排序和隐私限制。
- 保留 Windows DPAPI V1 学习词库，下一次有效写入时更新存储格式；支持较长短语并按时间衰减淘汰。
- 开发者模式新增候选来源、分数和本次学习状态。Windows 宿主应用交互仍待验收，本版仅为内测。

## [0.1.0-alpha.5] - 2026-12-05（内测第五版）

- 修复尾音节未输完时过度纠错的问题：`woyes` 优先显示「我也是」。
- 已确认的分段选词可按完整编码学习；同编码已学词即使未由引擎给出，也可进入候选。
- Windows 「关于」新增默认关闭的开发者模式，候选窗显示实际加载的版本和构建提交。

## [0.1.0-alpha.4] - 2026-12-05（内测第四版）

### 修复

- 修复中文学习词频在最终中英文候选合并时失效的问题：例如 `kend → 肯定` 经确认选用后优先于 `kind` 等英文纠错；兼容已有学习记录，覆盖智能增强和传统路径。
- 恢复 `nodeseek` 等 3–24 位自定义小写英文词的学习、补全、纠错和持久化恢复。移除误伤自定义词的有限白名单，保留提交后删除/撤销过滤、普通文本作用域限制、隐私模式与 DPAPI 加密。
- 设置程序与 Windows 安装包同步显示第四版版本号；升级继续保留个人学习数据。
- 发布打包支持从指定测试 Release 获取并按清单 SHA-256 校验离线模型，确保第四版 Windows 安装包保留第三版的 v2 模型。

## [0.1.0-alpha.3] - 2026-12-05（内测第三版）

### 新增

- **离线智能输入算法管线与神经上下文模型 (`lexora-context-lm-v2`)**：
  - 集成全新口语+百科+同音词对比学习训练的 **6.08 MiB INT8 2 层 GRU 模型**（5.11M 参数，纯 Rust `#![forbid(unsafe_code)]` 固定算子 `LXMD v1` 格式），10,088 条零泄漏评测中同音词及多音字 Top-1 达 **94.2%**（较传统算法 +13.7%，较 v1 +4.6%），历史下一词基线恢复 **100.0%**，开放域下一词较 v1 提升 3 倍。
  - 新增小鹤双拼与微软双拼方案（`core/intelligence/src/shuangpin.rs`），支持通过 C ABI 与设置页面独立切换。
  - 新增 10,088 条独立可追溯评测集（`benchmarks/quality/v3_large/`）与 Release 评测器 `v3_eval`。
- **Windows 10/11 TSF 客户端增强与离线安装包**：
  - 自动加载随包内置的 `models\lexora-context-lm.lxmd` 并强制执行 64 位 SHA-256 完整性校验；模型缺失或篡改时自动无感回退至传统/原生 Rime 引擎。
  - 设置程序（`LexoraSettings.exe`）新增全部 7 项独立算法开关（智能增强总开关、离线神经模型、模糊音、繁体输出、下一词联想、双拼方案、单按 Shift 切换中英文）。
  - 新增跨应用切换焦点时自动清空短上下文（`cancel_focus`），防止上下文跨窗口泄漏。
  - 安装程序支持 `alpha.2 -> alpha.3` 原地覆盖升级（保留用户数据并自动避让被占用 DLL/模型文件），卸载时弹窗询问是否保留或删除本地个人设置与学习数据。
- **持久化与隐私测试**：
  - `PersonalLearner` 与 `UserDictionary` 完成同步/落盘/清除桥接，新增加密 SQLite（`XChaChaCodec`）4 线程并发写入、数据库损坏防覆盖与墓碑清除集成测试。
  - 合并 Alpha.2 Windows DPAPI 隐私学习日志加固并实测通过。

### 优化

- **CPU 推理性能**：实现 4-row 分块 SIMD 友好 INT8 矩阵乘、零堆分配 `GruScratch`、单次前向长句增量前缀缓存、64 项隐私隔离 `RankCache` 与低配 CPU 自适应 EMA 熔断保护；高性能核热态延迟降至 **P50 0.53–0.74 ms / P95 6.37–6.62 ms**，单 E-core 低配核 P95 提速 **2.83 倍**，进程峰值内存仅 **30.26 MiB**。
- **技术实体保护与混输精度**：补充带参数命令行保护规则，500/500 受保护实体达 **100.0%**；修复纯拼音中间短缩写误切分问题。

### 安全与修复

- **模型解析与 C ABI 安全加固（修复 6 项 P0/P1）**：拦截畸形 `.lxmd` 二进制 OOM 分配炸弹与整数溢出；强制校验 64 位十六进制 SHA-256（拒绝 `NULL`/空哈希）；补全 GRU/Transformer 全权重维度边界校验；解除 `lexora_open` 持锁构造 `RimeEngine` 的锁序风险；修复翻页候选漂移、选词越界及提交计数重复累加。
- 详见 [docs/security-privacy-audit-alpha3.md](docs/security-privacy-audit-alpha3.md)、[training/reports/v3-ablation-report.md](training/reports/v3-ablation-report.md) 与 [docs/windows-install-alpha3.md](docs/windows-install-alpha3.md)。

## [未发布]

### 新增

- 桌面 Alpha 连续组字会话和 C ABI v1。提供分段选词、个人词候选重排、默认关闭的会话学习、隐私模式与清除统计。
- Windows x64 TSF、候选窗、设置程序及离线安装卸载。提供 macOS InputMethodKit 适配器和打包脚本。
- Lexora 应用图标：Windows 安装包、设置程序和 TSF 语言配置文件使用多尺寸 ICO；macOS 应用使用 ICNS，输入法菜单使用单色模板图标。源 SVG 在 `assets/brand/`。
- Windows 任务栏输入指示器显示 Lexora 单色图标，按任务栏深浅色自动切换黑白两版。
- Windows 候选窗改版：选中拼音下划线、首选高亮、隐私盾牌与翻页标记、英文候选“EN / 纠错”标签、Enter 原样上屏提示行，可调字号。设置程序改为左侧分页并带实时预览。密码/PIN 输入框和 Ctrl+空格切换时在光标旁短暂提示（切换提示默认关闭）。
- OpenCC 繁转简资源和 54 条 Alpha 输入质量样例与常见错拼纠正规则。
- Phase 0：可行性分析、架构与平台矩阵、威胁模型、个人词库数据模型、端到端加密同步协议草案、路线图、ADR-0001 至 ADR-0006。
- Monorepo 目录结构与基础 CI。
- 模块 1：Rust workspace；`lexora-dictionary`（词条与 CRDT 合并规则、HLC、存储接口）与 `lexora-engine`（引擎抽象、输入上下文与隐私策略）。
- 模块 2：`UserDictionary` 内存词库与导入导出（TXT / CSV / JSON / Rime，导入前预览）；`lexora-storage` SQLite 持久化（WAL、secure_delete、架构版本与损坏检测，记录编解码层可替换）。
- 模块 5：`lexora-crypto` 本地加密与密钥管理（XChaCha20-Poly1305、HKDF、Argon2id 口令封装、`KeyStore` 抽象）；`lexora-storage` 加入 `XChaChaCodec`、密钥校验、密钥轮换与明文库迁移。
- 模块 6：`lexora-sync` 端到端加密同步协议 LXS v1（信封、设备日志、纪元密钥、恢复密钥、配对、客户端状态机）。
- 模块 7：`lexora-server` 自托管同步服务器（设备日志与信封验证、挑战签名认证、恢复受限令牌、二维码与 SAS 配对、限速、管理接口、邀请码命令）。
- 模块 8（第一部分）：`lexora-keystore` 系统密钥库适配（Keychain、凭据管理器、Secret Service），无系统密钥库时由调用方退回口令封装文件存储。

- 原生 librime 后端支持离线全拼、基础简拼、候选翻页与分段选词上屏，并提供开发基准与原生集成测试。

### 修复

- SQLite 原子初始化表、架构版本与编解码器元信息。读取词库时使用一致性快照，并校验记录键与数据是否一致。
- 数据库错误隐藏来自文件的原始内容。重复应用导入预览可保留现有词频与手动调整。
- 修正置顶位次上限的排序，并把 workspace 最低 Rust 版本更新到锁定的 SQLite 依赖要求的 1.89。
- 组字查询、候选和上屏对象的 Debug 输出隐藏输入内容。
