//! 基础 CSS 关键字解析（display/position/方向/表格/flex/对齐/边框宽度）。

use super::*;

pub(super) fn parse_display(value: &str) -> Display {
    let value = value.trim();
    match value {
        "block" | "flow-root" => Display::Block,
        "inline" => Display::Inline,
        "inline-block" => Display::InlineBlock,
        "flex" => Display::Flex,
        "inline-flex" => Display::InlineFlex,
        "grid" => Display::Grid,
        "inline-grid" => Display::InlineGrid,
        "none" => Display::None,
        "contents" => Display::Contents,
        "list-item" => Display::ListItem,
        "table" => Display::Table,
        "inline-table" => Display::InlineTable,
        "table-row-group" => Display::TableRowGroup,
        "table-header-group" => Display::TableHeaderGroup,
        "table-footer-group" => Display::TableFooterGroup,
        "table-row" => Display::TableRow,
        "table-cell" => Display::TableCell,
        "table-column" => Display::TableColumn,
        "table-column-group" => Display::TableColumnGroup,
        "table-caption" => Display::TableCaption,
        other => {
            // 现代两值 display 序列化（如 "block flex"）。
            let tokens: Vec<&str> = other.split_whitespace().collect();
            let inline = tokens.contains(&"inline");
            let blockify = tokens.contains(&"block") || tokens.contains(&"flow-root");
            if tokens.contains(&"list-item") {
                Display::ListItem
            } else if tokens.contains(&"flex") {
                if inline {
                    Display::InlineFlex
                } else {
                    Display::Flex
                }
            } else if tokens.contains(&"grid") {
                if inline {
                    Display::InlineGrid
                } else {
                    Display::Grid
                }
            } else if tokens.contains(&"none") {
                Display::None
            } else if inline {
                if blockify {
                    Display::InlineBlock
                } else {
                    Display::Inline
                }
            } else if blockify {
                Display::Block
            } else {
                Display::Other
            }
        }
    }
}

pub(super) fn parse_position(value: &str) -> Position {
    match value.trim() {
        "relative" => Position::Relative,
        "absolute" => Position::Absolute,
        "fixed" => Position::Fixed,
        "sticky" => Position::Sticky,
        _ => Position::Static,
    }
}

pub(super) fn parse_direction(value: &str) -> Direction {
    match value.trim() {
        "rtl" => Direction::Rtl,
        _ => Direction::Ltr,
    }
}

pub(super) fn parse_float(value: &str, direction: Direction) -> Float {
    match value.trim() {
        "left" => Float::Left,
        "right" => Float::Right,
        "inline-start" => match direction {
            Direction::Rtl => Float::Right,
            Direction::Ltr => Float::Left,
        },
        "inline-end" => match direction {
            Direction::Rtl => Float::Left,
            Direction::Ltr => Float::Right,
        },
        _ => Float::None,
    }
}

pub(super) fn parse_clear(value: &str, direction: Direction) -> Clear {
    match value.trim() {
        "left" => Clear::Left,
        "right" => Clear::Right,
        "both" => Clear::Both,
        "inline-start" => match direction {
            Direction::Rtl => Clear::Right,
            Direction::Ltr => Clear::Left,
        },
        "inline-end" => match direction {
            Direction::Rtl => Clear::Left,
            Direction::Ltr => Clear::Right,
        },
        _ => Clear::None,
    }
}

pub(super) fn parse_list_style_type(value: &str) -> ListStyleType {
    match value.trim() {
        // `initial`（如 `list-style: initial`）→ CSS 初始值 disc。
        "initial" | "disc" => ListStyleType::Disc,
        "circle" => ListStyleType::Circle,
        "square" => ListStyleType::Square,
        "decimal" => ListStyleType::Decimal,
        "lower-alpha" | "lower-latin" => ListStyleType::LowerAlpha,
        "upper-alpha" | "upper-latin" => ListStyleType::UpperAlpha,
        "cjk-decimal" => ListStyleType::CjkDecimal,
        "disclosure-open" => ListStyleType::DisclosureOpen,
        "disclosure-closed" => ListStyleType::DisclosureClosed,
        "none" => ListStyleType::None,
        _ => ListStyleType::Other,
    }
}

pub(super) fn parse_list_style_position(value: &str) -> ListStylePosition {
    match value.trim() {
        "inside" => ListStylePosition::Inside,
        _ => ListStylePosition::Outside,
    }
}

pub(super) fn parse_border_collapse(value: &str) -> BorderCollapse {
    match value.trim() {
        "collapse" => BorderCollapse::Collapse,
        _ => BorderCollapse::Separate,
    }
}

pub(super) fn parse_border_spacing(value: &str) -> [f32; 2] {
    let mut parts = split_whitespace_ignoring_parens(value).into_iter();
    let horizontal = parts.next().map(parse_spacing_px).unwrap_or(0.0);
    let vertical = parts.next().map(parse_spacing_px).unwrap_or(horizontal);
    [horizontal, vertical]
}

/// `border-spacing` 的单个分量（只接受非百分比长度；`rem`/`em` 已提前折算）。
pub(super) fn parse_spacing_px(value: &str) -> f32 {
    match parse_dimension(value) {
        Dimension::Px(px) => px.max(0.0),
        Dimension::Calc {
            px,
            percent: 0.0,
            vw: 0.0,
            vh: 0.0,
        } => px.max(0.0),
        _ => 0.0,
    }
}

pub(super) fn parse_table_layout(value: &str) -> TableLayout {
    match value.trim() {
        "fixed" => TableLayout::Fixed,
        _ => TableLayout::Auto,
    }
}

pub(super) fn parse_flex_direction(value: &str) -> FlexDirection {
    match value.trim() {
        "row-reverse" => FlexDirection::RowReverse,
        "column" => FlexDirection::Column,
        "column-reverse" => FlexDirection::ColumnReverse,
        _ => FlexDirection::Row,
    }
}

pub(super) fn parse_flex_wrap(value: &str) -> FlexWrap {
    match value.trim() {
        "wrap" => FlexWrap::Wrap,
        "wrap-reverse" => FlexWrap::WrapReverse,
        _ => FlexWrap::NoWrap,
    }
}

pub(super) fn parse_justify_content(value: &str) -> JustifyContent {
    match value.trim() {
        "flex-end" => JustifyContent::FlexEnd,
        "center" => JustifyContent::Center,
        "space-between" => JustifyContent::SpaceBetween,
        "space-around" => JustifyContent::SpaceAround,
        "space-evenly" => JustifyContent::SpaceEvenly,
        "start" | "left" => JustifyContent::Start,
        "end" | "right" => JustifyContent::End,
        "stretch" | "normal" => JustifyContent::Stretch,
        _ => JustifyContent::FlexStart,
    }
}

pub(super) fn parse_align_items(value: &str) -> AlignItems {
    match value.trim() {
        "flex-end" => AlignItems::FlexEnd,
        "center" => AlignItems::Center,
        "stretch" | "normal" => AlignItems::Stretch,
        "baseline" => AlignItems::Baseline,
        "start" => AlignItems::Start,
        "end" => AlignItems::End,
        _ => AlignItems::FlexStart,
    }
}

/// 解析 `word-break` 的 CSS 文本。
pub(super) fn parse_word_break(value: &str) -> WordBreak {
    match value.trim() {
        "break-all" => WordBreak::BreakAll,
        "keep-all" => WordBreak::KeepAll,
        "break-word" => WordBreak::BreakWord,
        _ => WordBreak::Normal,
    }
}

/// 解析 `overflow-wrap`（含 `word-wrap` 别名）的 CSS 文本。
pub(super) fn parse_overflow_wrap(value: &str) -> OverflowWrap {
    match value.trim() {
        "break-word" => OverflowWrap::BreakWord,
        "anywhere" => OverflowWrap::Anywhere,
        _ => OverflowWrap::Normal,
    }
}

/// 解析 `text-align` 的 CSS 文本；`match-parent` 或无法识别时返回 `None`（保持继承值）。
pub(super) fn parse_text_align(value: &str) -> Option<TextAlign> {
    for token in value.split_whitespace() {
        let align = match token {
            "start" => TextAlign::Start,
            "end" => TextAlign::End,
            "left" | "-webkit-left" => TextAlign::Left,
            "right" | "-webkit-right" => TextAlign::Right,
            "center" | "-webkit-center" => TextAlign::Center,
            "justify" => TextAlign::Justify,
            _ => continue,
        };
        return Some(align);
    }
    None
}

/// 解析 `text-transform` 的 CSS 文本；`none` / 不支持的值返回 `None`。
pub(super) fn parse_text_transform(value: &str) -> Option<TextTransform> {
    let mut result: Option<TextTransform> = None;
    for token in value.split_whitespace() {
        let transform = match token {
            "uppercase" => TextTransform::Uppercase,
            "lowercase" => TextTransform::Lowercase,
            "capitalize" => TextTransform::Capitalize,
            "none" => TextTransform::None,
            // full-width / full-size-kana / math-auto：暂不变换（但保留其他大小写变换）。
            _ => continue,
        };
        result = Some(transform);
        if transform != TextTransform::None {
            break;
        }
    }
    result
}

/// 解析 `font-variant-numeric` 的 CSS 文本（`normal | tabular-nums ...`）。
pub(super) fn parse_font_variant_numeric(value: &str) -> FontVariantNumeric {
    let mut numeric = FontVariantNumeric::default();
    for token in value.split_whitespace() {
        match token {
            "lining-nums" => numeric.lining_nums = true,
            "oldstyle-nums" => numeric.oldstyle_nums = true,
            "proportional-nums" => numeric.proportional_nums = true,
            "tabular-nums" => numeric.tabular_nums = true,
            "diagonal-fractions" => numeric.diagonal_fractions = true,
            "stacked-fractions" => numeric.stacked_fractions = true,
            "slashed-zero" => numeric.slashed_zero = true,
            "ordinal" => numeric.ordinal = true,
            _ => {}
        }
    }
    numeric
}

pub(super) fn parse_overflow(value: &str) -> Overflow {
    match value.trim() {
        "hidden" => Overflow::Hidden,
        "scroll" => Overflow::Scroll,
        "auto" => Overflow::Auto,
        "clip" => Overflow::Clip,
        _ => Overflow::Visible,
    }
}

/// 解析 `line-clamp` / `-webkit-line-clamp` 的值：首个数词即最大行数；
/// `none` 或其他无法识别时返回 `None`。
pub(super) fn parse_line_clamp(value: &str) -> Option<u32> {
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("none") {
        return None;
    }
    for token in value.split_whitespace() {
        if let Ok(lines) = token.parse::<u32>() {
            return if lines > 0 { Some(lines) } else { None };
        }
    }
    None
}

/// `border-*-width`：支持 `thin`/`medium`/`thick` 关键字与 px（含 calc）。
pub(super) fn parse_border_width(value: &str) -> Option<f32> {
    match value.trim() {
        "thin" => Some(1.0),
        "medium" => Some(3.0),
        "thick" => Some(5.0),
        other => parse_px(other),
    }
}

/// 解析 `-webkit-app-region`（经预解析改写为自定义属性后保留的原文）。
/// 非法值返回 `None`，保持继承来的值。
pub(super) fn parse_app_region(value: &str) -> Option<AppRegion> {
    match value.trim() {
        "drag" => Some(AppRegion::Drag),
        "no-drag" => Some(AppRegion::NoDrag),
        _ => None,
    }
}
