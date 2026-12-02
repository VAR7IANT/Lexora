//! Lexora 多端同步协议 LXS v1（docs/sync-protocol.md）。
//!
//! 只组合成熟原语：Ed25519、X25519（dalek）、XChaCha20-Poly1305、HKDF、HMAC-SHA256
//! （RustCrypto），不发明新的密码学构造。服务器只看到信封密文与元数据。

mod error;

mod hexser;

pub mod auth;
pub mod devicelog;
pub mod envelope;
pub mod epoch;
pub mod identity;
pub mod pairing;
pub mod payload;
pub mod recovery;
pub mod replica;

pub use error::SyncError;
pub use identity::{AccountId, DeviceId, DeviceIdentity, DevicePublic};
