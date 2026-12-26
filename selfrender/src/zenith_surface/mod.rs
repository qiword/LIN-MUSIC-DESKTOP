//! GPU 表面适配：EGL 窗口表面、离屏上下文与 10bit 合成。
//!
//! - [`window`]：[`WindowGl`] — winit Wayland 窗口的 EGL window surface；
//! - [`headless`]：[`HeadlessGl`] / [`write_png`] — 离屏 EGL 上下文（截图/测试）；
//! - [`tenbit`]：[`TenBitGl`] — WebRender 8bit → DMA-BUF → wgpu 10bit → surface。

pub mod headless;
pub mod session;
pub mod tenbit;
pub mod window;

pub use headless::write_png;
pub use session::LxSession;
pub use tenbit::TenBitGl;
pub use window::WindowGl;
