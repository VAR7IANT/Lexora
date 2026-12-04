//! Lexora 同步代理（docs/architecture.md「同步代理」）。
//!
//! 这是唯一允许联网的组件：输入法进程与 `core/*` 不链接任何网络代码。代理与自托管
//! 同步服务器（`server/`）通信，只传输设备日志（公开数据与签名）、封装后的纪元密钥
//! 与加密信封；明文只在本进程内存中解密后合并进本地词库。
//!
//! - [`api`]：LXS v1 HTTP 接口的类型化客户端；
//! - [`agent`]：账户创建、同步、回滚与冻结检测、恢复、撤销与纪元轮换；
//! - [`pairing`]：二维码（MAC）与 SAS（带承诺）设备配对。

pub mod agent;
pub mod api;
mod error;
pub mod pairing;
pub mod transport;

pub use agent::{AgentState, SyncAgent, SyncReport};
pub use api::{ApiClient, Origin};
pub use error::{AgentError, Result};
pub use transport::{HttpTransport, Request, Response, Transport};
