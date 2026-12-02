# 平台前端

每个平台前端都是“薄壳”：负责与操作系统输入法框架交互、绘制候选窗、读取敏感字段标记，所有输入逻辑通过 C ABI（`core/ffi`）调用 Rust 核心。

| 目录 | 框架 | 语言 | 状态 |
| --- | --- | --- | --- |
| `windows/` | TSF | C++ | ⬜ 未开始（Phase 1） |
| `macos/` | InputMethodKit | Swift | ⬜ 未开始（Phase 1） |
| `ios/` | Keyboard Extension | Swift | ⬜ 未开始（Phase 4） |
| `android/` | InputMethodService | Kotlin | ⬜ 未开始（Phase 4） |
| `linux/` | Fcitx5（评估 IBus） | C++ | ⬜ 未开始（Phase 5） |

平台限制见 [docs/architecture.md](../docs/architecture.md#平台支持矩阵)。
