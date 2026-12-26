//! 行内格式化上下文（IFC）。
//!
//! 1. 把块容器内的行内级子树（文本、inline 盒、原子行内盒、`<br>`）展开成扁平 item 列表，
//!    文本按折行机会切成不可折片段；
//! 2. 逐行贪心排布：丢弃行首空白、行尾空白挂起、按 `text-align` 对齐、首行 `text-indent`；
//! 3. 生成行盒度量与 `LayoutBox` 子树（文本盒 / 行内元素盒 / 原子行内盒）。
//!
//! 性能：item/片段只存样式所属的元素节点 id，需要样式时再从 `LayoutContext::style_of` 借用
//! （避免逐个片段克隆带 `custom_properties` 的 `ComputedStyle`）。

use std::collections::HashMap;

use crate::services::dom::{NodeId, NodeKind};
use crate::services::layout::{
    BorderSide, CaretBox, LayoutBox, LayoutContext, LayoutRect, SelectionBox, TextLine,
    TextShapeOptions, apply_text_transform, can_break_between, element_layout_box,
    estimate_text_width, layout_text_node, measure_text_width, resolve_border, text_align_offset,
    translate_box,
};
use crate::services::stylo::{
    BackgroundRepeat, BackgroundSize, BlendMode, BoxSizing, ComputedStyle, CursorKind, Dimension,
    Display, LineHeight, ObjectFit, ObjectPosition, Overflow, OverflowWrap, PointerEvents, Rgba,
    TextAlign, TransformOrigin, Visibility, WhiteSpace, WordBreak,
};
use crate::services::taffy;
use crate::services::text::FontId;

/// 行内排版的子结果：容器内容盒内的子盒（绝对坐标）与占用尺寸。
pub(crate) struct InlineLayoutResult {
    /// 容器内容盒内的子盒（DOM 顺序）。
    pub boxes: Vec<LayoutBox>,
    /// 最宽行宽（不含被丢弃的行首/行尾空白）。
    pub width: f32,
    /// 行盒总高。
    pub height: f32,
}

/// 行内排版 item。
#[derive(Clone)]
enum Item {
    /// 不可折的文本片段；`is_space` 为行内空白（可丢弃 / 挂起）。
    Piece {
        node: NodeId,
        style_node: NodeId,
        text: String,
        is_space: bool,
        breakable_before: bool,
    },
    BoxStart {
        node: NodeId,
    },
    BoxEnd {
        node: NodeId,
    },
    Atomic {
        node: NodeId,
        breakable_before: bool,
    },
    HardBreak,
}

/// 文本流中的折行状态（跨 inline 盒边界延续）。
#[derive(Default)]
struct BreakState {
    prev_last_char: Option<char>,
    prev_atomic: bool,
}

impl BreakState {
    fn reset(&mut self) {
        self.prev_last_char = None;
        self.prev_atomic = false;
    }
}

/// CSS 可折叠空白字符（注意 U+00A0 不折叠）。
fn is_collapsible_whitespace(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\r' | '\u{000C}')
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for character in text.chars() {
        if is_collapsible_whitespace(character) {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(character);
            in_space = false;
        }
    }
    out
}

/// 一个元素样式对应的文本整形上下文（字体 + 选项）；每个 run 内按样式节点缓存。
struct StyleText {
    font: Option<FontId>,
    options: TextShapeOptions,
    font_size: f32,
}

fn resolve_style_text(context: &LayoutContext<'_>, style: &ComputedStyle) -> StyleText {
    let (font, fallbacks) = context.resolve_font_fallbacks(style);
    let mut options = TextShapeOptions::from_style(style);
    options.fallbacks = fallbacks;
    StyleText {
        font,
        options,
        font_size: style.font_size,
    }
}

fn measure_with(context: &LayoutContext<'_>, style_text: &StyleText, text: &str) -> f32 {
    match (context.text_engine, style_text.font) {
        (Some(engine), Some(font)) => measure_text_width(
            engine,
            font,
            text,
            style_text.font_size,
            &style_text.options,
        ),
        _ => estimate_text_width(text, style_text.font_size),
    }
}

fn shape_text_line(
    context: &LayoutContext<'_>,
    style: &ComputedStyle,
    style_text: &StyleText,
    text: &str,
    width: f32,
) -> TextLine {
    let (glyphs, ascent, descent, natural_height, line_font) =
        match (context.text_engine, style_text.font) {
            (Some(engine), Some(font)) => {
                match engine.shape_styled_with_fallbacks(
                    font,
                    &style_text.options.fallbacks,
                    text,
                    style_text.font_size,
                    style_text.options.letter_spacing,
                    style_text.options.word_spacing,
                    style_text.options.variant,
                    style_text.options.kerning,
                    &style_text.options.features,
                ) {
                    Some(shaped) => (
                        shaped.glyphs,
                        shaped.ascent,
                        shaped.descent,
                        shaped.height,
                        Some(font),
                    ),
                    None => (
                        Vec::new(),
                        style_text.font_size * 0.8,
                        style_text.font_size * 0.2,
                        style_text.font_size * 1.2,
                        None,
                    ),
                }
            }
            _ => (
                Vec::new(),
                style_text.font_size * 0.8,
                style_text.font_size * 0.2,
                style_text.font_size * 1.2,
                None,
            ),
        };
    let height = match style.line_height {
        LineHeight::Normal => natural_height,
        LineHeight::Number(number) => number * style_text.font_size,
        LineHeight::Px(px) => px,
    };
    // CSS 半行距：line-height 小于内容区时 leading 为负，基线相应上移。
    // 不能钳到 0，否则降部/中文下沿会被 overflow 裁掉。
    let leading = height - (ascent + descent);
    let baseline = leading / 2.0 + ascent;
    TextLine {
        text: text.to_owned(),
        width,
        height,
        baseline,
        glyphs,
        font: line_font,
        font_size: style_text.font_size,
        color: style.color,
        text_shadows: style.text_shadows.clone(),
        decorations: style.text_decorations.clone(),
        align_offset: 0.0,
        indent_offset: 0.0,
        top_offset: 0.0,
    }
}

fn nearest_element_node(context: &LayoutContext<'_>, node: NodeId) -> Option<NodeId> {
    let mut current = context.document.parent(node).ok().flatten();
    while let Some(id) = current {
        if context.document.element(id).is_some() {
            return Some(id);
        }
        current = context.document.parent(id).ok().flatten();
    }
    None
}

fn is_atomic_inline(style: &ComputedStyle, tag: &str) -> bool {
    matches!(
        style.display,
        Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
    ) || matches!(
        tag,
        "img" | "svg" | "canvas" | "video" | "audio" | "iframe" | "input" | "select" | "textarea"
    )
}

/// 无需子布局的直接尺寸原子盒（替换元素）。
fn is_replaced_leaf_inline(tag: &str) -> bool {
    matches!(tag, "img" | "svg" | "canvas" | "video" | "audio" | "iframe")
}

fn can_break_in_text(prev: char, ch: char, break_all: bool, keep_all: bool) -> bool {
    if break_all {
        return true;
    }
    if keep_all {
        return false;
    }
    can_break_between(prev, ch, false)
}

fn boundary_breakable(
    prev_char: Option<char>,
    first: char,
    prev_atomic: bool,
    break_all: bool,
    keep_all: bool,
) -> bool {
    match prev_char {
        Some(prev) => can_break_in_text(prev, first, break_all, keep_all),
        None => prev_atomic,
    }
}

/// 收集容器内一段行内级内容为扁平 item 列表。
fn collect_items(
    context: &LayoutContext<'_>,
    container: NodeId,
    container_style: &ComputedStyle,
    children: &[NodeId],
    items: &mut Vec<Item>,
    state: &mut BreakState,
) {
    for &child in children {
        match context.document.node(child).map(|node| node.kind()) {
            Some(NodeKind::Text(text)) => {
                let style_node = nearest_element_node(context, child).unwrap_or(container);
                let style = context.style_of(style_node).unwrap_or(container_style);
                collect_text(text, style_node, style, child, state, items);
            }
            Some(NodeKind::Element(_)) => {
                let Some(style) = context.style_of(child) else {
                    continue;
                };
                if style.display == Display::None {
                    continue;
                }
                let tag = context
                    .document
                    .element(child)
                    .map(|element| element.tag_name().to_owned())
                    .unwrap_or_default();
                if tag == "br" {
                    items.push(Item::HardBreak);
                    state.reset();
                    continue;
                }
                if is_atomic_inline(style, &tag) {
                    let breakable_before = state.prev_last_char.is_some() || state.prev_atomic;
                    items.push(Item::Atomic {
                        node: child,
                        breakable_before,
                    });
                    state.prev_last_char = None;
                    state.prev_atomic = true;
                    continue;
                }
                if style.display == Display::Inline {
                    items.push(Item::BoxStart { node: child });
                    let sub_children = taffy::ordered_children(context, child);
                    collect_items(context, container, style, &sub_children, items, state);
                    items.push(Item::BoxEnd { node: child });
                }
                // 块级子节点不会出现在 run 中，忽略。
            }
            _ => {}
        }
    }
}

fn collect_text(
    text: &str,
    style_node: NodeId,
    style: &ComputedStyle,
    node: NodeId,
    state: &mut BreakState,
    items: &mut Vec<Item>,
) {
    let transformed = apply_text_transform(text, style.text_transform);
    let source = transformed.as_deref().unwrap_or(text);
    match style.white_space {
        WhiteSpace::Pre | WhiteSpace::PreWrap => {
            let allow_wrap = style.white_space == WhiteSpace::PreWrap;
            for (index, segment) in source.split('\n').enumerate() {
                if index > 0 {
                    items.push(Item::HardBreak);
                    state.reset();
                }
                if segment.is_empty() {
                    continue;
                }
                push_text_pieces(segment, style_node, style, node, allow_wrap, state, items);
            }
        }
        _ => {
            let collapsed = collapse_whitespace(source);
            let allow_wrap = style.white_space == WhiteSpace::Normal;
            push_text_pieces(
                &collapsed, style_node, style, node, allow_wrap, state, items,
            );
        }
    }
}

fn push_text_pieces(
    segment: &str,
    style_node: NodeId,
    style: &ComputedStyle,
    node: NodeId,
    allow_wrap: bool,
    state: &mut BreakState,
    items: &mut Vec<Item>,
) {
    if segment.is_empty() {
        return;
    }
    if !allow_wrap {
        // NoWrap / Pre：整段不可折，保留空白（Pre 的换行已拆成 HardBreak）。
        items.push(Item::Piece {
            node,
            style_node,
            text: segment.to_owned(),
            is_space: false,
            breakable_before: false,
        });
        state.prev_last_char = segment.chars().last();
        state.prev_atomic = false;
        return;
    }
    let break_all = matches!(style.word_break, WordBreak::BreakAll)
        || matches!(style.overflow_wrap, OverflowWrap::Anywhere);
    let keep_all = matches!(style.word_break, WordBreak::KeepAll);
    let mut current = String::new();
    let mut current_breakable = false;
    let mut first = true;
    for character in segment.chars() {
        if is_collapsible_whitespace(character) {
            if !current.is_empty() {
                items.push(Item::Piece {
                    node,
                    style_node,
                    text: std::mem::take(&mut current),
                    is_space: false,
                    breakable_before: current_breakable,
                });
            }
            let breakable_before = if first {
                boundary_breakable(
                    state.prev_last_char,
                    ' ',
                    state.prev_atomic,
                    break_all,
                    keep_all,
                )
            } else {
                true
            };
            items.push(Item::Piece {
                node,
                style_node,
                text: " ".to_owned(),
                is_space: true,
                breakable_before,
            });
            first = false;
            current_breakable = true;
            continue;
        }
        if current.is_empty() {
            current_breakable = if first {
                boundary_breakable(
                    state.prev_last_char,
                    character,
                    state.prev_atomic,
                    break_all,
                    keep_all,
                )
            } else {
                true
            };
            current.push(character);
        } else {
            let previous = current.chars().last().unwrap_or(character);
            if can_break_in_text(previous, character, break_all, keep_all) {
                items.push(Item::Piece {
                    node,
                    style_node,
                    text: std::mem::take(&mut current),
                    is_space: false,
                    breakable_before: current_breakable,
                });
                current_breakable = true;
                current.push(character);
            } else {
                current.push(character);
            }
        }
        first = false;
    }
    if !current.is_empty() {
        items.push(Item::Piece {
            node,
            style_node,
            text: current,
            is_space: false,
            breakable_before: current_breakable,
        });
    }
    state.prev_last_char = segment.chars().last();
    state.prev_atomic = false;
}

fn resolve_dimension(dimension: &Dimension, basis: f32, viewport: (f32, f32)) -> f32 {
    dimension
        .resolve_px_with_viewport(basis, viewport.0, viewport.1)
        .unwrap_or(0.0)
}

/// 把一个元素的高度解析为 definite 像素：Percent 沿祖先链找最近的 definite 高度作基准；
/// 遇到 Auto 或无祖先则返回 `None`（indefinite）。
fn resolve_definite_height(context: &LayoutContext<'_>, node: NodeId) -> Option<f32> {
    let mut cur = node;
    let mut ratio = 1.0_f32;
    for _ in 0..16 {
        let style = context.style_of(cur)?;
        match &style.height {
            Dimension::Px(h) => return Some((*h * ratio).max(0.0)),
            Dimension::Percent(p) => {
                ratio *= *p / 100.0;
                cur = context.document.parent(cur).ok().flatten()?;
            }
            _ => return None,
        }
    }
    None
}

fn resolved_line_height(style: &ComputedStyle) -> f32 {
    match style.line_height {
        LineHeight::Normal => style.font_size * 1.2,
        LineHeight::Number(number) => number * style.font_size,
        LineHeight::Px(px) => px,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EdgeSide {
    Left,
    Right,
}

/// 行内盒一侧的水平占用（margin + border + padding）。
fn horizontal_edge(style: &ComputedStyle, side: EdgeSide, basis: f32, viewport: (f32, f32)) -> f32 {
    let (margin, padding, border_index) = match side {
        EdgeSide::Left => (&style.margin.left, &style.padding.left, 3),
        EdgeSide::Right => (&style.margin.right, &style.padding.right, 1),
    };
    let border = resolve_border(style);
    resolve_dimension(margin, basis, viewport)
        + border[border_index].width
        + resolve_dimension(padding, basis, viewport)
}

/// 一行里放置好的片段（`x` 相对容器内容盒左缘，未加对齐偏移）。
struct PlacedFrag {
    node: NodeId,
    style_node: NodeId,
    x: f32,
    visible: bool,
    kind: PlacedKind,
}

enum PlacedKind {
    Text { template: TextLine },
    Atomic { layout: Box<LayoutBox> },
}

struct BuiltLine {
    frags: Vec<PlacedFrag>,
    ascent: f32,
    height: f32,
    used_width: f32,
    /// 是否以强制换行结尾（`text-align: justify` 不对它拉伸）。
    ends_paragraph: bool,
}

fn finish_line(
    cur: &mut Vec<PlacedFrag>,
    cur_width: f32,
    container_style: &ComputedStyle,
    lines: &mut Vec<BuiltLine>,
) {
    if cur.is_empty() {
        let line_height = resolved_line_height(container_style);
        let ascent = line_height * 0.8;
        lines.push(BuiltLine {
            frags: Vec::new(),
            ascent,
            height: line_height,
            used_width: 0.0,
            ends_paragraph: false,
        });
        return;
    }
    let mut ascent = 0.0_f32;
    let mut descent = 0.0_f32;
    for frag in cur.iter() {
        match &frag.kind {
            PlacedKind::Text { template } => {
                ascent = ascent.max(template.baseline.max(0.0));
                descent = descent.max((template.height - template.baseline).max(0.0));
            }
            PlacedKind::Atomic { layout } => {
                ascent = ascent.max(layout.rect.height.max(0.0));
            }
        }
    }
    let height = (ascent + descent).max(0.0);
    lines.push(BuiltLine {
        frags: std::mem::take(cur),
        ascent,
        height,
        used_width: cur_width,
        ends_paragraph: false,
    });
}

#[allow(clippy::too_many_arguments)]
fn push_text_frag(
    context: &LayoutContext<'_>,
    text_cache: &mut HashMap<NodeId, StyleText>,
    cur: &mut Vec<PlacedFrag>,
    cur_width: &mut f32,
    node: NodeId,
    style_node: NodeId,
    style: &ComputedStyle,
    text: &str,
    width: f32,
    leading: f32,
) {
    let x = *cur_width + leading;
    let style_text = text_cache
        .entry(style_node)
        .or_insert_with(|| resolve_style_text(context, style));
    let template = shape_text_line(context, style, style_text, text, width);
    cur.push(PlacedFrag {
        node,
        style_node,
        x,
        visible: style.visibility == Visibility::Visible,
        kind: PlacedKind::Text { template },
    });
    *cur_width = x + width;
}

fn push_atomic_frag(
    cur: &mut Vec<PlacedFrag>,
    cur_width: &mut f32,
    node: NodeId,
    layout: Box<LayoutBox>,
    leading: f32,
) {
    let x = *cur_width + leading;
    let width = layout.rect.width.max(0.0);
    cur.push(PlacedFrag {
        node,
        style_node: node,
        x,
        visible: true,
        kind: PlacedKind::Atomic { layout },
    });
    *cur_width = x + width;
}

/// 属性长度值：数字（px）或百分比（相对可用宽度）。
enum AttrLength {
    Px(f32),
    Percent(f32),
}

fn attribute_length_raw(
    context: &LayoutContext<'_>,
    node: NodeId,
    name: &str,
) -> Option<AttrLength> {
    let text = context.document.get_attribute(node, name)?.trim();
    if let Some(percent) = text.strip_suffix('%') {
        return percent
            .parse::<f32>()
            .ok()
            .filter(|value| *value > 0.0)
            .map(AttrLength::Percent);
    }
    let number = text.strip_suffix("px").unwrap_or(text);
    number
        .parse::<f32>()
        .ok()
        .filter(|value| *value > 0.0)
        .map(AttrLength::Px)
}

/// 属性长度解析为像素；百分比相对 `available_width`（行内替换元素的父内容宽）。
fn attribute_length_px(
    context: &LayoutContext<'_>,
    node: NodeId,
    name: &str,
    available_width: f32,
) -> Option<f32> {
    match attribute_length_raw(context, node, name)? {
        AttrLength::Px(value) => Some(value),
        AttrLength::Percent(percent) => Some(available_width * percent / 100.0),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FormControlLayoutKind {
    TextInput,
    Textarea,
}

fn attribute_positive_u32(context: &LayoutContext<'_>, node: NodeId, name: &str) -> Option<u32> {
    context
        .document
        .get_attribute(node, name)
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|value| *value > 0)
}

fn measure_form_text_width(context: &LayoutContext<'_>, style: &ComputedStyle, text: &str) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let style_text = resolve_style_text(context, style);
    measure_with(context, &style_text, text)
}

fn form_input_text<'a>(context: &LayoutContext<'a>, node: NodeId, placeholder: &'a str) -> &'a str {
    context
        .document
        .get_attribute(node, "value")
        .filter(|value| !value.is_empty())
        .unwrap_or(placeholder)
}

pub(crate) fn form_control_layout_kind(
    context: &LayoutContext<'_>,
    node: NodeId,
    style: &ComputedStyle,
) -> Option<FormControlLayoutKind> {
    if style.display == Display::None {
        return None;
    }
    let element = context.document.element(node)?;
    let tag = element.tag_name();
    if tag == "input" {
        let input_type = context
            .document
            .get_attribute(node, "type")
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        match input_type.as_str() {
            "" | "text" | "password" | "email" | "number" | "tel" | "url" | "search" | "date"
            | "time" | "datetime-local" | "month" | "week" => {
                Some(FormControlLayoutKind::TextInput)
            }
            _ => None,
        }
    } else if tag == "textarea" {
        if context
            .document
            .children(node)
            .map(|children| !children.is_empty())
            .unwrap_or(false)
        {
            return None;
        }
        Some(FormControlLayoutKind::Textarea)
    } else {
        None
    }
}

pub(crate) fn form_control_content_size(
    context: &LayoutContext<'_>,
    node: NodeId,
    style: &ComputedStyle,
    kind: FormControlLayoutKind,
    available_width: Option<f32>,
) -> (f32, f32) {
    let line_height = resolved_line_height(style).max(style.font_size * 0.5);
    let char_width = (style.font_size * 0.6).max(1.0);
    match kind {
        FormControlLayoutKind::TextInput => {
            let size = attribute_positive_u32(context, node, "size")
                .unwrap_or(20)
                .max(1);
            let mut width = size as f32 * char_width;
            let placeholder = context
                .document
                .get_attribute(node, "placeholder")
                .unwrap_or("");
            let text = form_input_text(context, node, placeholder);
            let text_width = measure_form_text_width(context, style, text);
            width = width.max(text_width);
            if let Some(available_width) = available_width {
                width = width.min(available_width.max(0.0));
            }
            (width.max(0.0), line_height.max(0.0))
        }
        FormControlLayoutKind::Textarea => {
            let cols = attribute_positive_u32(context, node, "cols")
                .unwrap_or(20)
                .max(1);
            let rows = attribute_positive_u32(context, node, "rows")
                .unwrap_or(2)
                .max(1);
            let mut width = cols as f32 * char_width;
            if let Some(available_width) = available_width {
                width = width.min(available_width.max(0.0));
            }
            (width.max(0.0), (line_height * rows as f32).max(0.0))
        }
    }
}

/// 替换元素（svg / img 等）的固有尺寸（来自属性）。
/// SVG 走 [`crate::domain::svg`] 模型；img 等使用属性长度解析。
fn intrinsic_replaced_size(
    context: &LayoutContext<'_>,
    node: NodeId,
    tag: &str,
    available_width: f32,
) -> (Option<f32>, Option<f32>) {
    use crate::domain::svg::SvgIntrinsic;
    if tag == "svg" {
        let intrinsic = SvgIntrinsic::from_document(context.document, node);
        // 百分比高度的基准：父级高度 definite 时按父级高度，否则回退到 available_width。
        let parent_height = context
            .document
            .parent(node)
            .ok()
            .flatten()
            .and_then(|p| resolve_definite_height(context, p));
        let used = crate::domain::svg::resolve_svg_used_size_xy(
            &intrinsic,
            None,
            None,
            available_width,
            parent_height,
            (0.0, 0.0), // 内联 svg 无尺寸时 0×0，不撑高容器
        );
        return (Some(used.width), Some(used.height));
    }
    (
        attribute_length_px(context, node, "width", available_width),
        attribute_length_px(context, node, "height", available_width),
    )
}

/// 构造替换类原子行内盒（img / svg / canvas 等）：尺寸来自 CSS `width`/`height`
/// 或元素属性，不走临时 taffy 子树。
fn replaced_inline_box(
    context: &LayoutContext<'_>,
    node: NodeId,
    style: &ComputedStyle,
    viewport: (f32, f32),
    available_width: f32,
) -> LayoutBox {
    let tag = context
        .document
        .element(node)
        .map(|element| element.tag_name().to_owned())
        .unwrap_or_default();
    let (attr_width, attr_height) = intrinsic_replaced_size(context, node, &tag, available_width);
    let padding_left = resolve_dimension(&style.padding.left, available_width, viewport);
    let padding_right = resolve_dimension(&style.padding.right, available_width, viewport);
    let padding_top = resolve_dimension(&style.padding.top, available_width, viewport);
    let padding_bottom = resolve_dimension(&style.padding.bottom, available_width, viewport);
    let border = resolve_border(style);
    let pad_border_x = padding_left + padding_right + border[1].width + border[3].width;
    let pad_border_y = padding_top + padding_bottom + border[0].width + border[2].width;
    let to_outer = |value: f32, padding_border: f32| match style.box_sizing {
        BoxSizing::BorderBox => value,
        BoxSizing::ContentBox => value + padding_border,
    };
    let outer_width =
        match style
            .width
            .resolve_px_with_viewport(available_width, viewport.0, viewport.1)
        {
            Some(value) => to_outer(value, pad_border_x),
            None => attr_width
                .map(|value| to_outer(value, pad_border_x))
                .unwrap_or(0.0),
        };
    let outer_height = match style
        .height
        .resolve_px_with_viewport(viewport.1, viewport.0, viewport.1)
    {
        Some(value) => to_outer(value, pad_border_y),
        None => attr_height
            .map(|value| to_outer(value, pad_border_y))
            .unwrap_or(0.0),
    };
    let rect = LayoutRect::new(0.0, 0.0, outer_width.max(0.0), outer_height.max(0.0));
    let content_rect = LayoutRect::new(
        padding_left,
        padding_top,
        (outer_width - padding_left - padding_right).max(0.0),
        (outer_height - padding_top - padding_bottom).max(0.0),
    );
    // `<input>` 有值渲染当前值文本，空值渲染 `placeholder`。
    let text_layout = input_text_lines(context, node, style, content_rect);
    let mut result = element_layout_box(
        context,
        node,
        style,
        rect,
        content_rect,
        viewport,
        Vec::new(),
        text_layout.lines,
    );
    result.caret = text_layout.caret;
    result
}

/// 把输入框内容文本行居中放进内容盒：水平从内容盒左缘开始，整体垂直居中。
fn center_input_lines(lines: &mut [TextLine], content_rect: LayoutRect) {
    let total_height: f32 = lines.iter().map(|line| line.height).sum();
    let mut offset = content_rect.y + (content_rect.height - total_height).max(0.0) * 0.5;
    for line in lines {
        line.top_offset = offset;
        line.indent_offset = content_rect.x;
        offset += line.height;
    }
}

/// 输入框的文本行与插入光标几何（供 taffy/IFC 回写到 `LayoutBox`）。
pub(crate) struct InputTextLayout {
    pub(crate) lines: Vec<TextLine>,
    pub(crate) caret: Option<CaretBox>,
}

/// 把 JS 的 UTF-16 选区下标换成 UTF-8 字节偏移（不对时就取最近的字符边界）。
fn utf16_offset_to_byte(text: &str, offset: usize) -> usize {
    let mut units = 0usize;
    for (index, ch) in text.char_indices() {
        if units >= offset {
            return index;
        }
        units += ch.len_utf16();
        if units > offset {
            return index + ch.len_utf8();
        }
    }
    text.len()
}

/// 为当前聚焦的文本 input 生成输入光标（`caret-color: currentColor`）：
/// x = 内容盒左缘 + text-align 偏移 + 选区前缀宽度；y/高度跟随文本行。
fn input_caret_box(
    context: &LayoutContext<'_>,
    node: NodeId,
    style: &ComputedStyle,
    content_rect: LayoutRect,
    value: &str,
    lines: &[TextLine],
) -> Option<CaretBox> {
    let selection = context.document.text_selection()?;
    if selection.node != node {
        return None;
    }
    if !matches!(
        form_control_layout_kind(context, node, style),
        Some(FormControlLayoutKind::TextInput)
    ) {
        return None;
    }
    let width_at = |offset: usize| {
        let byte = utf16_offset_to_byte(value, offset);
        measure_form_text_width(context, style, &value[..byte])
    };
    let line = lines.first();
    let content_height = content_rect.height.max(1.0);
    let line_height = line
        .map(|line| line.height)
        .unwrap_or_else(|| resolved_line_height(style))
        .max(1.0);
    // line-height 可能大于 height；将 caret 夹紧在内容盒内。
    let caret_height = line_height.min(content_height).max(1.0);
    let top = line
        .map(|line| line.top_offset)
        .unwrap_or_else(|| content_rect.y + (content_height - caret_height) * 0.5);
    let max_top = (content_rect.y + content_height - caret_height).max(content_rect.y);
    let top = top.clamp(content_rect.y, max_top);
    let indent = line
        .map(|line| line.indent_offset)
        .unwrap_or(content_rect.x);
    let align = line.map(|line| line.align_offset).unwrap_or(0.0);
    let base_x = indent + align;
    let content_left = content_rect.x;
    let content_right = content_rect.x + content_rect.width;
    let max_x = (content_right - 1.0).max(content_left);
    let x = (base_x + width_at(selection.focus)).clamp(content_left, max_x);
    let selection_box = if selection.end > selection.start {
        let start_x = (base_x + width_at(selection.start)).clamp(content_left, content_right);
        let end_x = (base_x + width_at(selection.end)).clamp(content_left, content_right);
        (end_x > start_x).then_some(SelectionBox {
            x: start_x,
            y: top,
            width: end_x - start_x,
            height: caret_height,
            // 默认选区高亮（半透明蓝）。
            color: Rgba {
                r: 64,
                g: 128,
                b: 255,
                a: 96,
            },
        })
    } else {
        None
    };
    Some(CaretBox {
        x,
        y: top,
        width: 1.0,
        height: caret_height,
        color: style.color,
        selection: selection_box,
    })
}

/// 生成 `<input>` 当前内容文本行与 caret：有值渲染值文本，空值回退到 `placeholder`。
///
/// `content_rect` 为相对宿主盒原点的内容区（text_lines 坐标相对元素盒）。
pub(crate) fn input_text_lines(
    context: &LayoutContext<'_>,
    node: NodeId,
    style: &ComputedStyle,
    content_rect: LayoutRect,
) -> InputTextLayout {
    let empty = InputTextLayout {
        lines: Vec::new(),
        caret: None,
    };
    let Some(element) = context.document.element(node) else {
        return empty;
    };
    if element.tag_name() != "input" {
        return empty;
    }
    let value = context.document.get_attribute(node, "value").unwrap_or("");
    let lines = if value.is_empty() {
        input_placeholder_lines(context, node, style, content_rect)
    } else {
        let text_box = layout_text_node(
            context,
            node,
            value,
            Some(style),
            content_rect.x,
            content_rect.y,
            content_rect.width.max(1.0),
            Some(content_rect.width.max(1.0)),
        );
        let mut lines = text_box.text_lines;
        // 原生单行输入框不换行：只保留首行，避免长值向下溢出输入框。
        lines.truncate(1);
        center_input_lines(&mut lines, content_rect);
        lines
    };
    let caret = input_caret_box(context, node, style, content_rect, value, &lines);
    InputTextLayout { lines, caret }
}

/// 为 `<input placeholder="...">`（值为空时）生成一行占位文本。
fn input_placeholder_lines(
    context: &LayoutContext<'_>,
    node: NodeId,
    style: &ComputedStyle,
    content_rect: LayoutRect,
) -> Vec<TextLine> {
    let Some(element) = context.document.element(node) else {
        return Vec::new();
    };
    if element.tag_name() != "input" {
        return Vec::new();
    }
    let value = context.document.get_attribute(node, "value").unwrap_or("");
    let has_value = !value.is_empty()
        || context
            .document
            .children(node)
            .map(|c| !c.is_empty())
            .unwrap_or(false);
    if has_value {
        return Vec::new();
    }
    let Some(ph) = context.document.get_attribute(node, "placeholder") else {
        return Vec::new();
    };
    if ph.is_empty() {
        return Vec::new();
    }
    let placeholder_style = style.placeholder.as_deref();
    let text_style = placeholder_style.unwrap_or(style);
    let text_box = layout_text_node(
        context,
        node,
        ph,
        Some(text_style),
        content_rect.x,
        content_rect.y,
        content_rect.width.max(1.0),
        Some(content_rect.width.max(1.0)),
    );
    let mut lines = text_box.text_lines;
    // placeholder 颜色：优先用已级联的 ::placeholder 计算样式，否则用默认灰化。
    let fallback_muted = Rgba {
        r: (style.color.r as f32 * 0.55 + 120.0 * 0.45) as u8,
        g: (style.color.g as f32 * 0.55 + 120.0 * 0.45) as u8,
        b: (style.color.b as f32 * 0.55 + 120.0 * 0.45) as u8,
        a: 255,
    };
    let placeholder_color = placeholder_style
        .map(|value| value.color)
        .unwrap_or(fallback_muted);
    for line in &mut lines {
        line.color = placeholder_color;
    }
    // 单行输入框里 placeholder 在内容盒内垂直居中。
    center_input_lines(&mut lines, content_rect);
    lines
}

fn recompute_line_metrics(line: &mut BuiltLine) {
    let mut ascent = 0.0_f32;
    let mut descent = 0.0_f32;
    let mut used = 0.0_f32;
    for frag in &line.frags {
        used += match &frag.kind {
            PlacedKind::Text { template } => template.width,
            PlacedKind::Atomic { layout } => layout.rect.width.max(0.0),
        };
        match &frag.kind {
            PlacedKind::Text { template } => {
                ascent = ascent.max(template.baseline.max(0.0));
                descent = descent.max((template.height - template.baseline).max(0.0));
            }
            PlacedKind::Atomic { layout } => {
                ascent = ascent.max(layout.rect.height.max(0.0));
            }
        }
    }
    line.ascent = ascent;
    line.height = (ascent + descent).max(0.0);
    line.used_width = used;
}

/// 把一行截断到 `available_width` 内并以 `…` 结尾（`text-overflow: ellipsis` / `line-clamp`）。
///
/// `force` 为 true 时（line-clamp 截掉的最后一行）即使本行本身没超宽也追加省略号。
fn truncate_line_with_ellipsis(
    context: &LayoutContext<'_>,
    text_cache: &mut HashMap<NodeId, StyleText>,
    line: &mut BuiltLine,
    available_width: f32,
    force: bool,
) {
    let limit = available_width.max(0.0);
    if !force && line.used_width <= limit + 0.5 {
        return;
    }
    let fallback = ComputedStyle::default();
    // 省略号挂在最后一个文本片段的节点/样式上。
    let anchor = line.frags.iter().rev().find_map(|frag| match &frag.kind {
        PlacedKind::Text { .. } => Some((frag.node, frag.style_node, frag.visible)),
        PlacedKind::Atomic { .. } => None,
    });
    let Some((anchor_node, anchor_style_node, anchor_visible)) = anchor else {
        return;
    };
    let anchor_style = context.style_of(anchor_style_node).unwrap_or(&fallback);
    let ellipsis_width = {
        let style_text = text_cache
            .entry(anchor_style_node)
            .or_insert_with(|| resolve_style_text(context, anchor_style));
        measure_with(context, style_text, "…")
    };
    if ellipsis_width > limit + 0.5 {
        return;
    }
    let mut x = 0.0_f32;
    let mut cut_index = line.frags.len();
    let mut replacement: Option<PlacedFrag> = None;
    for (index, frag) in line.frags.iter().enumerate() {
        let frag_width = match &frag.kind {
            PlacedKind::Text { template } => template.width,
            PlacedKind::Atomic { layout } => layout.rect.width.max(0.0),
        };
        if x + frag_width + ellipsis_width <= limit + 0.5 {
            x += frag_width;
            continue;
        }
        cut_index = index;
        match &frag.kind {
            PlacedKind::Text { template } => {
                let remaining = (limit - x - ellipsis_width).max(0.0);
                let style = context.style_of(frag.style_node).unwrap_or(&fallback);
                let style_text = text_cache
                    .entry(frag.style_node)
                    .or_insert_with(|| resolve_style_text(context, style));
                let mut best: Option<String> = None;
                for (byte_index, ch) in template.text.char_indices() {
                    let end = byte_index + ch.len_utf8();
                    let candidate = format!("{}…", &template.text[..end]);
                    if measure_with(context, style_text, &candidate) <= remaining + 0.5 {
                        best = Some(candidate);
                    } else {
                        break;
                    }
                }
                let candidate = best.unwrap_or_else(|| "…".to_owned());
                let width = measure_with(context, style_text, &candidate);
                let text_line = shape_text_line(context, style, style_text, &candidate, width);
                replacement = Some(PlacedFrag {
                    node: frag.node,
                    style_node: frag.style_node,
                    x,
                    visible: frag.visible,
                    kind: PlacedKind::Text {
                        template: text_line,
                    },
                });
                x += width;
            }
            PlacedKind::Atomic { .. } => {
                // 丢弃原子盒，用省略号占位。
                let style = context.style_of(anchor_style_node).unwrap_or(&fallback);
                let style_text = text_cache
                    .entry(anchor_style_node)
                    .or_insert_with(|| resolve_style_text(context, style));
                let text_line = shape_text_line(context, style, style_text, "…", ellipsis_width);
                replacement = Some(PlacedFrag {
                    node: anchor_node,
                    style_node: anchor_style_node,
                    x,
                    visible: anchor_visible,
                    kind: PlacedKind::Text {
                        template: text_line,
                    },
                });
                x += ellipsis_width;
            }
        }
        break;
    }
    if cut_index == line.frags.len() {
        if force {
            let style = context.style_of(anchor_style_node).unwrap_or(&fallback);
            let style_text = text_cache
                .entry(anchor_style_node)
                .or_insert_with(|| resolve_style_text(context, style));
            let text_line = shape_text_line(context, style, style_text, "…", ellipsis_width);
            line.frags.push(PlacedFrag {
                node: anchor_node,
                style_node: anchor_style_node,
                x,
                visible: anchor_visible,
                kind: PlacedKind::Text {
                    template: text_line,
                },
            });
        }
    } else {
        line.frags.truncate(cut_index);
        if let Some(replacement) = replacement {
            line.frags.push(replacement);
        }
    }
    recompute_line_metrics(line);
}

fn build_lines(
    context: &LayoutContext<'_>,
    container_style: &ComputedStyle,
    items: &[Item],
    available_width: f32,
    viewport: (f32, f32),
    text_cache: &mut HashMap<NodeId, StyleText>,
) -> Vec<BuiltLine> {
    let style_of =
        |node: NodeId| -> &ComputedStyle { context.style_of(node).unwrap_or(container_style) };
    let limit = available_width.max(0.0) + 0.5;
    let mut lines: Vec<BuiltLine> = Vec::new();
    let mut cur: Vec<PlacedFrag> = Vec::new();
    let mut cur_width = 0.0_f32;
    let mut pending_space: Option<(f32, NodeId, NodeId)> = None;
    let mut pending_leading = 0.0_f32;

    for item in items {
        match item {
            Item::HardBreak => {
                pending_space = None;
                finish_line(&mut cur, cur_width, container_style, &mut lines);
                if let Some(last) = lines.last_mut() {
                    last.ends_paragraph = true;
                }
                cur_width = 0.0;
                pending_leading = 0.0;
            }
            Item::BoxStart { node } => {
                pending_leading +=
                    horizontal_edge(style_of(*node), EdgeSide::Left, available_width, viewport);
            }
            Item::BoxEnd { node } => {
                cur_width +=
                    horizontal_edge(style_of(*node), EdgeSide::Right, available_width, viewport);
            }
            Item::Piece {
                node,
                style_node,
                text,
                is_space,
                breakable_before,
            } => {
                let style = style_of(*style_node);
                if *is_space {
                    if !cur.is_empty() || pending_leading > 0.0 {
                        let style_text = text_cache
                            .entry(*style_node)
                            .or_insert_with(|| resolve_style_text(context, style));
                        let width = measure_with(context, style_text, text);
                        pending_space = Some((width, *node, *style_node));
                    }
                    continue;
                }
                let style_text = text_cache
                    .entry(*style_node)
                    .or_insert_with(|| resolve_style_text(context, style));
                let width = measure_with(context, style_text, text);
                let break_word = matches!(style.word_break, WordBreak::BreakWord)
                    || matches!(
                        style.overflow_wrap,
                        OverflowWrap::BreakWord | OverflowWrap::Anywhere
                    );
                let unit_texts: Vec<String> = if break_word
                    && matches!(style.white_space, WhiteSpace::Normal | WhiteSpace::PreWrap)
                    && width > available_width.max(0.0) + 0.5
                {
                    text.chars()
                        .map(|character| character.to_string())
                        .collect()
                } else {
                    vec![text.clone()]
                };
                for (unit_index, unit_text) in unit_texts.iter().enumerate() {
                    let unit_width = if unit_index == 0 {
                        width
                    } else {
                        let style_text = text_cache
                            .entry(*style_node)
                            .or_insert_with(|| resolve_style_text(context, style));
                        measure_with(context, style_text, unit_text)
                    };
                    let breakable = if unit_index == 0 {
                        *breakable_before
                    } else {
                        true
                    };
                    loop {
                        let space_w = pending_space.as_ref().map(|part| part.0).unwrap_or(0.0);
                        if cur.is_empty() {
                            pending_space = None;
                            let leading = pending_leading;
                            pending_leading = 0.0;
                            push_text_frag(
                                context,
                                text_cache,
                                &mut cur,
                                &mut cur_width,
                                *node,
                                *style_node,
                                style,
                                unit_text,
                                unit_width,
                                leading,
                            );
                            break;
                        }
                        let needed = pending_leading + space_w + unit_width;
                        if cur_width + needed <= limit {
                            if let Some((space_width, space_node, space_style_node)) =
                                pending_space.take()
                            {
                                let space_style = style_of(space_style_node);
                                push_text_frag(
                                    context,
                                    text_cache,
                                    &mut cur,
                                    &mut cur_width,
                                    space_node,
                                    space_style_node,
                                    space_style,
                                    " ",
                                    space_width,
                                    0.0,
                                );
                            }
                            let leading = pending_leading;
                            pending_leading = 0.0;
                            push_text_frag(
                                context,
                                text_cache,
                                &mut cur,
                                &mut cur_width,
                                *node,
                                *style_node,
                                style,
                                unit_text,
                                unit_width,
                                leading,
                            );
                            break;
                        }
                        if pending_space.is_some() || breakable {
                            pending_space = None;
                            finish_line(&mut cur, cur_width, container_style, &mut lines);
                            cur_width = 0.0;
                            continue;
                        }
                        // 不可折的超长片段：允许溢出。
                        let leading = pending_leading;
                        pending_leading = 0.0;
                        push_text_frag(
                            context,
                            text_cache,
                            &mut cur,
                            &mut cur_width,
                            *node,
                            *style_node,
                            style,
                            unit_text,
                            unit_width,
                            leading,
                        );
                        break;
                    }
                }
            }
            Item::Atomic {
                node,
                breakable_before,
            } => {
                let style = style_of(*node);
                let tag = context
                    .document
                    .element(*node)
                    .map(|element| element.tag_name().to_owned())
                    .unwrap_or_default();
                let layout = if is_replaced_leaf_inline(&tag) {
                    replaced_inline_box(context, *node, style, viewport, available_width)
                } else {
                    match taffy::layout_subtree_box(context, *node, viewport, available_width) {
                        Some(layout) => layout,
                        None => continue,
                    }
                };
                let mut layout = Some(Box::new(layout));
                let width = layout
                    .as_ref()
                    .map(|l| l.rect.width.max(0.0))
                    .unwrap_or(0.0);
                loop {
                    let space_w = pending_space.as_ref().map(|part| part.0).unwrap_or(0.0);
                    if cur.is_empty() {
                        pending_space = None;
                        let leading = pending_leading;
                        pending_leading = 0.0;
                        if let Some(layout) = layout.take() {
                            push_atomic_frag(&mut cur, &mut cur_width, *node, layout, leading);
                        }
                        break;
                    }
                    let needed = pending_leading + space_w + width;
                    if cur_width + needed <= limit {
                        if let Some((space_width, space_node, space_style_node)) =
                            pending_space.take()
                        {
                            let space_style = style_of(space_style_node);
                            push_text_frag(
                                context,
                                text_cache,
                                &mut cur,
                                &mut cur_width,
                                space_node,
                                space_style_node,
                                space_style,
                                " ",
                                space_width,
                                0.0,
                            );
                        }
                        let leading = pending_leading;
                        pending_leading = 0.0;
                        if let Some(layout) = layout.take() {
                            push_atomic_frag(&mut cur, &mut cur_width, *node, layout, leading);
                        }
                        break;
                    }
                    if pending_space.is_some() || *breakable_before {
                        pending_space = None;
                        finish_line(&mut cur, cur_width, container_style, &mut lines);
                        cur_width = 0.0;
                        continue;
                    }
                    // 不可折：允许溢出。
                    let leading = pending_leading;
                    pending_leading = 0.0;
                    if let Some(layout) = layout.take() {
                        push_atomic_frag(&mut cur, &mut cur_width, *node, layout, leading);
                    }
                    break;
                }
            }
        }
    }
    if !cur.is_empty() {
        finish_line(&mut cur, cur_width, container_style, &mut lines);
    }
    lines
}

fn union_rects(boxes: &[LayoutBox]) -> Option<LayoutRect> {
    let mut left = f32::INFINITY;
    let mut top = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    let mut bottom = f32::NEG_INFINITY;
    let mut any = false;
    for box_ in boxes {
        let rect = box_.rect;
        if rect.width <= 0.0 && rect.height <= 0.0 {
            continue;
        }
        any = true;
        left = left.min(rect.x);
        top = top.min(rect.y);
        right = right.max(rect.x + rect.width);
        bottom = bottom.max(rect.y + rect.height);
    }
    if !any {
        return None;
    }
    Some(LayoutRect::new(
        left,
        top,
        (right - left).max(0.0),
        (bottom - top).max(0.0),
    ))
}

fn build_inline_tree(
    context: &LayoutContext<'_>,
    children: &[NodeId],
    text_boxes: &mut HashMap<NodeId, LayoutBox>,
    atomic_boxes: &mut HashMap<NodeId, LayoutBox>,
    available_width: f32,
    viewport: (f32, f32),
) -> Vec<LayoutBox> {
    let fallback_style = ComputedStyle::default();
    let mut out = Vec::new();
    for &child in children {
        match context.document.node(child).map(|node| node.kind()) {
            Some(NodeKind::Text(_)) => {
                if let Some(text_box) = text_boxes.remove(&child) {
                    out.push(text_box);
                }
            }
            Some(NodeKind::Element(_)) => {
                let style = context.style_of(child).unwrap_or(&fallback_style);
                if style.display == Display::None {
                    continue;
                }
                let tag = context
                    .document
                    .element(child)
                    .map(|element| element.tag_name().to_owned())
                    .unwrap_or_default();
                if tag == "br" {
                    continue;
                }
                if is_atomic_inline(style, &tag) {
                    if let Some(atomic_box) = atomic_boxes.remove(&child) {
                        out.push(atomic_box);
                    }
                    continue;
                }
                if style.display == Display::Inline {
                    let inner = taffy::ordered_children(context, child);
                    let inner_boxes = build_inline_tree(
                        context,
                        &inner,
                        text_boxes,
                        atomic_boxes,
                        available_width,
                        viewport,
                    );
                    let content = union_rects(&inner_boxes);
                    let pad = |dimension: &Dimension| {
                        resolve_dimension(dimension, available_width, viewport)
                    };
                    let border = resolve_border(style);
                    let left = pad(&style.padding.left) + border[3].width;
                    let right = pad(&style.padding.right) + border[1].width;
                    let top = pad(&style.padding.top) + border[0].width;
                    let bottom = pad(&style.padding.bottom) + border[2].width;
                    let rect = match content {
                        Some(content_rect) => LayoutRect::new(
                            content_rect.x - left,
                            content_rect.y - top,
                            content_rect.width + left + right,
                            content_rect.height + top + bottom,
                        ),
                        None => LayoutRect::new(0.0, 0.0, 0.0, 0.0),
                    };
                    let content_rect = content.unwrap_or(rect);
                    let element_box = element_layout_box(
                        context,
                        child,
                        style,
                        rect,
                        content_rect,
                        viewport,
                        inner_boxes,
                        Vec::new(),
                    );
                    out.push(element_box);
                    continue;
                }
                if let Some(atomic_box) = atomic_boxes.remove(&child) {
                    out.push(atomic_box);
                }
            }
            _ => {}
        }
    }
    out
}

struct TextFragRecord {
    x: f32,
    line_top: f32,
    line_height: f32,
    line_ascent: f32,
    /// 该片段应携带的 `text-indent`（仅首行非零；已计入 `x`）。
    indent_offset: f32,
    template: TextLine,
    visible: bool,
    pointer_events: PointerEvents,
    cursor: CursorKind,
    color: Rgba,
}

/// 对一个 inline 运行（容器内一组连续的行内级子节点）做行内排版。
///
/// `origin` 为容器内容盒左上角（绝对坐标），`available_width` 为内容盒宽。
/// 返回的子盒均为绝对坐标。
pub(crate) fn layout_inline(
    context: &LayoutContext<'_>,
    container: NodeId,
    children: &[NodeId],
    origin: (f32, f32),
    available_width: f32,
    viewport: (f32, f32),
) -> InlineLayoutResult {
    let fallback_style = ComputedStyle::default();
    let container_style = context.style_of(container).unwrap_or(&fallback_style);
    if children.is_empty() {
        return InlineLayoutResult {
            boxes: Vec::new(),
            width: 0.0,
            height: 0.0,
        };
    }
    let mut items = Vec::new();
    let mut state = BreakState::default();
    collect_items(
        context,
        container,
        container_style,
        children,
        &mut items,
        &mut state,
    );
    let mut text_cache: HashMap<NodeId, StyleText> = HashMap::new();
    let mut lines = build_lines(
        context,
        container_style,
        &items,
        available_width,
        viewport,
        &mut text_cache,
    );
    if lines.is_empty() {
        return InlineLayoutResult {
            boxes: Vec::new(),
            width: 0.0,
            height: 0.0,
        };
    }
    // `line-clamp` / `-webkit-line-clamp`：截到 N 行，最后一行带省略号。
    if let Some(max_lines) = container_style.line_clamp {
        let max_lines = max_lines.max(1) as usize;
        if lines.len() > max_lines {
            lines.truncate(max_lines);
            if let Some(last) = lines.last_mut() {
                truncate_line_with_ellipsis(context, &mut text_cache, last, available_width, true);
            }
        }
    }
    // `text-overflow: ellipsis`（单行 nowrap 溢出）：截断并加省略号。
    let ellipsis_allowed = container_style.text_overflow_ellipsis
        && matches!(
            container_style.overflow_x,
            Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
        );
    if ellipsis_allowed && container_style.white_space == WhiteSpace::NoWrap {
        for line in lines.iter_mut() {
            truncate_line_with_ellipsis(context, &mut text_cache, line, available_width, false);
        }
    }

    let mut text_records: HashMap<NodeId, Vec<TextFragRecord>> = HashMap::new();
    let mut atomic_boxes: HashMap<NodeId, LayoutBox> = HashMap::new();
    let indent_total = resolve_dimension(&container_style.text_indent, available_width, viewport);
    let mut y = origin.1;
    let mut max_used = 0.0_f32;
    for (line_index, line) in lines.iter().enumerate() {
        let align = text_align_offset(container_style.text_align, available_width, line.used_width);
        let indent = if line_index == 0 { indent_total } else { 0.0 };
        // `text-align: justify`：非段落末行把剩余空间均摊到片段间隙。
        let justify_shift = if container_style.text_align == TextAlign::Justify
            && !line.ends_paragraph
            && line_index + 1 < lines.len()
            && line.frags.len() >= 2
        {
            ((available_width - line.used_width).max(0.0) / (line.frags.len() - 1) as f32).max(0.0)
        } else {
            0.0
        };
        let line_x = origin.0 + align + indent;
        for (frag_index, frag) in line.frags.iter().enumerate() {
            let final_x = line_x + frag.x + justify_shift * frag_index as f32;
            match &frag.kind {
                PlacedKind::Text { template } => {
                    let mut text_line = template.clone();
                    text_line.height = line.height;
                    text_line.baseline = line.ascent;
                    text_line.align_offset = 0.0;
                    text_line.indent_offset = 0.0;
                    text_line.top_offset = 0.0;
                    text_records
                        .entry(frag.node)
                        .or_default()
                        .push(TextFragRecord {
                            x: final_x,
                            line_top: y,
                            line_height: line.height,
                            line_ascent: line.ascent,
                            indent_offset: indent,
                            color: text_line.color,
                            template: text_line,
                            visible: frag.visible,
                            pointer_events: context
                                .style_of(frag.style_node)
                                .map(|style| style.pointer_events)
                                .unwrap_or_default(),
                            cursor: context
                                .style_of(frag.style_node)
                                .map(|style| {
                                    style.cursor.resolve(style.user_select.allows_text_cursor())
                                })
                                .unwrap_or(CursorKind::Text),
                        });
                }
                PlacedKind::Atomic { layout } => {
                    let mut atomic_box = (**layout).clone();
                    let target_x = final_x;
                    let target_y = y + line.ascent - atomic_box.rect.height.max(0.0);
                    translate_box(&mut atomic_box, target_x, target_y);
                    atomic_boxes.insert(frag.node, atomic_box);
                }
            }
        }
        max_used = max_used.max(line.used_width);
        y += line.height;
    }
    let total_height = (y - origin.1).max(0.0);

    let mut text_boxes: HashMap<NodeId, LayoutBox> = HashMap::new();
    for (node, records) in text_records {
        let Some(first) = records.first() else {
            continue;
        };
        let visible = first.visible;
        let pointer_events = first.pointer_events;
        let cursor = first.cursor;
        let color = first.color;
        let mut min_x = f32::INFINITY;
        let mut max_right = f32::NEG_INFINITY;
        let mut min_top = f32::INFINITY;
        let mut max_bottom = f32::NEG_INFINITY;
        for record in &records {
            min_x = min_x.min(record.x);
            max_right = max_right.max(record.x + record.template.width);
            min_top = min_top.min(record.line_top);
            max_bottom = max_bottom.max(record.line_top + record.line_height);
        }
        let mut text_lines = Vec::with_capacity(records.len());
        for record in records {
            let mut text_line = record.template;
            // 渲染层按 `rect.x + align_offset + indent_offset` 绘制：
            // 首行缩进记到 `indent_offset`，`align_offset` 扣掉它避免重复平移。
            text_line.indent_offset = record.indent_offset;
            text_line.align_offset = record.x - min_x - record.indent_offset;
            text_line.top_offset = record.line_top - min_top;
            text_line.height = record.line_height;
            text_line.baseline = record.line_ascent;
            text_lines.push(text_line);
        }
        let original_text = match context.document.node(node).map(|node| node.kind()) {
            Some(NodeKind::Text(text)) => text.clone(),
            _ => String::new(),
        };
        let rect = LayoutRect::new(
            min_x,
            min_top,
            (max_right - min_x).max(0.0),
            (max_bottom - min_top).max(0.0),
        );
        text_boxes.insert(
            node,
            LayoutBox {
                node,
                position: crate::domain::style::Position::Static,
                rect,
                content_rect: rect,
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
                text: Some(original_text),
                text_lines,
                children: Vec::new(),
            },
        );
    }

    let boxes = build_inline_tree(
        context,
        children,
        &mut text_boxes,
        &mut atomic_boxes,
        available_width,
        viewport,
    );
    InlineLayoutResult {
        boxes,
        width: max_used,
        height: total_height,
    }
}
