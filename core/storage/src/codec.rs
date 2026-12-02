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
