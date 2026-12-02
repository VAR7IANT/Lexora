# core：Rust 共享核心

| crate | 目录 | 内容 | 状态 |
| --- | --- | --- | --- |
| `lexora-dictionary` | `dictionary/` | 词条、HLC、LWW 寄存器、按设备词频计数器、分类、设置、存储接口；`UserDictionary` 与导入导出 | 模块 1–2 |
| `lexora-engine` | `engine/` | `Engine` trait、候选词、输入上下文与隐私策略 | 模块 1 |
| `lexora-storage` | `storage/` | SQLite 持久化、XChaCha20-Poly1305 记录加密、密钥轮换 | 模块 2 |
| 拼音 / 排序 / 个性化 | `pinyin/` `ranking/` `personalization/` | 拼音切分、候选排序、词频学习 | 模块 3 |
| librime 后端 | `engine/` | `RimeEngine` | 模块 4 |
| `lexora-crypto` | `crypto/` | 本地加密与密钥管理 | 模块 5 |
| `lexora-sync` | `sync/` | 端到端加密同步 | 模块 6 |
| `lexora-ffi` | `ffi/` | 平台前端使用的 C ABI | 随客户端适配加入 |

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

隐私约束：核心库不访问网络、不把用户输入写入日志或错误信息；敏感输入框与隐私模式下禁止学习与上下文保留（见 `engine/src/context.rs`）。
