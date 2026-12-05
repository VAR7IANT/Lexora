# Windows 真机验收与微软拼音对照清单

> 本清单用于真实 Windows 10/11（x64 / ARM64）设备上的安装、交互、隐私与微软拼音公平对照验收。在真机逐项勾验通过之前，以下涉及宿主应用 UI 与微软拼音对照的项目统一标记为**待真机验证**。

## 1. 安装、断网与基础交互验收

- [ ] **全新离线安装**：在断开网络环境下安装 `LexoraTip.dll` + `lexora_desktop.dll` + `rime.dll` + `rime/` + `models/weights/*.lxmd`。
- [ ] **宿主应用兼容性**：在记事本（Notepad）、Microsoft Edge、VS Code、Word 中均能正常切换 Lexora、弹出候选窗、连续组字、分段选词、上下左右翻页与上屏。
- [ ] **中英文混输真机体验**：输入 `aiwangguan`、`rustbianyiqi`、`vpszhichiipv6`、`dockerbushumysql`、`githubshangdepr`、`jintiandavalorant`，确认候选与大小写格式符合预期。
- [ ] **技术实体与英文保护**：输入 URL、IPv4/IPv6、Email、文件路径、`systemctl`、`cargo`、`snake_case_var`、`v0.1.0-alpha.2`，确认不被强行篡改为中文。
- [ ] **高 DPI 与多显示器**：在 100% / 150% / 200% 混合缩放多屏环境下，候选窗位置跟随光标且不超出屏幕边缘。
- [ ] **完全离线与零外联**：使用 Wireshark / Resource Monitor 抓包验证：连续输入 5 分钟期间，宿主进程与 `lexora_desktop.dll` 产生 **0 次**网络外联。

## 2. 安全、隐私与故障回退验收

- [ ] **密码框隔离**：在 Edge / Windows 登录框等 `IS_PASSWORD` 输入框中，确认不弹出中文候选、不保留上下文、不记录任何词频。
- [ ] **隐私模式隔离**：开启 Lexora 隐私模式后，连续输入若干新词并关闭隐私模式，确认既未写入学习日志也未影响后续候选排序。
- [ ] **退格防误学**：上屏一个非首选词后立即按 Backspace 或 Ctrl+Z，确认该词未被记录到学习日志。
- [ ] **学习数据清除**：在设置中执行“清除学习数据”，确认 `%LOCALAPPDATA%\Lexora\learning_log.dat` 立即删除且当前会话恢复默认排序。
- [ ] **模型损坏 / 缺失自动回退**：临时重命名或篡改 `.lxmd` 模型文件字节后重启宿主应用，确认 Lexora 自动静默回退至传统规则/原生 Rime，**绝不崩溃且可正常打字**。
- [ ] **独立开关验证**：关闭总智能开关（`LEXORA_INTELLIGENCE=0`）、关闭模糊音（`LEXORA_FUZZY_PINYIN=0`）、关闭神经模型（`LEXORA_NEURAL_MODEL=0`），确认各模块互不影响。

## 3. 微软拼音公平对照流程

运行 [windows-ms-pinyin-compare.ps1](../scripts/windows-ms-pinyin-compare.ps1) 生成带本机硬件信息的对照记录表，并在同一台 Windows 设备上完成对照填写：

```powershell
.\scripts\windows-ms-pinyin-compare.ps1 -ModelPath "models\weights\<winning-model>.lxmd"
```
