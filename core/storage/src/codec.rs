use crate::StorageError;

/// 记录类型，同时作为 AEAD 关联数据的一部分，防止记录被互换。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RecordKind {
    Entry,
    Category,
    Setting,
    Meta,
}

impl RecordKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Entry => "entry",
            Self::Category => "category",
            Self::Setting => "setting",
            Self::Meta => "meta",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Entry, Self::Category, Self::Setting, Self::Meta]
            .into_iter()
            .find(|k| k.as_str() == s)
    }

    /// 关联数据：`kind ‖ 0x00 ‖ id`。
    pub fn aad(self, id: &[u8]) -> Vec<u8> {
        let mut v = Vec::with_capacity(self.as_str().len() + 1 + id.len());
        v.extend_from_slice(self.as_str().as_bytes());
        v.push(0);
        v.extend_from_slice(id);
        v
    }
}

/// 记录编解码层。加密实现必须把 `kind.aad(id)` 作为关联数据。
pub trait RecordCodec: Send + Sync {
    /// 编码器标识，写入数据库元信息，打开时校验，防止用错编解码器。
    fn id(&self) -> &'static str;
    /// 返回 `(nonce, body)`。
    fn seal(
        &self,
        kind: RecordKind,
        id: &[u8],
        plain: &[u8],
    ) -> Result<(Vec<u8>, Vec<u8>), StorageError>;
    fn open(
        &self,
        kind: RecordKind,
        id: &[u8],
        nonce: &[u8],
        body: &[u8],
    ) -> Result<Vec<u8>, StorageError>;
}

/// 明文编解码器：只用于测试与开发。正式客户端在模块 5 后必须使用加密编解码器。
#[derive(Clone, Copy, Debug, Default)]
pub struct PlainCodec;

impl RecordCodec for PlainCodec {
    fn id(&self) -> &'static str {
        "plain"
    }

    fn seal(
        &self,
        _kind: RecordKind,
        _id: &[u8],
        plain: &[u8],
    ) -> Result<(Vec<u8>, Vec<u8>), StorageError> {
        Ok((Vec::new(), plain.to_vec()))
    }

    fn open(
        &self,
        _kind: RecordKind,
        _id: &[u8],
        _nonce: &[u8],
        body: &[u8],
    ) -> Result<Vec<u8>, StorageError> {
        Ok(body.to_vec())
    }
}

/// 正式编解码器：XChaCha20-Poly1305（经 `lexora-crypto` 调用 `chacha20poly1305`），
/// 每条记录随机 24 字节 nonce，AAD = `kind ‖ 0x00 ‖ id`，防止记录被调换或改类型。
/// 密钥应由 [`lexora_crypto::keystore::records_key`] 从系统安全存储中的本地根密钥派生。
pub struct XChaChaCodec {
    key: lexora_crypto::SecretKey,
}

impl XChaChaCodec {
    pub const ID: &'static str = "xchacha20poly1305/v1";

    pub fn new(key: lexora_crypto::SecretKey) -> Self {
        Self { key }
    }
}

impl std::fmt::Debug for XChaChaCodec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("XChaChaCodec(..)")
    }
}

impl RecordCodec for XChaChaCodec {
    fn id(&self) -> &'static str {
        Self::ID
    }

    fn seal(
        &self,
        kind: RecordKind,
        id: &[u8],
        plain: &[u8],
    ) -> Result<(Vec<u8>, Vec<u8>), StorageError> {
        let (nonce, body) = lexora_crypto::aead::seal(&self.key, &kind.aad(id), plain)
            .map_err(|_| StorageError::Codec)?;
        Ok((nonce.to_vec(), body))
    }

    fn open(
        &self,
        kind: RecordKind,
        id: &[u8],
        nonce: &[u8],
        body: &[u8],
    ) -> Result<Vec<u8>, StorageError> {
        lexora_crypto::aead::open(&self.key, nonce, &kind.aad(id), body).map_err(|_| {
            StorageError::Corrupt {
                kind: kind.as_str(),
            }
        })
    }
}
