//! Current-user Windows DPAPI key storage. Only authenticated, wrapped bytes
//! reach the filesystem. The platform must provide its private profile path.
#![allow(unsafe_code)]

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use tempfile::NamedTempFile;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};
use zeroize::Zeroize;

use crate::keystore::{validate_name, KeyStore};
use crate::{CryptoError, SecretKey};

const MAX_BLOB_BYTES: usize = 16 * 1024;
const ENTROPY_DOMAIN: &[u8] = b"lexora/dpapi-key/v1\0";

/// Key store backed by current-user Windows Data Protection API.
/// The platform supplies an application-owned directory under the user's profile.
pub struct DpapiKeyStore {
    directory: PathBuf,
}

impl fmt::Debug for DpapiKeyStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DpapiKeyStore(..)")
    }
}

impl DpapiKeyStore {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    fn path(&self, name: &str) -> Result<PathBuf, CryptoError> {
        validate_name(name)?;
        Ok(self.directory.join(format!("{name}.dpapi")))
    }

    fn temporary(&self, name: &str, key: &SecretKey) -> Result<NamedTempFile, CryptoError> {
        let wrapped = protect(name, key)?;
        fs::create_dir_all(&self.directory).map_err(io_error)?;
        let mut temporary = NamedTempFile::new_in(&self.directory).map_err(io_error)?;
        temporary.write_all(&wrapped).map_err(io_error)?;
        temporary.as_file().sync_all().map_err(io_error)?;
        Ok(temporary)
    }
}

impl KeyStore for DpapiKeyStore {
    fn load(&self, name: &str) -> Result<Option<SecretKey>, CryptoError> {
        let path = self.path(name)?;
        let Some(bytes) = read_blob(&path)? else {
            return Ok(None);
        };
        unprotect(name, &bytes).map(Some)
    }

    fn store(&self, name: &str, key: &SecretKey) -> Result<(), CryptoError> {
        let path = self.path(name)?;
        self.temporary(name, key)?
            .persist(path)
            .map_err(|error| io_error(error.error))?;
        Ok(())
    }

    fn store_if_absent(&self, name: &str, key: &SecretKey) -> Result<SecretKey, CryptoError> {
        let path = self.path(name)?;
        let temporary = self.temporary(name, key)?;
        // Same-volume atomic publication. A concurrent initializer must return
        // the key that reached the destination first.
        match fs::hard_link(temporary.path(), path) {
            Ok(()) => Ok(key.clone()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => self
                .load(name)?
                .ok_or_else(|| CryptoError::KeyStore("DPAPI 密钥在初始化期间被删除".into())),
            Err(error) => Err(io_error(error)),
        }
    }

    fn delete(&self, name: &str) -> Result<(), CryptoError> {
        match fs::remove_file(self.path(name)?) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_error(error)),
        }
    }
}

fn io_error(error: io::Error) -> CryptoError {
    CryptoError::KeyStore(format!("DPAPI 文件操作失败（{}）", error.kind()))
}

fn read_blob(path: &Path) -> Result<Option<Vec<u8>>, CryptoError> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(error)),
    };
    let metadata = file.metadata().map_err(io_error)?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(CryptoError::Malformed);
    }
    let mut bytes = Vec::new();
    file.take(MAX_BLOB_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.is_empty() || bytes.len() > MAX_BLOB_BYTES {
        return Err(CryptoError::Malformed);
    }
    Ok(Some(bytes))
}

fn input(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    }
}

struct DpapiBlob(CRYPT_INTEGER_BLOB);

impl DpapiBlob {
    fn empty() -> Self {
        Self(CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: null_mut(),
        })
    }

    fn bytes(&self) -> Result<&[u8], CryptoError> {
        if self.0.pbData.is_null() || self.0.cbData as usize > MAX_BLOB_BYTES {
            return Err(CryptoError::Malformed);
        }
        // SAFETY: Windows owns the allocation until this wrapper is dropped.
        Ok(unsafe { std::slice::from_raw_parts(self.0.pbData, self.0.cbData as usize) })
    }
}

impl Drop for DpapiBlob {
    fn drop(&mut self) {
        if !self.0.pbData.is_null() {
            // SAFETY: DPAPI provides a LocalFree-compatible allocation with the
            // stated length. This wrapper has exclusive access until freeing it.
            unsafe {
                std::slice::from_raw_parts_mut(self.0.pbData, self.0.cbData as usize).zeroize();
                LocalFree(self.0.pbData.cast());
            }
        }
    }
}

fn entropy(name: &str) -> Vec<u8> {
    [ENTROPY_DOMAIN, name.as_bytes()].concat()
}

fn protect(name: &str, key: &SecretKey) -> Result<Vec<u8>, CryptoError> {
    let entropy = entropy(name);
    let mut result = DpapiBlob::empty();
    // SAFETY: The input slices remain live throughout the call, and Windows
    // allocates and returns the only owning pointer in result.
    let ok = unsafe {
        CryptProtectData(
            &input(key.expose()),
            null(),
            &input(&entropy),
            null(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut result.0,
        )
    };
    if ok == 0 {
        return Err(CryptoError::KeyStore("Windows DPAPI 加密失败".into()));
    }
    Ok(result.bytes()?.to_vec())
}

fn unprotect(name: &str, bytes: &[u8]) -> Result<SecretKey, CryptoError> {
    let entropy = entropy(name);
    let mut result = DpapiBlob::empty();
    // SAFETY: The input ranges are bounded and live; result owns the allocation.
    let ok = unsafe {
        CryptUnprotectData(
            &input(bytes),
            null_mut(),
            &input(&entropy),
            null(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut result.0,
        )
    };
    if ok == 0 {
        return Err(CryptoError::KeyStore("Windows DPAPI 解密失败".into()));
    }
    SecretKey::from_slice(result.bytes()?)
}
