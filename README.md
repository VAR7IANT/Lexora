# Lexora

Lexora 是一款**安全与隐私优先**、**完全离线可用**、支持**自托管端到端加密同步**的全平台中文输入法。

> 状态：**开发早期（Phase 0 / Phase 1）**。目前还不能作为日常输入法安装使用。
> 已完成和未验证的部分以 [docs/development-status.md](docs/development-status.md) 为准，本 README 不做任何超出实测的承诺。

## 设计原则

所有设计决策按以下优先级执行：

**安全与隐私 > 稳定性 > 输入准确率 > 输入流畅性 > 易用性 > 功能丰富度 > 视觉效果**

- 不收集按键、不记录输入历史、不上传正在输入的文本、无遥测、无广告、无第三方统计 SDK。
- 输入引擎在无网络权限的环境中工作；同步由独立进程负责。
- 同步服务器由用户自己部署，只保存密文，管理员无法解密个人词库。
- 使用成熟、经过审计的密码学库，不自创算法。

## 仓库结构

```
core/          Rust 共享核心（拼音、词库、排序、加密、同步、引擎抽象、C ABI）
clients/       各平台原生前端（Windows TSF / macOS IMK / iOS / Android / Linux Fcitx5）
agent/         同步代理（唯一允许联网的组件，只传输加密信封）
server/        Go 自托管同步服务器（SQLite WAL）
admin/         Web 管理后台（React + TypeScript）
protocol/      同步协议定义（OpenAPI、数据格式）
dictionaries/  内置词库及其来源/许可证清单
deploy/        Docker Compose、systemd、一键安装脚本
benchmarks/    性能与输入质量基准
tests/         跨模块集成测试与测试数据
security/      安全相关材料（威胁模型补充、审计记录）
docs/          设计、部署、隐私、基准及进度文档
```

## 文档

| 文档 | 内容 |
| --- | --- |
| [ROADMAP.md](ROADMAP.md) | 开发阶段与验收标准 |
| [docs/development-status.md](docs/development-status.md) | 当前进度、已验证 / 未验证事项、已知问题 |
| [docs/feasibility.md](docs/feasibility.md) | 可行性与主要技术风险 |
| [docs/architecture.md](docs/architecture.md) | 总体架构、技术栈、平台支持矩阵 |
| [docs/threat-model.md](docs/threat-model.md) | 威胁模型 |
| [docs/security-model.md](docs/security-model.md) | 安全措施的实现与验证状态 |
| [docs/dictionary-model.md](docs/dictionary-model.md) | 个人词库数据结构 |
| [docs/sync-protocol.md](docs/sync-protocol.md) | 端到端加密同步协议 |
| [docs/privacy.md](docs/privacy.md) | 隐私说明 |
| [docs/deployment.md](docs/deployment.md) | 同步服务器部署 |
| [docs/benchmark.md](docs/benchmark.md) | 性能与准确率基准方法及结果 |
| [docs/adr/](docs/adr/) | 架构决策记录 |
| [SECURITY.md](SECURITY.md) | 漏洞报告方式 |
| [CONTRIBUTING.md](CONTRIBUTING.md) | 贡献指南 |

## 构建（开发者）

```bash
cargo test --workspace        # Rust 核心
```

离线原生引擎和基准命令见 [librime 开发说明](core/rime/README.md)。
桌面 Alpha 的安装及验收见 [Windows](clients/windows/README.md) 和 [macOS](clients/macos/README.md)。
各平台前端的构建方式见对应 `clients/<平台>/README.md`。

## 许可证

本项目自有代码以 `MIT OR Apache-2.0` 双许可证发布（见 [ADR-0001](docs/adr/0001-monorepo-and-licensing.md)）。
内置词库和第三方组件遵循各自许可证，清单见 [dictionaries/SOURCES.md](dictionaries/SOURCES.md) 与 [docs/third-party.md](docs/third-party.md)。
