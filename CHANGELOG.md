# 更新日志

格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循语义化版本。

## [未发布]

### 算法与离线神经模型（`feat/neural-multiscale-v3`）

- 完成 5 组多规模离线模型（6M/10M/15M GRU、6M 知识蒸馏 GRU、10M Transformer）的 Google Colab Pro 训练、INT8 量化与 9 组同条件 10,569 条独立消融评测，新增帕累托最优模型清单 `models/manifests/lexora-context-lm-v3.json`（`v3_gru_6m_kd`，6.08 MiB INT8，困难同音对 `homophone_context.tsv` `57.9% → 70.2%` / MRR `0.813`，1.2k 同音词 `94.4%`，10k 热态 P95 `9.87 ms`，低配单 E-core P95 `12.64 ms`，峰值内存 `31.77 MiB`）。
- 修复 `core/intelligence` 混合简拼死代码与尾声母切分，并移除跨词边界误改写长句的 `refine_long_sentence`：`简拼与混合简拼`（800 条）Top-1 由 `22.9%` 提升至 `53.9%`（Top-5 `87.8%`），10k `v3_large` 总首选率由 `63.3%` 提升至 `66.0%`。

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
