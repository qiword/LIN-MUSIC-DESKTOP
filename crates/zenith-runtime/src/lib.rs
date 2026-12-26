#![deny(unsafe_code)]
//! Zenith 自渲染 UI 运行时核心。
//!
//! 负责与图形 API 无关的运行时编排：
//!
//! ```text
//! 内嵌资产 (app://) ──▶ Runtime 状态/脏标记 ──▶ Scene ──▶ RenderBackend
//! ```
//!
//! - [`assets`]：内存资产表与 `app://localhost/` 协议解析；
//! - [`config`]：启动配置与校验；
//! - [`engine`]：脏标记帧调度与 Scene 提交；
//! - [`js_runtime`]：QuickJS（rquickjs）JS 运行时与最小 DOM API；
//! - [`services`]：样式解析/级联/计算、轻量 block+flex 布局、文本整形与字形
//!   光栅化（fontdb + rustybuzz + swash）、字形 → Scene 层合成；`ui_engine` 为别名；
//! - [`surface`]：Wayland DMA-BUF 表面契约；
//! - [`webrender`]：基于 WebRender 的 GPU 光栅化后端（含可插拔外部渲染目标
//!   [`webrender::ExternalRenderTarget`]）；
//! - [`domain::canvas`] / [`services::canvas`]：画布 2D 命令模型与光栅化
//!   （默认 resvg，`canvas` feature 下 Vello/wgpu）；
//! - [`wgpu_compose`]（`wgpu-compose` feature）：WebRender(8bit) → DMA-BUF →
//!   wgpu(10bit) 跨 API 零拷贝合成与 10bit surface present。

pub mod assets;
// 六边形出站适配器：资产/GPU 后端。
pub mod adapter_driven;
// 六边形入站适配器：指针/键盘/视口 → Action。
pub mod adapter_driving;
// 六边形会话层：RuntimeSession 门面。
pub mod config;
pub mod runtime_session;
// 六边形跨层数据契约：动作、帧结果、宿主闭环。
pub mod core;
// 六边形核心域：纯逻辑数据模型（DOM arena 等）。
pub mod domain;
pub mod engine;
#[path = "js-runtime/mod.rs"]
pub mod js_runtime;
// 六边形端口层：渲染/资产/字体/宿主调用契约。
pub mod ports;
mod ports_render;
// 六边形服务层：样式/布局/字形/文本/图片能力。
pub mod services;
pub mod surface;
/// 兼容别名：`ui_engine` 是 [`services`] 的别名。
pub use services as ui_engine;
pub mod webrender;
/// WebRender(8bit) → DMA-BUF → wgpu(10bit) 跨 API 零拷贝合成（`wgpu-compose` feature）。
#[cfg(feature = "wgpu-compose")]
pub mod wgpu_compose;

pub use adapter_driven::{DiskAssetStore, MemoryAssetStore};
pub use adapter_driving::input as input_actions;
pub use assets::{APP_ORIGIN, AssetError, MemoryAssets, ResolvedAsset};
pub use config::{ConfigError, RuntimeConfig};
pub use core::{
    Action, ActionOutcome, FrameMetrics, FrameTimings, HostCommand, HostEvent, KeyKind, PointerKind,
};
pub use domain::{
    Brush as CanvasBrush, CanvasCommand, CanvasError, CanvasImage, CanvasRect,
    Color as CanvasColor, ColorStop as CanvasColorStop, Document, DomError, ElementData,
    FillRule as CanvasFillRule, LineCap as CanvasLineCap, LineJoin as CanvasLineJoin,
    LineStyle as CanvasLineStyle, Node, NodeId, NodeKind, PathCommand as CanvasPathCommand,
    TextAlign as CanvasTextAlign, TextBaseline as CanvasTextBaseline,
    TextCommand as CanvasTextCommand, Transform as CanvasTransform, parse_html,
};
pub use engine::{Runtime, RuntimeError};
pub use js_runtime::{JsError, JsRuntime};
pub use ports::{
    AssetStore, DrawOutcome, FontProvider, HostInvoke, LayoutEngine, StyleEngine, TextShaper,
};
pub use runtime_session::{
    BootStep, FrameKey, RenderState, RuntimeSession, SessionError, SessionOptions, TickResult,
};
pub use services::canvas::{Canvas2D, CanvasStore, SharedCanvasStore, parse_commands, rasterize};
pub use services::glyphs::{CacheStats, GlyphCache, GlyphImage};
pub use services::layout::{
    LayoutBox, LayoutRect, LayoutTree, TextLine, layout, layout_to_scene, layout_with_text,
};
pub use services::stylo::{
    CompiledSheet, CursorKind, LineHeight, ParsedInlineStyle, ParsedStylesheet, StyleCache,
};
pub use services::taffy::{LayoutSession, layout_document};
pub use services::text::{
    FallbackFontClass, FontId, GlyphBitmap, GlyphFormat, MissingGlyph, ShapedGlyph, ShapedText,
    TextEngine, TextError,
};
pub use surface::{DmaBufFrame, RenderSurface, SurfaceError, SurfaceSize};
pub use webrender::{ExternalRenderTarget, WebRenderBackend, WebRenderError, WebRenderOptions};
/// 跨 API 零拷贝合成的上层类型（`wgpu-compose` feature）。
#[cfg(feature = "wgpu-compose")]
pub use wgpu_compose::{
    ComposeError, DmaBufSlice, GbmAllocator, GlDmaBufTarget, WgpuCompositor, WgpuPresenter,
};

/// 运行时库名称标识。
pub const RUNTIME_NAME: &str = "zenith-runtime";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_identity_is_stable() {
        assert_eq!(RUNTIME_NAME, "zenith-runtime");
    }
}
