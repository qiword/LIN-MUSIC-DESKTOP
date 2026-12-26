//! 可见性、盒模型、背景、圆角、clip-path、object-fit 与缩进解析。

use super::*;

pub(super) fn parse_visibility(value: &str) -> Visibility {
    match value.trim() {
        "hidden" => Visibility::Hidden,
        "collapse" => Visibility::Collapse,
        _ => Visibility::Visible,
    }
}

pub(super) fn parse_pointer_events(value: &str) -> PointerEvents {
    match value.trim().to_ascii_lowercase().as_str() {
        "none" => PointerEvents::None,
        // `auto` / `initial` / `visiblePainted` 等均按可命中处理。
        _ => PointerEvents::Auto,
    }
}

/// 解析 `user-select`（含 `-webkit-user-select`）关键字；`auto`/`initial`/`unset`/
/// `inherit` 均保留祖先折叠后的 used value。
pub(super) fn parse_user_select(value: &str) -> Option<UserSelect> {
    match value.trim().to_ascii_lowercase().as_str() {
        "text" => Some(UserSelect::Text),
        "none" => Some(UserSelect::None),
        "all" => Some(UserSelect::All),
        "contain" => Some(UserSelect::Contain),
        _ => None,
    }
}

/// 解析 CSS `cursor` 关键字；`unset`/`inherit` 保留父级继承值。
pub(super) fn parse_cursor(value: &str) -> Option<CursorKind> {
    let value = value.trim().to_ascii_lowercase();
    Some(match value.as_str() {
        "inherit" | "unset" => return None,
        "initial" | "auto" => CursorKind::Auto,
        "default" => CursorKind::Default,
        "context-menu" => CursorKind::ContextMenu,
        "help" => CursorKind::Help,
        "pointer" => CursorKind::Pointer,
        "progress" => CursorKind::Progress,
        "wait" => CursorKind::Wait,
        "cell" => CursorKind::Cell,
        "crosshair" => CursorKind::Crosshair,
        "text" => CursorKind::Text,
        "vertical-text" => CursorKind::VerticalText,
        "alias" => CursorKind::Alias,
        "copy" => CursorKind::Copy,
        "move" => CursorKind::Move,
        "no-drop" => CursorKind::NoDrop,
        "not-allowed" => CursorKind::NotAllowed,
        "grab" => CursorKind::Grab,
        "grabbing" => CursorKind::Grabbing,
        "e-resize" => CursorKind::EResize,
        "n-resize" => CursorKind::NResize,
        "ne-resize" => CursorKind::NeResize,
        "nw-resize" => CursorKind::NwResize,
        "s-resize" => CursorKind::SResize,
        "se-resize" => CursorKind::SeResize,
        "sw-resize" => CursorKind::SwResize,
        "w-resize" => CursorKind::WResize,
        "ew-resize" => CursorKind::EwResize,
        "ns-resize" => CursorKind::NsResize,
        "nesw-resize" => CursorKind::NeswResize,
        "nwse-resize" => CursorKind::NwseResize,
        "col-resize" => CursorKind::ColResize,
        "row-resize" => CursorKind::RowResize,
        "all-scroll" => CursorKind::AllScroll,
        "zoom-in" => CursorKind::ZoomIn,
        "zoom-out" => CursorKind::ZoomOut,
        "dnd-ask" => CursorKind::DndAsk,
        "all-resize" => CursorKind::AllResize,
        // `url(...), pointer` 等：取最后一个逗号分隔项中的关键字。
        _ => {
            let last = value.rsplit(',').next().unwrap_or("").trim().to_owned();
            if last != value {
                return parse_cursor(&last);
            }
            CursorKind::Auto
        }
    })
}

/// 从 `background-image` 文本中提取第一个 `url(...)` 的路径。
pub(super) fn parse_background_url(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value == "none" {
        return None;
    }
    let start = value.find("url(")? + 4;
    let rest = &value[start..];
    let end = rest.find(')')?;
    let inner = rest[..end].trim();
    let inner = inner
        .trim_matches(|character| character == '"' || character == '\'')
        .trim();
    if inner.is_empty() {
        None
    } else {
        Some(inner.to_owned())
    }
}

pub(super) fn parse_box_sizing(value: &str) -> BoxSizing {
    match value.trim() {
        "border-box" => BoxSizing::BorderBox,
        _ => BoxSizing::ContentBox,
    }
}

/// 把 `Dimension`（普通长度/百分比/calc）转为 `BackgroundPosition`；不支持的值返回 `None`。
pub(super) fn position_from_dimension(dimension: Dimension) -> Option<BackgroundPosition> {
    match dimension {
        Dimension::Px(px) => Some(BackgroundPosition::Px(px)),
        Dimension::Percent(percent) => Some(BackgroundPosition::Percent(percent)),
        Dimension::Calc { px, percent, .. } => Some(BackgroundPosition::Calc { px, percent }),
        _ => None,
    }
}

/// 解析单个背景位置分量（关键字、长度/百分比/calc，或「关键字 + 长度」侧边语法）。
pub(super) fn parse_background_position_axis(value: &str, is_x: bool) -> BackgroundPosition {
    // 多背景逗号分隔时只取第一项。
    let value = split_dimension_args(value)
        .into_iter()
        .next()
        .unwrap_or("")
        .trim();
    let tokens = split_whitespace_ignoring_parens(value);
    let Some(&first) = tokens.first() else {
        return BackgroundPosition::default();
    };
    match first.to_ascii_lowercase().as_str() {
        "center" => BackgroundPosition::Percent(50.0),
        "left" if is_x => BackgroundPosition::Percent(0.0),
        "right" if is_x => {
            if let Some(length) = tokens.get(1) {
                let (px, percent) = length_parts(length);
                BackgroundPosition::Calc {
                    px: -px,
                    percent: 100.0 - percent,
                }
            } else {
                BackgroundPosition::Percent(100.0)
            }
        }
        "top" if !is_x => {
            if let Some(length) = tokens.get(1) {
                let (px, percent) = length_parts(length);
                BackgroundPosition::Calc { px, percent }
            } else {
                BackgroundPosition::Percent(0.0)
            }
        }
        "bottom" if !is_x => {
            if let Some(length) = tokens.get(1) {
                let (px, percent) = length_parts(length);
                BackgroundPosition::Calc {
                    px: -px,
                    percent: 100.0 - percent,
                }
            } else {
                BackgroundPosition::Percent(100.0)
            }
        }
        _ => position_from_dimension(parse_dimension(first)).unwrap_or_default(),
    }
}

/// 展开 1–4 个圆角值到 CSS 四角顺序（左上、右上、右下、左下）。
pub(super) fn expand_radii(values: &[Dimension]) -> [Dimension; 4] {
    let fallback = || Dimension::Px(0.0);
    match values {
        [] => std::array::from_fn(|_| fallback()),
        [a] => [a.clone(), a.clone(), a.clone(), a.clone()],
        [a, b] => [a.clone(), b.clone(), a.clone(), b.clone()],
        [a, b, c] => [a.clone(), b.clone(), c.clone(), b.clone()],
        [a, b, c, d, ..] => [a.clone(), b.clone(), c.clone(), d.clone()],
    }
}

pub(super) fn parse_radius_side(value: &str) -> [Dimension; 4] {
    let tokens = split_whitespace_ignoring_parens(value.trim());
    let values: Vec<Dimension> = tokens.iter().map(|token| parse_dimension(token)).collect();
    expand_radii(&values)
}

pub(super) fn parse_border_radius_pair(value: &str) -> ([Dimension; 4], [Dimension; 4]) {
    let parts: Vec<&str> = value.split('/').collect();
    let x = parse_radius_side(parts.first().copied().unwrap_or(""));
    let y = if let Some(second) = parts.get(1) {
        parse_radius_side(second)
    } else {
        x.clone()
    };
    (x, y)
}

pub(super) fn parse_shape_radius(token: &str) -> ShapeRadius {
    match token.trim().to_ascii_lowercase().as_str() {
        "closest-side" | "" => ShapeRadius::ClosestSide,
        "farthest-side" => ShapeRadius::FarthestSide,
        "closest-corner" => ShapeRadius::ClosestCorner,
        "farthest-corner" => ShapeRadius::FarthestCorner,
        _ => ShapeRadius::Length(parse_dimension(token)),
    }
}

pub(super) fn parse_inset_shape(inner: &str) -> ClipPath {
    let (rect_text, round_text) = match inner.find(" round ") {
        Some(index) => (&inner[..index], Some(inner[index + 7..].trim())),
        None => (inner.trim(), None),
    };
    let tokens = split_whitespace_ignoring_parens(rect_text);
    let values: Vec<Dimension> = tokens.iter().map(|token| parse_dimension(token)).collect();
    let sides: [Dimension; 4] = match values.as_slice() {
        [] => std::array::from_fn(|_| Dimension::Px(0.0)),
        [a] => [a.clone(), a.clone(), a.clone(), a.clone()],
        [a, b] => [a.clone(), b.clone(), a.clone(), b.clone()],
        [a, b, c] => [a.clone(), b.clone(), c.clone(), b.clone()],
        [a, b, c, d, ..] => [a.clone(), b.clone(), c.clone(), d.clone()],
    };
    let (round_x, round_y) = match round_text {
        Some(text) if !text.is_empty() => parse_border_radius_pair(text),
        _ => (
            std::array::from_fn(|_| Dimension::Px(0.0)),
            std::array::from_fn(|_| Dimension::Px(0.0)),
        ),
    };
    ClipPath::Inset {
        top: sides[0].clone(),
        right: sides[1].clone(),
        bottom: sides[2].clone(),
        left: sides[3].clone(),
        round_x,
        round_y,
    }
}

pub(super) fn parse_center_position(value: &str) -> (BackgroundPosition, BackgroundPosition) {
    if value.trim().is_empty() {
        (
            BackgroundPosition::Percent(50.0),
            BackgroundPosition::Percent(50.0),
        )
    } else {
        parse_background_position(value)
    }
}

pub(super) fn parse_circle_shape(inner: &str) -> ClipPath {
    let (radius_text, position_text) = match inner.find(" at ") {
        Some(index) => (inner[..index].trim(), inner[index + 4..].trim()),
        None => (inner.trim(), ""),
    };
    ClipPath::Circle {
        center: parse_center_position(position_text),
        radius: parse_shape_radius(radius_text),
    }
}

pub(super) fn parse_ellipse_shape(inner: &str) -> ClipPath {
    let (radius_text, position_text) = match inner.find(" at ") {
        Some(index) => (inner[..index].trim(), inner[index + 4..].trim()),
        None => (inner.trim(), ""),
    };
    let radius_tokens = split_whitespace_ignoring_parens(radius_text);
    let radius_x = radius_tokens
        .first()
        .map(|token| parse_shape_radius(token))
        .unwrap_or(ShapeRadius::ClosestSide);
    let radius_y = radius_tokens
        .get(1)
        .or_else(|| radius_tokens.first())
        .map(|token| parse_shape_radius(token))
        .unwrap_or(ShapeRadius::ClosestSide);
    ClipPath::Ellipse {
        center: parse_center_position(position_text),
        radius_x,
        radius_y,
    }
}

/// 解析 `clip-path` 文本；`none` / 暂不支持函数返回 `None`。
pub(super) fn parse_clip_path(value: &str) -> Option<ClipPath> {
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("none") {
        return None;
    }
    if let Some(inner) = strip_function(value, "inset") {
        return Some(parse_inset_shape(inner));
    }
    if let Some(inner) = strip_function(value, "circle") {
        return Some(parse_circle_shape(inner));
    }
    if let Some(inner) = strip_function(value, "ellipse") {
        return Some(parse_ellipse_shape(inner));
    }
    None
}

/// 解析多层背景的 (x, y) 位置列表。
///
/// 优先用 Stylo 展开的 `background-position-x/-y`；否则按顶层逗号拆分简写文本。
/// 两轴列表不等长时按循环规则补齐；缺省轴取 `0%`。
pub(super) fn parse_background_position_layers(
    cascaded: &super::super::CascadedStyle,
) -> Vec<(BackgroundPosition, BackgroundPosition)> {
    if let Some(value) = cascaded.get("background-position")
        && !value.trim().is_empty()
    {
        return split_dimension_args(value)
            .into_iter()
            .map(parse_background_position)
            .collect();
    }
    let x_list: Vec<BackgroundPosition> = cascaded
        .get("background-position-x")
        .map(|value| {
            split_dimension_args(value)
                .into_iter()
                .map(|part| parse_background_position_axis(part, true))
                .collect()
        })
        .unwrap_or_default();
    let y_list: Vec<BackgroundPosition> = cascaded
        .get("background-position-y")
        .map(|value| {
            split_dimension_args(value)
                .into_iter()
                .map(|part| parse_background_position_axis(part, false))
                .collect()
        })
        .unwrap_or_default();
    let count = x_list.len().max(y_list.len());
    (0..count)
        .map(|index| {
            let x = if x_list.is_empty() {
                BackgroundPosition::default()
            } else {
                x_list[index % x_list.len()]
            };
            let y = if y_list.is_empty() {
                BackgroundPosition::default()
            } else {
                y_list[index % y_list.len()]
            };
            (x, y)
        })
        .collect()
}

/// 解析 `background-position` 简写文本（两轴）。
pub(super) fn parse_background_position(value: &str) -> (BackgroundPosition, BackgroundPosition) {
    let value = split_dimension_args(value)
        .into_iter()
        .next()
        .unwrap_or("")
        .trim();
    let tokens = split_whitespace_ignoring_parens(value);
    match tokens.as_slice() {
        [] => (BackgroundPosition::default(), BackgroundPosition::default()),
        [single] => match single.to_ascii_lowercase().as_str() {
            "center" => (
                BackgroundPosition::Percent(50.0),
                BackgroundPosition::Percent(50.0),
            ),
            "left" => (
                BackgroundPosition::Percent(0.0),
                BackgroundPosition::Percent(50.0),
            ),
            "right" => (
                BackgroundPosition::Percent(100.0),
                BackgroundPosition::Percent(50.0),
            ),
            "top" => (
                BackgroundPosition::Percent(50.0),
                BackgroundPosition::Percent(0.0),
            ),
            "bottom" => (
                BackgroundPosition::Percent(50.0),
                BackgroundPosition::Percent(100.0),
            ),
            _ => (
                position_from_dimension(parse_dimension(single)).unwrap_or_default(),
                BackgroundPosition::Percent(50.0),
            ),
        },
        [first, second, ..] => {
            let first_lower = first.to_ascii_lowercase();
            let second_lower = second.to_ascii_lowercase();
            let first_is_y = matches!(first_lower.as_str(), "top" | "bottom");
            let second_is_x = matches!(second_lower.as_str(), "left" | "right");
            if first_is_y || second_is_x {
                (
                    parse_background_position_axis(second, true),
                    parse_background_position_axis(first, false),
                )
            } else {
                (
                    parse_background_position_axis(first, true),
                    parse_background_position_axis(second, false),
                )
            }
        }
    }
}

/// 一个长度/百分比/calc 令牌的 (px, percent) 分量。
pub(super) fn length_parts(token: &str) -> (f32, f32) {
    match parse_dimension(token) {
        Dimension::Px(px) => (px, 0.0),
        Dimension::Percent(percent) => (0.0, percent),
        Dimension::Calc { px, percent, .. } => (px, percent),
        _ => (0.0, 0.0),
    }
}

/// 解析 `text-indent`：支持 `em` / `rem`（相对当前字号/根字号）与普通长度/百分比。
pub(super) fn parse_text_indent(value: &str, font_size: f32) -> Dimension {
    let value = value.trim();
    if let Some(number) = value.strip_suffix("rem")
        && let Ok(parsed) = number.trim().parse::<f32>()
    {
        return Dimension::Px(parsed * 16.0);
    }
    if let Some(number) = value.strip_suffix("em")
        && let Ok(parsed) = number.trim().parse::<f32>()
    {
        return Dimension::Px(parsed * font_size);
    }
    parse_dimension(value)
}

pub(super) fn parse_object_fit(value: &str) -> ObjectFit {
    match value.trim() {
        "contain" => ObjectFit::Contain,
        "cover" => ObjectFit::Cover,
        "none" => ObjectFit::None,
        "scale-down" => ObjectFit::ScaleDown,
        _ => ObjectFit::Fill,
    }
}

pub(super) fn parse_background_images(value: &str) -> Vec<(Option<String>, Option<String>)> {
    // 每个顶层逗号分隔项一层，括号内（渐变参数）的逗号不分层。
    if value.trim().is_empty() {
        return Vec::new();
    }
    split_dimension_args(value)
        .into_iter()
        .map(|part| {
            let part = part.trim();
            if part.is_empty() || part.eq_ignore_ascii_case("none") {
                (None, None)
            } else if part.to_ascii_lowercase().contains("gradient(") {
                (None, Some(part.to_owned()))
            } else {
                (parse_background_url(part), None)
            }
        })
        .collect()
}

pub(super) fn parse_background_size_list(value: &str) -> Vec<BackgroundSize> {
    if value.trim().is_empty() {
        return Vec::new();
    }
    split_dimension_args(value)
        .into_iter()
        .map(parse_background_size)
        .collect()
}

pub(super) fn parse_background_size(value: &str) -> BackgroundSize {
    let first = value.trim();
    if first.eq_ignore_ascii_case("cover") {
        return BackgroundSize::Cover;
    }
    if first.eq_ignore_ascii_case("contain") {
        return BackgroundSize::Contain;
    }
    let tokens = split_whitespace_ignoring_parens(first);
    let parse_axis = |token: &str| -> Dimension {
        let token = token.trim();
        if token.eq_ignore_ascii_case("auto") || token.is_empty() {
            Dimension::Auto
        } else {
            parse_dimension(token)
        }
    };
    match tokens.as_slice() {
        [] => BackgroundSize::Auto,
        [single] => {
            let width = parse_axis(single);
            if matches!(width, Dimension::Auto) {
                BackgroundSize::Auto
            } else {
                BackgroundSize::Explicit {
                    width,
                    height: Dimension::Auto,
                }
            }
        }
        [width, height, ..] => {
            let width = parse_axis(width);
            let height = parse_axis(height);
            if matches!(width, Dimension::Auto) && matches!(height, Dimension::Auto) {
                BackgroundSize::Auto
            } else {
                BackgroundSize::Explicit { width, height }
            }
        }
    }
}

pub(super) fn parse_background_repeat_list(value: &str) -> Vec<BackgroundRepeat> {
    if value.trim().is_empty() {
        return Vec::new();
    }
    split_dimension_args(value)
        .into_iter()
        .map(parse_background_repeat)
        .collect()
}

pub(super) fn parse_background_repeat(value: &str) -> BackgroundRepeat {
    let first = value.trim();
    let tokens = split_whitespace_ignoring_parens(first);
    let parse_keyword = |token: &str| -> Option<BackgroundRepeatKeyword> {
        if token.eq_ignore_ascii_case("repeat") {
            Some(BackgroundRepeatKeyword::Repeat)
        } else if token.eq_ignore_ascii_case("space") {
            Some(BackgroundRepeatKeyword::Space)
        } else if token.eq_ignore_ascii_case("round") {
            Some(BackgroundRepeatKeyword::Round)
        } else if token.eq_ignore_ascii_case("no-repeat") {
            Some(BackgroundRepeatKeyword::NoRepeat)
        } else {
            None
        }
    };
    match tokens.as_slice() {
        [single] => {
            if single.eq_ignore_ascii_case("repeat-x") {
                BackgroundRepeat {
                    horizontal: BackgroundRepeatKeyword::Repeat,
                    vertical: BackgroundRepeatKeyword::NoRepeat,
                }
            } else if single.eq_ignore_ascii_case("repeat-y") {
                BackgroundRepeat {
                    horizontal: BackgroundRepeatKeyword::NoRepeat,
                    vertical: BackgroundRepeatKeyword::Repeat,
                }
            } else if let Some(keyword) = parse_keyword(single) {
                BackgroundRepeat {
                    horizontal: keyword,
                    vertical: keyword,
                }
            } else {
                BackgroundRepeat::default()
            }
        }
        [horizontal, vertical, ..] => BackgroundRepeat {
            horizontal: parse_keyword(horizontal).unwrap_or(BackgroundRepeatKeyword::Repeat),
            vertical: parse_keyword(vertical).unwrap_or(BackgroundRepeatKeyword::Repeat),
        },
        [] => BackgroundRepeat::default(),
    }
}
