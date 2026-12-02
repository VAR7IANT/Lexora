use core::fmt;
use core::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::DictError;

macro_rules! id16 {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
        pub struct $name(pub [u8; 16]);

        impl $name {
            pub const fn from_bytes(b: [u8; 16]) -> Self {
                Self(b)
            }
            pub const fn as_bytes(&self) -> &[u8; 16] {
                &self.0
            }
            pub fn to_hex(&self) -> String {
                let mut s = String::with_capacity(32);
                for b in self.0 {
                    s.push_str(&format!("{b:02x}"));
                }
                s
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.to_hex())
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.to_hex())
            }
        }

        impl FromStr for $name {
            type Err = DictError;
            fn from_str(s: &str) -> Result<Self, DictError> {
                if s.len() != 32 || !s.is_ascii() {
                    return Err(DictError::BadId);
                }
                let mut out = [0u8; 16];
                for (i, chunk) in s.as_bytes().chunks(2).enumerate() {
                    let pair = core::str::from_utf8(chunk).map_err(|_| DictError::BadId)?;
                    out[i] = u8::from_str_radix(pair, 16).map_err(|_| DictError::BadId)?;
                }
                Ok(Self(out))
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(&self.to_hex())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                s.parse().map_err(serde::de::Error::custom)
            }
        }
    };
}

id16!(
    /// 设备 ID：`SHA-256("lexora/device-id/v1" ‖ 签名公钥)` 前 16 字节（见同步协议 §3）。
    DeviceId
);
id16!(
    /// 词条 ID：由 `(kind, code, text)` 确定性派生，见 [`crate::Entry::compute_id`]。
    EntryId
);
id16!(
    /// 分类 ID：用户分类为随机 16 字节，预设分类为固定值。
    CategoryId
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip() {
        let id = DeviceId::from_bytes([0xab; 16]);
        let s = id.to_string();
        assert_eq!(s.len(), 32);
        assert_eq!(s.parse::<DeviceId>().unwrap(), id);
        assert!("xyz".parse::<DeviceId>().is_err());
        assert!("zz".repeat(16).parse::<DeviceId>().is_err());
    }

    #[test]
    fn serde_as_hex_string() {
        let id = EntryId::from_bytes([1; 16]);
        let j = serde_json::to_string(&id).unwrap();
        assert_eq!(j, format!("\"{}\"", "01".repeat(16)));
        assert_eq!(serde_json::from_str::<EntryId>(&j).unwrap(), id);
    }
}
