# 开发进度与已知问题

最后更新：2026-12-03

图例：✅ 已完成并有自动化测试 · 🟡 部分完成 · ⬜ 未开始 · ❓ 已编写但**未验证**（缺少真实设备、证书或运行环境）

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
| 3 | 拼音解析、候选排序、用户词频学习 | 🟡 | librime 全拼、隔音符及基础简拼已通过小词库原生测试。双拼、模糊音、纠错、个性化重排与学习入口待实现 |
| 4 | librime 引擎集成 | 🟡 | Linux x86_64 验证了 librime 1.13.1、候选翻页、分段选词与离线基准。平台前端及发布包仍待验证 |
| 5 | 本地词库加密与密钥管理 | 🟡 | [PR #4](https://github.com/VAR7IANT/Lexora/pull/4) 实现记录加密（XChaCha20-Poly1305）、HKDF 派生、Argon2id 口令密钥存储和数据库密钥轮换，并已对齐 SQLite 加固。系统密钥库与实机验收待完成 |
| 6 | 多端词库同步协议 | ✅ | `lexora-sync`：设备身份（Ed25519 / X25519，dalek 3）、信封格式（签名 + XChaCha20-Poly1305 + 256 字节填充）、纪元密钥封装（设备 / 恢复）、设备日志（哈希链、签发者验证、回滚与分叉检测）、恢复密钥（Crockford Base32）、配对（二维码 HMAC、带承诺的 SAS）、客户端状态机（乱序缓存、幂等、分叉 / 回滚 / 冻结检测、撤销冻结、纪元轮换）。ID 与公钥的 JSON 为小写十六进制，与 Go 服务器一致。载荷只含词库与允许同步的设置。HTTP 传输与端到端联调见“同步代理”一行
| 7 | Go 自托管同步服务器 | ✅ | `server/`：纯 Go SQLite（WAL、secure_delete）；设备日志与信封签名验证、`seq`/`prev_hash` 连续性、409 冲突；挑战-签名认证与令牌哈希存储；恢复身份受限令牌；二维码与 SAS 配对顺序强制与承诺核对；按 IP 限速；独立管理接口与邀请码命令；新增 `GET /v1/heads` 供客户端回滚检测。已与 Rust 同步代理做端到端联调 |
| 6/7 | 同步代理与端到端联调 | 🟡 | `agent/`（`lexora-sync-agent`）：rustls（ring、系统证书库）HTTP 客户端、账户创建、挑战认证与自动重新认证、增量拉取 / 推送、二维码与 SAS 配对、恢复密钥加入、撤销与纪元轮换、更换恢复密钥。`agent/tests/e2e.rs` 对真实 `lexora-server` 进程验证协议 §12 场景：双向同步与并发编辑收敛、重复提交、服务器恢复旧备份（信封与设备日志）、篡改与隐藏数据、上传中途断网、密钥轮换，并确认服务器落盘数据中测试词条明文零命中。尚未接入桌面进程（IPC、系统密钥库保存设备私钥、持久化代理状态） |
| 8 | Windows / macOS / Linux / Android / iOS 客户端适配 | 🟡 | `lexora-keystore` 已接入系统密钥库（macOS Keychain、iOS 数据保护钥匙串、Windows 凭据管理器、Linux Secret Service，跨进程原子初始化；Android Keystore 由客户端经 FFI 提供）。[PR #9](https://github.com/VAR7IANT/Lexora/pull/9) 提供 Windows TSF、macOS IMK 与桌面 Alpha 打包流程；Windows 和 macOS 独立验收，其余平台待接入 |

详细阶段规划见 [ROADMAP.md](../ROADMAP.md)。

本轮在 Debian 13 上通过 61 项 Rust 单元与集成测试（包含原生 librime）。合成数据和本地 Luna Pinyin 数据的查询指标见 [基准记录](benchmark.md)。加密集成后共 81 项 Rust 测试通过。Windows、macOS 和移动端输入法尚未实机验收。

## v0.1.0-alpha.1

- `core/desktop` 提供连续组字、分段选词、候选翻页、会话词频重排与 C ABI v1。Linux 原生 ABI 测试涵盖隐私切换、允许学习、安全输入范围、成功上屏后学习和清除统计。
- 用户学习仅在当前会话内存生效，默认关闭。系统密钥库、持久词库与桌面同步尚待接入。桌面构建不依赖 Go 服务或同步网络。
- 以 54 条自编样例进行第二轮组字测量。全拼、简拼、长句、错拼、专业词和中英文混输分组结果见 [基准记录](benchmark.md)。
- Windows 安装、TSF 注册、离线选词、卸载及设置均有对应构建与冒烟步骤。真实 Notepad/Edge、Windows 10/11、密码框及混合 DPI 验收见 [测试清单](../clients/windows/README.md)。macOS InputMethodKit 测试包采用 ad-hoc 签名，实际系统输入源验收见 [macOS 安装说明](../clients/macos/README.md)。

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

- 同步代理的待同步标记（`UserDictionary::take_outbound`）只在内存中：修改后、同步前进程退出时，这些修改留在本地，直到再次修改或由快照带出。持久化方案随桌面集成一起实现。
- 代理保留本设备签发的全部信封以便服务器回滚后重传，尚未实现按快照压缩。
- 轮换纪元时若用户不提供恢复密钥，恢复身份无法解开新纪元（见 `docs/sync-protocol.md` §10）。

- SQLite 提供开发用 `PlainCodec` 和 `XChaChaCodec`。正式客户端的系统安全密钥存储、密钥恢复流程和清除学习数据仍待实现。
- TXT/Rime 导出省略以 `#` 起始的普通词。此类词条可以通过 CSV 或 JSON 导出。使用电子表格打开 CSV 时应将词库字段作为纯文本导入。
- SQLite 由单个词库实例串行写入。跨进程写入协调、导入峰值内存、平台隐私检测和产品日志行为仍待验收。
