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
| Monorepo 与 CI | 🟡 | 目录与 CI 已建立；Rust/Go 代码在后续 PR 中加入 |

## Phase 1–5

尚未开始，见 [ROADMAP.md](../ROADMAP.md)。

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
