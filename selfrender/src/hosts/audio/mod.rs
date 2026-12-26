//! 宿主音频引擎：解码、播放状态机与输出。
//!
//! - [`decode`]：Symphonia 纯 Rust 解码与重采样；
//! - [`source`]：`http(s)` / `file://` 音频源解析；
//! - [`host`]：`lx_audio` 控制面与 PulseAudio 输出。

pub mod decode;
pub mod host;
pub mod source;
