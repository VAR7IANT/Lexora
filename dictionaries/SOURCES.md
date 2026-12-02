# 词库来源与许可证

每个随 Lexora 分发的词库都必须在此登记。未登记的词库不得进入发布包。

| 词库 | 来源 | 许可证 | 再分发条件 | 状态 |
| --- | --- | --- | --- | --- |
| `core/rime/tests/data/` 测试词库 | Lexora 贡献者手工编写的少量常见词 | MIT OR Apache-2.0 | 无 | 仅用于测试 |
| Luna Pinyin | Debian `rime-data-luna-pinyin`，上游 rime/rime-luna-pinyin | LGPL-3 | 保留来源与版权声明，分发前复核源数据义务 | 本地基准及 Alpha 测试包 |
| Rime Essay | Debian `rime-essay`，上游 rime/rime-essay | LGPL-3 | 保留来源与版权声明，分发前复核源数据义务 | 本地基准及 Alpha 测试包 |
| OpenCC 繁转简 | librime 1.13.1 的依赖产物 | Apache-2.0 | 保留许可与来源说明 | Alpha 测试包 |
| Alpha 质量测试集 | Lexora 贡献者编写的 54 条样例 | MIT OR Apache-2.0 | 保留许可声明 | 仅测试 |

## 规则

1. 只接受来源公开、许可证允许再分发的词库。
2. 禁止复制商业输入法的私有词库、语言模型或其他专有数据，也不接受从商业输入法导出后再分发的数据。
3. LGPL/GPL 词库作为独立数据文件分发，保留原许可证与来源说明，用户可替换。
4. 预设专业词库（计算机、Linux、网络、AI、编程语言、医学、法律、金融、游戏、日常生活）在建立时逐一登记来源。
