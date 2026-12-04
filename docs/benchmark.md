# 基准测试

本文档记录性能与输入质量的测试方法和**真实结果**。没有实测数据的项目一律写“未测量”，不写估计值。

## 1. 性能目标（待验证）

| 指标 | 目标 | 当前结果 |
| --- | --- | --- |
| 热状态单次按键候选响应 P95 | ≤ 20 ms | 未测量 |
| 常用词检索 | ≤ 10 ms | 未测量 |
| 长句候选生成 P95 | ≤ 50 ms | 未测量 |
| 桌面端核心进程空闲内存 | ≤ 80 MB | 未测量 |
| 同步服务空闲内存 | 尽可能低（256 MB VPS 可运行） | 未测量 |

每条结果必须同时记录：CPU 型号、内存、操作系统版本、词库规模、样本集版本、测量工具与命令、日期、提交哈希。

## 2. 输入质量测试集

位于 `benchmarks/quality/`（Phase 3 建立），分类：

1. 单字输入
2. 高频词输入
3. 长句输入
4. 模糊音
5. 简拼
6. 错误拼音
7. 中英文混输
8. 网络流行语
9. 专业术语
10. 自定义词语

每条样本：`拼音输入序列 → 期望文本`。样本只使用公开、虚构或常见语料，不包含任何真实用户数据。

## 3. 与微软拼音对比方法

在同一台 Windows 设备上、相同样本集、默认设置下分别记录：

| 指标 | 定义 |
| --- | --- |
| Top-1 准确率 | 首选候选等于期望文本的比例 |
| Top-5 命中率 | 期望文本出现在前 5 个候选中的比例 |
| 平均按键数 | 完成一条样本所需按键（含选词、翻页） |
| 平均选词操作次数 | 非首选选择次数 |
| 平均纠错次数 | 退格/重新输入次数 |
| 候选响应延迟 | 按键到候选窗刷新的时间 |
| 长句成功率 | 长句样本一次上屏正确的比例 |
| 主观体验 | 记录测试者、场景与评价，单独标注为主观数据 |

对比结果在实测之前保持空白。**在拿到这份数据之前，Lexora 不声称达到或超过微软拼音。**

## 4. 结果记录

（暂无。）

## 2026-12-02 原生组字快速基准

Debian 13 x86_64、Intel Xeon Platinum 8573C、Rust 1.100.1 Release、librime 1.13.1。使用 [6 条固定测试输入](../benchmarks/quality/rime-smoke.tsv)，每条执行 100 次已预热的查询。峰值 RSS 为基准子进程的 Linux `wait4` 结果。

| 字典资源 | Top-1 | Top-5 | P50 查询延迟 | P95 查询延迟 | 峰值 RSS |
| --- | ---: | ---: | ---: | ---: | ---: |
| 仓库合成字典 | 6/6 | 6/6 | 0.004 ms | 0.005 ms | 8,448 KiB |
| Debian Luna Pinyin + Rime Essay 本地构建 | 5/6 | 6/6 | 0.009 ms | 0.056 ms | 10,636 KiB |

按 [引擎说明](../core/rime/README.md) 复现合成数据。第二次测试使用 Debian `rime-data-luna-pinyin`（`781ba52`）和 `rime-essay`（`573bbeb`），将 `luna_pinyin.dict.yaml` 和 `essay.txt` 加到构建资源，并使用如下字典头替换合成字典。外部数据未随项目分发。

```yaml
---
name: lexora_pinyin
version: "1"
sort: by_weight
use_preset_vocabulary: true
import_tables:
  - luna_pinyin
...
```

该基准衡量组字查询和基准进程的内存。完整键盘事件、客户端空闲内存、真实场景命中率及微软拼音对照待测。

## v0.1.0-alpha.1 连续组字基线

通过 `core/desktop/examples/alpha_quality.rs` 逐键调用 C ABI，关闭个性化。使用 [54 条 Lexora 自编样例](../benchmarks/quality/alpha.tsv)，按仓库 MIT OR Apache-2.0 许可分发。使用固定版本的 Luna Pinyin、Rime Essay、OpenCC 繁转简和 librime 1.13.1。在 Debian 13 x86_64 云环境使用 Release 构建，预热一遍后采样 19 遍。

| 场景 | Top‑1 | Top‑5 |
| --- | ---: | ---: |
| 全拼 | 12/12 | 12/12 |
| 长句 | 8/10 | 8/10 |
| 简拼 | 3/8 | 7/8 |
| 错拼 | 6/8 | 6/8 |
| 专业术语 | 6/8 | 6/8 |
| 中英文混输 | 0/8 | 0/8 |

10,773 次键事件的 P50 为 0.093 ms，P95 为 2.182 ms，峰值 RSS 为 19,760 KiB。加入六条保守的拼写派生规则后，错拼 Top‑5 从 2/8 提高到 6/8。中英文混输仍有明确的质量缺口。桌面 UI、完整应用输入及微软拼音的对照数据待测。

先使用 [固定的词库源](../dictionaries/rime/sources.json) 和 `dictionaries/rime/` 的 YAML 方案通过 librime 1.13.1 的 `rime_deployer --build` 生成预编译资源。把 OpenCC 的 `t2s.json`、`TSPhrases.ocd2` 和 `TSCharacters.ocd2` 放在目标资源目录的 `opencc/`。然后运行 `cargo run --release --locked -p lexora-desktop --features native --example alpha_quality -- <预编译资源目录> benchmarks/quality/alpha.tsv`。

## 2026-12-05 Alpha.2 隐私修复验证边界

本轮运行单元/集成、MSVC 编译和 DPAPI 回归，没有采集真实 TSF 按键、长句响应或空闲内存。因此 P95 ≤20ms / ≤50ms 与 ≤80MB 仍是目标，不能由测试通过推导达标。实际编辑确认需要短范围读取和加密写盘，后续应在 Windows 应用场景中专门测量该路径。
