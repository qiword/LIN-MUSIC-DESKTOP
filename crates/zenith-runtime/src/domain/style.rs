//! 样式纯值类型（字体/文本枚举、位集、`ComputedStyle` 等）。
//!
//! 解析/级联/计算逻辑在 `services::stylo`；这里只放数据模型，避免样式服务与
//! 文本/布局服务互相依赖。

use std::collections::BTreeMap;

/// `font-variant-numeric` 的 OpenType 数字特性开关。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FontVariantNumeric {
    /// `lining-nums`。
    pub lining_nums: bool,
    /// `oldstyle-nums`。
    pub oldstyle_nums: bool,
    /// `proportional-nums`。
    pub proportional_nums: bool,
    /// `tabular-nums`。
    pub tabular_nums: bool,
    /// `diagonal-fractions`。
    pub diagonal_fractions: bool,
    /// `stacked-fractions`。
    pub stacked_fractions: bool,
    /// `slashed-zero`。
    pub slashed_zero: bool,
    /// `ordinal`。
    pub ordinal: bool,
}

impl FontVariantNumeric {
    /// 是否没有任何特性开启。
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }
}

/// `font-kerning`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FontKerning {
    /// 自动。
    #[default]
    Auto,
    /// 强制开启。
    Normal,
    /// 关闭。
    None,
}

/// 单个 `font-feature-settings` 项（4 字节 OpenType 标签 + 整数值）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FontFeatureSetting {
    /// OpenType 标签（4 字节）。
    pub tag: [u8; 4],
    /// 标签值。
    pub value: u32,
}

/// `font-style`（`oblique` 角度暂不参与选面）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FontStyle {
    /// 正常。
    #[default]
    Normal,
    /// 斜体。
    Italic,
    /// 倾斜。
    Oblique,
}

/// 层与下层内容的混合模式（CSS `mix-blend-mode`）。
///
/// 纯值定义；渲染端口的 `BlendMode` 由 `services` 侧转换。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlendMode {
    /// `normal`：source-over。
    #[default]
    Normal,
    /// `multiply`。
    Multiply,
    /// `screen`。
    Screen,
    /// `overlay`。
    Overlay,
    /// `darken`。
    Darken,
    /// `lighten`。
    Lighten,
    /// `color-dodge`。
    ColorDodge,
    /// `color-burn`。
    ColorBurn,
    /// `hard-light`。
    HardLight,
    /// `soft-light`。
    SoftLight,
    /// `difference`。
    Difference,
    /// `exclusion`。
    Exclusion,
    /// `hue`。
    Hue,
    /// `saturation`。
    Saturation,
    /// `color`。
    Color,
    /// `luminosity`。
    Luminosity,
    /// `plus-lighter`。
    PlusLighter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    /// 透明黑。
    pub const TRANSPARENT: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };
    /// 不透明白。
    pub const WHITE: Self = Self {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
    /// 不透明黑。
    pub const BLACK: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };
}

/// `display` 枚举。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    Block,
    /// `display: list-item`（UA 样式：li 默认；list-style:none 时布局等价 block）。
    ListItem,
    Inline,
    InlineBlock,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    /// `display: table` / `inline-table`（表格根）。
    Table,
    InlineTable,
    /// 表格内部显示类型（`display: table-*`）。
    TableRowGroup,
    TableHeaderGroup,
    TableFooterGroup,
    TableRow,
    TableCell,
    TableColumn,
    TableColumnGroup,
    TableCaption,
    None,
    Contents,
    Other,
}

/// CSS `border-collapse`（表格边框模型；继承属性，初始 `separate`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BorderCollapse {
    /// 合并相邻边框（`collapse`）。
    Collapse,
    /// 独立边框 + `border-spacing`（初始值）。
    #[default]
    Separate,
}

/// CSS `table-layout`（表格列宽算法；非继承，初始 `auto`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TableLayout {
    /// 自动表格布局（列宽由内容/首行宽度决定）。
    #[default]
    Auto,
    /// 固定表格布局（列宽只由首行/`<col>` 决定）。
    Fixed,
}

/// `position`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
    Sticky,
}

/// CSS `list-style-type`：列表项标记形状。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ListStyleType {
    /// 实心圆点 `•`（初始值）。
    #[default]
    Disc,
    /// 空心圆 `◦`。
    Circle,
    /// 方块 `▪`。
    Square,
    /// 十进制 `1. ` / `2. `。
    Decimal,
    /// 小写字母 `a. `。
    LowerAlpha,
    /// 大写字母 `A. `。
    UpperAlpha,
    /// 中文数字 `一、`。
    CjkDecimal,
    /// `▾` / `▸`（折叠箭头）。
    DisclosureOpen,
    DisclosureClosed,
    /// `list-style-type: none`：不画标记。
    None,
    /// 其他未支持的值（不画标记，避免错标记）。
    Other,
}

/// CSS `list-style-position`：列表标记在内容内/外。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ListStylePosition {
    /// 标记在边框盒外左侧（初始值）。
    #[default]
    Outside,
    /// 标记在内容流开头。
    Inside,
}

/// 尺寸值。
///
/// 覆盖 `px` / 百分比 / 视口单位，以及线性 `calc()`、`min()` / `max()` / `clamp()`。
#[derive(Clone, Debug, PartialEq)]
pub enum Dimension {
    Auto,
    Px(f32),
    Percent(f32),
    /// `vw`（视口宽百分比）。
    Vw(f32),
    /// `vh`（视口高百分比）。
    Vh(f32),
    /// 线性 `calc()` 组合：`px + percent% * basis + vw*vw + vh*vh`。
    Calc {
        px: f32,
        percent: f32,
        vw: f32,
        vh: f32,
    },
    /// `min(a, b, ...)`。
    Min(Vec<Dimension>),
    /// `max(a, b, ...)`。
    Max(Vec<Dimension>),
    /// `clamp(min, preferred, max)`。
    Clamp {
        min: Box<Dimension>,
        preferred: Box<Dimension>,
        max: Box<Dimension>,
    },
}

impl Dimension {
    /// 是否包含百分比分量（百分比需要布局时才知道基准）。
    pub fn has_percent(&self) -> bool {
        match self {
            Self::Percent(_) => true,
            Self::Calc { percent, .. } => *percent != 0.0,
            Self::Min(values) | Self::Max(values) => values.iter().any(Self::has_percent),
            Self::Clamp {
                min,
                preferred,
                max,
            } => min.has_percent() || preferred.has_percent() || max.has_percent(),
            _ => false,
        }
    }

    /// 是否含视口单位（`vw`/`vh`，或 `calc(..)` 里的 vw/vh 分量）。
    /// 用于 `StyleCache` 判断：视口变化时只需重算这些节点（其余节点的计算样式与视口无关）。
    pub fn has_viewport_unit(&self) -> bool {
        match self {
            Self::Vw(_) | Self::Vh(_) => true,
            Self::Calc { vw, vh, .. } => *vw != 0.0 || *vh != 0.0,
            Self::Min(values) | Self::Max(values) => values.iter().any(Self::has_viewport_unit),
            Self::Clamp {
                min,
                preferred,
                max,
            } => {
                min.has_viewport_unit()
                    || preferred.has_viewport_unit()
                    || max.has_viewport_unit()
            }
            _ => false,
        }
    }

    /// 解析为像素（父尺寸已知时才有意义）；`Auto` / 视口单位返回 `None`。
    pub fn resolve_px(&self, basis: f32) -> Option<f32> {
        match self {
            Self::Auto => None,
            Self::Px(px) => Some(*px),
            Self::Percent(p) => Some(basis * p / 100.0),
            Self::Vw(_) | Self::Vh(_) => None,
            Self::Calc { px, percent, .. } => Some(px + basis * percent / 100.0),
            Self::Min(values) => {
                let mut result = f32::INFINITY;
                for value in values {
                    result = result.min(value.resolve_px(basis)?);
                }
                result.is_finite().then_some(result)
            }
            Self::Max(values) => {
                let mut result = f32::NEG_INFINITY;
                for value in values {
                    result = result.max(value.resolve_px(basis)?);
                }
                result.is_finite().then_some(result)
            }
            Self::Clamp {
                min,
                preferred,
                max,
            } => {
                let min = min.resolve_px(basis)?;
                let preferred = preferred.resolve_px(basis)?;
                let max = max.resolve_px(basis)?;
                Some(preferred.max(min).min(max))
            }
        }
    }

    /// 解析为像素，并带入视口尺寸（供 taffy 映射使用）。
    pub fn resolve_px_with_viewport(
        &self,
        basis: f32,
        viewport_width: f32,
        viewport_height: f32,
    ) -> Option<f32> {
        match self {
            Self::Auto => None,
            Self::Px(px) => Some(*px),
            Self::Percent(p) => Some(basis * p / 100.0),
            Self::Vw(value) => Some(viewport_width * value / 100.0),
            Self::Vh(value) => Some(viewport_height * value / 100.0),
            Self::Calc {
                px,
                percent,
                vw,
                vh,
            } => Some(
                px + basis * percent / 100.0
                    + viewport_width * vw / 100.0
                    + viewport_height * vh / 100.0,
            ),
            Self::Min(values) => {
                let mut result = f32::INFINITY;
                for value in values {
                    result = result.min(value.resolve_px_with_viewport(
                        basis,
                        viewport_width,
                        viewport_height,
                    )?);
                }
                result.is_finite().then_some(result)
            }
            Self::Max(values) => {
                let mut result = f32::NEG_INFINITY;
                for value in values {
                    result = result.max(value.resolve_px_with_viewport(
                        basis,
                        viewport_width,
                        viewport_height,
                    )?);
                }
                result.is_finite().then_some(result)
            }
            Self::Clamp {
                min,
                preferred,
                max,
            } => {
                let min = min.resolve_px_with_viewport(basis, viewport_width, viewport_height)?;
                let preferred =
                    preferred.resolve_px_with_viewport(basis, viewport_width, viewport_height)?;
                let max = max.resolve_px_with_viewport(basis, viewport_width, viewport_height)?;
                Some(preferred.max(min).min(max))
            }
        }
    }
}

/// 用视口尺寸折叠 `vw`/`vh` 与可静态求值的 `min()/max()/clamp()`。
pub fn simplify_dimension(dimension: &mut Dimension, viewport: (f32, f32)) {
    match dimension {
        Dimension::Vw(_) | Dimension::Vh(_) | Dimension::Calc { .. } => {
            let simplified = match dimension {
                Dimension::Vw(value) => Some(Dimension::Px(viewport.0 * *value / 100.0)),
                Dimension::Vh(value) => Some(Dimension::Px(viewport.1 * *value / 100.0)),
                Dimension::Calc {
                    px,
                    percent,
                    vw,
                    vh,
                } => {
                    let length = *px + viewport.0 * *vw / 100.0 + viewport.1 * *vh / 100.0;
                    if *percent == 0.0 {
                        Some(Dimension::Px(length))
                    } else {
                        *px = length;
                        *vw = 0.0;
                        *vh = 0.0;
                        None
                    }
                }
                _ => None,
            };
            if let Some(value) = simplified {
                *dimension = value;
            }
            return;
        }
        Dimension::Min(values) | Dimension::Max(values) => {
            for value in values.iter_mut() {
                simplify_dimension(value, viewport);
            }
        }
        Dimension::Clamp {
            min,
            preferred,
            max,
        } => {
            simplify_dimension(min, viewport);
            simplify_dimension(preferred, viewport);
            simplify_dimension(max, viewport);
        }
        _ => return,
    }
    let collapsible = match dimension {
        Dimension::Min(values) | Dimension::Max(values) => {
            values.iter().all(|value| !value.has_percent())
        }
        Dimension::Clamp {
            min,
            preferred,
            max,
        } => !min.has_percent() && !preferred.has_percent() && !max.has_percent(),
        _ => false,
    };
    if collapsible && let Some(px) = dimension.resolve_px_with_viewport(0.0, viewport.0, viewport.1)
    {
        *dimension = Dimension::Px(px);
    }
}

/// 该计算样式是否含有任何依赖视口的维度（`vw`/`vh` 或含 vw/vh 的 `calc`）。
///
/// 对应 [`simplify_style_dimensions`] 会碰到的字段：视口变化时，只有这些节点的
/// 简化结果会变；其余节点的 `ComputedStyle` 与视口无关（无需重新级联/计算）。
/// `font_size_pending` 非空也视为依赖视口（它按视口求 px）。
pub fn style_has_viewport_unit(style: &ComputedStyle) -> bool {
    style.font_size_pending.is_some()
        || style.width.has_viewport_unit()
        || style.height.has_viewport_unit()
        || style.min_width.has_viewport_unit()
        || style.min_height.has_viewport_unit()
        || style.max_width.has_viewport_unit()
        || style.max_height.has_viewport_unit()
        || style.margin.top.has_viewport_unit()
        || style.margin.right.has_viewport_unit()
        || style.margin.bottom.has_viewport_unit()
        || style.margin.left.has_viewport_unit()
        || style.padding.top.has_viewport_unit()
        || style.padding.right.has_viewport_unit()
        || style.padding.bottom.has_viewport_unit()
        || style.padding.left.has_viewport_unit()
        || style.inset.top.has_viewport_unit()
        || style.inset.right.has_viewport_unit()
        || style.inset.bottom.has_viewport_unit()
        || style.inset.left.has_viewport_unit()
        || style.flex_basis.has_viewport_unit()
        || style.border_radius.iter().any(|r| r.has_viewport_unit())
        || style.border_radius_y.iter().any(|r| r.has_viewport_unit())
        || style.row_gap.has_viewport_unit()
        || style.column_gap.has_viewport_unit()
        || style.text_indent.has_viewport_unit()
        || match &style.background_size {
            BackgroundSize::Explicit { width, height } => {
                width.has_viewport_unit() || height.has_viewport_unit()
            }
            _ => false,
        }
}

/// 用视口尺寸折叠样式里所有 `Dimension` 字段。
pub fn simplify_style_dimensions(style: &mut ComputedStyle, viewport: (f32, f32)) {
    if let Some(dimension) = style.font_size_pending.take()
        && let Some(px) =
            dimension.resolve_px_with_viewport(style.font_size, viewport.0, viewport.1)
    {
        style.font_size = px;
    }
    simplify_dimension(&mut style.width, viewport);
    simplify_dimension(&mut style.height, viewport);
    simplify_dimension(&mut style.min_width, viewport);
    simplify_dimension(&mut style.min_height, viewport);
    simplify_dimension(&mut style.max_width, viewport);
    simplify_dimension(&mut style.max_height, viewport);
    simplify_dimension(&mut style.margin.top, viewport);
    simplify_dimension(&mut style.margin.right, viewport);
    simplify_dimension(&mut style.margin.bottom, viewport);
    simplify_dimension(&mut style.margin.left, viewport);
    simplify_dimension(&mut style.padding.top, viewport);
    simplify_dimension(&mut style.padding.right, viewport);
    simplify_dimension(&mut style.padding.bottom, viewport);
    simplify_dimension(&mut style.padding.left, viewport);
    simplify_dimension(&mut style.inset.top, viewport);
    simplify_dimension(&mut style.inset.right, viewport);
    simplify_dimension(&mut style.inset.bottom, viewport);
    simplify_dimension(&mut style.inset.left, viewport);
    simplify_dimension(&mut style.flex_basis, viewport);
    for radius in &mut style.border_radius {
        simplify_dimension(radius, viewport);
    }
    for radius in &mut style.border_radius_y {
        simplify_dimension(radius, viewport);
    }
    simplify_dimension(&mut style.row_gap, viewport);
    simplify_dimension(&mut style.column_gap, viewport);
    simplify_dimension(&mut style.text_indent, viewport);
    if let BackgroundSize::Explicit { width, height } = &mut style.background_size {
        simplify_dimension(width, viewport);
        simplify_dimension(height, viewport);
    }
}

/// 四边值。
#[derive(Clone, Debug, PartialEq)]
pub struct Sides<T> {
    pub top: T,
    pub right: T,
    pub bottom: T,
    pub left: T,
}

impl<T: Clone> Sides<T> {
    /// 四边同值。
    pub fn all(value: T) -> Self {
        Self {
            top: value.clone(),
            right: value.clone(),
            bottom: value.clone(),
            left: value,
        }
    }
}

/// `flex-direction`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}

/// `direction`（书写方向）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    #[default]
    Ltr,
    Rtl,
}

/// `float`（最小布局子集；逻辑值在解析时按 `direction` 折叠）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Float {
    #[default]
    None,
    Left,
    Right,
}

/// `clear`（最小布局子集）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Clear {
    #[default]
    None,
    Left,
    Right,
    Both,
}

/// `flex-wrap`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexWrap {
    NoWrap,
    Wrap,
    WrapReverse,
}

/// `justify-content`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JustifyContent {
    FlexStart,
    FlexEnd,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
    Start,
    End,
    Stretch,
}

/// `align-items` / `align-self`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignItems {
    FlexStart,
    FlexEnd,
    Center,
    Stretch,
    Baseline,
    Start,
    End,
}

/// `overflow-x` / `overflow-y`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overflow {
    Visible,
    Hidden,
    Scroll,
    Auto,
    Clip,
}

/// `border-style` 的完整关键字集。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BorderStyle {
    #[default]
    None,
    Hidden,
    Solid,
    Dashed,
    Dotted,
    Double,
    Groove,
    Ridge,
    Inset,
    Outset,
}

/// 单个 `box-shadow`。
#[derive(Clone, Debug, PartialEq)]
pub struct BoxShadow {
    pub offset_x: f32,
    pub offset_y: f32,
    /// 模糊半径（非负）。
    pub blur: f32,
    /// 扩展半径（可负）。
    pub spread: f32,
    pub color: Rgba,
    pub inset: bool,
}

/// 单个 `text-shadow`（颜色已解析为 `Rgba`）。
#[derive(Clone, Debug, PartialEq)]
pub struct TextShadow {
    pub offset_x: f32,
    pub offset_y: f32,
    /// 模糊半径（非负）。
    pub blur: f32,
    pub color: Rgba,
}

/// `text-decoration-line` 的绘制线位组合（`none` 时全部为 `false`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextDecorationLines {
    pub underline: bool,
    pub overline: bool,
    pub line_through: bool,
}

impl TextDecorationLines {
    /// 没有任何装饰线。
    pub fn is_empty(&self) -> bool {
        !self.underline && !self.overline && !self.line_through
    }
}

/// `text-decoration-style` 的绘制样式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextDecorationStyle {
    #[default]
    Solid,
    Double,
    Dotted,
    Dashed,
    Wavy,
}

/// 一条已求值的文字装饰（颜色/厚度/偏移已结合元素 `color` 与 `font-size`）。
///
/// CSS 中 `text-decoration` 不继承，但会传播到后代的文本；本结构沿
/// `ComputedStyle` 逐层累积，供字形渲染层在文本行上绘制。
#[derive(Clone, Debug, PartialEq)]
pub struct TextDecoration {
    pub lines: TextDecorationLines,
    pub style: TextDecorationStyle,
    pub color: Rgba,
    /// 装饰线厚度（px）；`None` 表示 `auto`。
    pub thickness: Option<f32>,
    /// 下划线相对基线的偏移（px）；`None` 表示 `auto`。
    pub underline_offset: Option<f32>,
}

/// `text-align`（简化：start/end 按 LTR 处理为左/右）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextAlign {
    #[default]
    Start,
    End,
    Left,
    Right,
    Center,
    Justify,
}

/// `text-transform` 的大小写变换。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextTransform {
    #[default]
    None,
    Uppercase,
    Lowercase,
    Capitalize,
}

/// `word-break` 的折行模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WordBreak {
    #[default]
    Normal,
    BreakAll,
    KeepAll,
    /// `break-word`（兼容值）：等效于 `overflow-wrap: anywhere` + `word-break: normal`。
    BreakWord,
}

/// `overflow-wrap` 的折行模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverflowWrap {
    #[default]
    Normal,
    BreakWord,
    Anywhere,
}

/// `backdrop-filter` 的简化模型（覆盖壳界面常用的模糊 / 饱和度 / 亮度）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackdropFilter {
    /// 高斯模糊半径（像素）；`0` 表示不模糊。
    pub blur: f32,
    /// 饱和度倍数（`1` 表示不变）。
    pub saturate: f32,
    /// 亮度倍数（`1` 表示不变）。
    pub brightness: f32,
}

impl Default for BackdropFilter {
    fn default() -> Self {
        Self {
            blur: 0.0,
            saturate: 1.0,
            brightness: 1.0,
        }
    }
}

/// `visibility`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Visibility {
    #[default]
    Visible,
    Hidden,
    Collapse,
}

/// `pointer-events`（继承属性；初始 `auto`）。
///
/// `none` 让元素及其后代不参与鼠标命中测试（如隐藏的 Popup 浮层）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PointerEvents {
    #[default]
    Auto,
    None,
}

/// CSS `user-select`（含 `-webkit-user-select`）的已解析 used value。
///
/// 按 CSS UI 4 把 `auto` 沿祖先折叠后的结果：父级 `none` 会让后代 `auto`
/// 也成为 `None`，而 `text` / `all` / `contain` 可局部覆盖。可编辑文本控件
/// 的 used value 恒为 `Contain`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UserSelect {
    /// 可选文本（默认值；根元素 `auto` 的 used value）。
    #[default]
    Text,
    /// 文本不可选（不响应鼠标划选，`cursor: auto` 不再显示 I-beam）。
    None,
    /// 一次划选覆盖整个元素。
    All,
    /// 选区限制在元素内部。
    Contain,
}

impl UserSelect {
    /// `auto` 的 used value：父级 `all`/`none` 继续传播，其余（含 `contain`）
    /// 回落为 `text`（CSS UI 4 user-select 的 used value 规则）。
    pub fn auto_used(parent: Option<Self>) -> Self {
        match parent {
            Some(Self::All) => Self::All,
            Some(Self::None) => Self::None,
            _ => Self::Text,
        }
    }

    /// `cursor: auto` 命中文本 fragment 时是否应表现为 I-beam。
    ///
    /// 不可选文本上的 `cursor: auto` 等同 `default`。
    pub fn allows_text_cursor(self) -> bool {
        !matches!(self, Self::None)
    }
}

/// CSS `cursor` 关键字（继承属性）。
///
/// 命中文本节点时为 `Text`（I-beam），普通盒为 `Default`；
/// `user-select: none` 的文本回落为 `Default`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorKind {
    #[default]
    Auto,
    Default,
    ContextMenu,
    Help,
    Pointer,
    Progress,
    Wait,
    Cell,
    Crosshair,
    Text,
    VerticalText,
    Alias,
    Copy,
    Move,
    NoDrop,
    NotAllowed,
    Grab,
    Grabbing,
    EResize,
    NResize,
    NeResize,
    NwResize,
    SResize,
    SeResize,
    SwResize,
    WResize,
    EwResize,
    NsResize,
    NeswResize,
    NwseResize,
    ColResize,
    RowResize,
    AllScroll,
    ZoomIn,
    ZoomOut,
    DndAsk,
    AllResize,
}

impl CursorKind {
    /// 解析 `auto`：`auto_text` 为 true 时对应文本 fragment（I-beam），否则普通盒。
    pub fn resolve(self, auto_text: bool) -> Self {
        match self {
            Self::Auto => {
                if auto_text {
                    Self::Text
                } else {
                    Self::Default
                }
            }
            other => other,
        }
    }
}

/// Chromium `-webkit-app-region`：自绘无边框窗口的可拖动区域标记。
///
/// 继承父元素的值：`drag`（按下时宿主拖动窗口）可被后代的 `no-drag`
/// （按钮、输入框等交互控件）覆盖；未声明时为 `None`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AppRegion {
    /// 未声明 / 不拖动（初始值）。
    #[default]
    None,
    /// `drag`：鼠标按下时由宿主拖动窗口，不向页面派发按下事件。
    Drag,
    /// `no-drag`：显式排除拖动（覆盖祖先的 `drag`）。
    NoDrag,
}

/// `white-space` 折叠/折行的简化模型（由 `text-wrap-mode` 与
/// `white-space-collapse` 两个长手组合得出）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WhiteSpace {
    /// `normal`：可折行、空白折叠。
    #[default]
    Normal,
    /// `nowrap`：不折行、空白折叠。
    NoWrap,
    /// `pre`：不折行、保留空白与换行。
    Pre,
    /// `pre-wrap` / `pre-line` / `break-spaces`：可折行、保留换行（及空白）。
    PreWrap,
}

/// `transform: translate(...)` 的平移分量（其余 transform 函数暂忽略）。
#[derive(Clone, Debug, PartialEq)]
pub struct Translate {
    pub x: Dimension,
    pub y: Dimension,
}

impl Default for Translate {
    fn default() -> Self {
        Self {
            x: Dimension::Px(0.0),
            y: Dimension::Px(0.0),
        }
    }
}

/// CSS `transform` 的二维仿射展开（scale / rotate / translate 子集）。
///
/// 矩阵 `[a, b, c, d, tx, ty]` 将局部坐标映射为：
/// `x' = a*x + c*y + tx`、`y' = b*x + d*y + ty`。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub matrix: [f32; 6],
}

impl Transform {
    /// 单位变换。
    pub const fn identity() -> Self {
        Self {
            matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        }
    }

    /// 是否为单位变换。
    pub fn is_identity(&self) -> bool {
        self.matrix == [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
    }

    /// 矩阵乘法 `self * other`（点先经 `other` 变换，再经 `self`）。
    /// CSS 变换函数从左到右累积：每读到一个函数就 `result = result.mul(func)`。
    pub fn multiply(&self, other: &Transform) -> Transform {
        let a = self.matrix;
        let b = other.matrix;
        Transform {
            matrix: [
                a[0] * b[0] + a[2] * b[1],
                a[1] * b[0] + a[3] * b[1],
                a[0] * b[2] + a[2] * b[3],
                a[1] * b[2] + a[3] * b[3],
                a[0] * b[4] + a[2] * b[5] + a[4],
                a[1] * b[4] + a[3] * b[5] + a[5],
            ],
        }
    }
}

impl Default for Transform {
    fn default() -> Self {
        Self::identity()
    }
}

/// CSS `transform-origin`：相对元素 border box 的位置（默认 `50% 50%`）。
#[derive(Clone, Debug, PartialEq)]
pub struct TransformOrigin {
    pub x: Dimension,
    pub y: Dimension,
}

impl Default for TransformOrigin {
    fn default() -> Self {
        Self {
            x: Dimension::Percent(50.0),
            y: Dimension::Percent(50.0),
        }
    }
}

/// `background-repeat` 的单轴重复方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundRepeatKeyword {
    Repeat,
    Space,
    Round,
    NoRepeat,
}

/// `background-repeat` 的两轴重复方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackgroundRepeat {
    pub horizontal: BackgroundRepeatKeyword,
    pub vertical: BackgroundRepeatKeyword,
}

impl Default for BackgroundRepeat {
    fn default() -> Self {
        Self {
            horizontal: BackgroundRepeatKeyword::Repeat,
            vertical: BackgroundRepeatKeyword::Repeat,
        }
    }
}

impl BackgroundRepeat {
    /// `no-repeat no-repeat`。
    pub fn no_repeat() -> Self {
        Self {
            horizontal: BackgroundRepeatKeyword::NoRepeat,
            vertical: BackgroundRepeatKeyword::NoRepeat,
        }
    }

    /// 任一轴需要重复/平铺。
    pub fn repeats_any(&self) -> bool {
        self.horizontal != BackgroundRepeatKeyword::NoRepeat
            || self.vertical != BackgroundRepeatKeyword::NoRepeat
    }
}

/// `background-size`。
///
/// `Auto` 等价于 `auto auto`（使用图片固有尺寸）；`Explicit` 对应一或两个
/// `<length-percentage> | auto`，未指定的轴为 `Dimension::Auto`。
#[derive(Clone, Debug, Default, PartialEq)]
pub enum BackgroundSize {
    /// 默认 `auto auto`：使用图片固有尺寸。
    #[default]
    Auto,
    /// 按比例铺满盒子（超出部分裁剪，不溢出盒子）。
    Cover,
    /// 按比例完整放入盒子并居中/靠左上。
    Contain,
    /// 显式尺寸（`auto` 轴按图片固有宽高比补齐）。
    Explicit { width: Dimension, height: Dimension },
}

/// `background-position` 的单轴值：百分比（相对「盒尺寸 − 图尺寸」剩余空间）、像素偏移或 calc 混合。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackgroundPosition {
    Percent(f32),
    Px(f32),
    Calc { px: f32, percent: f32 },
}

impl Default for BackgroundPosition {
    fn default() -> Self {
        Self::Percent(0.0)
    }
}

impl BackgroundPosition {
    /// 按剩余空间 `free = 盒尺寸 − 图尺寸` 解析为相对盒左/上缘的偏移。
    pub fn resolve(&self, free: f32) -> f32 {
        match *self {
            Self::Percent(percent) => free * percent / 100.0,
            Self::Px(px) => px,
            Self::Calc { px, percent } => px + free * percent / 100.0,
        }
    }
}

/// 单个背景层（`background-image` 列表里的一项及其 `size` / `repeat` / `position`）。
///
/// `image` 为 `url(...)` 路径，`gradient` 为渐变原文；两者都为 `None` 表示 `none` 占位层。
#[derive(Clone, Debug, PartialEq)]
pub struct BackgroundLayer {
    pub image: Option<String>,
    pub gradient: Option<String>,
    pub size: BackgroundSize,
    pub repeat: BackgroundRepeat,
    pub position: (BackgroundPosition, BackgroundPosition),
}

impl Default for BackgroundLayer {
    fn default() -> Self {
        Self {
            image: None,
            gradient: None,
            size: BackgroundSize::Auto,
            repeat: BackgroundRepeat::default(),
            position: (BackgroundPosition::default(), BackgroundPosition::default()),
        }
    }
}

/// `object-position` 的两轴位置（初始值 `50% 50%`，与 `background-position` 的 `0% 0%` 不同）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ObjectPosition {
    pub x: BackgroundPosition,
    pub y: BackgroundPosition,
}

impl Default for ObjectPosition {
    fn default() -> Self {
        Self {
            x: BackgroundPosition::Percent(50.0),
            y: BackgroundPosition::Percent(50.0),
        }
    }
}

impl ObjectPosition {
    /// 转为 `fit_image` 使用的 `(x, y)` 坐标对。
    pub fn pair(self) -> (BackgroundPosition, BackgroundPosition) {
        (self.x, self.y)
    }
}

/// `circle()` / `ellipse()` 的半径关键字或长度。
#[derive(Clone, Debug, PartialEq)]
pub enum ShapeRadius {
    ClosestSide,
    FarthestSide,
    ClosestCorner,
    FarthestCorner,
    Length(Dimension),
}

/// `clip-path` 的基础形状（目前支持 `inset()` / `circle()` / `ellipse()`；`polygon()` / `path()` 暂不绘制）。
///
/// `Inset` 变体携带 4 个边长与 2 组圆角，尺寸显著大于另外两个变体；
/// 这是 CSS 值类型的公开枚举，按值直访字段比额外装箱更实用。
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum ClipPath {
    /// `inset(top right bottom left [round radius])`。
    Inset {
        top: Dimension,
        right: Dimension,
        bottom: Dimension,
        left: Dimension,
        round_x: [Dimension; 4],
        round_y: [Dimension; 4],
    },
    /// `circle(radius at x y)`；半径省略时为 `closest-side`。
    Circle {
        center: (BackgroundPosition, BackgroundPosition),
        radius: ShapeRadius,
    },
    /// `ellipse(rx ry at x y)`。
    Ellipse {
        center: (BackgroundPosition, BackgroundPosition),
        radius_x: ShapeRadius,
        radius_y: ShapeRadius,
    },
}

/// `object-fit`（`<img>` 等替换内容的适配模式）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ObjectFit {
    /// 拉伸填满（默认）。
    #[default]
    Fill,
    /// 按比例完整放入并居中。
    Contain,
    /// 按比例铺满并居中裁剪。
    Cover,
    /// 保持原始尺寸居中。
    None,
    /// 原始尺寸偏大时按 `contain`，否则同 `none`。
    ScaleDown,
}

/// `box-sizing`（宽度/高度是否包含 padding 与 border）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoxSizing {
    /// `content-box`（默认）：尺寸不含 padding。
    #[default]
    ContentBox,
    /// `border-box`：尺寸包含 padding。
    BorderBox,
}

/// `line-height`。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum LineHeight {
    /// `normal`：使用字体自身的行高度量（ascent + descent + leading）。
    #[default]
    Normal,
    /// 相对字号倍数（如 `1.5`）。
    Number(f32),
    /// 固定像素值（如 `20px`）。
    Px(f32),
}

/// 某元素上的一条 CSS 动画参数（由 `animation-*` 声明解析）。
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationSpec {
    pub name: String,
    pub duration_ms: f64,
    pub delay_ms: f64,
    /// 迭代次数；`f64::INFINITY` 表示 `infinite`。
    pub iterations: f64,
    pub timing_function: String,
    pub direction: String,
    pub fill_mode: String,
    pub play_state: String,
}

/// 元素的精简计算样式。
#[derive(Clone, Debug, PartialEq)]
pub struct ComputedStyle {
    pub display: Display,
    pub position: Position,
    /// `direction`（继承属性；影响 flex/grid/表格列顺序与文本对齐）。
    pub direction: Direction,
    /// `float`（非继承，仅影响处在块格式化上下文中的子项）。
    pub float: Float,
    /// `clear`（非继承）。
    pub clear: Clear,
    pub color: Rgba,
    pub background_color: Option<Rgba>,
    pub width: Dimension,
    pub height: Dimension,
    pub min_width: Dimension,
    pub min_height: Dimension,
    pub max_width: Dimension,
    pub max_height: Dimension,
    pub margin: Sides<Dimension>,
    pub padding: Sides<Dimension>,
    pub font_size: f32,
    /// 根元素（`html`）的 `font-size`（px），供 `rem` 单位换算使用；
    /// 沿 DOM 继承，初始 16px（浏览器默认根字号）。
    pub root_font_size: f32,
    /// `font-weight`（1–1000；初始 400；继承属性）。
    pub font_weight: f32,
    /// `font-style`（初始 `normal`；继承属性）。
    pub font_style: FontStyle,
    /// `font-width` / `font-stretch`（百分比，初始 100；继承属性）。
    pub font_stretch: f32,
    /// `aspect-ratio` 的宽高比（`width / height`；`None` = auto / 未声明）。
    pub aspect_ratio: Option<f32>,
    /// 尚未折叠视口单位的 `font-size`（由 [`simplify_style_dimensions`] 求值）。
    /// `font-size` 的 `Dimension`。
    pub font_size_pending: Option<Dimension>,
    /// 字距（`letter-spacing`，px；可为负）。
    pub letter_spacing: f32,
    /// 词距（`word-spacing`，px；额外加到词分隔字符）。
    pub word_spacing: f32,
    /// `font-kerning`（继承属性）。
    pub font_kerning: FontKerning,
    /// `font-feature-settings`（继承属性；低层 OpenType 特性列表）。
    pub font_feature_settings: Vec<FontFeatureSetting>,
    /// `white-space` 行为（由 `text-wrap-mode` + `white-space-collapse` 决定）。
    pub white_space: WhiteSpace,
    /// `text-align`（继承属性）。
    pub text_align: TextAlign,
    /// `text-transform`（继承属性）。
    pub text_transform: TextTransform,
    /// `font-variant-numeric`（继承属性；OpenType 数字特性）。
    pub font_variant_numeric: FontVariantNumeric,
    /// `word-break`（继承属性）。
    pub word_break: WordBreak,
    /// `overflow-wrap`（继承属性）。
    pub overflow_wrap: OverflowWrap,
    /// 单行溢出时是否用省略号（`text-overflow: ellipsis`）。
    pub text_overflow_ellipsis: bool,
    /// 多行截断的最大行数（`line-clamp` / `-webkit-line-clamp`；`None` 表示不限制）。
    pub line_clamp: Option<u32>,
    /// `font-family` 的首个家族名（未加引号）。
    pub font_family: Option<String>,
    /// `font-family` 完整家族列表（按声明顺序回退）。
    pub font_families: Vec<String>,
    /// `line-height`。
    pub line_height: LineHeight,
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub row_gap: Dimension,
    pub column_gap: Dimension,
    /// 顺序：左上、右上、右下、左下（水平半径）。
    pub border_radius: [Dimension; 4],
    /// 顺序：左上、右上、右下、左下（垂直半径；与水平半径相同即圆角，不同即椭圆角）。
    pub border_radius_y: [Dimension; 4],
    /// 四边框宽度（px；顺序上、右、下、左；初始值 `medium` = 3px，样式为 none 时不绘制）。
    pub border_width: Sides<f32>,
    /// 四边框样式。
    pub border_style: Sides<BorderStyle>,
    /// 四边框颜色（`None` 表示 `currentColor`，取元素 `color`）。
    pub border_color: Sides<Option<Rgba>>,
    pub opacity: f32,
    pub visibility: Visibility,
    /// `pointer-events`（继承；`none` 时元素及后代不接收指针命中）。
    pub pointer_events: PointerEvents,
    /// `user-select` 的 used value（`auto` 已按祖先折叠；影响 `cursor: auto` 的文本判定）。
    pub user_select: UserSelect,
    /// `cursor`（继承；`auto` 按命中 fragment 类型与 `user-select` 决定 text/default）。
    pub cursor: CursorKind,
    /// `-webkit-app-region` 窗口拖动区域（继承；初始值 `None`）。
    pub app_region: AppRegion,
    pub translate: Translate,
    /// `transform` 的二维仿射矩阵（默认单位变换）。
    pub transform: Transform,
    /// `transform-origin`（默认 `50% 50%`）。
    pub transform_origin: TransformOrigin,
    /// 首层背景的 `url(...)` 路径（镜像 `background_layers[0].image`，供手工构造回退）。
    pub background_image: Option<String>,
    /// 首层背景的渐变原文（镜像 `background_layers[0].gradient`）。
    pub background_gradient: Option<String>,
    /// 首层背景的 `background-size`（默认 `auto auto`）。
    pub background_size: BackgroundSize,
    /// 首层背景的 `background-repeat`（默认两轴 `repeat`）。
    pub background_repeat: BackgroundRepeat,
    /// 首层背景的 `background-position`（默认 0% 0%）。
    pub background_position: (BackgroundPosition, BackgroundPosition),
    /// 多背景层列表（CSS 顺序：索引 0 在最上层，绘制时逆序遍历；样式层与首层字段同步维护）。
    pub background_layers: Vec<BackgroundLayer>,
    /// `clip-path` 基础形状（`None` 表示 `none` / 不支持的值）。
    pub clip_path: Option<ClipPath>,
    /// `object-fit`（`<img>` 等替换内容适配模式；初始 `fill`）。
    pub object_fit: ObjectFit,
    /// `object-position`（初始 `50% 50%`；非继承）。
    pub object_position: ObjectPosition,
    /// `text-indent`（继承属性；首行缩进）。
    pub text_indent: Dimension,
    /// `box-sizing`（初始 `content-box`；非继承属性）。
    pub box_sizing: BoxSizing,
    /// `filter` 原文（图像层应用颜色类滤镜：brightness/invert/saturate 等）。
    pub filter: Option<String>,
    /// `backdrop-filter` 的简化模型（对背后已渲染内容做模糊/饱和/亮度）。
    pub backdrop_filter: Option<BackdropFilter>,
    /// `will-change` 是否包含会建立包含块的属性（transform/filter/perspective/contain）。
    pub will_change_containing_block: bool,
    /// `perspective` 是否非 none（建立 fixed/absolute 包含块）。
    pub perspective_containing_block: bool,
    /// `contain` 的 layout 位（layout / strict / content）。
    pub contain_layout: bool,
    /// `contain` 的 paint 位（paint / strict / content）。
    pub contain_paint: bool,
    /// `mix-blend-mode`（默认 `normal`；非继承）。
    pub mix_blend_mode: BlendMode,
    /// `outline`（不参与布局，画在边框盒外）。
    pub outline_width: f32,
    pub outline_style: BorderStyle,
    pub outline_color: Option<Rgba>,
    pub outline_offset: f32,
    /// `box-shadow` 列表（外阴影绘制；inset 暂不绘制）。
    pub box_shadows: Vec<BoxShadow>,
    /// `text-shadow` 列表（CSS 顺序：首项在最上层）。
    pub text_shadows: Vec<TextShadow>,
    /// 生效的文字装饰列表（祖先传播来的 + 自身声明的）。
    pub text_decorations: Vec<TextDecoration>,
    pub overflow_x: Overflow,
    pub overflow_y: Overflow,
    pub z_index: Option<i32>,
    // 定位四边偏移（`top` / `right` / `bottom` / `left`）。
    pub inset: Sides<Dimension>,
    // Flex 子项属性。
    pub flex_basis: Dimension,
    pub order: i32,
    /// `list-style-type`（列表项标记样式；继承，初始 `disc`）。
    pub list_style_type: ListStyleType,
    /// `list-style-position`（列表标记位置；继承，初始 `outside`）。
    pub list_style_position: ListStylePosition,
    /// `border-collapse`（表格边框模型；继承，初始 `separate`）。
    pub border_collapse: BorderCollapse,
    /// `border-spacing`（水平/垂直间距，px；继承，初始 0）。
    pub border_spacing: [f32; 2],
    /// `table-layout`（非继承，初始 `auto`）。
    pub table_layout: TableLayout,
    // `align-self` / `align-content` / `justify-items` / `justify-self`。
    pub align_self: Option<AlignItems>,
    pub align_content: Option<JustifyContent>,
    pub justify_items: Option<AlignItems>,
    pub justify_self: Option<AlignItems>,
    // Grid 容器 / 子项属性：保留 CSS 长手文本，由布局模块（taffy）解析语法。
    pub grid_template_columns: Option<String>,
    pub grid_template_rows: Option<String>,
    /// `grid-template-areas` 原文（由 taffy 映射为命名区域几何）。
    pub grid_template_areas: Option<String>,
    pub grid_auto_columns: Option<String>,
    pub grid_auto_rows: Option<String>,
    pub grid_auto_flow: Option<String>,
    pub grid_column_start: Option<String>,
    pub grid_column_end: Option<String>,
    pub grid_row_start: Option<String>,
    pub grid_row_end: Option<String>,
    /// 已解析的 CSS 自定义属性（`--name`），从父元素继承并支持 `var()`。
    pub custom_properties: BTreeMap<String, String>,
    /// `::before` 伪元素的计算样式（仅当规则匹配且 content 非 none 时生成）。
    pub before: Option<Box<ComputedStyle>>,
    /// `::after` 伪元素的计算样式。
    pub after: Option<Box<ComputedStyle>>,
    /// `::placeholder` 伪元素的计算样式（仅表单控件 placeholder 绘制使用）。
    pub placeholder: Option<Box<ComputedStyle>>,
}

/// 内存尺寸护栏：当前 `ComputedStyle` = 2376 字节，留 184 字节余量防字段膨胀。
const _: () = assert!(core::mem::size_of::<ComputedStyle>() <= 2560);
