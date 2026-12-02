# 安全策略

Lexora 把安全与隐私放在所有功能之前。感谢你帮助我们发现问题。

## 报告漏洞

**请不要在公开 Issue 中报告安全漏洞。**

请通过 GitHub 的 [Private vulnerability reporting](https://docs.github.com/zh/code-security/security-advisories/guidance-on-reporting-and-writing-information-about-vulnerabilities/privately-reporting-a-security-vulnerability)（仓库 Security 标签页 → Report a vulnerability）提交。请包含：

- 受影响的组件与版本（或提交哈希）
- 复现步骤或概念验证
- 你评估的影响

我们会在收到后尽快确认，并在修复发布前与你协调披露时间。

## 支持的版本

项目处于开发早期，尚无正式发布版本。安全修复只针对 `main` 分支。

## 范围

范围内：`core/`、`server/`、`clients/`、`admin/`、`deploy/` 中的代码，同步协议设计（`docs/sync-protocol.md`），发布与更新机制。

范围外（见 [docs/threat-model.md](docs/threat-model.md) §7）：已被完全控制的终端设备、被盗的恢复密钥、流量元数据、宿主应用读取上屏文本。

## 安全设计文档

- [威胁模型](docs/threat-model.md)
- [同步协议](docs/sync-protocol.md)
- [隐私说明](docs/privacy.md)
