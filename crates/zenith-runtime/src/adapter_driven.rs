//! 出站适配器层：实现 [`crate::ports`] 中定义的外部能力接口。
//!
//! 负责接触外部环境（内嵌资产、磁盘、GPU），不反向依赖 [`crate::adapter_driving`]。
//!
//! - [`assets`]：`AssetStore` 实现（内嵌 [`MemoryAssetStore`] / 磁盘 [`DiskAssetStore`]）；
//! - [`render`]：WebRender GPU 渲染后端 [`GpuBackend`]。

pub mod assets;
pub mod render;

pub use assets::{DiskAssetStore, MemoryAssetStore};
pub use render::GpuBackend;
