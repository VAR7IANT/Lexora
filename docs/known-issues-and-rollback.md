# Lexora v0.1.0-alpha.3 已知问题与回退指南

## 1. 当前已知限制（诚实披露）

1. **真实 Windows 桌面交互应用验收状态**：
   - 自动化测试已完整验证 Rust 核心、`lexora_desktop.dll` C ABI、MSVC `/W4 /WX` 编编译、Windows DPAPI 隐私持久化与 `LexoraProbe.exe` 离线端到端推理。
   - **真机交互式宿主应用 UI 测试**（记事本、Edge、Chrome、VS Code、Office、微信/QQ、浏览器密码框实际焦点、多显示器高 DPI 光标跟随、真机安装向导点击与重启升级）需在用户真实 Windows 桌面会话中人工执行，当前标记为 **待真机交互验收**（详见 `docs/windows-acceptance-checklist.md`）。
2. **安装包数字签名**：
   - `v0.1.0-alpha.3` 为内测 Pre-release，尚未购买 Authenticode 代码签名证书，Windows SmartScreen 首次运行可能弹出未知发布者提示；请先对照 `SHA256SUMS.txt` 校验后再运行。
3. **长句整句召回边界**：
   - 在超长无分隔全拼整句（> 12 字）场景中，原生 Rime 词典路径与拼音切分仍可能存在词库召回缺失（Recall Miss）；建议按自然语义短语分段选词以获得最佳准确率与响应速度。
4. **Windows 客户端学习数据后端**：
   - Rust 核心已完成 `PersonalLearner` ↔ `UserDictionary` ↔ `SqliteStore(XChaChaCodec)` 加密持久化桥接及并发/损坏/重启测试；Windows C++ TSF 端当前继续沿用 Alpha.2 的 DPAPI 加密学习日志（仅在用户主动开启学习且仅限普通文本框），下一版本将把 TSF 客户端直接切换至统一加密 SQLite 后端。
5. **模型训练与更新机制**：
   - 当前为完全离线随包分发的固定模型（`.lxmd` + `.sha256`），无自动静默下载行为。

## 2. 功能降级与即时回退

### 2.1 无需卸载：即时关闭神经模型或智能增强

如果遇到排序异常、低配电脑延迟偏高或兼容性问题：

1. 打开 **Lexora Alpha 设置 → 输入**。
2. **仅关闭神经模型**：取消勾选 **离线神经上下文模型** → 立即回退至纯传统规则 + Rime 引擎（0 神经推理开销）。
3. **完全回退至原生 Rime**：取消勾选 **智能候选增强** → 立即关闭全部新增算法模块。

### 2.2 完整回退至 v0.1.0-alpha.2

1. 在 Windows **设置 → 应用** 中卸载 **Lexora Alpha**。
2. 当卸载向导询问**“是否删除本地个人设置与学习记录”**时，点击 **否** 以保留你的个人设置与学习数据。
3. 从 GitHub Releases 重新运行 `v0.1.0-alpha.2` 安装包即可恢复至上一内测版本。
4. 如回退后个别已打开的程序仍残留旧版候选窗，注销并重新登录 Windows 即可完成 COM DLL 刷新。
