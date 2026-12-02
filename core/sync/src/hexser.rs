//! 定长字节数组的十六进制 serde 编码（设备日志等 JSON 结构使用）。

use serde::{Deserialize, Deserializer, Serializer};

pub fn ser<S: Serializer, const N: usize>(b: &[u8; N], s: S) -> Result<S::Ok, S::Error> {
    let mut out = String::with_capacity(N * 2);
    for x in b {
        out.push_str(&format!("{x:02x}"));
    }
    s.serialize_str(&out)
}

pub fn de<'de, D: Deserializer<'de>, const N: usize>(d: D) -> Result<[u8; N], D::Error> {
    let s = String::deserialize(d)?;
    let bad = || serde::de::Error::custom("十六进制格式错误");
    if s.len() != N * 2
        || !s
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err(bad());
    }
    let mut out = [0u8; N];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).map_err(|_| bad())?;
    }
    Ok(out)
}

/// `Option<[u8; N]>` 的十六进制编码；`None` 编码为缺省字段（配合 `skip_serializing_if`）。
pub mod opt {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn ser<S: Serializer, const N: usize>(
        b: &Option<[u8; N]>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match b {
            Some(b) => super::ser(b, s),
            None => s.serialize_none(),
        }
    }

    pub fn de<'de, D: Deserializer<'de>, const N: usize>(
        d: D,
    ) -> Result<Option<[u8; N]>, D::Error> {
        #[derive(Deserialize)]
        struct W<const M: usize>(#[serde(deserialize_with = "super::de")] [u8; M]);
        Ok(Option::<W<N>>::deserialize(d)?.map(|w| w.0))
    }
}
