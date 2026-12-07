# Lexora v0.1.0-alpha.11 · Windows 内测第十一版（软件内导入个人习惯模型）

下载 `Lexora-0.1.0-alpha.11-windows-x64.exe` 和 `SHA256SUMS.txt`，核对 SHA-256。Windows 10/11 x64 安装前先切换到其他输入法，再关闭正在用 Lexora 的应用。从 Alpha.3–Alpha.10 覆盖安装会保留设置、DPAPI 加密词库和已导入的个人习惯模型，无需卸载或清除个人数据。安装包已内置经 64 位 SHA-256 强制校验的离线 v3 知识蒸馏神经模型（`v3_gru_6m_kd`，6.08 MiB INT8），未做正式 Authenticode 签名。

本版核心更新：
- **软件内一键导入个人习惯模型（PersonalAdapter）**：打开 `Lexora 设置 → 词库与同步 → 个人习惯模型（PersonalAdapter）`，点击「导入模型…」选择自托管 VPS 训练出的 `.lxmd` 增量模型（仅约 56–160 KiB）。导入前自动校验 `LXMD v1` 格式、基座 `SHA-256` 绑定与文件完整性，通过后立即热生效，**无需重启系统或重开应用**；也可一键「移除」立刻回退纯通用基座。
- **软件内一键导出本机脱敏习惯**：在同一页面点击「导出 JSONL…」，可将本机 DPAPI 加密学习词条导出为标准 `.jsonl` 文件，直接投给自托管 1C2G VPS 上的 `lexora-personal-trainer` 归档训练。
- **配套 1C2G VPS 一键部署与一键拉取脚本**：仓库提供 `deploy/personal-trainer/install-vps.sh`（自动限流 `systemd` 夜间慢训 + 通用 57 组同音零退化门禁 + Ed25519 签名）与 `scripts/pull-personal-adapter.ps1`（拉取验签并自动触发输入法热重载）。
- 完整保留 Alpha.10 全场景即时学习、撤销回滚、鼠标点选候选与内置 `v3_gru_6m_kd` 离线神经模型。
