//! DMA-BUF 导出端：用 GBM 分配 8bit ARGB8888 buffer 并导出 fd。
//!
//! 负责分配 buffer 并给出跨 API 导入所需的几何信息（fd / stride /
//! offset / fourcc / modifier）。使用 LINEAR modifier 以兼容 Vulkan 导入。

use std::os::fd::OwnedFd;

use gbm::{BufferObjectFlags, Device as GbmDevice, Format, Modifier};

/// DRM fourcc：`DRM_FORMAT_ARGB8888`（内存字节序 B,G,R,A）。
pub const FOURCC_AR24: u32 = u32::from_le_bytes(*b"AR24");
/// DRM fourcc：`DRM_FORMAT_ABGR8888`（保留常量，当前只用 AR24）。
pub const FOURCC_AB24: u32 = u32::from_le_bytes(*b"AB24");

/// 一块可跨 API 共享的 DMA-BUF。
#[derive(Debug)]
pub struct DmaBufSlice {
    /// GBM BO（持有底层 dmabuf）。
    bo: gbm::BufferObject<OwnedFd>,
    width: u32,
    height: u32,
    stride: u32,
    fourcc: u32,
    modifier: u64,
    /// BO 身份键（分配时捕获的底层 fd 数值 + 尺寸），供下游缓存判同。
    identity: u64,
}

impl DmaBufSlice {
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn stride(&self) -> u32 {
        self.stride
    }
    pub fn offset(&self) -> u32 {
        0
    }
    pub fn fourcc(&self) -> u32 {
        self.fourcc
    }
    pub fn modifier(&self) -> u64 {
        self.modifier
    }
    /// BO 身份键：同一块显存在其生命周期内稳定，用于下游缓存复用判同。
    pub fn identity(&self) -> u64 {
        self.identity
    }

    /// 取一份 fd 交给 Vulkan 导入（fd 已 dup，成功后由 Vulkan 接管）。
    pub fn dup_fd(&self) -> std::io::Result<OwnedFd> {
        self.bo.fd().map_err(|e| {
            std::io::Error::new(std::io::ErrorKind::Other, format!("gbm bo fd: {e:?}"))
        })
    }

    /// CPU 映射并填充像素（闭包收到 `(字节切片, stride)`）。
    ///
    /// 失败返回 `Err`（调用方可选择忽略或上抛）。
    pub fn fill_rgba(&mut self, f: impl FnOnce(&mut [u8], usize)) -> Result<(), String> {
        let w = self.width;
        let h = self.height;
        self.bo
            .map_mut(0, 0, w, h, |mapped| {
                let stride = mapped.stride() as usize;
                f(mapped.buffer_mut(), stride);
            })
            .map(|_| ())
            .map_err(|e| format!("gbm bo map_mut 失败：{e:?}"))
    }
}

/// GBM 分配器：打开 DRM render node，分配线性 ARGB8888 buffer。
pub struct GbmAllocator {
    device: GbmDevice<OwnedFd>,
}

impl GbmAllocator {
    /// 打开 `/dev/dri/renderD128`（或指定路径）创建 GBM device。
    pub fn open(path: &str) -> Result<Self, String> {
        let owned: OwnedFd = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|e| format!("打开 {path} 失败：{e}"))?
            .into();
        let device = GbmDevice::new(owned).map_err(|e| format!("gbm 创建 device 失败：{e}"))?;
        Ok(Self { device })
    }

    /// 自动探测 render node（优先 renderD128）。
    pub fn open_default() -> Result<Self, String> {
        Self::open("/dev/dri/renderD128")
    }

    /// 分配一张线性 ARGB8888 buffer（供 GL 渲染 + Vulkan 导入）。
    pub fn allocate(&self, width: u32, height: u32) -> Result<DmaBufSlice, String> {
        let linear = Modifier::from(0u64); // DRM_FORMAT_MOD_LINEAR
        // 部分驱动对 usage flags 组合挑剔：逐一尝试。
        let flag_sets = [
            BufferObjectFlags::RENDERING,
            BufferObjectFlags::RENDERING | BufferObjectFlags::LINEAR,
            BufferObjectFlags::SCANOUT,
            BufferObjectFlags::empty(),
        ];
        let mut last = String::new();
        let mut bo = None;
        for flags in flag_sets {
            match self.device.create_buffer_object_with_modifiers2(
                width,
                height,
                Format::Argb8888,
                std::iter::once(linear),
                flags,
            ) {
                Ok(candidate) => {
                    bo = Some(candidate);
                    break;
                }
                Err(e) => last = format!("{e}"),
            }
        }
        let bo = bo.ok_or_else(|| format!("gbm 分配 BO 失败（所有 flags 组合）：{last}"))?;
        let stride = bo.stride();
        let modifier = bo.modifier().into();
        // BO 身份键：进程内单调递增序号（全局唯一、稳定），供下游缓存判同。
        // 不用 fd 数值（dup_fd 会得到新号且会回收）。
        static BO_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let identity = BO_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(DmaBufSlice {
            bo,
            width,
            height,
            stride,
            fourcc: FOURCC_AR24,
            modifier,
            identity,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fourcc_constants_are_little_endian() {
        assert_eq!(FOURCC_AR24, u32::from_le_bytes(*b"AR24"));
        assert_eq!(FOURCC_AB24, u32::from_le_bytes(*b"AB24"));
    }
}
