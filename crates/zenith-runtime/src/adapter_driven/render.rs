//! GPU 渲染后端门面。
//!
//! 底层实现位于 [`crate::webrender`]；这里提供稳定的公开名称和构造入口，
//! 让宿主无需依赖 WebRender 内部细节。

pub use crate::webrender::{WebRenderBackend as GpuBackend, WebRenderError, WebRenderOptions};

/// 用 GL 函数表与输出尺寸创建 GPU 后端。
pub fn new_gpu_backend(
    gl: std::rc::Rc<dyn gleam::gl::Gl>,
    output: crate::ports::OutputInfo,
) -> Result<GpuBackend, WebRenderError> {
    GpuBackend::new(gl, output)
}
