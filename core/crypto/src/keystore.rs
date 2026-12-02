//! 密钥存储抽象。正式客户端由各平台实现（DPAPI、Keychain、Android Keystore、
//! Secret Service，见模块 8）；本 crate 提供内存实现（测试用）与口令封装文件
//! 实现（无系统安全存储时的后备）。

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::passphrase::{KdfParams, Passphrase};
use crate::wrap::{self, WrappedKey};
use crate::{kdf, CryptoError, SecretKey};

/// 本地根密钥在密钥存储中的名称。
pub const LOCAL_ROOT: &str = "local-root";

/// 密钥存储。实现必须保证密钥不以明文落盘。
pub trait KeyStore: Send + Sync {
    fn load(&self, name: &str) -> Result<Option<SecretKey>, CryptoError>;
    fn store(&self, name: &str, key: &SecretKey) -> Result<(), CryptoError>;
    /// 原子地“不存在才写入”，返回最终保存的密钥（可能是其他调用方先写入的）。
    /// 并发初始化时所有调用方都得到同一把密钥。
    fn store_if_absent(&self, name: &str, key: &SecretKey) -> Result<SecretKey, CryptoError>;
    fn delete(&self, name: &str) -> Result<(), CryptoError>;
}

/// 名称只允许小写字母、数字、`-`，防止路径穿越与注入。
pub fn validate_name(name: &str) -> Result<(), CryptoError> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(CryptoError::KeyStore("密钥名称不合法".into()))
    }
}

/// 读取本地根密钥；不存在则生成并保存。
pub fn load_or_create_local_root(store: &dyn KeyStore) -> Result<SecretKey, CryptoError> {
    if let Some(k) = store.load(LOCAL_ROOT)? {
        return Ok(k);
    }
    store.store_if_absent(LOCAL_ROOT, &SecretKey::generate()?)
}

/// 由本地根密钥派生数据库记录加密密钥。
pub fn records_key(root: &SecretKey) -> Result<SecretKey, CryptoError> {
    kdf::derive(root, b"", kdf::info::LOCAL_RECORDS)
}

/// 内存密钥存储，只用于测试。
#[derive(Default)]
pub struct MemoryKeyStore {
    keys: Mutex<HashMap<String, SecretKey>>,
}

impl fmt::Debug for MemoryKeyStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemoryKeyStore(..)")
    }
}

impl MemoryKeyStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, HashMap<String, SecretKey>>, CryptoError> {
        self.keys
            .lock()
            .map_err(|_| CryptoError::KeyStore("锁已损坏".into()))
    }
}

impl KeyStore for MemoryKeyStore {
    fn load(&self, name: &str) -> Result<Option<SecretKey>, CryptoError> {
        validate_name(name)?;
        Ok(self.lock()?.get(name).cloned())
    }

    fn store(&self, name: &str, key: &SecretKey) -> Result<(), CryptoError> {
        validate_name(name)?;
        self.lock()?.insert(name.to_owned(), key.clone());
        Ok(())
    }

    fn store_if_absent(&self, name: &str, key: &SecretKey) -> Result<SecretKey, CryptoError> {
        validate_name(name)?;
        Ok(self
            .lock()?
            .entry(name.to_owned())
            .or_insert_with(|| key.clone())
            .clone())
    }

    fn delete(&self, name: &str) -> Result<(), CryptoError> {
        validate_name(name)?;
        self.lock()?.remove(name);
        Ok(())
    }
}

/// 口令封装文件存储：每把密钥用口令经 Argon2id 封装后写入
/// `<dir>/<name>.lexkey`。写入先写临时文件再原子替换；Unix 上权限为 0600。
pub struct PassphraseFileStore {
    dir: PathBuf,
    pass: Passphrase,
    params: KdfParams,
}

impl fmt::Debug for PassphraseFileStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PassphraseFileStore")
            .field("dir", &self.dir)
            .field("params", &self.params)
            .finish_non_exhaustive()
    }
}

impl PassphraseFileStore {
    /// 使用推荐参数。
    pub fn new(dir: impl Into<PathBuf>, pass: Passphrase) -> Self {
        Self {
            dir: dir.into(),
            pass,
            params: KdfParams::RECOMMENDED,
        }
    }

    /// 指定参数。参数不达最低强度时只能用于测试。
    #[doc(hidden)]
    pub fn with_params(dir: impl Into<PathBuf>, pass: Passphrase, params: KdfParams) -> Self {
        Self {
            dir: dir.into(),
            pass,
            params,
        }
    }

    fn path(&self, name: &str) -> Result<PathBuf, CryptoError> {
        validate_name(name)?;
        Ok(self.dir.join(format!("{name}.lexkey")))
    }
}

fn io_err(e: std::io::Error) -> CryptoError {
    CryptoError::KeyStore(format!("文件操作失败：{}", e.kind()))
}

/// 写入同目录下唯一命名的临时文件（权限 0600，已 fsync），返回其路径。
fn write_tmp(path: &Path, data: &[u8]) -> Result<PathBuf, CryptoError> {
    let dir = path.parent().ok_or(CryptoError::Malformed)?;
    fs::create_dir_all(dir).map_err(io_err)?;
    let suffix = crate::hex::encode(&crate::random_bytes::<8>()?);
    let tmp = path.with_extension(format!("lexkey.{suffix}.tmp"));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp).map_err(io_err)?;
    f.write_all(data).map_err(io_err)?;
    f.sync_all().map_err(io_err)?;
    Ok(tmp)
}

fn write_private(path: &Path, data: &[u8]) -> Result<(), CryptoError> {
    let tmp = write_tmp(path, data)?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        io_err(e)
    })
}

/// 只在目标不存在时发布：用硬链接实现原子的“不存在才创建”（跨进程有效），
/// 目标文件一旦出现就是完整内容。返回 false 表示已存在。
fn publish_if_absent(path: &Path, data: &[u8]) -> Result<bool, CryptoError> {
    let tmp = write_tmp(path, data)?;
    let r = fs::hard_link(&tmp, path);
    let _ = fs::remove_file(&tmp);
    match r {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(io_err(e)),
    }
}

impl KeyStore for PassphraseFileStore {
    fn load(&self, name: &str) -> Result<Option<SecretKey>, CryptoError> {
        let path = self.path(name)?;
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_err(e)),
        };
        let w = WrappedKey::from_json(&text)?;
        w.unwrap_with_passphrase(&self.pass, name).map(Some)
    }

    fn store(&self, name: &str, key: &SecretKey) -> Result<(), CryptoError> {
        let path = self.path(name)?;
        let w = wrap::wrap_passphrase_unchecked(&self.pass, key, name, self.params)?;
        write_private(&path, w.to_json()?.as_bytes())
    }

    fn store_if_absent(&self, name: &str, key: &SecretKey) -> Result<SecretKey, CryptoError> {
        let path = self.path(name)?;
        let w = wrap::wrap_passphrase_unchecked(&self.pass, key, name, self.params)?;
        if publish_if_absent(&path, w.to_json()?.as_bytes())? {
            return Ok(key.clone());
        }
        self.load(name)?
            .ok_or_else(|| CryptoError::KeyStore("密钥文件不可读".into()))
    }

    fn delete(&self, name: &str) -> Result<(), CryptoError> {
        match fs::remove_file(self.path(name)?) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_err(e)),
        }
    }
}
