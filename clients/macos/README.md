# Lexora Alpha · macOS

本适配器使用公开的 InputMethodKit 和共享 C ABI。目标为 macOS 13 或更新版本。构建产物按运行构建的机器架构生成。Apple Silicon 活动测试和 Intel 兼容性待验收。

安装时将解压后的 `Lexora Alpha.app` 复制到 `~/Library/Input Methods`。在“系统设置 → 键盘 → 文本输入”中添加 Lexora。使用系统输入源菜单切换。组字中用空格或数字选词，用 Option+空格切换中英文。卸载时先切换到其他输入源，然后在系统设置删除 Lexora 并移除应用包。

测试包使用 ad-hoc 签名。Developer ID 签名、公证以及真实设备中的输入源注册、候选窗、应用切换和安全输入验证待完成。输入环境按未知范围处理，词频学习关闭。

在装有 Xcode 命令行工具、Rustup 和 Python 3 的 macOS 上，从仓库根目录执行 `bash clients/macos/build.sh /tmp/lexora-macos-alpha`。安装后应先在 TextEdit、Safari 及终端重复全拼、翻页、取消、断网输入和卸载测试，并核对安全输入环境下系统接管。
