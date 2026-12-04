# 算法扩展接口 v1（交接审查基线）

日期：2026-12-05。实现：`core/engine/src/algorithm.rs`。这是供 Neon 评审的兼容基线，尚未获得 Neon 的确认，也未接入生产桌面选择链；不固定网络架构、张量布局或推理框架。

## 已实现的边界

`CandidateRanker` 是离线 Rust 适配器 trait。`RankingRuntime` 可无模型创建，返回原候选；有模型时只接受当前请求的完整有限评分表，按分数降序稳定排序。返回的是原记录的排列，模型不能替换上屏文本、原生索引或组字范围。没有权重时 workspace 正常构建和测试。

`RankingRequest::new(input, safety, previous, candidates)`：

- `input` 是当前未上屏组字的小写 ASCII 拼音/英文和隔音符，不是文档全文；1–128 字节。
- `safety` 必须由前端明确给出 NormalText / Unknown / Sensitive / Private。未知、敏感和隐私请求不交给模型，input/previous 在请求内部清空；候选仍留在宿主以便原样回退。
- `previous` 默认 None；只有用户明确开启上下文辅助、普通文本作用域且前端限定内容时才可传入，最多 64 字节；禁止完整历史。接口不主动读取宿主文本。
- 最多 64 个候选，每条最多 4096 UTF-8 字节；禁止控制字符、重复原生索引和越界范围。

## 候选身份与选择

`CandidateId { request: u64, ordinal: u16 }` 由请求创建方分配，同一请求中稳定。进程内请求号单调，耗尽拒绝创建，不复用旧号；进程重启后所有旧结果失效。身份不依据文本哈希：同文本可对应不同原生索引、分段与来源。

`native_index: Option<usize>` 是绝对原生候选索引，不是显示页的第几个。`span: Option<InputSpan>` 使用当前组字的 ASCII 字节区间 `[start,end)`。Rime 的 consumed=0 表示原生会话管理分段，此时必须保持 None，禁止猜测消耗范围。宿主自有候选使用 native_index=None，其提交规则仍由宿主管理。

后续桌面集成必须把重排后的选择映射回原始 `native_index`，继续调用原生 Rime 分段选择；不能直接把重排后的屏幕序号传给 Rime。组字、作用域或候选页变化后废弃前次请求，不缓存跨请求 ID。

## 评分与提案

评分响应必须声明 `interface_version=1`、相同 request，且每个候选恰好一次；score 必须有限，confidence 为有限的 `[0,1]` 且达到门槛。缺失、重复、越界、NaN、错误版本或过期身份均整批回退，不部分应用。相同分数保留原始次序。

`TextProposal` 与 `ProposalKind` 定义 Correction / Expansion / Association：包含 request、UTF-8 文本、置信度、当前组字范围；联想要求无消耗范围，纠错/扩展要求有效非空区间。`accepts_proposal` 提供校验，`CandidateRanker::propose` 默认为 Unavailable。**v1 runtime 只执行 rank，不调用 propose，也不自动上屏提案**。Neon 与主线先确认纠错、分段及用户选择语义，再单独扩展兼容测试和适配器。

## 超时、资源与异常

默认模型等待预算 5ms，模型驻留估算上限 64MiB，最低置信度 0.5，均可由宿主配置。这些是接入预算，不是性能实测。

每个长期存活的 runtime 最多一个工作线程、一个未完成任务。超时后宿主返回原候选，迟到结果的独立通道被丢弃；后续请求在该任务仍运行时立即 Busy 回退，不累计队列。无模型、隐私、版本不符、模型错误、响应错误、超时和 Busy 都返回完整原候选。不得每次按键重建 runtime。宿主不得在输入线程 join 卡住的 worker。

线程不能强杀正在运行的推理，也不能硬性限制模型实际分配；resident_bytes 只是接入估算。卡住的 worker 可保留一个受限请求直至退出；模型 panic 的默认 Rust hook 也不能由此 API 安全地全局替换。仅加载经审查的离线适配器代码，禁止输入日志和外部 I/O；要获得硬内存限制、可强制终止和更强隔离，真实权重接入必须另外设计受限推理进程/平台运行器。不得把这个线程接口宣传为不可信代码沙箱。

## 验收

`cargo test -p lexora-engine --test algorithm --test model --locked` 覆盖无模型、模拟模型、重复文本的原生索引保持、作用域绕过、Debug 脱敏、候选/范围上限、无效/过期评分、完整回退、单次超时与 Busy、提案边界、清单路径/版本/资源检查。仍需桌面选择链、实际 CPU 延迟/内存、故障权重及 Neon 真实模型验收。
