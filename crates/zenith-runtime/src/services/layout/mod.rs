//! 轻量布局引擎（block + flex 子集）。
//!
//! 消费 [`crate::services::stylo`] 产出的 [`ComputedStyle`]，将 DOM 树排成绝对坐标的盒树，
//! 可转换为 [`crate::ports::Scene`] 交给渲染后端。
//!
//! 支持：块级/行内块垂直堆叠；Flexbox 子集（flex-direction / justify-content / align-items /
//! gap / flex-grow）；width/height/min/max 的 px 与 %；margin/padding 的 px 与 %；
//! 文本按字号估算或真实整形折行。
//!
//! 未支持：浮动、grid、表格、内联基线对齐。

use crate::ports::{Layer, Rect, Scene};

use crate::ports::TextShaper;
use crate::services::dom::{Document, NodeId, NodeKind};
use crate::services::stylo::{
    AlignItems, BackgroundRepeat, BackgroundSize, BlendMode, BorderStyle, BoxSizing, ComputedStyle,
    CursorKind, Dimension, Display, FlexDirection, FontFeatureSetting, FontKerning,
    FontVariantNumeric, JustifyContent, LineHeight, ListStyleType, ObjectFit, ObjectPosition,
    Overflow, OverflowWrap, ParsedStylesheet, PointerEvents, Position, Rgba, Sides, TextAlign,
    TextTransform, TransformOrigin, Visibility, WhiteSpace, WordBreak, simplify_style_dimensions,
};
use crate::services::text::FontId;

// 布局纯值兼容 re-export（定义在 `crate::domain::layout`）。
pub use crate::domain::layout::{
    BorderSide, CaretBox, LayoutRect, Outline, ScrollbarBox, SelectionBox,
};

/// 元素是否裁剪溢出子内容（`overflow-x` / `-y` 任一非 `visible`）。
pub(crate) fn clips_overflow(style: &ComputedStyle) -> bool {
    let clips = |overflow: Overflow| !matches!(overflow, Overflow::Visible);
    clips(style.overflow_x) || clips(style.overflow_y)
}

/// 子元素绘制排序键：`(z-index, 是否定位)`；稳定排序保留同一键的 DOM 顺序。
pub(crate) fn paint_order_key(style: Option<&ComputedStyle>) -> (i32, u8) {
    match style {
        Some(style) => {
            let positioned = !matches!(style.position, Position::Static);
            (style.z_index.unwrap_or(0), if positioned { 1 } else { 0 })
        }
        None => (0, 0),
    }
}

/// 是否形成绘制层根：自己绘制其中定位的后代（定位 / 溢出裁剪 / 原子绘制效果）。
pub(crate) fn is_paint_layer_root(style: &ComputedStyle) -> bool {
    !matches!(style.position, Position::Static)
        || clips_overflow(style)
        || style.opacity < 1.0
        || style.filter.is_some()
        || style.backdrop_filter.is_some()
        || !style.transform.is_identity()
        || style.clip_path.is_some()
        || !matches!(style.mix_blend_mode, BlendMode::Normal)
}

/// 是否形成新的层叠上下文。
pub(crate) fn is_stacking_context_root(style: &ComputedStyle, is_flex_or_grid_item: bool) -> bool {
    if style.opacity < 1.0 {
        return true;
    }
    let has_z_index = style.z_index.is_some();
    let position_based = match style.position {
        Position::Fixed | Position::Sticky => true,
        Position::Relative | Position::Absolute => has_z_index,
        Position::Static => has_z_index && is_flex_or_grid_item,
    };
    if position_based {
        return true;
    }
    !style.transform.is_identity()
        || style.filter.is_some()
        || style.backdrop_filter.is_some()
        || style.clip_path.is_some()
        || !matches!(style.mix_blend_mode, BlendMode::Normal)
}

/// 子盒绘制顺序键 `(绘制层级, flex/grid order)`。
///
/// 文档流 0、定位（relative/sticky/absolute/fixed）2；flex/grid 子项用 `order` 细化
/// （absolute/fixed 不参与 order）。
pub(crate) fn node_to_paint_order(
    style: Option<&ComputedStyle>,
    is_flex_or_grid_container: bool,
) -> (i32, i32) {
    let Some(style) = style else {
        return (0, 0);
    };
    if is_flex_or_grid_container {
        match style.position {
            Position::Static => (0, style.order),
            Position::Relative | Position::Sticky => (2, style.order),
            Position::Absolute | Position::Fixed => (2, 0),
        }
    } else {
        let level = match style.position {
            Position::Static => 0,
            _ => 2,
        };
        (level, 0)
    }
}

/// 列表项标记文本。
/// 返回 `(标记文本, 是否符号类字符)`；`None` 表示不画（`none` 或未支持值）。
pub(crate) fn list_marker_text(style: &ComputedStyle, index: usize) -> Option<(String, bool)> {
    match style.list_style_type {
        ListStyleType::None | ListStyleType::Other => None,
        ListStyleType::Disc => Some(("•".to_owned(), true)),
        ListStyleType::Circle => Some(("◦".to_owned(), true)),
        ListStyleType::Square => Some(("▪".to_owned(), true)),
        ListStyleType::DisclosureOpen => Some(("▾".to_owned(), true)),
        ListStyleType::DisclosureClosed => Some(("▸".to_owned(), true)),
        ListStyleType::Decimal => Some((format!("{}. ", index + 1), false)),
        ListStyleType::LowerAlpha => {
            let mut marker = String::new();
            build_alpha_marker(index, &mut marker);
            Some((format!("{marker}. "), false))
        }
        ListStyleType::UpperAlpha => {
            let mut marker = String::new();
            build_alpha_marker(index, &mut marker);
            Some((format!("{}. ", marker.to_ascii_uppercase()), false))
        }
        ListStyleType::CjkDecimal => Some((cjk_decimal_marker(index + 1), false)),
    }
}

const ALPHABET: [char; 26] = [
    'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r', 's',
    't', 'u', 'v', 'w', 'x', 'y', 'z',
];

/// 字母序号（a, b, ..., z, aa, ...）。
fn build_alpha_marker(index: usize, out: &mut String) {
    let rem = index % 26;
    out.insert(0, ALPHABET[rem]);
    let rest = (index - rem) as i64 / 26 - 1;
    if rest >= 0 {
        build_alpha_marker(rest as usize, out);
    }
}

/// 中文数字序号（一、二、…）。
fn cjk_decimal_marker(ordinal: usize) -> String {
    const DIGITS: [char; 10] = ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
    let exponent = ordinal.checked_ilog10().unwrap_or(0);
    let mut marker = String::with_capacity(3 * (exponent as usize + 2));
    let mut divisor = 10usize.pow(exponent);
    while divisor != 0 {
        marker.push(DIGITS[(ordinal / divisor) % 10]);
        divisor /= 10;
    }
    marker.push('、');
    marker
}

/// 把样式里的 `outline-*` 解析为实际绘制值；`outline-style: none/hidden` 或宽为 0 不画。
pub(crate) fn resolve_outline(style: &ComputedStyle) -> Option<Outline> {
    if matches!(style.outline_style, BorderStyle::None | BorderStyle::Hidden)
        || style.outline_width <= 0.0
    {
        return None;
    }
    Some(Outline {
        width: style.outline_width,
        color: style.outline_color.unwrap_or(style.color),
        style: style.outline_style,
        offset: style.outline_offset.max(0.0),
    })
}

/// 把样式里的四边框（上、右、下、左）解析为实际绘制值：
/// `border-style: none` 或宽度为 0 时不绘制；颜色缺省取 `currentColor`（元素 `color`）。
pub(crate) fn resolve_border(style: &ComputedStyle) -> [BorderSide; 4] {
    let resolve = |border_style: BorderStyle, width: f32, color: Option<Rgba>| -> BorderSide {
        if matches!(border_style, BorderStyle::None | BorderStyle::Hidden) || width <= 0.0 {
            BorderSide::NONE
        } else {
            BorderSide {
                width,
                color: color.unwrap_or(style.color),
                style: border_style,
            }
        }
    };
    [
        resolve(
            style.border_style.top,
            style.border_width.top,
            style.border_color.top,
        ),
        resolve(
            style.border_style.right,
            style.border_width.right,
            style.border_color.right,
        ),
        resolve(
            style.border_style.bottom,
            style.border_width.bottom,
            style.border_color.bottom,
        ),
        resolve(
            style.border_style.left,
            style.border_width.left,
            style.border_color.left,
        ),
    ]
}

// 布局值兼容 re-export（定义在 `crate::domain::layout`）。
pub use crate::domain::layout::{LayoutBox, LayoutTree, TextLine};

/// 对文档做布局（不启用文本整形，文本宽度用估算）。
pub fn layout(
    document: &Document,
    sheets: &[&ParsedStylesheet],
    viewport_width: f32,
    viewport_height: f32,
) -> LayoutTree {
    layout_with_text(
        document,
        sheets,
        viewport_width,
        viewport_height,
        None,
        None,
    )
}

/// 对文档做布局，启用真实文本整形与按宽折行。
///
/// `default_font` 在元素未声明 `font-family` 或字体库中找不到对应家族时使用。
pub fn layout_with_text(
    document: &Document,
    sheets: &[&ParsedStylesheet],
    viewport_width: f32,
    viewport_height: f32,
    text_engine: Option<&dyn TextShaper>,
    default_font: Option<FontId>,
) -> LayoutTree {
    let mut styles = compute_all_styles(document, sheets, (viewport_width, viewport_height));
    for style in styles.iter_mut().flatten() {
        simplify_style_dimensions(style, (viewport_width, viewport_height));
    }
    let context = LayoutContext {
        document,
        styles: &styles,
        text_engine,
        default_font,
        image_sizes: None,
    };
    let root = document
        .document_element()
        .map(|root| layout_node(&context, root, 0.0, 0.0, viewport_width, None, None));
    LayoutTree {
        viewport: (viewport_width, viewport_height),
        root,
    }
}

/// 把布局树转为绘制场景（纯色背景层，绘制顺序为前序）。
pub fn layout_to_scene(tree: &LayoutTree) -> Scene {
    let width = tree.viewport.0.max(0.0).round() as u32;
    let height = tree.viewport.1.max(0.0).round() as u32;
    let mut scene = Scene::new(width, height);
    if let Some(root) = &tree.root {
        push_box_layers(&mut scene, root);
    }
    scene
}

fn push_box_layers(scene: &mut Scene, layout_box: &LayoutBox) {
    if let Some(background) = layout_box.background {
        let rect = Rect::new(
            layout_box.rect.x,
            layout_box.rect.y,
            layout_box.rect.width,
            layout_box.rect.height,
        );
        if !rect.is_empty() {
            scene.push(Layer::solid(rect, background.to_premultiplied()));
        }
    }
    for child in &layout_box.children {
        push_box_layers(scene, child);
    }
}

pub(crate) struct LayoutContext<'a> {
    pub(crate) document: &'a Document,
    pub(crate) styles: &'a [Option<ComputedStyle>],
    pub(crate) text_engine: Option<&'a dyn TextShaper>,
    pub(crate) default_font: Option<FontId>,
    /// 图片固有尺寸共享表（`<img>` auto 尺寸推导）；`None` 时保持旧行为。
    pub(crate) image_sizes:
        Option<&'a std::cell::RefCell<crate::services::image_sizes::ImageIntrinsicSizes>>,
}

impl LayoutContext<'_> {
    /// 查询图片固有尺寸（CSS px）；未知 URL 会登记到 `pending` 由宿主解析后回写。
    pub(crate) fn image_intrinsic_size(&self, url: &str) -> Option<(f32, f32)> {
        let sizes = self.image_sizes?;
        sizes.borrow_mut().lookup(url)
    }
    pub(crate) fn style_of(&self, node: NodeId) -> Option<&ComputedStyle> {
        self.styles.get(node.0 as usize).and_then(|s| s.as_ref())
    }

    /// 解析元素样式对应的字体（`font-family` 列表按顺序回退），按 `font-weight` 选最接近字重。
    pub(crate) fn resolve_font(&self, style: &ComputedStyle) -> Option<FontId> {
        self.resolve_font_fallbacks(style).0
    }

    /// 同 [`Self::resolve_font`]，但返回主字体之后仍能解析的字体作为用户回退链。
    ///
    /// 主字体缺字时，整形先按此链逐字符回退，再走后端全局回退与按需字体发现。
    pub(crate) fn resolve_font_fallbacks(
        &self,
        style: &ComputedStyle,
    ) -> (Option<FontId>, Vec<FontId>) {
        let Some(engine) = self.text_engine else {
            return (None, Vec::new());
        };
        let weight = style.font_weight;
        let mut primary: Option<FontId> = None;
        let mut fallbacks: Vec<FontId> = Vec::new();
        let mut consider = |family: &str| {
            let Some(font) =
                engine.query_font_with_style(family, weight, style.font_style, style.font_stretch)
            else {
                return;
            };
            if primary.is_none() {
                primary = Some(font);
            } else if primary != Some(font) && !fallbacks.contains(&font) {
                fallbacks.push(font);
            }
        };
        for family in &style.font_families {
            consider(family);
        }
        if let Some(family) = style.font_family.as_deref() {
            consider(family);
        }
        if primary.is_none() {
            primary = self.default_font;
        }
        (primary, fallbacks)
    }
}

/// 为每个元素计算样式（前序处理，带父元素继承）。
///
/// 实现在 [`crate::services::style::compute_all_styles`]；此处保留转发。
pub(crate) fn compute_all_styles(
    document: &Document,
    sheets: &[&ParsedStylesheet],
    viewport: (f32, f32),
) -> Vec<Option<ComputedStyle>> {
    crate::services::style::compute_all_styles(document, sheets, viewport)
}

#[derive(Clone, Copy, Default)]
struct SidesPx {
    top: f32,
    right: f32,
    bottom: f32,
    left: f32,
}

impl SidesPx {
    fn horizontal(&self) -> f32 {
        self.left + self.right
    }

    fn vertical(&self) -> f32 {
        self.top + self.bottom
    }
}

fn resolve_len(dimension: &Dimension, basis: f32) -> f32 {
    dimension.resolve_px(basis).unwrap_or(0.0)
}

fn resolve_sides(sides: &Sides<Dimension>, basis: f32) -> SidesPx {
    SidesPx {
        top: resolve_len(&sides.top, basis),
        right: resolve_len(&sides.right, basis),
        bottom: resolve_len(&sides.bottom, basis),
        left: resolve_len(&sides.left, basis),
    }
}

fn resolve_height(dimension: &Dimension) -> Option<f32> {
    match dimension {
        Dimension::Px(px) => Some(*px),
        _ => None,
    }
}

pub(crate) fn estimate_text_width(text: &str, font_size: f32) -> f32 {
    text.chars().count() as f32 * font_size * 0.6
}

/// 文本整形/测量所需的完整排版选项（从 `ComputedStyle` 提取）。
#[derive(Clone, Debug, Default)]
pub(crate) struct TextShapeOptions {
    pub letter_spacing: f32,
    pub word_spacing: f32,
    pub variant: FontVariantNumeric,
    pub kerning: FontKerning,
    pub features: Vec<FontFeatureSetting>,
    /// CSS `font-family` 列表的用户回退链（主字体之后仍存在的字体）。
    pub fallbacks: Vec<FontId>,
}

impl TextShapeOptions {
    pub(crate) fn from_style(style: &ComputedStyle) -> Self {
        Self {
            letter_spacing: style.letter_spacing,
            word_spacing: style.word_spacing,
            variant: style.font_variant_numeric,
            kerning: style.font_kerning,
            features: style.font_feature_settings.clone(),
            fallbacks: Vec::new(),
        }
    }
}

pub(crate) fn measure_text_width(
    engine: &dyn TextShaper,
    font: FontId,
    text: &str,
    font_size: f32,
    options: &TextShapeOptions,
) -> f32 {
    engine
        .shape_styled_with_fallbacks(
            font,
            &options.fallbacks,
            text,
            font_size,
            options.letter_spacing,
            options.word_spacing,
            options.variant,
            options.kerning,
            &options.features,
        )
        .map(|shaped| shaped.width)
        .unwrap_or_else(|| estimate_text_width(text, font_size))
}

/// 相邻两字符之间是否存在折行机会（CSS `line-break: auto` / `word-break: normal`）。
///
/// - 空白之后允许折行；
/// - CJK 字符之间允许折行，但避头尾：句读/闭括号不放行首、开括号不放行尾；
/// - `break_anywhere` 时任意处可折。
pub(crate) fn can_break_between(prev: char, ch: char, break_anywhere: bool) -> bool {
    if break_anywhere || prev == ' ' || prev == '\t' {
        return true;
    }
    if !(is_cjk(prev) || is_cjk(ch)) {
        return false;
    }
    !no_line_break_before(ch) && !no_line_break_after(prev)
}

/// 是否 CJK 相关字符（允许在字符间折行的主要字符集）。
pub(crate) fn is_cjk(ch: char) -> bool {
    matches!(ch as u32,
        0x1100..=0x11FF        // 谚文字母
        | 0x2E80..=0x2FDF      // CJK 部首
        | 0x3000..=0x303F      // CJK 符号与标点
        | 0x3040..=0x30FF      // 平假名 / 片假名
        | 0x31C0..=0x31EF      // CJK 笔画
        | 0x3200..=0x4DBF      // 带圈字符 / CJK 扩展 A
        | 0x4E00..=0x9FFF      // CJK 统一表意文字
        | 0xAC00..=0xD7AF      // 谚文音节
        | 0xF900..=0xFAFF      // CJK 兼容表意文字
        | 0xFE30..=0xFE4F      // CJK 兼容形式
        | 0xFF00..=0xFFEF      // 半角及全角形式
    )
}

/// 避头：不允许出现在行首的字符。
pub(crate) fn no_line_break_before(ch: char) -> bool {
    matches!(
        ch,
        '）' | '】'
            | '」'
            | '』'
            | '〕'
            | '〉'
            | '》'
            | '〙'
            | '〗'
            | '〟'
            | '］'
            | '｝'
            | '｠'
            | '»'
            | '，'
            | '。'
            | '、'
            | '；'
            | '：'
            | '！'
            | '？'
            | '…'
            | '”'
            | '’'
            | '·'
            | ','
            | '.'
            | ';'
            | ':'
            | '!'
            | '?'
            | ')'
            | ']'
            | '}'
            | '%'
    )
}

/// 避尾：不允许出现在行尾的字符。
pub(crate) fn no_line_break_after(ch: char) -> bool {
    matches!(
        ch,
        '（' | '【'
            | '「'
            | '『'
            | '〔'
            | '〈'
            | '《'
            | '〘'
            | '〖'
            | '〝'
            | '［'
            | '｛'
            | '｟'
            | '«'
            | '“'
            | '‘'
            | '('
            | '['
            | '{'
            | '$'
            | '¥'
            | '£'
    )
}

/// 按最大宽度做贪心折行（按字符边界，优先在空白/CJK 字符间断开）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn wrap_text(
    engine: &dyn TextShaper,
    font: FontId,
    text: &str,
    font_size: f32,
    options: &TextShapeOptions,
    max_width: f32,
    word_break: WordBreak,
    overflow_wrap: OverflowWrap,
) -> Vec<String> {
    let mut lines = Vec::new();
    // 容忍 0.5px 的取整误差（taffy 将尺寸舍入到整数像素）。
    let limit = max_width + 0.5;
    // 是否允许单词内部折行（overflow-wrap / word-break）。
    let break_anywhere = matches!(word_break, WordBreak::BreakAll | WordBreak::BreakWord)
        || matches!(
            overflow_wrap,
            OverflowWrap::BreakWord | OverflowWrap::Anywhere
        );
    for segment in text.split('\n') {
        if segment.is_empty() {
            lines.push(String::new());
            continue;
        }
        if max_width <= 0.0
            || measure_text_width(engine, font, segment, font_size, options) <= limit
        {
            lines.push(segment.to_owned());
            continue;
        }
        let mut current = String::new();
        // 当前行内最后一个可折位置（字节下标，指向下一行的首字节）。
        let mut last_break: Option<usize> = None;
        let mut previous: Option<char> = None;
        for character in segment.chars() {
            // 折行机会发生在「上一字符」与「当前字符」之间；先登记再判超宽。
            if let Some(prev) = previous
                && can_break_between(prev, character, break_anywhere)
            {
                last_break = Some(current.len());
            }
            // 直接追加到 current，超宽时回退最后一个字符，避免每字符克隆整行。
            current.push(character);
            // 没有已登记折点且不允许任意断词时，超宽分支不会做任何事；
            // 跳过逐字符测宽，避免长不可断词把前缀测量放大成 O(n²)。
            if (last_break.is_some() || break_anywhere)
                && measure_text_width(engine, font, &current, font_size, options) > limit
            {
                let without_last = current.len() - character.len_utf8();
                if let Some(position) = last_break {
                    // 在最后一个可折位置断开；行尾行首的空白按 CSS 规则丢弃。
                    let head = current[..position].trim_end().to_owned();
                    let tail = current[position..without_last].trim_start().to_owned();
                    if !head.is_empty() {
                        lines.push(head);
                    }
                    current = tail;
                    last_break = None;
                    current.push(character);
                } else if break_anywhere {
                    current.truncate(without_last);
                    lines.push(std::mem::take(&mut current));
                    current.push(character);
                }
                // else：没有折行机会，保留已追加的 character 以允许长串溢出。
            }
            previous = Some(character);
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// 单行文本超过 `max_width` 时截断并以 `…` 结尾。
fn truncate_with_ellipsis(
    engine: &dyn TextShaper,
    font: FontId,
    text: &str,
    font_size: f32,
    options: &TextShapeOptions,
    max_width: f32,
) -> String {
    let limit = max_width + 0.5;
    if max_width <= 0.0 || measure_text_width(engine, font, text, font_size, options) <= limit {
        return text.to_owned();
    }
    // 二分查找能容纳「前缀 + …」的最长字符前缀：把 O(n) 次整形降为 O(log n) 次。
    // 注意：`measure_text_width` 是 trait 对象，无法直接拿逐字形 advance；
    // 二分仅依赖候选宽度随前缀长度单调，不假设具体整形实现。
    let chars: Vec<char> = text.chars().collect();
    let mut low = 0;
    let mut high = chars.len();
    while low < high {
        let mid = low + (high - low) / 2 + 1;
        let candidate: String = chars.iter().take(mid).collect::<String>() + "…";
        if measure_text_width(engine, font, &candidate, font_size, options) <= limit {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    let prefix_len = low;
    if prefix_len > 0 {
        let mut candidate: String = chars.iter().take(prefix_len).collect();
        candidate.push('…');
        return candidate;
    }
    if measure_text_width(engine, font, "…", font_size, options) <= limit {
        "…".to_owned()
    } else {
        String::new()
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_text_node(
    context: &LayoutContext<'_>,
    node: NodeId,
    text: &str,
    parent_style: Option<&ComputedStyle>,
    x: f32,
    y: f32,
    available_width: f32,
    forced_outer_width: Option<f32>,
) -> LayoutBox {
    let font_size = parent_style.map(|style| style.font_size).unwrap_or(16.0);
    let line_height = parent_style
        .map(|style| style.line_height)
        .unwrap_or(LineHeight::Normal);
    let font = parent_style.and_then(|style| context.resolve_font(style));
    let fallbacks = parent_style
        .map(|style| context.resolve_font_fallbacks(style).1)
        .unwrap_or_default();
    let engine_font = context.text_engine.zip(font);
    let mut options = parent_style
        .map(TextShapeOptions::from_style)
        .unwrap_or_default();
    options.fallbacks = fallbacks;
    let white_space = parent_style
        .map(|style| style.white_space)
        .unwrap_or(WhiteSpace::Normal);
    let ellipsis = parent_style
        .map(|style| {
            style.text_overflow_ellipsis
                && matches!(
                    style.overflow_x,
                    Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
                )
        })
        .unwrap_or(false);
    let max_width = forced_outer_width.unwrap_or(available_width);

    // `text-transform`：变换后再整形/换行（`layout_box.text` 仍保留原文）。
    let text_transform = parent_style
        .map(|style| style.text_transform)
        .unwrap_or_default();
    let transformed: Option<String> = match text_transform {
        TextTransform::None => None,
        TextTransform::Uppercase => Some(text.to_uppercase()),
        TextTransform::Lowercase => Some(text.to_lowercase()),
        TextTransform::Capitalize => Some(capitalize_text(text)),
    };
    let shaped_text: &str = transformed.as_deref().unwrap_or(text);
    let word_break = parent_style
        .map(|style| style.word_break)
        .unwrap_or_default();
    let overflow_wrap = parent_style
        .map(|style| style.overflow_wrap)
        .unwrap_or_default();

    let lines: Vec<String> = match white_space {
        WhiteSpace::NoWrap => vec![shaped_text.replace('\n', " ")],
        WhiteSpace::Pre => shaped_text.split('\n').map(str::to_owned).collect(),
        WhiteSpace::PreWrap | WhiteSpace::Normal => match engine_font {
            Some((engine, font)) => wrap_text(
                engine,
                font,
                shaped_text,
                font_size,
                &options,
                max_width,
                word_break,
                overflow_wrap,
            ),
            None => vec![shaped_text.to_owned()],
        },
    };
    let lines: Vec<String> = if ellipsis && white_space == WhiteSpace::NoWrap {
        match engine_font {
            Some((engine, font)) => lines
                .into_iter()
                .map(|line| {
                    truncate_with_ellipsis(engine, font, &line, font_size, &options, max_width)
                })
                .collect(),
            None => lines,
        }
    } else {
        lines
    };
    // `line-clamp` / `-webkit-line-clamp`：截到最多 N 行，末行末尾加省略号。
    let mut lines = lines;
    if let Some(max_lines) = parent_style.and_then(|style| style.line_clamp) {
        let max_lines = max_lines.max(1) as usize;
        if lines.len() > max_lines {
            lines.truncate(max_lines);
            if let Some(last) = lines.last_mut() {
                match engine_font {
                    Some((engine, font)) => {
                        let candidate = format!("{last}…");
                        *last = if measure_text_width(engine, font, &candidate, font_size, &options)
                            <= max_width + 0.5
                        {
                            candidate
                        } else {
                            truncate_with_ellipsis(
                                engine, font, last, font_size, &options, max_width,
                            )
                        };
                    }
                    None => last.push('…'),
                }
            }
        }
    }

    let mut text_lines = Vec::with_capacity(lines.len());
    let mut box_width = 0.0_f32;
    let mut box_height = 0.0_f32;
    let color = parent_style.map(|style| style.color).unwrap_or(Rgba::BLACK);
    for line in lines {
        let (width, ascent, descent, natural_height, glyphs, line_font) = match engine_font {
            Some((engine, font)) => {
                match engine.shape_styled_with_fallbacks(
                    font,
                    &options.fallbacks,
                    &line,
                    font_size,
                    options.letter_spacing,
                    options.word_spacing,
                    options.variant,
                    options.kerning,
                    &options.features,
                ) {
                    Some(shaped) => (
                        shaped.width,
                        shaped.ascent,
                        shaped.descent,
                        shaped.height,
                        shaped.glyphs,
                        Some(font),
                    ),
                    None => {
                        let width = estimate_text_width(&line, font_size);
                        (
                            width,
                            font_size * 0.8,
                            font_size * 0.2,
                            font_size * 1.2,
                            Vec::new(),
                            None,
                        )
                    }
                }
            }
            None => {
                let width = estimate_text_width(&line, font_size);
                (
                    width,
                    font_size * 0.8,
                    font_size * 0.2,
                    font_size * 1.2,
                    Vec::new(),
                    None,
                )
            }
        };
        let height = match line_height {
            LineHeight::Normal => natural_height,
            LineHeight::Number(number) => number * font_size,
            LineHeight::Px(px) => px,
        };
        // 半行距可为负（line-height < ascent+descender 时基线居中上移），不钳到 0，
        // 否则降部/中文下沿会超出行盒被 overflow 裁掉。
        let leading = height - (ascent + descent);
        let baseline = leading / 2.0 + ascent;
        box_width = box_width.max(width);
        let top_offset = box_height;
        box_height += height;
        text_lines.push(TextLine {
            text: line,
            width,
            height,
            baseline,
            glyphs,
            font: line_font,
            font_size,
            color,
            text_shadows: parent_style
                .map(|style| style.text_shadows.clone())
                .unwrap_or_default(),
            decorations: parent_style
                .map(|style| style.text_decorations.clone())
                .unwrap_or_default(),
            align_offset: 0.0,
            indent_offset: 0.0,
            top_offset,
        });
    }

    let width = forced_outer_width.unwrap_or(box_width);
    // 行内对齐：每行在文本盒宽度内居中/靠右；盒子再由父级按 text-align 平移。
    let text_align = parent_style
        .map(|style| style.text_align)
        .unwrap_or_default();
    if !matches!(
        text_align,
        TextAlign::Start | TextAlign::Left | TextAlign::Justify
    ) {
        for line in &mut text_lines {
            line.align_offset = text_align_offset(text_align, width, line.width);
        }
    }
    let visible = parent_style
        .map(|style| style.visibility == Visibility::Visible)
        .unwrap_or(true);
    let pointer_events = parent_style
        .map(|style| style.pointer_events)
        .unwrap_or(PointerEvents::Auto);
    let cursor = parent_style
        .map(|style| style.cursor.resolve(style.user_select.allows_text_cursor()))
        .unwrap_or(CursorKind::Default);
    LayoutBox {
        node,
        position: crate::domain::style::Position::Static,
        rect: LayoutRect::new(x, y, width, box_height),
        content_rect: LayoutRect::new(x, y, width, box_height),
        background: None,
        opacity: 1.0,
        visible,
        pointer_events,
        cursor,
        caret: None,
        scrollbar: None,
        clips_overflow: false,
        background_image: None,
        background_gradient: None,
        background_size: BackgroundSize::Auto,
        background_repeat: BackgroundRepeat::default(),
        background_position: Default::default(),
        background_layers: Vec::new(),
        clip_path: None,
        object_fit: ObjectFit::Fill,
        object_position: ObjectPosition::default(),
        border_radius: [0.0; 4],
        border_radius_y: [0.0; 4],
        border: [BorderSide::NONE; 4],
        image: None,
        svg: None,
        color,
        filter: None,
        backdrop_filter: None,
        mix_blend_mode: BlendMode::Normal,
        transform: None,
        transform_origin: TransformOrigin::default(),
        outline: None,
        box_shadows: Vec::new(),
        text: Some(text.to_owned()),
        text_lines,
        children: Vec::new(),
    }
}

pub(crate) fn translate_box(layout_box: &mut LayoutBox, dx: f32, dy: f32) {
    layout_box.rect.x += dx;
    layout_box.rect.y += dy;
    layout_box.content_rect.x += dx;
    layout_box.content_rect.y += dy;
    if let Some(scrollbar) = &mut layout_box.scrollbar {
        scrollbar.track.x += dx;
        scrollbar.track.y += dy;
        scrollbar.thumb.x += dx;
        scrollbar.thumb.y += dy;
    }
    for child in &mut layout_box.children {
        translate_box(child, dx, dy);
    }
}

/// 构造元素盒（`LayoutBox`）：几何 + 样式装饰字段（taffy convert_box 与 inline 共用）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn element_layout_box(
    context: &LayoutContext<'_>,
    node: NodeId,
    style: &ComputedStyle,
    rect: LayoutRect,
    content_rect: LayoutRect,
    viewport: (f32, f32),
    children: Vec<LayoutBox>,
    text_lines: Vec<TextLine>,
) -> LayoutBox {
    // CSS：水平半径的百分比相对边框盒宽，垂直相对边框盒高。
    let radius_basis_x = rect.width.max(0.0);
    let radius_basis_y = rect.height.max(0.0);
    let border_radius = [
        style.border_radius[0]
            .resolve_px_with_viewport(radius_basis_x, viewport.0, viewport.1)
            .unwrap_or(0.0),
        style.border_radius[1]
            .resolve_px_with_viewport(radius_basis_x, viewport.0, viewport.1)
            .unwrap_or(0.0),
        style.border_radius[2]
            .resolve_px_with_viewport(radius_basis_x, viewport.0, viewport.1)
            .unwrap_or(0.0),
        style.border_radius[3]
            .resolve_px_with_viewport(radius_basis_x, viewport.0, viewport.1)
            .unwrap_or(0.0),
    ];
    let border_radius_y = [
        style.border_radius_y[0]
            .resolve_px_with_viewport(radius_basis_y, viewport.0, viewport.1)
            .unwrap_or(0.0),
        style.border_radius_y[1]
            .resolve_px_with_viewport(radius_basis_y, viewport.0, viewport.1)
            .unwrap_or(0.0),
        style.border_radius_y[2]
            .resolve_px_with_viewport(radius_basis_y, viewport.0, viewport.1)
            .unwrap_or(0.0),
        style.border_radius_y[3]
            .resolve_px_with_viewport(radius_basis_y, viewport.0, viewport.1)
            .unwrap_or(0.0),
    ];
    let tag = context
        .document
        .element(node)
        .map(|element| element.tag_name())
        .unwrap_or_default();
    let image = if tag == "img" || tag == "video" {
        context
            .document
            .get_attribute(node, "src")
            .map(str::to_owned)
    } else {
        None
    };
    let svg = if tag == "svg" {
        Some(context.document.serialize_outer_html(node))
    } else {
        None
    };
    LayoutBox {
        node,
        position: style.position,
        rect,
        content_rect,
        background: style.background_color,
        opacity: style.opacity,
        visible: style.visibility == Visibility::Visible,
        pointer_events: style.pointer_events,
        cursor: style.cursor.resolve(false),
        caret: None,
        scrollbar: None,
        clips_overflow: clips_overflow(style),
        background_image: style.background_image.clone(),
        background_gradient: style.background_gradient.clone(),
        background_size: style.background_size.clone(),
        background_repeat: style.background_repeat,
        background_position: style.background_position,
        background_layers: style.background_layers.clone(),
        clip_path: style.clip_path.clone(),
        object_fit: style.object_fit,
        object_position: style.object_position,
        border_radius,
        border_radius_y,
        border: resolve_border(style),
        image,
        svg,
        color: style.color,
        filter: style.filter.clone(),
        backdrop_filter: style.backdrop_filter,
        mix_blend_mode: style.mix_blend_mode,
        transform: if style.transform.is_identity() {
            None
        } else {
            Some(style.transform)
        },
        transform_origin: style.transform_origin.clone(),
        outline: resolve_outline(style),
        box_shadows: style.box_shadows.clone(),
        text: None,
        text_lines,
        children,
    }
}

/// `text-align` 在给定宽度内的水平偏移（LTR：`start`/`end` 与左/右一致）。
pub(crate) fn text_align_offset(align: TextAlign, available_width: f32, line_width: f32) -> f32 {
    let free = (available_width - line_width).max(0.0);
    match align {
        TextAlign::Center => free / 2.0,
        TextAlign::Right | TextAlign::End => free,
        _ => 0.0,
    }
}

/// `text-transform`：变换后文本（供整形/折行使用）。
pub(crate) fn apply_text_transform(text: &str, transform: TextTransform) -> Option<String> {
    match transform {
        TextTransform::None => None,
        TextTransform::Uppercase => Some(text.to_uppercase()),
        TextTransform::Lowercase => Some(text.to_lowercase()),
        TextTransform::Capitalize => Some(capitalize_text(text)),
    }
}

/// 每个单词首字母大写，保留空白。
fn capitalize_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut word_start = true;
    for character in text.chars() {
        if character.is_whitespace() {
            word_start = true;
            out.push(character);
        } else if word_start {
            out.extend(character.to_uppercase());
            word_start = false;
        } else {
            out.push(character);
        }
    }
    out
}

fn child_margins(context: &LayoutContext<'_>, child: NodeId, basis: f32) -> SidesPx {
    context
        .style_of(child)
        .map(|style| resolve_sides(&style.margin, basis))
        .unwrap_or_default()
}

fn layout_node(
    context: &LayoutContext<'_>,
    node: NodeId,
    x: f32,
    y: f32,
    available_width: f32,
    forced_outer_width: Option<f32>,
    parent_style: Option<&ComputedStyle>,
) -> LayoutBox {
    match context.document.node(node).map(|node| node.kind()) {
        Some(NodeKind::Text(text)) => layout_text_node(
            context,
            node,
            text,
            parent_style,
            x,
            y,
            available_width,
            forced_outer_width,
        ),
        Some(NodeKind::Element(_)) => match context.style_of(node) {
            Some(style) => layout_element(
                context,
                node,
                style,
                x,
                y,
                available_width,
                forced_outer_width,
            ),
            None => layout_element(
                context,
                node,
                &ComputedStyle::initial(),
                x,
                y,
                available_width,
                forced_outer_width,
            ),
        },
        _ => LayoutBox {
            node,
            position: crate::domain::style::Position::Static,
            rect: LayoutRect::new(x, y, 0.0, 0.0),
            content_rect: LayoutRect::new(x, y, 0.0, 0.0),
            background: None,
            opacity: 1.0,
            visible: true,
            pointer_events: PointerEvents::Auto,
            cursor: CursorKind::Default,
            caret: None,
            scrollbar: None,
            clips_overflow: false,
            background_image: None,
            background_gradient: None,
            background_size: BackgroundSize::Auto,
            background_repeat: BackgroundRepeat::default(),
            background_position: Default::default(),
            background_layers: Vec::new(),
            clip_path: None,
            object_fit: ObjectFit::Fill,
            object_position: ObjectPosition::default(),
            border_radius: [0.0; 4],
            border_radius_y: [0.0; 4],
            border: [BorderSide::NONE; 4],
            image: None,
            svg: None,
            color: Rgba::BLACK,
            filter: None,
            backdrop_filter: None,
            mix_blend_mode: BlendMode::Normal,
            transform: None,
            transform_origin: TransformOrigin::default(),
            outline: None,
            box_shadows: Vec::new(),
            text: None,
            text_lines: Vec::new(),
            children: Vec::new(),
        },
    }
}

fn layout_element(
    context: &LayoutContext<'_>,
    node: NodeId,
    style: &ComputedStyle,
    x: f32,
    y: f32,
    available_width: f32,
    forced_outer_width: Option<f32>,
) -> LayoutBox {
    let padding = resolve_sides(&style.padding, available_width);
    // 尺寸类属性按 `box-sizing` 解释（border-box 包含 padding）。
    let to_outer_width = |width: f32| match style.box_sizing {
        BoxSizing::BorderBox => width,
        BoxSizing::ContentBox => width + padding.horizontal(),
    };

    let mut outer_width = match forced_outer_width {
        Some(width) => width,
        None => match style.width.resolve_px(available_width) {
            Some(width) => to_outer_width(width),
            None => available_width,
        },
    };
    if let Some(min_width) = style.min_width.resolve_px(available_width) {
        let outer_min = to_outer_width(min_width);
        if outer_width < outer_min {
            outer_width = outer_min;
        }
    }
    if let Some(max_width) = style.max_width.resolve_px(available_width) {
        let outer_max = to_outer_width(max_width);
        if outer_width > outer_max {
            outer_width = outer_max;
        }
    }
    let content_width = (outer_width - padding.horizontal()).max(0.0);
    let content_x = x + padding.left;
    let content_y = y + padding.top;

    let explicit_height = resolve_height(&style.height)
        .map(|height| match style.box_sizing {
            BoxSizing::BorderBox => (height - padding.vertical()).max(0.0),
            BoxSizing::ContentBox => height,
        })
        .or_else(|| {
            style
                .aspect_ratio
                .filter(|ratio| *ratio > 0.0)
                .map(|ratio| content_width / ratio)
        });
    let children: &[NodeId] = context.document.children(node).unwrap_or(&[]);

    let (mut child_boxes, used_content_height) = match style.display {
        Display::Flex | Display::InlineFlex
            if matches!(
                style.flex_direction,
                FlexDirection::Column | FlexDirection::ColumnReverse
            ) =>
        {
            let gap = resolve_len(&style.row_gap, content_width);
            let mut boxes = layout_vertical(
                context,
                style,
                children,
                content_x,
                content_y,
                content_width,
                gap,
                true,
            );
            let content_height = if let Some(height) = explicit_height {
                height
            } else {
                vertical_stack_extent(&boxes).max(
                    boxes
                        .iter()
                        .map(|item| item.rect.height)
                        .fold(0.0_f32, f32::max),
                ) - content_y
            };
            if let Some(height) = explicit_height {
                let used: f32 = boxes.iter().map(|item| item.rect.height).sum::<f32>()
                    + gap * children.len().saturating_sub(1) as f32;
                let offset = justify_offset(style.justify_content, height, used);
                if offset != 0.0 {
                    for item in &mut boxes {
                        translate_box(item, 0.0, offset);
                    }
                }
            }
            (boxes, content_height)
        }
        Display::Flex | Display::InlineFlex => layout_horizontal(
            context,
            style,
            children,
            content_x,
            content_y,
            content_width,
            explicit_height,
        ),
        _ => {
            let boxes = layout_vertical(
                context,
                style,
                children,
                content_x,
                content_y,
                content_width,
                0.0,
                false,
            );
            let content_height = if let Some(height) = explicit_height {
                height
            } else {
                (vertical_stack_extent(&boxes) - content_y).max(0.0)
            };
            (boxes, content_height)
        }
    };

    // 绘制顺序：按 `z-index`（同层非定位元素先于定位元素）稳定排序。
    child_boxes.sort_by_key(|child_box| paint_order_key(context.style_of(child_box.node)));

    let outer_height = used_content_height + padding.vertical();
    // CSS：水平半径的百分比相对边框盒宽，垂直相对边框盒高。
    let radius_basis_x = outer_width.max(0.0);
    let radius_basis_y = outer_height.max(0.0);
    let border_radius = [
        style.border_radius[0]
            .resolve_px(radius_basis_x)
            .unwrap_or(0.0),
        style.border_radius[1]
            .resolve_px(radius_basis_x)
            .unwrap_or(0.0),
        style.border_radius[2]
            .resolve_px(radius_basis_x)
            .unwrap_or(0.0),
        style.border_radius[3]
            .resolve_px(radius_basis_x)
            .unwrap_or(0.0),
    ];
    let border_radius_y = [
        style.border_radius_y[0]
            .resolve_px(radius_basis_y)
            .unwrap_or(0.0),
        style.border_radius_y[1]
            .resolve_px(radius_basis_y)
            .unwrap_or(0.0),
        style.border_radius_y[2]
            .resolve_px(radius_basis_y)
            .unwrap_or(0.0),
        style.border_radius_y[3]
            .resolve_px(radius_basis_y)
            .unwrap_or(0.0),
    ];
    let image = if context
        .document
        .element(node)
        .is_some_and(|element| matches!(element.tag_name(), "img" | "video"))
    {
        context
            .document
            .get_attribute(node, "src")
            .map(str::to_owned)
    } else {
        None
    };
    // 内联 `<svg>`：序列化 outerHTML（供字形/图像层光栅化为贴图）。
    let svg = if context
        .document
        .element(node)
        .is_some_and(|element| element.tag_name() == "svg")
    {
        Some(context.document.serialize_outer_html(node))
    } else {
        None
    };

    let mut result = LayoutBox {
        node,
        position: style.position,
        rect: LayoutRect::new(x, y, outer_width, outer_height),
        content_rect: LayoutRect::new(content_x, content_y, content_width, used_content_height),
        background: style.background_color,
        opacity: style.opacity,
        visible: style.visibility == Visibility::Visible,
        pointer_events: style.pointer_events,
        cursor: style.cursor.resolve(false),
        caret: None,
        scrollbar: None,
        clips_overflow: clips_overflow(style),
        background_image: style.background_image.clone(),
        background_gradient: style.background_gradient.clone(),
        background_size: style.background_size.clone(),
        background_repeat: style.background_repeat,
        background_position: style.background_position,
        background_layers: style.background_layers.clone(),
        clip_path: style.clip_path.clone(),
        object_fit: style.object_fit,
        object_position: style.object_position,
        border_radius,
        border_radius_y,
        border: resolve_border(style),
        image,
        svg,
        color: style.color,
        filter: style.filter.clone(),
        backdrop_filter: style.backdrop_filter,
        mix_blend_mode: style.mix_blend_mode,
        transform: if style.transform.is_identity() {
            None
        } else {
            Some(style.transform)
        },
        transform_origin: style.transform_origin.clone(),
        outline: resolve_outline(style),
        box_shadows: style.box_shadows.clone(),
        text: None,
        text_lines: Vec::new(),
        children: child_boxes,
    };
    let dx = style
        .translate
        .x
        .resolve_px(result.rect.width)
        .unwrap_or(0.0);
    let dy = style
        .translate
        .y
        .resolve_px(result.rect.height)
        .unwrap_or(0.0);
    if dx != 0.0 || dy != 0.0 {
        translate_box(&mut result, dx, dy);
    }
    result
}

fn vertical_stack_extent(boxes: &[LayoutBox]) -> f32 {
    boxes
        .iter()
        .fold(0.0_f32, |acc, item| acc.max(item.rect.bottom()))
}

fn justify_offset(justify: JustifyContent, available: f32, used: f32) -> f32 {
    match justify {
        JustifyContent::Center => ((available - used) / 2.0).max(0.0),
        JustifyContent::FlexEnd | JustifyContent::End => (available - used).max(0.0),
        _ => 0.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_vertical(
    context: &LayoutContext<'_>,
    style: &ComputedStyle,
    children: &[NodeId],
    base_x: f32,
    base_y: f32,
    content_width: f32,
    gap: f32,
    is_column_flex: bool,
) -> Vec<LayoutBox> {
    let mut boxes = Vec::new();
    let mut cursor_y = base_y;
    let mut indent_pending = true;
    let count = children.len();
    let reversed = matches!(style.flex_direction, FlexDirection::ColumnReverse);
    let ordered: std::borrow::Cow<'_, [NodeId]> = if reversed {
        children.iter().rev().copied().collect::<Vec<_>>().into()
    } else {
        std::borrow::Cow::Borrowed(children)
    };

    for (index, child) in ordered.iter().enumerate() {
        let margins = child_margins(context, *child, content_width);
        let mut child_x = base_x + margins.left;

        if is_column_flex {
            let hinted_width = child_outer_width_hint(context, *child, content_width, style);
            match (style.align_items, hinted_width) {
                (AlignItems::Center, Some(width)) => {
                    let free = content_width - margins.horizontal() - width;
                    child_x = base_x + margins.left + (free / 2.0).max(0.0);
                }
                (AlignItems::FlexEnd | AlignItems::End, Some(width)) => {
                    let free = content_width - margins.horizontal() - width;
                    child_x = base_x + margins.left + free.max(0.0);
                }
                _ => {}
            }
        }

        let mut child_box = layout_node(
            context,
            *child,
            child_x,
            cursor_y + margins.top,
            content_width,
            None,
            Some(style),
        );
        // `text-align`：块级/行内流中的文本节点在父内容区按对齐方式水平平移。
        // `text-indent`：块容器首个文本节点的第一行缩进。
        if !is_column_flex
            && context
                .document
                .node(*child)
                .is_some_and(|node| matches!(node.kind(), NodeKind::Text(_)))
        {
            if indent_pending {
                indent_pending = false;
                let indent = style.text_indent.resolve_px(content_width).unwrap_or(0.0);
                if indent != 0.0
                    && let Some(line) = child_box.text_lines.first_mut()
                {
                    line.indent_offset += indent;
                }
            }
            let align_width = (content_width - margins.horizontal()).max(0.0);
            let dx = text_align_offset(style.text_align, align_width, child_box.rect.width);
            if dx != 0.0 {
                translate_box(&mut child_box, dx, 0.0);
            }
        }
        let child_height = child_box.rect.height;
        cursor_y += margins.top + child_height + margins.bottom;
        if index + 1 < count {
            cursor_y += gap;
        }
        boxes.push(child_box);
    }
    boxes
}

fn child_outer_width_hint(
    context: &LayoutContext<'_>,
    child: NodeId,
    basis: f32,
    parent_style: &ComputedStyle,
) -> Option<f32> {
    match context.document.node(child).map(|node| node.kind()) {
        Some(NodeKind::Element(_)) => {
            let style = context.style_of(child)?;
            style.width.resolve_px(basis).map(|width| {
                let padding = resolve_sides(&style.padding, basis);
                match style.box_sizing {
                    BoxSizing::BorderBox => width,
                    BoxSizing::ContentBox => width + padding.horizontal(),
                }
            })
        }
        Some(NodeKind::Text(text)) => {
            let (font, fallbacks) = context.resolve_font_fallbacks(parent_style);
            let mut options = TextShapeOptions::from_style(parent_style);
            options.fallbacks = fallbacks;
            let width = match (context.text_engine, font) {
                (Some(engine), Some(font)) => {
                    measure_text_width(engine, font, text, parent_style.font_size, &options)
                }
                _ => estimate_text_width(text, parent_style.font_size),
            };
            Some(width.min(basis.max(0.0)))
        }
        _ => Some(0.0),
    }
}

struct FlexItem {
    child: NodeId,
    margins: SidesPx,
    outer_width: f32,
    auto_height: bool,
}

fn layout_horizontal(
    context: &LayoutContext<'_>,
    style: &ComputedStyle,
    children: &[NodeId],
    base_x: f32,
    base_y: f32,
    content_width: f32,
    explicit_height: Option<f32>,
) -> (Vec<LayoutBox>, f32) {
    let gap = resolve_len(&style.column_gap, content_width);
    let reversed = matches!(style.flex_direction, FlexDirection::RowReverse);
    let ordered: std::borrow::Cow<'_, [NodeId]> = if reversed {
        children.iter().rev().copied().collect::<Vec<_>>().into()
    } else {
        std::borrow::Cow::Borrowed(children)
    };
    let count = ordered.len();

    let mut fixed: Vec<Option<f32>> = Vec::with_capacity(count);
    let mut weights: Vec<f32> = Vec::with_capacity(count);
    let mut margins_list: Vec<SidesPx> = Vec::with_capacity(count);
    for child in ordered.iter() {
        let margins = child_margins(context, *child, content_width);
        margins_list.push(margins);
        match context.document.node(*child).map(|node| node.kind()) {
            Some(NodeKind::Element(_)) => {
                let Some(child_style) = context.style_of(*child) else {
                    fixed.push(Some(0.0));
                    weights.push(0.0);
                    continue;
                };
                let padding = resolve_sides(&child_style.padding, content_width);
                let fixed_width = child_style.width.resolve_px(content_width).map(|width| {
                    match child_style.box_sizing {
                        BoxSizing::BorderBox => width,
                        BoxSizing::ContentBox => width + padding.horizontal(),
                    }
                });
                fixed.push(fixed_width);
                weights.push(if child_style.flex_grow > 0.0 {
                    child_style.flex_grow
                } else {
                    1.0
                });
            }
            Some(NodeKind::Text(text)) => {
                let (font, fallbacks) = context.resolve_font_fallbacks(style);
                let mut options = TextShapeOptions::from_style(style);
                options.fallbacks = fallbacks;
                let width = match (context.text_engine, font) {
                    (Some(engine), Some(font)) => {
                        measure_text_width(engine, font, text, style.font_size, &options)
                    }
                    _ => estimate_text_width(text, style.font_size),
                };
                fixed.push(Some(width.min(content_width.max(0.0))));
                weights.push(0.0);
            }
            _ => {
                fixed.push(Some(0.0));
                weights.push(0.0);
            }
        }
    }

    let total_gaps = gap * count.saturating_sub(1) as f32;
    let fixed_total: f32 = ordered
        .iter()
        .enumerate()
        .filter(|(index, _)| fixed[*index].is_some())
        .map(|(index, _)| fixed[index].unwrap_or(0.0) + margins_list[index].horizontal())
        .sum();
    let pending_total_weight: f32 = ordered
        .iter()
        .enumerate()
        .filter(|(index, _)| fixed[*index].is_none())
        .map(|(index, _)| weights[index])
        .sum();
    let remaining = (content_width - total_gaps - fixed_total).max(0.0);

    let mut items: Vec<FlexItem> = Vec::with_capacity(count);
    for (index, child) in ordered.iter().enumerate() {
        let margins = margins_list[index];
        let outer_width = match fixed[index] {
            Some(width) => width,
            None => {
                let share = if pending_total_weight > 0.0 {
                    remaining * weights[index] / pending_total_weight
                } else {
                    0.0
                };
                (share - margins.horizontal()).max(0.0)
            }
        };
        let auto_height = match context.document.node(*child).map(|node| node.kind()) {
            Some(NodeKind::Element(_)) => context
                .style_of(*child)
                .map(|style| resolve_height(&style.height).is_none())
                .unwrap_or(true),
            _ => true,
        };
        items.push(FlexItem {
            child: *child,
            margins,
            outer_width,
            auto_height,
        });
    }

    let used_total: f32 = items
        .iter()
        .map(|item| item.outer_width + item.margins.horizontal())
        .sum::<f32>()
        + total_gaps;
    let free = (content_width - used_total).max(0.0);
    let (start_offset, extra_gap) = match style.justify_content {
        JustifyContent::Center => (free / 2.0, 0.0),
        JustifyContent::FlexEnd | JustifyContent::End => (free, 0.0),
        JustifyContent::SpaceBetween if count > 1 => (0.0, free / (count - 1) as f32),
        JustifyContent::SpaceAround if count > 0 => {
            let each = free / count as f32;
            (each / 2.0, each)
        }
        JustifyContent::SpaceEvenly if count > 0 => {
            let each = free / (count + 1) as f32;
            (each, each)
        }
        _ => (0.0, 0.0),
    };

    let mut cursor_x = base_x + start_offset;
    let mut boxes: Vec<LayoutBox> = Vec::with_capacity(count);
    for item in &items {
        let child_x = cursor_x + item.margins.left;
        let child_box = layout_node(
            context,
            item.child,
            child_x,
            base_y + item.margins.top,
            item.outer_width + item.margins.horizontal(),
            Some(item.outer_width),
            Some(style),
        );
        cursor_x += item.outer_width + item.margins.horizontal() + gap + extra_gap;
        boxes.push(child_box);
    }

    let max_child_height = boxes
        .iter()
        .enumerate()
        .map(|(index, item)| item.rect.height + items[index].margins.vertical())
        .fold(0.0_f32, f32::max);
    let content_height = explicit_height.unwrap_or(max_child_height);

    for (index, child_box) in boxes.iter_mut().enumerate() {
        let item = &items[index];
        match style.align_items {
            AlignItems::Center => {
                let free_y = content_height - item.margins.vertical() - child_box.rect.height;
                if free_y > 0.0 {
                    translate_box(child_box, 0.0, free_y / 2.0);
                }
            }
            AlignItems::FlexEnd | AlignItems::End => {
                let free_y = content_height - item.margins.vertical() - child_box.rect.height;
                if free_y > 0.0 {
                    translate_box(child_box, 0.0, free_y);
                }
            }
            AlignItems::Stretch if item.auto_height && child_box.rect.height < content_height => {
                let delta = content_height - item.margins.vertical() - child_box.rect.height;
                if delta > 0.0 {
                    child_box.rect.height += delta;
                    child_box.content_rect.height += delta;
                }
            }
            _ => {}
        }
    }

    (boxes, content_height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::stylo::parse_stylesheet;
    use crate::services::text::TextEngine;

    fn list_style_of(ty: ListStyleType) -> ComputedStyle {
        let mut style = ComputedStyle::default();
        style.list_style_type = ty;
        style
    }

    #[test]
    fn list_marker_text_matches_blitz() {
        use ListStyleType as T;
        let text = |ty, i| list_marker_text(&list_style_of(ty), i).map(|(s, _)| s);
        assert_eq!(text(T::Disc, 0).as_deref(), Some("•"));
        assert_eq!(text(T::Decimal, 0).as_deref(), Some("1. "));
        assert_eq!(text(T::Decimal, 1).as_deref(), Some("2. "));
        assert_eq!(text(T::LowerAlpha, 0).as_deref(), Some("a. "));
        assert_eq!(text(T::LowerAlpha, 26).as_deref(), Some("aa. "));
        assert_eq!(text(T::LowerAlpha, 27).as_deref(), Some("ab. "));
        assert_eq!(text(T::UpperAlpha, 0).as_deref(), Some("A. "));
        assert_eq!(text(T::UpperAlpha, 27).as_deref(), Some("AB. "));
        assert_eq!(text(T::CjkDecimal, 0).as_deref(), Some("一、"));
        assert_eq!(text(T::CjkDecimal, 9).as_deref(), Some("一〇、"));
        assert_eq!(text(T::None, 0), None);
        assert_eq!(text(T::Other, 0), None);
    }

    fn find_box<'a>(
        layout_box: &'a LayoutBox,
        id: &str,
        document: &Document,
    ) -> Option<&'a LayoutBox> {
        let target = document.get_element_by_id(id)?;
        if layout_box.node == target {
            return Some(layout_box);
        }
        for child in &layout_box.children {
            if let Some(found) = find_box(child, id, document) {
                return Some(found);
            }
        }
        None
    }

    #[test]
    fn block_layout_stacks_children_vertically() {
        let document = Document::parse_html(
            "<html><body><div id=\"a\"></div><div id=\"b\"></div></body></html>",
        );
        let sheet = parse_stylesheet("body { margin: 0; } div { width: 100px; height: 50px; }");
        let tree = layout(&document, &[&sheet], 800.0, 600.0);
        let root = tree.root.as_ref().expect("root");
        let a = find_box(root, "a", &document).expect("a");
        let b = find_box(root, "b", &document).expect("b");
        assert_eq!(a.rect, LayoutRect::new(0.0, 0.0, 100.0, 50.0));
        assert_eq!(b.rect, LayoutRect::new(0.0, 50.0, 100.0, 50.0));
    }

    #[test]
    fn block_layout_with_padding_and_auto_width() {
        let document = Document::parse_html("<html><body><div id=\"a\"></div></body></html>");
        let sheet = parse_stylesheet(
            "body { margin: 0; padding: 10px; } div { height: 20px; padding: 5px; }",
        );
        let tree = layout(&document, &[&sheet], 400.0, 300.0);
        let root = tree.root.as_ref().expect("root");
        let a = find_box(root, "a", &document).expect("a");
        assert_eq!(a.rect.x, 10.0);
        assert_eq!(a.rect.width, 380.0);
        assert_eq!(a.rect.height, 30.0);
        assert_eq!(a.content_rect.x, 15.0);
        assert_eq!(a.content_rect.width, 370.0);
    }

    #[test]
    fn flex_row_justify_center_and_gap() {
        let document = Document::parse_html(
            "<html><body><div id=\"row\" style=\"display: flex; justify-content: center; column-gap: 10px; width: 300px\"><div id=\"a\" style=\"width: 50px; height: 20px\"></div><div id=\"b\" style=\"width: 50px; height: 20px\"></div></div></body></html>",
        );
        let tree = layout(&document, &[], 800.0, 600.0);
        let root = tree.root.as_ref().expect("root");
        let row = find_box(root, "row", &document).expect("row");
        let a = find_box(root, "a", &document).expect("a");
        let b = find_box(root, "b", &document).expect("b");
        assert_eq!(row.rect.width, 300.0);
        assert_eq!(a.rect.x, 95.0);
        assert_eq!(b.rect.x, 95.0 + 50.0 + 10.0);
    }

    #[test]
    fn flex_grow_distributes_remaining_space() {
        let document = Document::parse_html(
            "<html><body><div id=\"row\" style=\"display: flex; width: 300px\"><div id=\"a\" style=\"flex-grow: 1; height: 10px\"></div><div id=\"b\" style=\"flex-grow: 2; height: 10px\"></div></div></body></html>",
        );
        let tree = layout(&document, &[], 800.0, 600.0);
        let root = tree.root.as_ref().expect("root");
        let a = find_box(root, "a", &document).expect("a");
        let b = find_box(root, "b", &document).expect("b");
        assert_eq!(a.rect.width, 100.0);
        assert_eq!(b.rect.width, 200.0);
    }

    #[test]
    fn flex_column_with_gap() {
        let document = Document::parse_html(
            "<html><body><div id=\"col\" style=\"display: flex; flex-direction: column; row-gap: 8px; width: 100px\"><div id=\"a\" style=\"height: 10px\"></div><div id=\"b\" style=\"height: 20px\"></div></div></body></html>",
        );
        let tree = layout(&document, &[], 800.0, 600.0);
        let root = tree.root.as_ref().expect("root");
        let a = find_box(root, "a", &document).expect("a");
        let b = find_box(root, "b", &document).expect("b");
        let col = find_box(root, "col", &document).expect("col");
        assert_eq!(a.rect.y, 0.0);
        assert_eq!(b.rect.y, 10.0 + 8.0);
        assert_eq!(col.rect.height, 10.0 + 8.0 + 20.0);
    }

    #[test]
    fn scene_contains_background_layers() {
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"width: 10px; height: 20px; background-color: rgb(255, 0, 0)\"></div></body></html>",
        );
        let tree = layout(&document, &[], 100.0, 100.0);
        let scene = layout_to_scene(&tree);
        assert_eq!(scene.size, [100, 100]);
        assert_eq!(scene.layers.len(), 1);
        assert_eq!(
            scene.layers[0].content,
            crate::ports::LayerContent::Solid(crate::ports::Color::rgb(1.0, 0.0, 0.0))
        );
        assert_eq!(scene.layers[0].rect, Rect::new(0.0, 0.0, 10.0, 20.0));
    }

    #[test]
    fn text_node_gets_estimated_box() {
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"font-size: 10px\">abcd</div></body></html>",
        );
        let tree = layout(&document, &[], 200.0, 100.0);
        let root = tree.root.as_ref().expect("root");
        let a = find_box(root, "a", &document).expect("a");
        let text_box = a
            .children
            .iter()
            .find(|child| child.text.is_some())
            .expect("text child");
        assert_eq!(text_box.text.as_deref(), Some("abcd"));
        assert!((text_box.rect.height - 12.0).abs() < 0.01);
    }

    fn text_engine_with_test_font() -> (TextEngine, FontId) {
        let mut engine = TextEngine::new();
        let font = engine
            .load_font_file(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../assets/fonts/JetBrainsMono-Regular.ttf"),
            )
            .expect("load test font");
        (engine, font)
    }

    fn text_child(layout_box: &LayoutBox) -> &LayoutBox {
        layout_box
            .children
            .iter()
            .find(|child| child.text.is_some())
            .expect("text child")
    }

    #[test]
    fn text_layout_uses_shaped_width() {
        let (engine, font) = text_engine_with_test_font();
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"font-size: 16px\">hello</div></body></html>",
        );
        let tree = layout_with_text(&document, &[], 500.0, 300.0, Some(&engine), Some(font));
        let root = tree.root.as_ref().expect("root");
        let a = find_box(root, "a", &document).expect("a");
        let text_box = text_child(a);
        let expected = engine.shape(font, "hello", 16.0).expect("shape").width;
        assert!((text_box.rect.width - expected).abs() < 0.01);
        assert_eq!(text_box.text_lines.len(), 1);
        assert_eq!(text_box.text_lines[0].text, "hello");
        assert!((text_box.text_lines[0].width - expected).abs() < 0.01);
    }

    #[test]
    fn cjk_text_wraps_between_characters_without_spaces() {
        let (engine, font) = text_engine_with_test_font();
        let options = TextShapeOptions::default();
        let text = "在使用本软件前，你（使用者）需签署本协议才可继续使用！";
        let lines = wrap_text(
            &engine,
            font,
            text,
            16.0,
            &options,
            100.0,
            WordBreak::Normal,
            OverflowWrap::Normal,
        );
        assert!(lines.len() >= 2, "无空格 CJK 应能按字折行: {lines:?}");
        assert_eq!(lines.concat(), text, "折行不应丢字符");
        for line in &lines {
            assert!(!line.is_empty());
        }
        // 避头尾：闭标点不放行首，开括号不放行尾。
        for pair in lines.windows(2) {
            let next_first = pair[1].chars().next().expect("非空行");
            assert!(
                !matches!(
                    next_first,
                    '，' | '。' | '！' | '？' | '；' | '：' | '）' | '”'
                ),
                "行首不应是闭标点: {pair:?}"
            );
            let prev_last = pair[0].chars().last().expect("非空行");
            assert!(
                !matches!(prev_last, '（' | '“' | '《' | '【'),
                "行尾不应是开标点: {pair:?}"
            );
        }
    }

    #[test]
    fn text_layout_wraps_when_exceeds_width() {
        let (engine, font) = text_engine_with_test_font();
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"font-size: 16px; width: 80px\">hello world</div></body></html>",
        );
        let tree = layout_with_text(&document, &[], 200.0, 100.0, Some(&engine), Some(font));
        let root = tree.root.as_ref().expect("root");
        let a = find_box(root, "a", &document).expect("a");
        let text_box = text_child(a);
        assert!(
            text_box.text_lines.len() >= 2,
            "lines: {:?}",
            text_box.text_lines
        );
        for line in &text_box.text_lines {
            assert!(line.width <= 80.0 + 0.01, "line {line:?} 超宽");
        }
        let joined: String = text_box
            .text_lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(joined.contains("hello"));
        assert!(joined.contains("world"));
    }

    #[test]
    fn text_white_space_nowrap_and_ellipsis_truncate_line() {
        let (engine, font) = text_engine_with_test_font();
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"font-size: 16px; width: 80px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis\">hello world</div></body></html>",
        );
        let tree = layout_with_text(&document, &[], 200.0, 100.0, Some(&engine), Some(font));
        let root = tree.root.as_ref().expect("root");
        let a = find_box(root, "a", &document).expect("a");
        let text_box = text_child(a);
        assert_eq!(
            text_box.text_lines.len(),
            1,
            "nowrap 应只有一行: {:?}",
            text_box.text_lines
        );
        let line = &text_box.text_lines[0];
        assert!(
            line.text.ends_with('…'),
            "应截断并带省略号: {:?}",
            line.text
        );
        assert!(
            line.width <= 80.0 + 0.01,
            "截断后行宽应不超宽: {}",
            line.width
        );
    }

    #[test]
    fn line_height_number_and_px_affect_height() {
        let (engine, font) = text_engine_with_test_font();
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"font-size: 16px; line-height: 2\">hello</div><div id=\"b\" style=\"font-size: 16px; line-height: 20px\">hello</div></body></html>",
        );
        let tree = layout_with_text(&document, &[], 500.0, 300.0, Some(&engine), Some(font));
        let root = tree.root.as_ref().expect("root");
        let a = find_box(root, "a", &document).expect("a");
        let b = find_box(root, "b", &document).expect("b");
        let text_a = text_child(a);
        let text_b = text_child(b);
        assert!(
            (text_a.rect.height - 32.0).abs() < 0.01,
            "height={}",
            text_a.rect.height
        );
        assert!(
            (text_b.rect.height - 20.0).abs() < 0.01,
            "height={}",
            text_b.rect.height
        );
    }

    #[test]
    fn font_family_selects_font_from_engine() {
        let (engine, font) = text_engine_with_test_font();
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"font-family: 'JetBrains Mono', monospace; font-size: 16px\">hi</div></body></html>",
        );
        let tree = layout_with_text(&document, &[], 500.0, 300.0, Some(&engine), None);
        let root = tree.root.as_ref().expect("root");
        let a = find_box(root, "a", &document).expect("a");
        let text_box = text_child(a);
        let expected = engine.shape(font, "hi", 16.0).expect("shape").width;
        assert!(text_box.rect.width > 0.0);
        assert!((text_box.rect.width - expected).abs() < 0.01);
    }

    #[test]
    fn font_weight_selects_bold_face_from_loaded_family() {
        let fonts_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        let mut engine = TextEngine::new();
        let regular = engine
            .load_font_file(fonts_dir.join("JetBrainsMono-Regular.ttf"))
            .expect("regular");
        let bold = engine
            .load_font_file(fonts_dir.join("JetBrainsMono-Bold.ttf"))
            .expect("bold");
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"font-family: 'JetBrains Mono'; font-size: 16px; font-weight: bold\">hi</div><div id=\"b\" style=\"font-family: 'JetBrains Mono'; font-size: 16px\">hi</div></body></html>",
        );
        let tree = layout_with_text(&document, &[], 400.0, 300.0, Some(&engine), Some(regular));
        let root = tree.root.as_ref().expect("root");
        let a_text = text_child(find_box(root, "a", &document).expect("a"));
        assert_eq!(a_text.text_lines[0].font, Some(bold));
        let b_text = text_child(find_box(root, "b", &document).expect("b"));
        assert_eq!(b_text.text_lines[0].font, Some(regular));
        assert_eq!(
            engine.query_font_weight("JetBrains Mono", 700.0),
            Some(bold)
        );
    }

    #[test]
    fn text_line_carries_text_decoration_from_ancestor() {
        let (engine, font) = text_engine_with_test_font();
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"font-size: 16px; text-decoration: underline dotted\"><span id=\"b\">hi</span></div></body></html>",
        );
        let tree = layout_with_text(&document, &[], 300.0, 200.0, Some(&engine), Some(font));
        let root = tree.root.as_ref().expect("root");
        let _a = find_box(root, "a", &document).expect("a");
        let b = find_box(root, "b", &document).expect("b");
        let text_box = text_child(b);
        let line = &text_box.text_lines[0];
        assert_eq!(line.decorations.len(), 1);
        assert!(line.decorations[0].lines.underline);
        assert_eq!(
            line.decorations[0].style,
            crate::services::stylo::TextDecorationStyle::Dotted
        );
    }

    #[test]
    fn line_clamp_truncates_to_max_lines_with_ellipsis() {
        let (engine, font) = text_engine_with_test_font();
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"font-size: 16px; width: 60px; -webkit-line-clamp: 2\">one two three four five six seven</div></body></html>",
        );
        let tree = layout_with_text(&document, &[], 300.0, 300.0, Some(&engine), Some(font));
        let root = tree.root.as_ref().expect("root");
        let a = find_box(root, "a", &document).expect("a");
        let text_box = text_child(a);
        assert_eq!(
            text_box.text_lines.len(),
            2,
            "应截到 2 行: {:?}",
            text_box.text_lines
        );
        let last = &text_box.text_lines[1];
        assert!(last.text.ends_with('…'), "末行应带省略号: {:?}", last.text);
        assert!(last.width <= 60.0 + 0.01, "末行不应超宽: {}", last.width);

        // `line-clamp: none` → 不受限，折成更多行。
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"font-size: 16px; width: 60px; line-clamp: none\">one two three four five six seven</div></body></html>",
        );
        let tree = layout_with_text(&document, &[], 300.0, 300.0, Some(&engine), Some(font));
        let root = tree.root.as_ref().expect("root");
        let a = find_box(root, "a", &document).expect("a");
        assert!(text_child(a).text_lines.len() > 2);
    }

    #[test]
    fn elliptical_border_radius_resolves_axes_against_width_and_height() {
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"width: 100px; height: 40px; border-radius: 50%\"></div><div id=\"b\" style=\"width: 100px; height: 40px; border-radius: 10px / 20px\"></div></body></html>",
        );
        let tree = layout(&document, &[], 400.0, 400.0);
        let root = tree.root.as_ref().expect("root");
        let a = find_box(root, "a", &document).expect("a");
        // 水平百分比相对宽 100 → 50；垂直相对高 40 → 20。
        assert_eq!(a.border_radius, [50.0; 4]);
        assert_eq!(a.border_radius_y, [20.0; 4]);
        let b = find_box(root, "b", &document).expect("b");
        assert_eq!(b.border_radius, [10.0; 4]);
        assert_eq!(b.border_radius_y, [20.0; 4]);
    }

    #[test]
    fn text_align_offsets_text_boxes_and_lines() {
        let (engine, font) = text_engine_with_test_font();
        let document = Document::parse_html(
            "<html><body><div id=\"c\" style=\"font-size: 16px; width: 200px; text-align: center\">hi</div><div id=\"r\" style=\"font-size: 16px; width: 200px; text-align: right\">hi</div><div id=\"l\" style=\"font-size: 16px; width: 200px; text-align: left\">hi</div></body></html>",
        );
        let tree = layout_with_text(&document, &[], 400.0, 400.0, Some(&engine), Some(font));
        let root = tree.root.as_ref().expect("root");
        let center = text_child(find_box(root, "c", &document).expect("c"));
        let right = text_child(find_box(root, "r", &document).expect("r"));
        let left = text_child(find_box(root, "l", &document).expect("l"));
        assert!(center.rect.width > 0.0);
        assert!(
            (center.rect.x - (200.0 - center.rect.width) / 2.0).abs() < 0.01,
            "center x={} width={}",
            center.rect.x,
            center.rect.width
        );
        assert!(
            (right.rect.x - (200.0 - right.rect.width)).abs() < 0.01,
            "right x={} width={}",
            right.rect.x,
            right.rect.width
        );
        assert!(left.rect.x.abs() < 0.01, "left x={}", left.rect.x);

        // 多行居中：较短的行在文本盒内也有居中偏移。
        let document = Document::parse_html(
            "<html><body><div id=\"m\" style=\"font-size: 16px; width: 60px; text-align: center\">one two three</div></body></html>",
        );
        let tree = layout_with_text(&document, &[], 400.0, 400.0, Some(&engine), Some(font));
        let root = tree.root.as_ref().expect("root");
        let text_box = text_child(find_box(root, "m", &document).expect("m"));
        assert!(text_box.text_lines.len() >= 2);
        let narrower = text_box
            .text_lines
            .iter()
            .min_by(|a, b| a.width.total_cmp(&b.width))
            .expect("line");
        assert!(
            narrower.align_offset > 0.0,
            "较短行应在盒内居中: width={} box={}",
            narrower.width,
            text_box.rect.width
        );
    }

    #[test]
    fn text_transform_uppercase_and_capitalize_shape_transformed_text() {
        let (engine, font) = text_engine_with_test_font();
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"font-size: 16px; text-transform: uppercase\">ab</div><div id=\"b\" style=\"font-size: 16px; text-transform: capitalize\">hello world</div></body></html>",
        );
        let tree = layout_with_text(&document, &[], 400.0, 400.0, Some(&engine), Some(font));
        let root = tree.root.as_ref().expect("root");
        let a = text_child(find_box(root, "a", &document).expect("a"));
        assert_eq!(a.text_lines[0].text, "AB");
        assert_eq!(a.text.as_deref(), Some("ab"), "原文保留在 text 字段");
        let b = text_child(find_box(root, "b", &document).expect("b"));
        assert_eq!(b.text_lines[0].text, "Hello World");
    }

    #[test]
    fn font_variant_numeric_tabular_nums_shapes_digits() {
        let (engine, font) = text_engine_with_test_font();
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"font-size: 16px; font-variant-numeric: tabular-nums\">123</div></body></html>",
        );
        let tree = layout_with_text(&document, &[], 400.0, 200.0, Some(&engine), Some(font));
        let root = tree.root.as_ref().expect("root");
        let text_box = text_child(find_box(root, "a", &document).expect("a"));
        assert_eq!(text_box.text_lines.len(), 1);
        assert_eq!(text_box.text_lines[0].text, "123");
        assert_eq!(text_box.text_lines[0].glyphs.len(), 3);
        assert!(text_box.text_lines[0].width > 0.0);
    }

    #[test]
    fn aspect_ratio_derives_height_from_width() {
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"width: 200px; aspect-ratio: 2 / 1\"></div><div id=\"b\" style=\"width: 160px; aspect-ratio: 16 / 10\"></div><div id=\"c\" style=\"width: 100px; height: 30px; aspect-ratio: 1\"></div></body></html>",
        );
        let tree = layout(&document, &[], 400.0, 400.0);
        let root = tree.root.as_ref().expect("root");
        let a = find_box(root, "a", &document).expect("a");
        assert!(
            (a.rect.height - 100.0).abs() < 0.01,
            "a height={}",
            a.rect.height
        );
        let b = find_box(root, "b", &document).expect("b");
        assert!(
            (b.rect.height - 100.0).abs() < 0.01,
            "b height={}",
            b.rect.height
        );
        // 显式 height 优先于 aspect-ratio。
        let c = find_box(root, "c", &document).expect("c");
        assert!(
            (c.rect.height - 30.0).abs() < 0.01,
            "c height={}",
            c.rect.height
        );
    }

    #[test]
    fn word_break_controls_long_word_wrapping() {
        let (engine, font) = text_engine_with_test_font();
        let lines_for = |extra: &str| -> usize {
            let document = Document::parse_html(&format!(
                "<html><body><div id=\"a\" style=\"font-size: 16px; width: 50px; {extra}\">abcdefghij</div></body></html>"
            ));
            let tree = layout_with_text(&document, &[], 300.0, 200.0, Some(&engine), Some(font));
            let root = tree.root.as_ref().expect("root");
            let a = find_box(root, "a", &document).expect("a");
            text_child(a).text_lines.len()
        };
        // 默认不允许词内折行：长词溢出，仍为 1 行。
        assert_eq!(lines_for(""), 1);
        assert_eq!(lines_for("word-break: normal"), 1);
        assert_eq!(lines_for("word-break: keep-all"), 1);
        // 允许词内折行：折成多行。
        assert!(lines_for("word-break: break-all") >= 2);
        assert!(lines_for("overflow-wrap: break-word") >= 2);
        assert!(lines_for("overflow-wrap: anywhere") >= 2);
        assert!(lines_for("word-break: break-word") >= 2);
        assert!(lines_for("word-wrap: break-word") >= 2);
    }

    #[test]
    fn font_style_and_stretch_layout_path_uses_resolved_font() {
        let (engine, font) = text_engine_with_test_font();
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"font-family: 'JetBrains Mono'; font-size: 16px; font-style: italic; font-stretch: 75%\">hi</div></body></html>",
        );
        let tree = layout_with_text(&document, &[], 400.0, 200.0, Some(&engine), Some(font));
        let root = tree.root.as_ref().expect("root");
        let text_box = text_child(find_box(root, "a", &document).expect("a"));
        assert_eq!(text_box.text_lines.len(), 1);
        assert_eq!(text_box.text_lines[0].font, Some(font));
        assert_eq!(text_box.text_lines[0].glyphs.len(), 2);
    }

    #[test]
    fn object_fit_reaches_layout_box() {
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"object-fit: cover\"></div><div id=\"b\" style=\"object-fit: contain\"></div></body></html>",
        );
        let tree = layout(&document, &[], 200.0, 100.0);
        let root = tree.root.as_ref().expect("root");
        let a = find_box(root, "a", &document).expect("a");
        assert_eq!(a.object_fit, ObjectFit::Cover);
        let b = find_box(root, "b", &document).expect("b");
        assert_eq!(b.object_fit, ObjectFit::Contain);
    }

    #[test]
    fn box_sizing_controls_padding_inclusion() {
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"width: 100px; height: 40px; padding: 10px; box-sizing: border-box\"></div><div id=\"b\" style=\"width: 100px; height: 40px; padding: 10px\"></div><div id=\"c\" style=\"width: 50px; min-width: 80px; padding: 10px; box-sizing: border-box\"></div></body></html>",
        );
        let tree = layout(&document, &[], 400.0, 400.0);
        let root = tree.root.as_ref().expect("root");
        // border-box：外盒 100×40，内容区 80×20。
        let a = find_box(root, "a", &document).expect("a");
        assert_eq!((a.rect.width, a.rect.height), (100.0, 40.0));
        assert_eq!((a.content_rect.width, a.content_rect.height), (80.0, 20.0));
        // 默认 content-box：外盒 100+20 / 40+20，内容区 100×40。
        let b = find_box(root, "b", &document).expect("b");
        assert_eq!((b.rect.width, b.rect.height), (120.0, 60.0));
        assert_eq!((b.content_rect.width, b.content_rect.height), (100.0, 40.0));
        // border-box 下的 min-width 也包含 padding。
        let c = find_box(root, "c", &document).expect("c");
        assert_eq!(c.rect.width, 80.0);
        assert_eq!(c.content_rect.width, 60.0);
    }

    #[test]
    fn children_paint_order_follows_z_index_and_position() {
        let document = Document::parse_html(
            "<html><body><div id=\"parent\"><div id=\"high\" style=\"position: absolute; z-index: 10; width: 10px; height: 10px\"></div><div id=\"low\" style=\"position: relative; z-index: 1; width: 10px; height: 10px\"></div><div id=\"neg\" style=\"position: relative; z-index: -1; width: 10px; height: 10px\"></div><div id=\"static1\" style=\"width: 10px; height: 10px\"></div><div id=\"pos\" style=\"position: relative; width: 10px; height: 10px\"></div></div></body></html>",
        );
        let tree = layout(&document, &[], 200.0, 200.0);
        let root = tree.root.as_ref().expect("root");
        let parent = find_box(root, "parent", &document).expect("parent");
        let ids: Vec<&str> = parent
            .children
            .iter()
            .filter_map(|child| document.get_attribute(child.node, "id"))
            .collect();
        // (z-index, 是否定位) 升序：负值 → 静态(0,0) → 定位无 z(0,1) → z1 → z10。
        assert_eq!(ids, vec!["neg", "static1", "pos", "low", "high"]);
    }

    #[test]
    fn word_spacing_reaches_text_layout_width() {
        let (engine, font) = text_engine_with_test_font();
        let measure = |extra: &str| -> f32 {
            let html = format!(
                "<html><body><div id=\"a\" style=\"width:500px;font-size:16px;{extra}\">a b</div></body></html>"
            );
            let document = Document::parse_html(&html);
            let tree = layout_with_text(&document, &[], 500.0, 300.0, Some(&engine), Some(font));
            let root = tree.root.as_ref().expect("root");
            let text_box = text_child(find_box(root, "a", &document).expect("a"));
            text_box.text_lines[0].width
        };
        let base = measure("");
        let spaced = measure("word-spacing: 10px;");
        assert!(
            (spaced - base - 10.0).abs() < 0.5,
            "base={base} spaced={spaced}"
        );
    }

    #[test]
    fn text_indent_shifts_first_line_of_block() {
        let document = Document::parse_html(
            "<html><body style=\"margin:0\"><div id=\"a\" style=\"width:200px;font-size:20px;text-indent:0.12em\">hello world</div></body></html>",
        );
        let tree = layout(&document, &[], 200.0, 100.0);
        let root = tree.root.as_ref().expect("root");
        let a = find_box(root, "a", &document).expect("a");
        let text_box = text_child(a);
        assert_eq!(text_box.text_lines.len(), 1);
        assert!(
            (text_box.text_lines[0].indent_offset - 2.4).abs() < 0.01,
            "indent_offset={}",
            text_box.text_lines[0].indent_offset
        );
    }

    #[test]
    fn truncate_with_ellipsis_binary_search_matches_greedy_prefix() {
        let (engine, font) = text_engine_with_test_font();
        let options = TextShapeOptions::default();
        for text in ["abcdefghij", "中文测试文本一二三四", "a 中 b 文 c"] {
            let full = measure_text_width(&engine, font, text, 16.0, &options);
            for limit in [10.0, 25.0, 50.0, 80.0, full + 1.0] {
                let got = truncate_with_ellipsis(&engine, font, text, 16.0, &options, limit);
                let rendered = measure_text_width(&engine, font, &got, 16.0, &options);
                assert!(
                    rendered <= limit + 0.5,
                    "text={text} limit={limit} got={got} width={rendered}"
                );
                // 若未截断，必须等于原文；若截断，必须包含省略号。
                if got != text {
                    assert!(got.ends_with('…'), "text={text} got={got}");
                }
                // 与逐字符贪心结果一致（同单调宽度假设下）。
                let expected =
                    if measure_text_width(&engine, font, text, 16.0, &options) <= limit + 0.5 {
                        text.to_owned()
                    } else {
                        let mut chars: Vec<char> = text.chars().collect();
                        let mut found = String::new();
                        while !chars.is_empty() {
                            chars.pop();
                            let candidate: String = chars.iter().collect();
                            let candidate = format!("{candidate}…");
                            if measure_text_width(&engine, font, &candidate, 16.0, &options)
                                <= limit + 0.5
                            {
                                found = candidate;
                                break;
                            }
                        }
                        found
                    };
                assert_eq!(got, expected, "text={text} limit={limit}");
            }
        }
    }

    #[test]
    fn wrap_text_preserves_break_rules_without_clone() {
        let (engine, font) = text_engine_with_test_font();
        let options = TextShapeOptions::default();
        let lines = wrap_text(
            &engine,
            font,
            "中文测试中文测试",
            16.0,
            &options,
            40.0,
            WordBreak::Normal,
            OverflowWrap::Normal,
        );
        assert!(lines.len() > 1, "应发生 CJK 折行: {lines:?}");
        assert!(lines.iter().all(|line| !line.is_empty()));
        assert_eq!(lines.join(""), "中文测试中文测试", "折行不应丢字符");
        let break_all = wrap_text(
            &engine,
            font,
            "abcdefghij",
            16.0,
            &options,
            40.0,
            WordBreak::BreakAll,
            OverflowWrap::Normal,
        );
        assert!(
            break_all.len() > 1,
            "break-all 应允许词内折行: {break_all:?}"
        );
        assert_eq!(break_all.join(""), "abcdefghij");
    }

    #[test]
    fn wrap_text_keeps_unbreakable_word_on_one_line() {
        let (engine, font) = text_engine_with_test_font();
        let options = TextShapeOptions::default();
        let word = "a".repeat(400);
        let lines = wrap_text(
            &engine,
            font,
            &word,
            16.0,
            &options,
            40.0,
            WordBreak::Normal,
            OverflowWrap::Normal,
        );
        assert_eq!(lines, vec![word.clone()], "不可断词应整词留在单行溢出");
        let mixed = format!("{word} tail");
        let lines = wrap_text(
            &engine,
            font,
            &mixed,
            16.0,
            &options,
            40.0,
            WordBreak::Normal,
            OverflowWrap::Normal,
        );
        assert_eq!(lines, vec![word, "tail".to_owned()]);
    }
}
