//! Lexora 本地加密与密钥管理。
//!
//! 原则：只组合成熟、经过审计的 RustCrypto 实现
//! （`chacha20poly1305`、`hkdf`、`argon2`），不自行设计任何密码学算法；
//! 密钥类型离开作用域清零，`Debug` 不输出密钥内容。

mod error;
mod hex;
mod key;

pub mod aead;
pub mod kdf;
pub mod keystore;
pub mod passphrase;
pub mod wrap;

pub use error::CryptoError;
pub use key::{random_bytes, SecretKey, KEY_LEN};
pub use keystore::{KeyStore, MemoryKeyStore, PassphraseFileStore};
pub use passphrase::{KdfParams, Passphrase};
pub use wrap::WrappedKey;

#[cfg(windows)]
mod dpapi;
#[cfg(windows)]
pub use dpapi::DpapiKeyStore;
