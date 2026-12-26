//! 宿主服务层：`__zenithHostInvoke` 各通道的 Rust 实现。
//!
//! 通道按名字分发到对应模块；[`router::HostRouter`] 汇总除 `lx_window`
//! 之外的所有宿主通道：
//!
//! - [`http`]：`lx_http` / `fetch_host`；
//! - [`crypto`]：`lx_crypto` / `lx_zlib`；
//! - [`worker`]：`worker_main`；
//! - [`user_api`]：`lx_user_api`；
//! - [`audio`]：`lx_audio`；
//! - [`image`]：远程图片下载；
//! - [`state`]：`lx_state` 状态快照持久化；
//! - [`clipboard`]：`lx_clipboard` 系统剪贴板桥。

pub mod audio;
pub mod clipboard;
pub mod crypto;
pub mod http;
pub mod image;
pub mod router;
pub mod state;
pub mod user_api;
pub mod video;
pub mod worker;
pub mod worker_s2t;
