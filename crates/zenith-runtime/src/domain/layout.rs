//! 布局结果纯值类型，不依赖字体引擎或图形后端。
//!
//! 布局树节点、文本行与滚动条/选区几何都定义在此；文本整形与布局计算在 `services::layout`。
//! 仅依赖 `domain::{document, style, text}` 的纯值类型。

use crate::domain::document::NodeId;
use crate::domain::style::{
    BackdropFilter, BackgroundLayer, BackgroundPosition, BackgroundRepeat, BackgroundSize,
    BlendMode, BorderStyle, BoxShadow, ClipPath, CursorKind, ObjectFit, ObjectPosition,
    PointerEvents, Position, Rgba, TextDecoration, TextShadow, Transform, TransformOrigin,
};
use crate::domain::text::{FontId, ShapedGlyph};

/// 单侧边框（已解析为像素、颜色与绘制样式）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BorderSide {
    /// 宽度（像素）。
    pub width: f32,
    /// 颜色。
    pub color: Rgba,
    /// 线型。
    pub style: BorderStyle,
}

impl BorderSide {
    /// 无边框。
    pub const NONE: Self = Self {
        width: 0.0,
        color: Rgba::TRANSPARENT,
        style: BorderStyle::None,
    };
}

/// 元素轮廓（`outline`，不参与布局，画在边框盒外）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outline {
    /// 宽度（像素）。
    pub width: f32,
    /// 颜色。
    pub color: Rgba,
    /// 线型。
    pub style: BorderStyle,
    /// 与边框盒的间距（px；负值按 0 处理）。
    pub offset: f32,
}

/// 布局矩形（绝对坐标，单位 CSS 像素）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutRect {
    /// X。
    pub x: f32,
    /// Y。
    pub y: f32,
    /// 宽。
    pub width: f32,
    /// 高。
    pub height: f32,
}

impl LayoutRect {
    /// 构造布局矩形。
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// 底边 y 坐标。
    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }
}

/// 文本节点的一行排版结果。
#[derive(Clone, Debug, PartialEq)]
pub struct TextLine {
    /// 该行文本。
    pub text: String,
    /// 该行宽度（像素）。
    pub width: f32,
    /// 该行行高（像素）。
    pub height: f32,
    /// 基线相对该行顶部的偏移（像素）。
    pub baseline: f32,
    /// 整形后的字形序列（advance 从行首累加）。
    pub glyphs: Vec<ShapedGlyph>,
    /// 该行使用的字体（未启用文本整形或空行为 `None`）。
    pub font: Option<FontId>,
    /// 该行字号（像素）。
    pub font_size: f32,
    /// 该行文字颜色。
    pub color: Rgba,
    /// 该行 `text-shadow` 列表。
    pub text_shadows: Vec<TextShadow>,
    /// 该行生效的文字装饰（祖先传播来的 + 自身声明的）。
    pub decorations: Vec<TextDecoration>,
    /// `text-align` 在该行盒子内的水平偏移（像素，已针对 `box width - line width` 计算）。
    pub align_offset: f32,
    /// `text-indent` 首行缩进偏移（像素；仅块容器首个文本的第一行非零）。
    pub indent_offset: f32,
    /// 该行行盒顶相对 `LayoutBox.rect.y` 的偏移（像素）。
    /// 普通文本按行高累加；行内格式化上下文里同一文本节点的行片可能跨越非相邻行。
    pub top_offset: f32,
}

/// 文本选区高亮几何：相对宿主 `LayoutBox.rect` 左上角的 CSS 像素。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectionBox {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub color: Rgba,
}

/// 文本插入光标（caret）几何：相对宿主 `LayoutBox.rect` 左上角的 CSS 像素。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaretBox {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub color: Rgba,
    /// 非空选区高亮（同一行）；caret 在 focus 端。
    pub selection: Option<SelectionBox>,
}

/// 垂直滚动条几何（绝对 CSS 像素，与子盒 `rect` 同坐标系）。
///
/// 仅在 `overflow-y: auto | scroll` 且内容高度超出视口时由布局生成；
/// 场景构建时按 `track` / `thumb` 绘制。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarBox {
    /// 轨道区域（容器内容视口高度、右侧边缘）。
    pub track: LayoutRect,
    /// 滑块（随 scrollTop 在轨道内移动）。
    pub thumb: LayoutRect,
    pub track_color: Rgba,
    pub thumb_color: Rgba,
    /// 圆角半径（= 滚动条宽度的一半）。
    pub radius: f32,
    /// 可滚动的最大 scrollTop（= 内容高度 - 视口高度），供滚动快路径直接更新滑块。
    pub max_scroll: f32,
}

/// 布局盒。
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutBox {
    /// 对应 DOM 节点。
    pub node: NodeId,
    /// 计算后的 CSS `position`（供 `offsetParent`：最近定位祖先）。
    pub position: Position,
    /// 边框盒。
    pub rect: LayoutRect,
    /// 内容盒。
    pub content_rect: LayoutRect,
    /// 背景色（若元素有 background-color）。
    pub background: Option<Rgba>,
    /// 元素自身 `opacity`（0–1，0 表示完全透明）。
    pub opacity: f32,
    /// 元素在自身 `visibility` 下是否可见（`hidden` / `collapse` 为 `false`）。
    pub visible: bool,
    /// `pointer-events`（`none` 不参与指针命中；继承已由 `ComputedStyle` 处理）。
    pub pointer_events: PointerEvents,
    /// 命中本盒时的鼠标光标（`auto` 已按 fragment 类型解析）。
    pub cursor: CursorKind,
    /// 文本输入插入光标（仅当前聚焦的文本 input 有）。
    pub caret: Option<CaretBox>,
    /// 垂直滚动条（`overflow-y: auto|scroll` 且内容溢出时）。
    pub scrollbar: Option<ScrollbarBox>,
    /// 是否裁剪溢出子内容（`overflow-x` / `overflow-y` 任一非 `visible`）。
    pub clips_overflow: bool,
    /// 背景图（`background-image: url(...)` 的路径）。
    pub background_image: Option<String>,
    /// 背景渐变（`background-image: *-gradient(...)` 的原文）。
    pub background_gradient: Option<String>,
    /// 背景图适配方式。
    pub background_size: BackgroundSize,
    /// 背景图重复方式（x, y 两轴）。
    pub background_repeat: BackgroundRepeat,
    /// 背景图位置（x, y；百分比相对「盒尺寸 − 图尺寸」）。
    pub background_position: (BackgroundPosition, BackgroundPosition),
    /// 多背景层列表（CSS 顺序：索引 0 在最上层）。
    pub background_layers: Vec<BackgroundLayer>,
    /// `clip-path` 基础形状（对元素自身与后代整体裁剪）。
    pub clip_path: Option<ClipPath>,
    /// `object-fit`（`<img>` 等替换内容的适配模式）。
    pub object_fit: ObjectFit,
    /// `object-position`（`<img>` 等替换内容的位置，初始 50% 50%）。
    pub object_position: ObjectPosition,
    /// 已解析为像素的圆角水平半径（左上、右上、右下、左下）。
    pub border_radius: [f32; 4],
    /// 已解析为像素的圆角垂直半径（左上、右上、右下、左下）。
    pub border_radius_y: [f32; 4],
    /// 四边框（顺序：上、右、下、左）。
    pub border: [BorderSide; 4],
    /// `<img>` 的 `src`（仅图片元素有）。
    pub image: Option<String>,
    /// 内联 `<svg>` 的 `outerHTML`（仅 svg 元素有）：光栅化为贴图绘制。
    pub svg: Option<String>,
    /// 元素计算后的 `color`（给内联 SVG 的 `currentColor` 用）。
    pub color: Rgba,
    /// `filter` 原文（图像层应用颜色类滤镜）。
    pub filter: Option<String>,
    /// `backdrop-filter`（对背后已渲染内容应用模糊/饱和/亮度）。
    pub backdrop_filter: Option<BackdropFilter>,
    /// `mix-blend-mode`（对元素子树绘制结果与下层混合）。
    pub mix_blend_mode: BlendMode,
    /// CSS `transform` 的二维仿射（`None` 表示无变换）。
    pub transform: Option<Transform>,
    /// CSS `transform-origin`（相对 border box；默认 50% 50%）。
    pub transform_origin: TransformOrigin,
    /// `outline`（不参与布局，画在边框盒外；`None` 表示不画）。
    pub outline: Option<Outline>,
    /// `box-shadow` 列表（外阴影绘制；inset 暂不绘制）。
    pub box_shadows: Vec<BoxShadow>,
    /// 文本节点内容（仅文本节点有）。
    pub text: Option<String>,
    /// 文本节点分行结果（仅文本节点有）。
    pub text_lines: Vec<TextLine>,
    /// 子盒。
    pub children: Vec<LayoutBox>,
}

/// 布局结果。
#[derive(Clone, Debug)]
pub struct LayoutTree {
    /// 视口尺寸（CSS 像素）。
    pub viewport: (f32, f32),
    /// 根元素盒（`<html>` 对应的元素）。
    pub root: Option<LayoutBox>,
}

/// 内存尺寸护栏：当前 `LayoutBox` = 1096 字节，留 56 字节余量防字段膨胀。
const _: () = assert!(core::mem::size_of::<LayoutBox>() <= 1152);
