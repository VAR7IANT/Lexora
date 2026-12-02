//! 离线 librime 后端。启用 `native` 后需要已安装的 librime 和可信的预编译方案资源。

#[cfg(feature = "native")]
mod native;

#[cfg(feature = "native")]
pub use native::{RimeEngine, MAX_CANDIDATES, MAX_INPUT_BYTES};
