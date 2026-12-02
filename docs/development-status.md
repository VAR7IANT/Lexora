# 开发进度与已知问题

最后更新：2026-12-02

图例：✅ 已完成并有自动化测试 · 🟡 部分完成 · ⬜ 未开始 · ❓ 已编写但**未验证**（缺少真实设备、证书或运行环境）

## Phase 0：架构与安全设计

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
| 3 | 拼音解析、候选排序、用户词频学习 | ⬜ | |
| 4 | librime 引擎集成 | ⬜ | |
| 5 | 本地词库加密与密钥管理 | ✅ | `lexora-crypto`：XChaCha20-Poly1305、HKDF-SHA256、Argon2id（均为 RustCrypto 实现）；密钥清零与不可打印；密钥封装（AAD 绑定版本、用途与 KDF 参数）；`KeyStore` 抽象 + 口令封装文件后备。`lexora-storage`：`XChaChaCodec`（AAD = kind‖id）、打开时密钥校验、`rekey` 密钥轮换与明文库迁移、`compact` 清除残留。系统安全存储（DPAPI / Keychain / Keystore / Secret Service）在模块 8 实现 |
| 6 | 多端词库同步协议 | ✅ | `lexora-sync`：设备身份（Ed25519 / X25519，dalek 3）、信封格式（签名 + XChaCha20-Poly1305 + 256 字节填充）、纪元密钥封装（设备 / 恢复）、设备日志（哈希链、签发者验证、回滚与分叉检测）、恢复密钥（Crockford Base32）、配对（二维码 HMAC、带承诺的 SAS）、客户端状态机（乱序缓存、幂等、分叉 / 回滚 / 冻结检测、撤销冻结、纪元轮换）。载荷只含词库与允许同步的设置。HTTP 传输与服务器在模块 7 |
| 7 | Go 自托管同步服务器 | ⬜ | |
| 8 | Windows / macOS / Linux / Android / iOS 客户端适配 | ⬜ | 需要真实设备，验证状态将如实标注 |

详细阶段规划见 [ROADMAP.md](../ROADMAP.md)。

## 需要项目所有者或真实环境才能完成的事项

| 事项 | 原因 |
| --- | --- |
| Windows TSF 输入法注册与真实应用测试 | 需要 Windows 10/11 设备（x64 与 ARM64） |
| Windows 代码签名 | 需要 Authenticode 证书 |
| macOS 输入法安装、签名与公证 | 需要 Mac 设备与 Apple Developer ID |
| iOS / Android 真机测试与分发 | 需要真机与开发者账号 |
| 同步服务器在 256 MB VPS 上的资源实测 | 需要真实 VPS |
| 与微软拼音的对比测试 | 需要 Windows 设备与人工/UI 自动化测试 |
| 发布签名密钥 | 应由项目所有者离线生成和保管，不能放在 CI 中 |

## 已知问题

- 暂无。
