# Alpha.6 个人学习 P0 验收

发布门槛：同一编码下，**明确选择一次、成功上屏并确认**的正确候选，下一次应优先于历史高频的错误候选；手动置顶、受保护输入和隐私规则仍优先。重复确认形成持久偏好，重启后仍生效；旧学习记录保留。未跑完真实 Windows 宿主应用验收，不发布下一内测版。

## 可复现的排序证据

环境：Debian 13 amd64、Rust 1.89.0、librime 1.13.1。真实发行词典从 Alpha.5 的 `Lexora-Rime-Sources.zip`、仓库锁定的 Luna Pinyin/Essay 源和相同 schema 构建，两个源归档分别比对 `dictionaries/rime/sources.json` 的 SHA-256。模型为 Alpha.5 附件 `lexora-context-lm-v2.lxmd`，SHA-256 为 `6de482a54728d9f6bc047cf4da7ff31cbf5243c6fe374361b307423cc1be45c0`；基线为 `f6b48b075448bbc153f9c7ce063f3ba216f7df1f`。报告的词与编码只用于测试，不作为生产特例。无个人词库、账号、历史上下文；默认字符转换导致候选可能显示繁体。

| 输入与条件 | Alpha.5 C ABI | P0 C ABI |
| --- | --- | --- |
| `nizhuangsha`：历史「你装傻」500 次，近期明确纠正「你装啥」1 次 | 你裝傻、你装啥、你住、你煮、泥豬 | **你装啥**、你裝傻、你住、你煮、泥豬 |
| 同一词库，输入混合简拼 `nizhs` | 逆詐、你這、筆札、筆者、機詐 | **你装啥**、逆詐、你這、筆札、筆者 |
| 同一词库，输入首字母简拼 `nzs` | 那只是、碾子山、南朝宋、扭轉身、女執事 | **你装啥**、那只是、碾子山、南朝宋、扭轉身 |
| 无学习记录，`woyes` | **我也是**、我也說、我也、沃野、我要 | **我也是**、我也說、我也、沃野、我要 |
| 无学习记录，`weism` | **为什么**、爲私密、爲私募、爲粟米、爲肅穆 | **为什么**、爲私密、爲私募、爲粟米、爲肅穆 |

Alpha.5 的 C ABI 只能接收历史次数；P0 比对为相同次数，另外记录旧词为 180 天以前、新词为现在且是明确纠正。合成小词典中，传统与智能增强两条路径均测得 `ni` 从「你、呢、拟」到「呢、你、拟」；撤销临时提权恢复原排序，重新打开会话并恢复记录后又回到「呢、你、拟」。`woyes` 和 `weism` 的 Windows 现场问题在上述 Linux 干净环境未复现，不能称为 Windows 已验收。

运行普通 C ABI 回归（需要 librime ≥ 1.13、rime_deployer）：

```bash
cargo test --locked -p lexora-desktop --features native --test c_abi
```

要跑发行词典用例，解包发布的 Rime 源码附件，将其中的 YAML、`luna_pinyin.dict.yaml` 与 `essay.txt` 放进干净目录。校验归档后在临时目录执行 `rime_deployer --build WORK SOURCE BUNDLE`。使用安装包中的独立测试模型或同一发布模型附件（不要从个人输入法目录取学习数据）：

```bash
export LEXORA_P0_RELEASE_RIME_BUNDLE=/absolute/path/to/BUNDLE
export LEXORA_P0_RELEASE_MODEL=/absolute/path/to/lexora-context-lm-v2.lxmd
export LEXORA_P0_RELEASE_MODEL_SHA256=6de482a54728d9f6bc047cf4da7ff31cbf5243c6fe374361b307423cc1be45c0
cargo test --locked -p lexora-desktop --features native --test c_abi \
  p0_production_dictionary_reported_cases -- --ignored --nocapture
```

## Windows 10/11 x64 真机/VM 检查（目前未跑）

优先用 Windows VM 快照或测试本机账户，禁止复制真实个人词库、原始输入、截图中的敏感内容。记录 Windows 版本、应用、是否启用简繁/学习/模型、打字时的版本与 SHA、每一步首屏前 5 项和学习记录变化。不要用仅有 CLI 或 GitHub Hosted Runner 的安装结果替代真实窗口交互。

1. **升级和兼容**：在隔离账户安装 Alpha.5，在一个明确支持学习的普通文本框留下合成中文与小写英文记录。退出对应应用并覆盖安装测试构建，重开应用；在「关于」启用开发者模式，确认候选窗显示新构建 SHA、旧记录数量和词条仍可见。不要先清除学习数据。Ubuntu 的 ABI hydration 通过并不等于 Windows DPAPI 文件迁移通过。
2. **一次纠正**：选一个有两种实际读法且都能出现在候选中的码，例如 `nizhuangsha`，以旧记录复现错误候选排第一。显式选择非首候选、成功上屏，在同一普通文本框继续下一次真实组字。重打相同码应看到明确选择的候选升为第一。若正确项在初始列表缺失，先按正常分段选择把整句上屏，验证下一次完整候选出现。同一条码已有手动置顶时不得被学习顶掉。
3. **撤销与持续性**：在确认前按 Backspace 或 Ctrl+Z 撤销，重打前一编码；短期提权应取消、日志次数应不变。再明确选中、正常继续组字 2–3 次。刷新「学习进度」，每次确认只加一次，重启宿主乃至重登 Windows 后依然可召回。用 `nizhs`、`nzs` 再测全拼到简拼迁移，另外用不相关的英文/拼音检查不会出现误召回。
4. **隐私和不同输入框**：仅用合成样例，分别在普通框、搜索/聊天框、密码框、隐私模式测试；被判定为聊天/搜索/未知/私密的框不留记录。普通框 A 可看到某个已确认词，切至普通框 B 验证同一 Windows 帐户的本地学习按设计生效；切换时不得附带上个应用的即时上下文。验证开发者详情只显示评分元数据/未学习原因，不应记录或传输原始输入、当前内容或词库。
5. **覆盖冲突场景**：普通文本框重试 `woyes`、`weism`、未回归的自定义英文 `nodeseek`、英文拼写纠错 `pyhton`、分页/空格/数字选择、6 字短语、切换应用和隐私。若某个框不能学习，开发者模式应明确说明，不能把「学习记录不变」解释成算法失效。
