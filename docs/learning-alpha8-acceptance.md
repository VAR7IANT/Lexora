# Alpha.8 Windows 即时学习验收

基线为 main/Alpha.7 `c5961ad7915cb01da56f914b60574e5ea7598750`；修复位于独立分支 `codex/windows-immediate-learning`。原项目 `codex/algorithm-contract-v1` 和工作区未改动。修复前真实 TIP 提交回调回归出现 21 项失败，均涉及提交后不继续输入就没有持久记录。

## 提交与排序

所有最终提交汇入 `Tip::commit_to_host`。只有 `SetText` 和 `EndComposition` 均成功后才同步记录单次加密增量，随后按绝对统计回灌 Rust。TIP 始终调用 `lexora_finish_commit(session, 0)`，避免 Rust 再加一笔。临时分段不入库，最终短语使用完整输入编码；标点完成多个分段也只记一次。Lexora 自己处理的回车可学习 3–24 位小写英文词（包含 nodeseek 等自定义词）；英文模式直输和粘贴不监听。

最近一次成功学习的同码词优先，读取旧快照/重建会话不会重复计数。该顺序保留至下一次同码选择改变，跨编码召回仍按已有匹配和偏好规则处理；手动/保护候选的优先级保留。普通框里的已学词完整显示，不增加内容黑名单。

## 撤销与存储

单次收据保存本次 count/corrections 增量及上一时间，撤销在同一跨进程互斥锁内做减法。只回退该笔，不替换整库；其他进程新增的计数和时间保留。清库代次变化或词条被淘汰后不复活旧收据。

支持范围为：本 TIP 仍持有该次提交的同一 TSF context/range；Ctrl+Z 前范围文字与本次上屏一致、光标紧随其后；随后宿主的 TSF 文本编辑通知显示该范围已为空且包含在变更范围中。Ctrl+Z 本身透传给应用。没有可靠通知、菜单撤销、焦点切换之后的撤销、普通逐字删除及 redo 不保证识别/补回，不能据此声称适配了所有应用撤销。

文件仍为原有 DPAPI V2 格式，继续读取 V1/V2，不清空旧词库。解密快照缓存只在文件标识/时间/大小一致时复用；每次写入均在互斥锁内检查版本，另一进程替换文件后重新读取。缓存不跳过加密原子替换或刷盘。已入库仅在加密保存成功后显示；存储失败与宿主失败分别显示原因。

## 自动回归命令

```powershell
./clients/windows/test-privacy.ps1 -BuildRoot D:\Codex\Work\alpha8-storage-new
./clients/windows/test-commit-learning.ps1 -BuildRoot D:\Codex\Work\alpha8-tip-new -NativeDir D:\Codex\Work\Lexora-alpha8-build\payload
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked --offline -- -D warnings
cargo test --workspace --all-features --locked --offline
cargo test -p lexora-desktop --features native --locked --offline --test c_abi p0_production_dictionary_reported_cases -- --ignored --exact --nocapture
```

原生命令需要 `LEXORA_RIME_INCLUDE`、`LEXORA_RIME_LIB`、`LEXORA_RIME_DEPLOYER`，并将 librime DLL 目录加进 PATH。最后一个命令还需要 `LEXORA_P0_RELEASE_RIME_BUNDLE`、`LEXORA_P0_RELEASE_MODEL` 和 `LEXORA_P0_RELEASE_MODEL_SHA256`；模型 SHA-256 为 `6de482a54728d9f6bc047cf4da7ff31cbf5243c6fe374361b307423cc1be45c0`。发行词典与小型 fixture 测试应分别启动，librime 不支持同进程切换全局 bundle。

Windows 独立测试覆盖所有提交入口、宿主写入/结束组合失败、取消组合、未标注和读取失败框、聊天/搜索、密码/PIN/私密框、隐私和学习开关、可靠 Ctrl+Z 与不发生文本撤销、鼠标命中、日志自动刷新、V1/V2、加密损坏不覆盖、两进程各 25 次同词写入无丢失、撤销保留其他写入。所有数据在隔离目录，TIP 测试注册表重定向到临时键，不访问个人词库。

`commit_learning.cpp` 还使用真实 Rust DLL、发行 Rime 词典和离线模型，通过可控 TSF 宿主执行真实 TIP 回调：逐段选“你/装/啥”仅最终学一次，新会话候选从“你装傻”变为“你装啥”；woyes、weism、kend 及 nodeseek 回车/恢复均通过。此测试没有注册系统输入法，也不等于真实聊天应用验收。

## 排名证据

| 输入 | 未学习时的发行词典前五项 | 一次成功学习后 |
| --- | --- | --- |
| nizhuangsha | 你装傻、你住、你煮、泥猪、你 | 你装啥、你装傻、你住、你煮、泥猪 |
| woyes | 我也是、我也说、我也、沃野、我要 | 我也是仍为首选 |
| weism | waist、weigh、weird、为什么、为私密 | 为什么、waist、weigh、weird、为私密 |
| ni（1000 次旧词、100 次纠错） | 你为已有偏好 | 一次无纠错标记的新记录“呢”排第一 |
| shi（同类对照） | 是为已有偏好 | 一次新记录“时”排第一 |

完整 TIP + 原生引擎新会话验证：`nizhuangsha: 你装傻 → 你装啥`、`woyes: 我也是 → 我也是`、`weism: waist → 为什么`、`kend: 可呢 → 肯定`。示例只在测试中出现，排序实现没有按词语硬编码。未学习时 weism 的英文首选是现状，本版承诺一次选用后的学习效果。

## I/O 测量

4096 词条、连续 64 次加密原子写入：初始整库重解密中位数 29–35ms、P95 37–39ms；版本缓存后中位数 14.12ms、P95 16.21ms、最大 17.26ms。普通字母输入不写词库。测量针对当前 Windows 主机；慢盘、杀毒扫描、跨进程锁竞争仍可能增加上屏等待，互斥锁原有 200ms 超时不变。不能把本机结果当作所有设备的延迟保证。

## Windows 真机验收步骤

1. 校验安装包 SHA-256，切换到其他输入法后覆盖安装 Alpha.8，重新打开使用 Lexora 的应用。不要清空词库。设置里开启学习和扩展学习范围，关闭隐私模式；开发者模式可看版本、候选分数与学习状态。
2. 在记事本中输入 nizhuangsha，按候选逐段选择“你/装/啥”。不再输入任何字，查看学习进度：完整短语只新增 1 次，自动移到顶部。再试数字选择、鼠标选择、翻页选择和空格首选。
3. 分别输入 woyes、weism，选“我也是”“为什么”，直接发送（在聊天应用中）或立即切窗口/关闭应用；回来输入同码，目标词应优先。再选数次，核对次数每次只加 1；旧的“你装傻”历史保留。
4. 在 Lexora 中文组合中输入 nodeseek，按回车原样上屏后立即发送或关应用；重开后输入 nodesee 应能补全。直接英文模式输入或粘贴 nodeseek 不应产生记录。
5. 对正在组合的多段短语按英文标点，完整短语只学 1 次，标点继续由宿主处理。用其他同类短语重复，确认没有针对示例的特例。
6. 上屏后同框立即 Ctrl+Z：宿主确实撤销整次提交且提供 TSF 通知时，日志次数只减 1，开发者模式下次候选窗显示“已撤回”。另一应用新学的记录保留。没有文本变化的 Ctrl+Z 不减计数。
7. 关闭学习、打开隐私模式，以及使用明确标注的密码/PIN/私密框分别输入，词库均不变；取消组合不入库。聊天、搜索、未标注/读取失败框在扩展开启时正常学习。
8. 保持学习进度页面打开，在另一应用上屏新词：无需刷新按钮，约 500ms 后词条移到顶部，次数、等级和总数同步变化。

## 尚未在真实应用中验证

微信/QQ/Telegram 的发送与撤销、浏览器搜索框及网页密码/PIN、Word/VS Code/记事本的真实 TSF 通知、真实覆盖升级和系统重启恢复、多显示器及高 DPI 鼠标选词、慢盘/高并发锁竞争的实际打字手感。自动 TSF 宿主、原生 ABI 和设置消息测试均不能替代这些交互验收。安装包的正式代码签名未做。
