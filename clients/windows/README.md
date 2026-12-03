# Lexora Alpha · Windows x64

目标系统为 Windows 10 22H2 和 Windows 11 x64。测试安装包需要管理员权限。Lexora 使用桌面 TSF。在系统语言设置为简体中文添加 Lexora 拼音后，用 Win+空格选择。

- 输入小写字母连续组字，空格选首项，Enter 直接上屏英文/原始拼音，数字 1–5 选当前页，Page Up / Page Down 翻页。Backspace 删除一键，Esc 取消。
- Ctrl+空格切换中英文。此快捷键可能被应用保留。
- 开始菜单的 Lexora Settings 可切换候选窗横/竖排（默认横排）、浅/深色主题（默认跟随系统），也可开关隐私模式、本会话学习及清除学习统计。设置在下次处理按键时生效。学习默认关闭，仅在明确标记的普通输入框启用。词频保存在会话内存。
- 卸载前先切换到另一个输入法并关闭用过 Lexora 的应用。在设置的“已安装的应用”中卸载 Lexora Alpha。当前用户的非内容设置保留，以便重新安装。

安装包待代码签名和真实桌面验收。测试人员从项目 Release 获取安装包及 `SHA256SUMS.txt`，在安装前核对 SHA-256。组字使用安装包内置词库。

## 人工验收

1. 用 Win+空格切换到 Lexora。在记事本、Edge 及 Word 或 VS Code 分别输入 `nihao`，检查候选窗、数字选词及“你好”上屏。
2. 输入超过 8 个拼音音节的句子。检查退格、分段选词、翻页、切换窗口与 Esc。再用不同缩放的双显示器复测候选窗。
3. 打开密码框，确认 Lexora 停止组字。开启隐私模式，确认排序不应用会话学习。重启应用后检查会话统计。
4. 安装完断网，重启应用并重复输入。检查网络流量、程序目录、注册表、缓存、WAL 和日志，确认只保留非内容设置。
5. 从 Windows 设置卸载，确认 Win+空格菜单中无 Lexora 输入源，重开应用后检查程序目录及 COM 注册。

## 构建

需要 Visual Studio 2022 x64 C++ 工具、Windows SDK、Rustup、7-Zip 和 Inno Setup 6。PowerShell 7 从仓库根目录运行 `./clients/windows/build.ps1 -BuildRoot "$env:TEMP\lexora-alpha"`。输出位于 `release` 子目录。在干净的管理员测试机上加入 `-Smoke` 可验证安装、COM 注册、离线引擎选词与卸载。
