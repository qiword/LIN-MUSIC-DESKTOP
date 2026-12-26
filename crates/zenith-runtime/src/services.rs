//! 服务层实现内层 `domain` + `ports` 定义的能力。
//!
//! 可依赖 `core` / `domain` / `ports` 与同层服务，但不依赖宿主与适配器
//! （`adapter_*` / `session`）。`crate::ui_engine` 为本层别名。
//!
//! - [`style`]：样式级联与计算；
//! - [`dom`]：DOM 节点兼容门面（实现在 [`crate::domain::document`]）；
//! - [`asset_store`]：`AssetStore` 端口实现（内存 `MemoryAssetStore` / 磁盘
//!   `DiskAssetStore` / 分层 `LayeredAssetStore`）；
//! - [`stylo`]：CSS 解析/级联/计算；
//! - [`layout`]：轻量 block+flex 布局与布局树值；
//! - [`taffy`]：taffy 布局会话与布局入口；
//! - [`text`]：文本整形；
//! - [`glyphs`]：字形/图片 → Scene 层合成；
//! - [`image`]：图片解码、SVG 光栅化、渐变/阴影/圆角贴图；
//! - [`canvas`]：画布 2D（`Canvas2D` 录制器、`rasterize` 软件后端、`json`/`store`、
//!   `canvas` feature 下的 `VelloCanvas`）。

pub mod asset_store;
pub mod canvas;
pub mod dom;
pub mod frame_metrics;
pub mod glyphs;
pub mod image;
pub mod image_sizes;
pub mod inline;
pub mod layout;
pub mod style;
pub mod stylo;
pub mod taffy;
pub mod text;
