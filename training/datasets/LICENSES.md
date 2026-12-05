# 训练语料来源与许可证合规清单

所有用于 Lexora 算法训练与评估的数据来源均在此登记。严格遵循以下合规准则：

1. **禁止来源不明语料**：公开可访问不等于允许训练或再分发，每一来源必须有明确开源/知识共享许可证。
2. **禁止商业输入法专有数据**：严禁复制或导出搜狗、百度、讯飞、微软拼音等商业输入法词库或模型权重。
3. **禁止用户真实私人数据**：严禁使用任何真实用户输入历史、聊天记录、邮箱或个人词库作为训练数据。
4. **隐私清洗**：全量语料在分词与增强前执行正则脱敏，剔除邮箱、手机号、身份证号、银行卡号、URL、API 密钥样式。
5. **同源隔离与基准零泄漏**：先按原始文章/词条来源划分 `train / val / test`，再分别生成拼音、简拼、错拼和中英混输增强样本，并强制校验与 `benchmarks/quality/*.tsv` 零重叠。

## 已登记数据源

| 数据集名称 | 上游地址 | 版本 / 固定快照 | 许可证 | 训练允许 | 模型产物分发要求 | 用途 |
| --- | --- | --- | --- | --- | --- | --- |
| `pleisto/wikipedia-cn-20230720-filtered` | https://huggingface.co/datasets/pleisto/wikipedia-cn-20230720-filtered | 2023-07-20 filtered snapshot | CC BY-SA 4.0 | 是 | 公开中文维基百科文本用于统计与神经网络上下文语言模型训练；保留归因声明，不直接嵌入原文段落 | 中文上下文语言模型（GRU / Transformer / N-gram）与长句/同音词训练语料 |
| `fxsjy/jieba` (`dict.txt`) | https://github.com/fxsjy/jieba | master pinned commit | MIT | 是 | 保留 MIT 版权与许可声明 | 通用中文词表与词频参考、中文分词 |
| `mozillazg/pinyin-data` (`pinyin.txt`) | https://github.com/mozillazg/pinyin-data | master pinned commit | MIT | 是 | 保留 MIT 版权与许可声明 | Unicode 汉字标准拼音映射 |
| `mozillazg/phrase-pinyin-data` (`large_pinyin.txt`) | https://github.com/mozillazg/phrase-pinyin-data | pinned commit `99b9fa87503f6598c94dd7c083c170b71675410b` | MIT | 是 | 保留 MIT 版权与许可声明 | 多音字词组读音标注与同音词困难负样本配对 |
| `Mxode/Chinese-Instruct` (`chinese_qa_afaf.jsonl`) | https://huggingface.co/datasets/Mxode/Chinese-Instruct | pinned commit `1576ffc1e0b2` (SHA-256 前缀 `98275b5d470f2ee1`) | CC BY-SA 4.0 | 是 | 保留 CC BY-SA 4.0 归因声明，不直接嵌入原文段落；按 `blake2b(source:doc_id) % 100` 严格隔离训练/验证与测试集 | Alpha.3 口语/日常问答语料训练及独立 10,088 评测集抽样（`mod >= 95` 仅限最终测试） |
| `hfl/ruozhiba_gpt4` (`ruozhiba_qa2449_gpt4o.json`) | https://huggingface.co/datasets/hfl/ruozhiba_gpt4 | pinned commit `c581c5753c39` (SHA-256 前缀 `ea80d2a2798c77e5`) | Apache-2.0 | 是 | 保留 Apache-2.0 声明 | Alpha.3 中文口语表达、逻辑问句与长句泛化语料 |
| Lexora 原创合成语料（科技/混输/错拼/简拼/办公） | 本仓库 `training/scripts/prepare_data.py` 与 `build_v3_benchmark.py` 生成 | v1.0 / v3.0 | MIT OR Apache-2.0 | 是 | 无额外限制 | 计算机/AI/网络/VPS/中英混输/拼音错拼/简拼/受保护实体/对抗超长输入评测集（与训练集严格隔离） |

> 注：`dictionaries/rime/` 中的 `luna_pinyin` 与 `essay`（LGPL-3）仅作为 Rime 独立外部词库资产使用，不参与神经网络权重训练，以避免模型权重的许可证传播歧义。实际下载后的文件 SHA-256、样本规模与清洗统计由 `prepare_data.py` 自动写入 `training/datasets/manifest.json`。
