//! 核心域层：纯数据模型与值类型，不依赖图形 / IO / 网络。
//!
//! 样式计算、布局求解、文本整形与光栅化属于 `services`，宿主与渲染后端属于 `adapter_*`。
//!
//! 依赖方向：只允许 `domain -> core`、`domain -> domain`。

#![warn(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

pub mod canvas;
pub mod document;
pub mod layout;
pub mod style;
pub mod svg;
pub mod text;

pub use canvas::{
    Brush, CanvasCommand, CanvasError, CanvasImage, CanvasRect, Color, ColorStop, FillRule,
    LineCap, LineJoin, LineStyle, PathCommand, TextAlign, TextBaseline, TextCommand, Transform,
    parse_css_color,
};
pub use document::{
    Document, DomError, ElementData, Node, NodeId, NodeKind, parse_html, parse_markup, parse_xml,
};
pub use layout::{BorderSide, LayoutRect, Outline};
pub use style::{BlendMode, FontFeatureSetting, FontKerning, FontStyle, FontVariantNumeric};
pub use svg::{
    SVG_DEFAULT_SIZE, SvgIntrinsic, SvgLength, SvgUsedSize, parse_view_box, resolve_svg_used_size,
    resolve_svg_used_size_xy,
};
pub use text::{FontId, GlyphBitmap, GlyphFormat, ShapedGlyph, ShapedText, TextError};
