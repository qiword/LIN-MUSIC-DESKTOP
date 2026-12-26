//! WebRender(8bit) → DMA-BUF → wgpu(10bit) 跨 API 零拷贝合成。
//!
//! wgpu 安全 API 不支持从 DMA-BUF fd 创建纹理，因此下沉到 wgpu-core/hal，
//! 用 `VK_EXT_external_memory_dma_buf` 导入为 VkImage，再用
//! `create_texture_from_hal` 提升回安全的 `wgpu::Texture`。
//!
//! 数据流：
//! ```text
//! GL/WebRender 8bit ARGB8888 → GBM BO → DMA-BUF fd
//!   → wgpu-hal texture_from_dmabuf_fd → wgpu::Texture (Rgba8UnormSrgb)
//!   → 10bit Rgb10a2Unorm 合成 → readback / present
//! ```
//!
//! 本模块全部 `#![allow(unsafe_code)]`：底层 Vulkan/external memory 不可避免。

#![allow(unsafe_code)]

pub mod compose;
pub mod dmabuf;
pub mod gl_target;
pub mod present;

pub use compose::{
    ComposeError, HDR_PEAK_NITS, Offscreen, OutputMode, WgpuCompositor,
    decode_linear_rgba16f_to_srgb8, decode_rgba16f_to_rgba8, f16_to_f32,
};
pub use dmabuf::{DmaBufSlice, GbmAllocator};
pub use gl_target::GlDmaBufTarget;
pub use present::WgpuPresenter;
