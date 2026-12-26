//! 前端注入脚本与构建期内嵌前端辅助。
//!
//! - [`embedded`]：`dist/` 内嵌资产表与预编译 `renderer.js` 字节码；
//! - [`frontend_html`]：`index.html` 内联脚本/样式引用提取（`build.rs` 与运行时共用）；
//! - [`renderer_source`]：`renderer.js` 预处理（逻辑赋值降级、去 sourceMappingURL、包裹）。

pub mod embedded;
pub mod frontend_html;
pub mod renderer_source;
