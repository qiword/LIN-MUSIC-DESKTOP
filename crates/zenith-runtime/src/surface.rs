//! 窗口表面与 DMA-BUF 提交契约。
//!
//! Wayland 宿主（winit/EGL 或 Smithay 合成器表面）实现 [`RenderSurface`]，
//! 运行时把 WebRender 导出的 DMA-BUF 帧交给它上屏。

use std::fmt;
use std::os::fd::OwnedFd;

/// 表面尺寸与缩放。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceSize {
    /// 物理像素宽。
    pub width: u32,
    /// 物理像素高。
    pub height: u32,
    /// 每逻辑像素的物理像素数。
    pub scale_factor: f64,
}

impl SurfaceSize {
    /// 构造并校验尺寸（宽高非零、缩放为正的有限数）。
    pub fn new(width: u32, height: u32, scale_factor: f64) -> Option<Self> {
        if width > 0 && height > 0 && scale_factor.is_finite() && scale_factor > 0.0 {
            Some(Self {
                width,
                height,
                scale_factor,
            })
        } else {
            None
        }
    }
}

/// 一帧可上屏的 DMA-BUF 描述。
#[derive(Debug)]
pub struct DmaBufFrame {
    /// DMA-BUF 文件描述符（所有权转移给表面）。
    pub fd: OwnedFd,
    /// 可选的显式同步释放栅栏（acquire fence）。
    pub fence: Option<OwnedFd>,
    /// 像素宽。
    pub width: u32,
    /// 像素高。
    pub height: u32,
    /// 行跨度（字节）。
    pub stride: u32,
    /// 平面偏移（字节）。
    pub offset: u32,
    /// DRM fourcc（如 `AR24`）。
    pub fourcc: u32,
    /// DRM modifier。
    pub modifier: u64,
}

impl DmaBufFrame {
    /// 构造一帧描述。
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        fd: OwnedFd,
        width: u32,
        height: u32,
        stride: u32,
        offset: u32,
        fourcc: u32,
        modifier: u64,
    ) -> Self {
        Self {
            fd,
            fence: None,
            width,
            height,
            stride,
            offset,
            fourcc,
            modifier,
        }
    }

    /// 附带 acquire fence。
    pub fn with_fence(mut self, fence: Option<OwnedFd>) -> Self {
        self.fence = fence;
        self
    }
}

/// 表面错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SurfaceError {
    /// 当前表面不支持提交 DMA-BUF。
    Unsupported(String),
    /// 上屏失败。
    PresentFailed(String),
}

impl fmt::Display for SurfaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(what) => write!(f, "表面不支持：{what}"),
            Self::PresentFailed(what) => write!(f, "表面上屏失败：{what}"),
        }
    }
}

impl std::error::Error for SurfaceError {}

/// 自渲染引擎的输出表面。
pub trait RenderSurface {
    /// 当前表面尺寸。
    fn size(&self) -> SurfaceSize;

    /// 提交一帧 DMA-BUF 并上屏。
    fn present(&mut self, frame: DmaBufFrame) -> Result<(), SurfaceError>;
}
