//! WebRender 自渲染后端。
//!
//! 直接把与 Servo 同版本的 `webrender` 作为 GPU 光栅化器：
//!
//! ```text
//! crate::ports::Scene ──▶ DisplayList ──▶ WebRender ──▶ FBO / DMA-BUF
//! ```
//!
//! 不依赖 `servo` 主 crate、不走 C ABI。调用方提供当前 GL 上下文（合成器
//! 自有的 EGL context、winit EGL surface 或离屏上下文），通过 [`gleam::gl::Gl`]
//! 函数表交给本后端。

pub mod display_list;
pub mod external;
mod notifier;
mod renderer;

pub use display_list::{CONTENT_PIPELINE, build_display_list};
pub use external::{ExternalImages, ExternalTexture};
pub use notifier::FrameCount;
pub use renderer::{ExternalRenderTarget, WebRenderBackend, WebRenderError, WebRenderOptions};
