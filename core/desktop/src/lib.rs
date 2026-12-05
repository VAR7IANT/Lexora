//! Offline composition for OS input-method adapters. The C ABI is available
//! with the `native` feature and is specified in `include/lexora.h`.

#[cfg(feature = "native")]
mod abi;
#[cfg(any(feature = "native", test))]
mod english;
#[cfg(any(feature = "native", test))]
mod learning;
#[cfg(feature = "native")]
mod session;

#[cfg(feature = "native")]
pub use abi::*;
