# 第三方组件

| 组件 | 用途 | 许可证 | 使用方式 |
| --- | --- | --- | --- |
| librime | 基础输入引擎 | BSD-3-Clause | 可选原生特性，Linux 原生测试已验证共享库链接 |
| rusqlite（含 SQLite） | 本地持久化 | MIT（SQLite 为公有领域） | 静态链接（bundled） |
| chacha20poly1305 | 记录与密钥封装 AEAD | Apache-2.0 OR MIT | Rust crate |
| hkdf、sha2 | 密钥派生、ID 哈希 | Apache-2.0 OR MIT | Rust crate |
| argon2 | 口令派生 | Apache-2.0 OR MIT | Rust crate |
| ed25519-dalek、x25519-dalek（curve25519-dalek 5） | 设备签名与密钥协商 | BSD-3-Clause | Rust crate |
| keyring-core 及 apple-native / windows-native / zbus-secret-service-keyring-store | 系统密钥库访问 | MIT OR Apache-2.0 | Rust crate |
| hmac | 配对 MAC | Apache-2.0 OR MIT | Rust crate |
| zeroize | 密钥清零 | Apache-2.0 OR MIT | Rust crate |
| modernc.org/sqlite | 同步服务器存储（纯 Go SQLite） | BSD-3-Clause | Go 模块 |

Rust 与 Go 依赖的完整许可证清单由 `cargo deny check licenses` 与 `go-licenses`（计划）生成。发布时附带 SBOM（CycloneDX）。
