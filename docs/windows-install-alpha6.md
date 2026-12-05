# Lexora v0.1.0-alpha.6 · Windows 内测第六版

下载 `Lexora-0.1.0-alpha.6-windows-x64.exe` 和 `SHA256SUMS.txt`，核对 SHA-256 后安装。Windows 10/11 x64 可直接覆盖 Alpha.5，保留设置和学习词库；不要先清空个人数据。重开使用输入法的应用，避免仍加载旧 DLL。安装包包含与 Alpha.5 相同的离线 v2 模型；未做正式 Authenticode 签名。

在「Lexora 设置 → 关于」开启开发者模式，可以核对实际版本和构建提交。在支持学习的普通文本框中测试同码选词、撤销和重启恢复。旧格式 DPAPI 词库在有效写入时按新格式保存；如果打不开，界面报告不可用而不是清空文件。真实应用交互、覆盖升级和 `weism` 的 Windows 现场行为仍待验收。见仓库 `docs/learning-alpha6-acceptance.md`。
