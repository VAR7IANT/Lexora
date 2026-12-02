//! 系统密钥库适配（模块 8）。
//!
//! 把 `lexora_crypto::KeyStore` 接到各平台的安全存储上：
//! macOS 用 Keychain，iOS 用数据保护钥匙串，Windows 用凭据管理器（DPAPI 保护），
//! Linux / BSD 用 Secret Service（GNOME Keyring、KWallet 等）。
//! 底层全部交给成熟的 keyring 生态库，本 crate 不含 unsafe 代码。
//!
//! Android 的 Keystore 需要 JNI 上下文，由 Android 客户端在 Kotlin 侧实现并通过
//! FFI 提供；没有可用系统密钥库时，调用方应退回 `lexora_crypto::PassphraseFileStore`。
//!
//! 只保存 Lexora 自己生成的 32 字节密钥，从不读写其他应用的凭据。

use std::fmt;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use keyring_core::{CredentialStore, Entry, Error as KrError};
use lexora_crypto::keystore::{validate_name, KeyStore};
use lexora_crypto::{CryptoError, SecretKey};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// 默认服务名前缀：系统密钥库中所有 Lexora 条目都挂在“前缀.目录哈希”下。
pub const DEFAULT_SERVICE: &str = "dev.lexora.keys";

/// 进程间互斥文件名，保证 `store_if_absent` 跨进程原子。
const LOCK_FILE: &str = "keystore.lock";

fn err(context: &str, e: KrError) -> CryptoError {
    // 只带错误类别，不带底层可能含有的条目内容。
    let kind = match e {
        KrError::NoStorageAccess(_) => "无法访问系统密钥库",
        KrError::PlatformFailure(_) => "系统密钥库调用失败",
        KrError::NoDefaultStore => "没有可用的系统密钥库",
        KrError::BadEncoding(_) | KrError::BadDataFormat(..) => "条目格式不符",
        _ => "系统密钥库错误",
    };
    CryptoError::KeyStore(format!("{context}：{kind}"))
}

#[cfg(target_os = "macos")]
fn native() -> Result<Arc<CredentialStore>, KrError> {
    Ok(apple_native_keyring_store::keychain::Store::new()?)
}

#[cfg(target_os = "ios")]
fn native() -> Result<Arc<CredentialStore>, KrError> {
    Ok(apple_native_keyring_store::protected::Store::new()?)
}

#[cfg(target_os = "windows")]
fn native() -> Result<Arc<CredentialStore>, KrError> {
    Ok(windows_native_keyring_store::Store::new()?)
}

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn native() -> Result<Arc<CredentialStore>, KrError> {
    Ok(zbus_secret_service_keyring_store::Store::new()?)
}

#[cfg(any(target_os = "android", not(any(unix, windows))))]
fn native() -> Result<Arc<CredentialStore>, KrError> {
    Err(KrError::NoDefaultStore)
}

/// 当前平台的系统凭据存储。不可用时（例如 Linux 上没有运行 Secret Service）返回错误，
/// 调用方据此退回口令封装文件存储。
pub fn platform_store() -> Result<Arc<CredentialStore>, CryptoError> {
    native().map_err(|e| err("打开系统密钥库", e))
}

/// 基于系统凭据存储的 `KeyStore`。
pub struct OsKeyStore {
    store: Arc<CredentialStore>,
    service: String,
    lock_path: PathBuf,
    local: Mutex<()>,
}

impl fmt::Debug for OsKeyStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsKeyStore")
            .field("service", &self.service)
            .finish_non_exhaustive()
    }
}

impl OsKeyStore {
    /// 打开当前平台的系统密钥库。`state_dir` 是 Lexora 的本地数据目录，
    /// 只用来放一个空的互斥文件。
    pub fn open(state_dir: &Path) -> Result<Self, CryptoError> {
        Self::with_store(platform_store()?, DEFAULT_SERVICE, state_dir)
    }

    /// 指定底层存储与服务名（测试与多配置文件场景）。
    ///
    /// 系统密钥库中的命名空间 = 服务名 + 状态目录规范路径的哈希，互斥文件也放在
    /// 该目录下，因此“同一命名空间”与“同一把锁”一一对应：不同数据目录各有独立密钥，
    /// 同一数据目录的多个进程共享同一把锁。
    pub fn with_store(
        store: Arc<CredentialStore>,
        service: &str,
        state_dir: &Path,
    ) -> Result<Self, CryptoError> {
        let ok = !service.is_empty()
            && service.len() <= 64
            && service
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
        if !ok {
            return Err(CryptoError::KeyStore("服务名不合法".into()));
        }
        let dir = std::fs::canonicalize(state_dir)
            .map_err(|e| CryptoError::KeyStore(format!("状态目录不可用：{}", e.kind())))?;
        let digest = Sha256::digest(dir.as_os_str().as_encoded_bytes());
        let tag: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
        Ok(Self {
            store,
            service: format!("{service}.{tag}"),
            lock_path: dir.join(LOCK_FILE),
            local: Mutex::new(()),
        })
    }

    /// 系统密钥库中实际使用的服务名（含目录哈希），用于诊断。
    pub fn namespace(&self) -> &str {
        &self.service
    }

    fn entry(&self, name: &str) -> Result<Entry, CryptoError> {
        validate_name(name)?;
        Entry::new_in_store(&self.store, &self.service, name).map_err(|e| err("创建条目", e))
    }

    fn read(&self, name: &str) -> Result<Option<SecretKey>, CryptoError> {
        match self.entry(name)?.get_secret() {
            Ok(v) => {
                let v = Zeroizing::new(v);
                SecretKey::from_slice(&v).map(Some)
            }
            Err(KrError::NoEntry) => Ok(None),
            Err(e) => Err(err("读取密钥", e)),
        }
    }

    fn write(&self, name: &str, key: &SecretKey) -> Result<(), CryptoError> {
        self.entry(name)?
            .set_secret(key.expose())
            .map_err(|e| err("保存密钥", e))
    }

    /// 进程内互斥 + 进程间文件锁，覆盖“读—判断—写”整段。
    fn exclusive<T>(&self, f: impl FnOnce() -> Result<T, CryptoError>) -> Result<T, CryptoError> {
        let _g = self
            .local
            .lock()
            .map_err(|_| CryptoError::KeyStore("锁已损坏".into()))?;
        let file: File = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&self.lock_path)
            .map_err(|e| CryptoError::KeyStore(format!("打开锁文件失败：{}", e.kind())))?;
        file.lock()
            .map_err(|e| CryptoError::KeyStore(format!("加锁失败：{}", e.kind())))?;
        let r = f();
        let _ = file.unlock();
        r
    }
}

impl KeyStore for OsKeyStore {
    fn load(&self, name: &str) -> Result<Option<SecretKey>, CryptoError> {
        self.read(name)
    }

    fn store(&self, name: &str, key: &SecretKey) -> Result<(), CryptoError> {
        self.exclusive(|| self.write(name, key))
    }

    fn store_if_absent(&self, name: &str, key: &SecretKey) -> Result<SecretKey, CryptoError> {
        self.exclusive(|| {
            if let Some(k) = self.read(name)? {
                return Ok(k);
            }
            self.write(name, key)?;
            Ok(key.clone())
        })
    }

    fn delete(&self, name: &str) -> Result<(), CryptoError> {
        self.exclusive(|| match self.entry(name)?.delete_credential() {
            Ok(()) | Err(KrError::NoEntry) => Ok(()),
            Err(e) => Err(err("删除密钥", e)),
        })
    }
}
