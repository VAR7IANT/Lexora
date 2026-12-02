# ADR-0003：密码学原语与库

## 决定
| 用途 | 选择 | 库（Rust） | Go 服务器 |
| --- | --- | --- | --- |
| AEAD | XChaCha20-Poly1305 | `chacha20poly1305` | 服务器不解密，不需要 |
| KDF | HKDF-SHA256 | `hkdf` + `sha2` | — |
| 口令 KDF | Argon2id | `argon2` | 管理员口令哈希：`golang.org/x/crypto/argon2` |
| 密钥协商 | X25519 | `x25519-dalek` | — |
| 签名 | Ed25519 | `ed25519-dalek`（启用严格验证 `verify_strict`） | `crypto/ed25519`（验证设备签名） |
| 随机数 | OS CSPRNG | `getrandom` / `rand_core::OsRng` | `crypto/rand` |
| 密钥清零 | — | `zeroize` | — |

所有密码学调用集中在 `core/crypto`，其他 crate 不直接依赖底层密码学库。

## 选择 XChaCha20-Poly1305 而非 AES-256-GCM
- 24 字节 nonce 可安全使用随机值，不需要跨设备的 nonce 计数器协调（多设备同步场景下计数器极易出错）。
- 在没有 AES 硬件指令的 ARM 设备上，ChaCha20 软件实现仍然是常数时间且较快。
- AES-256-GCM 在有硬件加速的平台上同样安全；若未来因合规需要切换，可通过协议版本号升级。

## 备选方案
- **libsodium（sodiumoxide）**：成熟，但 Rust 绑定已停止维护。
- **ring**：质量高，但不提供 XChaCha20 与 Argon2。
- **OpenSSL**：体积大、配置面广，平台差异多。

## 后果
- 依赖 RustCrypto 与 dalek 的维护与审计状态；CI 中 `cargo audit` / `cargo deny` 持续检查公告。
