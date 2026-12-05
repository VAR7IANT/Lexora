# Lexora 智能输入算法现状审计与强化方案

审计基线提交：`90b861d`（`main`，合并 PR #19 `v0.1.0-alpha.2`）  
开发分支：`feature/intelligence-enhancement`  
审计日期：2026-12-05

## 1. 仓库与环境现状审计（基于源代码核验）

| 审计项 | 源码核验结论 | 对应文件 |
| --- | --- | --- |
| 1. 真实开发进度 | Rust workspace 8 个 crate 全部可编译；非 native 单元与集成测试全部通过；最新合并 PR #19（`v0.1.0-alpha.2`）；另存在开放中的 PR #14（`claude/eloquent-ritchie-p6fl19`，同步代理联调）及 3 个 dependabot PR，本分支完全隔离、不修改其范围 | `Cargo.toml`, `docs/development-status.md` |
| 2. librime 离线引擎集成 | `core/rime/src/native.rs` + `native.cc` 封装 librime 1.13.1 C API；强制检查 `enable_user_dict: false` 与 `.lexora-no-user-data` 不存在；使用 `luna_pinyin` + `essay` + OpenCC `t2s.json`；单次查询最多返回 `MAX_CANDIDATES = 128` 候选，输入上限 `MAX_INPUT_BYTES = 128`（仅小写 `a-z` 与 `'`） | `core/rime/src/native.rs`, `core/rime/src/native.cc`, `dictionaries/rime/lexora_pinyin.schema.yaml` |
| 3. 拼音解析、候选生成及排序 | Rime 负责全拼切分与整句组字；`lexora_pinyin.schema.yaml` 仅含 1 条首字母简拼规则（`abbrev/^([a-z]).+$/$1/`）和 6 条硬编码错拼规则（`haoo`, `[djlqtx]ian->ain`, `ing->ign`, `xie->ixe`, `[gkh]ua->u[gkh]a`, `shV->hsV`）。`core/desktop/src/english.rs` 提供约 5,100 词静态英文词表及 Damerau-Levenshtein 纠错。**缺少**：通用拼音错拼模型、模糊音、中英文混合切分与大小写保留、多特征排序、上下文语义评分、智能联想 | `core/desktop/src/session.rs`, `core/desktop/src/english.rs`, `dictionaries/rime/lexora_pinyin.schema.yaml` |
| 4. 词频学习机制 | `core/desktop/src/session.rs` 仅维护内存 `HashMap<String, HashMap<String, u32>>`（1–4 字纯汉字）与 `HashMap<String, u32>`（3–24 字母纯英文），上限 `MAX_LEARNED = 2048`。排序时仅按原始计数降序排列，**无时间衰减、无最近使用加权、无上下文二元学习、无领域偏好**。Windows TSF 侧实现了退格/撤销误选保护（`observe_post_commit_key`） | `core/desktop/src/session.rs`, `clients/windows/src/tip.cpp` |
| 5. 个人词库与加密存储 | `core/dictionary`（CRDT + HLC + LWW + G-Counter）与 `core/storage`（SQLite WAL + `secure_delete` + `XChaChaCodec`）已完整实现并通过测试，但尚未接入 `core/desktop` 会话；Windows TSF 侧目前以独立 DPAPI 加密文件（`learning_log.h`）持久化学习计数并在激活时通过 `lexora_record_learned` 注入会话 | `core/dictionary/`, `core/storage/`, `clients/windows/src/learning_log.h` |
| 6. 上下文获取与隐私约束 | `core/engine/src/engine.rs` 已定义 `Query::previous` 并在 `InputContext::may_keep_context()` 为假时强制丢弃；`Query`/`Candidate`/`Commit` 的 `Debug` 实现已脱敏。但 `core/desktop/src/session.rs` 尚未传递 `previous` 短期上下文；`FieldKind` 敏感域与 `Scope::Sensitive`/隐私模式完整阻断学习 | `core/engine/src/engine.rs`, `core/engine/src/context.rs`, `core/desktop/src/session.rs` |
| 7. Windows 客户端接入程度 | `clients/windows` 已完整实现 TSF TIP（`tip.cpp`）、Fluent 候选窗、设置窗、任务栏图标、InputScope 密码框检测、退格防误学、DPAPI 学习日志和 SHA-256 更新器，通过 C ABI v1（`lexora_desktop.dll`）通信；新增智能算法可通过兼容 C ABI v1 扩展（保持向后兼容）无缝接入 | `clients/windows/src/tip.cpp`, `clients/windows/src/runtime.h`, `core/desktop/include/lexora.h` |
| 8. 已有算法测试与性能基线 | 仅 `benchmarks/quality/alpha.tsv`（54 条）和 `rime-smoke.tsv`（6 条）。历史 `v0.1.0-alpha.1` 数据：全拼 12/12、长句 8/10、简拼 3/8（Top-5 7/8）、错拼 6/8、专业术语 6/8、中英文混输 0/8；P50 0.093 ms、P95 2.182 ms、峰值 RSS 19,760 KiB | `benchmarks/quality/alpha.tsv`, `core/desktop/examples/alpha_quality.rs`, `docs/benchmark.md` |
| 9. 已知缺陷、技术债务与安全风险 | ① 中英文混输完全未实现（0/8），且英文建议仅针对整串、全部小写输出；② 拼音纠错硬编码 6 条规则，无法泛化到相邻键误触/普遍漏字/普遍颠倒/平翘舌与前后鼻音；③ 简拼排序能力弱（3/8）且缺少多音节/半简拼扩展；④ 缺少上下文消歧与下一词联想；⑤ `luna_pinyin` + `essay` 现代科技/开发/AI/游戏术语覆盖不足；⑥ `core/desktop` 为单一模块，算法逻辑与会话状态耦合 | `core/desktop/src/session.rs`, `core/desktop/src/english.rs`, `dictionaries/rime/lexora_pinyin.schema.yaml` |
| 10. 与其他模块冲突评估 | 无冲突。本次工作集中于新增独立算法 crate（`core/intelligence`）与 `training/`、`models/`、`benchmarks/`，并在 `core/desktop` 内以特性开关和可回退管线接入，不修改 `core/crypto`、`core/sync`、`core/storage` 与 `server/` 的既有协议与加密结构 | `Cargo.toml`, `docs/architecture.md` |

## 2. 质量缺口根因分析（区分召回不足与排序错误）

1. **中英文混输（历史 0/8 → 召回不足 + 边界切分缺失）**
   - 例如 `aiwangguan -> AI 网关`、`rustbianyiqi -> Rust 编译器`、`vpsbushu -> VPS 部署`、`ipv6`、`http403`。
   - 根因：`Session::english_suggestions()` 仅匹配整个输入串，Rime 仅输出纯汉字，两者之间没有**中英文边界切分器**、**规范大小写词典**（`Rust` / `Python` / `AI` / `VPS` / `API` / `JSON` / `HTTP` / `IPv6` / `GitHub` / `PR` / `Docker` / `MySQL` / `Valorant`）和**中英混合候选组合**。
2. **简拼与半简拼（历史 Top-1 3/8、Top-5 7/8 → 排序错误为主，长简拼兼有召回不足）**
   - Rime 的首字母规则已经能把大部分 2–3 字简拼召回到前 5，但缺少高频简拼先验与上下文加权导致 Top-1 偏低；4 字以上简拼（如 `jntq -> 今天天气`、`wxyg -> 我想要个`）与混合简拼（如 `wsm -> 为什么`、`wzd -> 我知道`）需要独立 Trie/词图检索扩展候选。
3. **拼音错拼（历史 6/8 → 召回不足）**
   - 仅 6 条 Rime 拼写规则覆盖有限，`surufa -> 输入法`、`shjiei -> 世界`、`nioa -> niao`、`dainnao -> diannao`、`zongguo -> zhongguo` 均需要系统的**键盘布局编辑距离 + 音节切分动态规划 + 模糊音规则**（受用户设置开关控制），并将高置信纠正后的规范拼音送入 Rime / 扩展解码器生成候选，同时保留原始输入与英文保护。
4. **上下文语义消歧与长句（历史 8/10 → 上下文模型缺失 + 排序特征单一）**
   - 同音词（`电脑/电恼`、`内存/内村`、`报告/包糕`、`节点/结电`）与长句分词歧义需要结合：
     - 短期内存上下文（仅当前会话非敏感场景，受 `InputContext::may_keep_context()` 约束，不落盘、不上传）；
     - 轻量级中文语言模型（先评估 N-gram 与 GBDT/线性排序基线，再通过 Colab GPU 对比 Tiny GRU / Tiny Transformer 重排序与上下文打分模型）；
     - 共享语言模型同时服务于**候选重排序**与**下一词智能联想**。
5. **专业术语与个性化学习（历史 6/8 → 领域词库不足 + 统计模型过于简单）**
   - 需要可扩展的离线专业词库（CS、软件工程、Rust/Java/Python/C++/Go、Linux、VPS/服务器、网络协议、AI、数据库、游戏、办公），结合上下文领域激活而非无条件置顶；
   - 个性化学习引入时间衰减（指数半衰期）、最近使用加权、领域偏好、纠错反馈调整与防误选机制，并保持只存词条与统计计数，兼容 E2EE 同步。

## 3. 混合算法总体架构

新增纯 Rust、零网络依赖、`#![forbid(unsafe_code)]` 的 `core/intelligence` crate（被 `core/desktop` 集成，可独立开关、异常自动回退至原生 Rime）：

```text
用户输入 + 短期内存上下文（非敏感模式）
  ├── 1. 输入类型识别与技术实体保护（URL / IP / Email / 路径 / 命令 / 代码 / 版本号 / 英文词）
  ├── 2. 中英文混合切分器（前缀/中缀/后缀英文 + 规范大小写词典 + Rime 中文子串组合）
  ├── 3. 拼音解析与纠错（键盘相邻键加权编辑距离 + 音节切分 DP + 可配置模糊音）
  ├── 4. 简拼与半简拼扩展（紧凑 Trie + 高频短语/专业词库索引 + Beam Search）
  ├── 5. 原生 Rime 候选生成（保留原生候选身份、native_index 与分段选词行为）
  ├── 6. 多特征候选重排序（传统基线特征 + 轻量级模型评分：线性/GBDT 或量化 MLP/GRU/TinyLM）
  ├── 7. 本地个性化学习（时间衰减 + 最近使用 + 领域适应 + 误选防护，敏感/隐私模式强制禁用）
  └── 8. 下一词智能联想（共享上下文语言模型，支持独立开关）
```

### 安全与回退硬约束
- **完全离线**：`core/intelligence` 不引入任何网络或异步 HTTP 依赖，满足 CI `cargo deny` 许可证白名单（MIT/Apache-2.0/BSD/ISC/Zlib/Unicode-3.0/CC0-1.0）。
- **固定算子安全推理**：采用纯 Rust 确定性推理（固定结构量化权重二进制格式 + SHA-256 完整性校验 + 可信清单校验），绝不执行任意外部脚本或 pickle/Python 代码。
- **故障隔离与自动回退**：模型文件缺失、哈希不匹配、版本不兼容、推理超预算或返回 NaN 时，立即静默降级至传统规则/原生 Rime，绝不崩溃或阻塞按键。
- **独立开关**：总智能开关、拼音纠错开关、模糊音开关、中英文混输开关、上下文重排序开关、智能联想开关、本地学习开关均可独立关闭。
