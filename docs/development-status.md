# 开发进度与已知问题

最后更新：2026-12-02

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
| 5 | 本地词库加密与密钥管理 | ✅ | 已与 #5 的 SQLite 加固合并（迁移事务内校验密钥）。`lexora-crypto`：XChaCha20-Poly1305、HKDF-SHA256、Argon2id（均为 RustCrypto 实现）；密钥清零与不可打印；密钥封装（AAD 绑定版本、用途与 KDF 参数）；`KeyStore` 抽象 + 口令封装文件后备。`lexora-storage`：`XChaChaCodec`（AAD = kind‖id）、打开时密钥校验、`rekey` 密钥轮换与明文库迁移、`compact` 清除残留。系统安全存储（DPAPI / Keychain / Keystore / Secret Service）在模块 8 实现 |
| 6 | 多端词库同步协议 | 🟡 | `core/m6-sync` 有独立开发代码，主线验收、联网代理和多设备互操作测试待完成 |
| 7 | Go 自托管同步服务器 | ⬜ | |
| 8 | Windows / macOS / Linux / Android / iOS 客户端适配 | ⬜ | 需要真实设备，验证状态将如实标注 |

详细阶段规划见 [ROADMAP.md](../ROADMAP.md)。

本轮在 Debian 13 上通过 61 项 Rust 单元与集成测试（包含原生 librime）。合成数据和本地 Luna Pinyin 数据的查询指标见 [基准记录](benchmark.md)。Windows、macOS 和移动端输入法尚未实机验收。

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

- SQLite 目前提供开发用明文编解码器 `PlainCodec`。正式客户端的本地加密、系统安全密钥存储和清除学习数据仍待实现。
- TXT/Rime 导出省略以 `#` 起始的普通词。此类词条可以通过 CSV 或 JSON 导出。使用电子表格打开 CSV 时应将词库字段作为纯文本导入。
- SQLite 由单个词库实例串行写入。跨进程写入协调、导入峰值内存、平台隐私检测和产品日志行为仍待验收。
