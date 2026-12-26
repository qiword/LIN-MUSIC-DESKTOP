//! 字体大小应用、边框样式、文字装饰与阴影解析。

use super::*;

pub(super) fn apply_font_size(style: &mut ComputedStyle, dimension: Dimension) {
    match dimension {
        Dimension::Px(px) => {
            style.font_size = px;
            style.font_size_pending = None;
        }
        Dimension::Percent(percent) => {
            // 百分比相对继承的 font-size（继承阶段已把父值复制进 style.font_size）。
            style.font_size = style.font_size * percent / 100.0;
            style.font_size_pending = None;
        }
        other => {
            // vw/vh/calc/min/max/clamp 等需要视口，延迟到 simplify_style_dimensions。
            style.font_size_pending = Some(other);
        }
    }
}

pub(super) fn parse_border_style(value: &str) -> BorderStyle {
    match value.trim() {
        "none" => BorderStyle::None,
        "hidden" => BorderStyle::Hidden,
        "solid" => BorderStyle::Solid,
        "dashed" => BorderStyle::Dashed,
        "dotted" => BorderStyle::Dotted,
        "double" => BorderStyle::Double,
        "groove" => BorderStyle::Groove,
        "ridge" => BorderStyle::Ridge,
        "inset" => BorderStyle::Inset,
        "outset" => BorderStyle::Outset,
        "auto" => BorderStyle::Solid,
        _ => BorderStyle::None,
    }
}

pub(super) fn parse_text_decoration_lines(value: &str) -> TextDecorationLines {
    let mut lines = TextDecorationLines::default();
    for token in value.split_whitespace() {
        match token.to_ascii_lowercase().as_str() {
            "underline" => lines.underline = true,
            "overline" => lines.overline = true,
            "line-through" => lines.line_through = true,
            _ => {}
        }
    }
    lines
}

pub(super) fn parse_text_decoration_style(value: &str) -> TextDecorationStyle {
    match value.trim() {
        "double" => TextDecorationStyle::Double,
        "dotted" => TextDecorationStyle::Dotted,
        "dashed" => TextDecorationStyle::Dashed,
        "wavy" => TextDecorationStyle::Wavy,
        _ => TextDecorationStyle::Solid,
    }
}

/// 解析 `text-decoration-thickness` / `text-underline-offset` 的长度
/// （`%` 与 `em` 相对 `font_size`；`auto` / `from-font` 返回 `None`）。
pub(super) fn parse_decoration_length(value: &str, font_size: f32) -> Option<f32> {
    let value = value.trim();
    if value.is_empty()
        || value.eq_ignore_ascii_case("auto")
        || value.eq_ignore_ascii_case("from-font")
    {
        return None;
    }
    if let Some(percent) = value.strip_suffix('%') {
        return percent
            .trim()
            .parse::<f32>()
            .ok()
            .map(|percent| font_size * percent / 100.0);
    }
    if let Some(em) = value.strip_suffix("em") {
        return em.trim().parse::<f32>().ok().map(|em| font_size * em);
    }
    parse_px(value)
}

pub(super) fn parse_text_shadows(value: &str, current_color: Rgba) -> Vec<TextShadow> {
    let value = value.trim();
    if value.is_empty() || value == "none" {
        return Vec::new();
    }
    split_dimension_args(value)
        .into_iter()
        .filter(|part| !part.is_empty())
        .filter_map(|part| parse_text_shadow(part, current_color))
        .collect()
}

pub(super) fn parse_text_shadow(part: &str, current_color: Rgba) -> Option<TextShadow> {
    let mut color: Option<Rgba> = None;
    let mut lengths: Vec<f32> = Vec::new();
    for token in split_whitespace_ignoring_parens(part) {
        if let Some(parsed) = parse_color(token) {
            color = Some(parsed);
            continue;
        }
        let length = parse_shadow_length(token)?;
        lengths.push(length);
    }
    if lengths.len() < 2 {
        return None;
    }
    Some(TextShadow {
        offset_x: lengths[0],
        offset_y: lengths[1],
        blur: lengths.get(2).copied().unwrap_or(0.0).max(0.0),
        color: color.unwrap_or(current_color),
    })
}

pub(super) fn parse_box_shadows(value: &str, current_color: Rgba) -> Vec<BoxShadow> {
    let value = value.trim();
    if value.is_empty() || value == "none" {
        return Vec::new();
    }
    split_dimension_args(value)
        .into_iter()
        .filter(|part| !part.is_empty())
        .filter_map(|part| parse_box_shadow(part, current_color))
        .collect()
}

pub(super) fn parse_box_shadow(part: &str, current_color: Rgba) -> Option<BoxShadow> {
    let mut inset = false;
    let mut color: Option<Rgba> = None;
    let mut lengths: Vec<f32> = Vec::new();
    for token in split_whitespace_ignoring_parens(part) {
        if token == "inset" {
            inset = true;
            continue;
        }
        if let Some(parsed) = parse_color(token) {
            color = Some(parsed);
            continue;
        }
        let length = parse_shadow_length(token)?;
        lengths.push(length);
    }
    if lengths.len() < 2 {
        return None;
    }
    let offset_x = lengths[0];
    let offset_y = lengths[1];
    let blur = lengths.get(2).copied().unwrap_or(0.0).max(0.0);
    let spread = lengths.get(3).copied().unwrap_or(0.0);
    Some(BoxShadow {
        offset_x,
        offset_y,
        blur,
        spread,
        color: color.unwrap_or(current_color),
        inset,
    })
}

pub(super) fn parse_shadow_length(token: &str) -> Option<f32> {
    let token = token.trim();
    if token == "0" {
        return Some(0.0);
    }
    if let Some(px) = token.strip_suffix("px") {
        return px.trim().parse::<f32>().ok();
    }
    parse_px(token)
}

pub(crate) fn split_whitespace_ignoring_parens(input: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    for (index, ch) in input.char_indices() {
        match ch {
            '(' => {
                depth += 1;
                if start.is_none() {
                    start = Some(index);
                }
            }
            ')' => depth = depth.saturating_sub(1),
            c if c.is_whitespace() && depth == 0 => {
                if let Some(begin) = start.take() {
                    tokens.push(&input[begin..index]);
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(index);
                }
            }
        }
    }
    if let Some(begin) = start {
        tokens.push(&input[begin..]);
    }
    tokens
}
