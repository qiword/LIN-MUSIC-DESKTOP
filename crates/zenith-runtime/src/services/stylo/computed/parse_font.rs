//! 文本、字体、white-space、混合模式与宽高比解析。

use super::*;

/// 由 `text-wrap-mode` 与 `white-space-collapse` 两个长手推导 `white-space` 行为。
pub(super) fn resolve_white_space(wrap_mode: Option<&str>, collapse: Option<&str>) -> WhiteSpace {
    let nowrap = matches!(wrap_mode.map(str::trim), Some("nowrap"));
    let collapse = collapse.map(str::trim);
    let preserve = matches!(
        collapse,
        Some("preserve") | Some("preserve-spaces") | Some("break-spaces")
    );
    let preserve_breaks = matches!(collapse, Some("preserve-breaks"));
    match (nowrap, preserve, preserve_breaks) {
        (true, true, _) => WhiteSpace::Pre,
        (true, false, true) => WhiteSpace::Pre,
        (true, false, false) => WhiteSpace::NoWrap,
        (false, true, _) | (false, false, true) => WhiteSpace::PreWrap,
        (false, false, false) => WhiteSpace::Normal,
    }
}

/// `letter-spacing`：支持 `normal` / `px` / `em` / `rem`。
pub(super) fn parse_letter_spacing(value: &str, font_size: f32) -> f32 {
    let value = value.trim();
    if value == "normal" {
        return 0.0;
    }
    if let Some(rem) = value.strip_suffix("rem")
        && let Ok(number) = rem.trim().parse::<f32>()
    {
        return number * 16.0;
    }
    if let Some(em) = value.strip_suffix("em")
        && let Ok(number) = em.trim().parse::<f32>()
    {
        return number * font_size;
    }
    if let Some(px) = value.strip_suffix("px")
        && let Ok(number) = px.trim().parse::<f32>()
    {
        return number;
    }
    0.0
}

pub(super) fn parse_mix_blend_mode(value: &str) -> BlendMode {
    match value.trim().to_ascii_lowercase().as_str() {
        "multiply" => BlendMode::Multiply,
        "screen" => BlendMode::Screen,
        "overlay" => BlendMode::Overlay,
        "darken" => BlendMode::Darken,
        "lighten" => BlendMode::Lighten,
        "color-dodge" => BlendMode::ColorDodge,
        "color-burn" => BlendMode::ColorBurn,
        "hard-light" => BlendMode::HardLight,
        "soft-light" => BlendMode::SoftLight,
        "difference" => BlendMode::Difference,
        "exclusion" => BlendMode::Exclusion,
        "hue" => BlendMode::Hue,
        "saturation" => BlendMode::Saturation,
        "color" => BlendMode::Color,
        "luminosity" => BlendMode::Luminosity,
        "plus-lighter" => BlendMode::PlusLighter,
        _ => BlendMode::Normal,
    }
}

pub(super) fn parse_font_kerning(value: &str) -> FontKerning {
    match value.trim().to_ascii_lowercase().as_str() {
        "normal" => FontKerning::Normal,
        "none" => FontKerning::None,
        _ => FontKerning::Auto,
    }
}

pub(super) fn parse_font_feature_settings(value: &str) -> Vec<FontFeatureSetting> {
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("normal") {
        return Vec::new();
    }
    let mut settings = Vec::new();
    for part in split_dimension_args(value) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (tag_text, rest) = if part.starts_with('"') || part.starts_with('\'') {
            let quote = part.as_bytes()[0] as char;
            let Some(end) = part[1..].find(quote).map(|index| index + 1) else {
                continue;
            };
            (&part[1..end], part[end + 1..].trim())
        } else {
            let mut tokens = part.splitn(2, char::is_whitespace);
            let tag = tokens.next().unwrap_or("");
            (tag, tokens.next().unwrap_or("").trim())
        };
        let tag_bytes = tag_text.as_bytes();
        if tag_bytes.len() != 4 || !tag_bytes.is_ascii() {
            continue;
        }
        let tag = [tag_bytes[0], tag_bytes[1], tag_bytes[2], tag_bytes[3]];
        let value = if rest.is_empty() || rest.eq_ignore_ascii_case("on") {
            1
        } else if rest.eq_ignore_ascii_case("off") {
            0
        } else {
            rest.parse::<u32>().unwrap_or(1)
        };
        settings.push(FontFeatureSetting { tag, value });
    }
    settings
}

/// 解析 `font-style` 的 CSS 文本（`normal` / `italic` / `oblique [angle]`）。
pub(super) fn parse_font_style(value: &str) -> FontStyle {
    for token in value.split_whitespace() {
        match token {
            "italic" => return FontStyle::Italic,
            "oblique" => return FontStyle::Oblique,
            "normal" => return FontStyle::Normal,
            _ => {}
        }
    }
    FontStyle::Normal
}

/// 解析 `font-width` / `font-stretch` 的 CSS 文本（关键字或百分比），返回百分比（100 = normal）。
pub(super) fn parse_font_stretch(value: &str) -> f32 {
    for token in value.split_whitespace() {
        let percent = match token {
            "ultra-condensed" => Some(50.0),
            "extra-condensed" => Some(62.5),
            "condensed" => Some(75.0),
            "semi-condensed" => Some(87.5),
            "normal" => Some(100.0),
            "semi-expanded" => Some(112.5),
            "expanded" => Some(125.0),
            "extra-expanded" => Some(150.0),
            "ultra-expanded" => Some(200.0),
            other => other
                .trim_end_matches('%')
                .parse::<f32>()
                .ok()
                .filter(|value| value.is_finite() && *value > 0.0)
                .map(|value| value.clamp(1.0, 1000.0)),
        };
        if let Some(percent) = percent {
            return percent;
        }
    }
    100.0
}

/// 解析 `font-weight`（`normal`/`bold`/`bolder`/`lighter`/数值），返回 1–1000 的字重。
/// `bolder`/`lighter` 按 CSS Fonts 4 相对 `inherited` 计算。
pub(super) fn parse_font_weight(value: &str, inherited: f32) -> f32 {
    let value = value.trim();
    match value {
        "normal" => 400.0,
        "bold" => 700.0,
        "bolder" => {
            if inherited < 350.0 {
                400.0
            } else if inherited < 550.0 {
                700.0
            } else {
                900.0
            }
        }
        "lighter" => {
            if inherited < 550.0 {
                inherited.min(100.0)
            } else if inherited < 750.0 {
                400.0
            } else {
                700.0
            }
        }
        other => other
            .parse::<f32>()
            .map(|weight| weight.clamp(1.0, 1000.0))
            .unwrap_or(inherited),
    }
}

/// 解析 `aspect-ratio` 的 CSS 文本（`auto || <ratio>`），返回 `width / height`。
pub(super) fn parse_aspect_ratio(value: &str) -> Option<f32> {
    let mut numbers: Vec<f32> = Vec::new();
    for token in value.split_whitespace() {
        if token == "auto" || token == "/" {
            continue;
        }
        if let Ok(number) = token.parse::<f32>()
            && number.is_finite()
            && number > 0.0
        {
            numbers.push(number);
        }
    }
    match numbers.as_slice() {
        [width, height] => Some(width / height),
        [single] => Some(*single),
        _ => None,
    }
}

pub(super) fn parse_font_size(value: &str) -> Option<f32> {
    let value = value.trim();
    if value.ends_with("px") || strip_function(value, "calc").is_some() {
        return parse_px(value);
    }
    // 关键字字号映射（浏览器默认中等字号 16px）。
    match value {
        "medium" => Some(16.0),
        "xx-small" => Some(9.0),
        "x-small" => Some(10.0),
        "small" => Some(13.0),
        "large" => Some(18.0),
        "x-large" => Some(24.0),
        "xx-large" => Some(32.0),
        "xxx-large" => Some(48.0),
        _ => None,
    }
}

pub fn parse_font_family_list(value: &str) -> Option<Vec<String>> {
    let families: Vec<String> = value
        .split(',')
        .filter_map(|part| {
            let name = part
                .trim()
                .trim_matches(|character| character == '"' || character == '\'')
                .trim();
            if name.is_empty() {
                None
            } else {
                Some(name.to_owned())
            }
        })
        .collect();
    if families.is_empty() {
        None
    } else {
        Some(families)
    }
}

#[cfg(test)]
pub(super) fn parse_font_family(value: &str) -> Option<String> {
    let first = value.split(',').next()?.trim();
    if first.is_empty() {
        return None;
    }
    let first = first.trim_matches(|character| character == '"' || character == '\'');
    if first.is_empty() {
        return None;
    }
    Some(first.to_owned())
}

pub(super) fn parse_line_height(value: &str) -> LineHeight {
    let value = value.trim();
    if value == "normal" {
        return LineHeight::Normal;
    }
    if let Some(px) = value
        .strip_suffix("px")
        .and_then(|number| number.trim().parse::<f32>().ok())
    {
        return LineHeight::Px(px);
    }
    if let Some(percent) = value
        .strip_suffix('%')
        .and_then(|number| number.trim().parse::<f32>().ok())
    {
        return LineHeight::Number(percent / 100.0);
    }
    value
        .parse::<f32>()
        .map(LineHeight::Number)
        .unwrap_or(LineHeight::Normal)
}
