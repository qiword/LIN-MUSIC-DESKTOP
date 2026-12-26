//! transform/backdrop-filter/z-index/grid 原始值解析。

use super::*;

/// 从 `transform` 文本中提取平移分量（`translate` / `translateX` / `translateY` / `translate3d`）。
///
/// 其他函数（`scale` / `rotate` 等）暂忽略。
pub(super) fn parse_translate_transform(value: &str) -> Translate {
    let mut translate = Translate::default();
    for_each_css_function(value, |name, inner| match name {
        "translate" => {
            let mut parts = inner.split(',');
            if let Some(x) = parts.next() {
                translate.x = add_dimensions(&translate.x, &parse_dimension(x));
            }
            if let Some(y) = parts.next() {
                translate.y = add_dimensions(&translate.y, &parse_dimension(y));
            }
        }
        "translateX" => {
            translate.x = add_dimensions(&translate.x, &parse_dimension(inner));
        }
        "translateY" => {
            translate.y = add_dimensions(&translate.y, &parse_dimension(inner));
        }
        "translate3d" => {
            let mut parts = inner.split(',');
            if let Some(x) = parts.next() {
                translate.x = add_dimensions(&translate.x, &parse_dimension(x));
            }
            if let Some(y) = parts.next() {
                translate.y = add_dimensions(&translate.y, &parse_dimension(y));
            }
        }
        _ => {}
    });
    translate
}

/// 解析 `transform` 文本为二维仿射矩阵（scale / rotate / translate 子集）。
///
/// 变换函数按 CSS 规范从左到右累积（矩阵左乘）；百分比平移在此阶段取 0
/// （依赖元素尺寸的百分比平移由旧的 `translate` 布局近似处理）。
pub(super) fn parse_transform(value: &str) -> Transform {
    let mut result = Transform::identity();
    for_each_css_function(value, |name, inner| {
        let matrix = match name {
            "scale" => {
                let mut parts = inner.split(',').map(str::trim);
                let sx = parts.next().and_then(parse_f32).unwrap_or(1.0);
                let sy = parts.next().and_then(parse_f32).unwrap_or(sx);
                [sx, 0.0, 0.0, sy, 0.0, 0.0]
            }
            "scaleX" => [parse_f32(inner).unwrap_or(1.0), 0.0, 0.0, 1.0, 0.0, 0.0],
            "scaleY" => [1.0, 0.0, 0.0, parse_f32(inner).unwrap_or(1.0), 0.0, 0.0],
            "rotate" => {
                let radians = parse_angle_deg(inner).to_radians();
                let (c, s) = (radians.cos(), radians.sin());
                [c, s, -s, c, 0.0, 0.0]
            }
            "translate" => {
                let mut parts = inner.split(',').map(str::trim);
                let tx = parts.next().map(transform_length_px).unwrap_or(0.0);
                let ty = parts.next().map(transform_length_px).unwrap_or(0.0);
                [1.0, 0.0, 0.0, 1.0, tx, ty]
            }
            "translateX" => [1.0, 0.0, 0.0, 1.0, transform_length_px(inner), 0.0],
            "translateY" => [1.0, 0.0, 0.0, 1.0, 0.0, transform_length_px(inner)],
            "translate3d" => {
                let mut parts = inner.split(',').map(str::trim);
                let tx = parts.next().map(transform_length_px).unwrap_or(0.0);
                let ty = parts.next().map(transform_length_px).unwrap_or(0.0);
                [1.0, 0.0, 0.0, 1.0, tx, ty]
            }
            _ => return,
        };
        result = result.multiply(&Transform { matrix });
    });
    result
}

/// CSS 角度转度（支持 `deg` / `turn` / `rad` / `grad` 与裸数字）。
pub(super) fn parse_angle_deg(value: &str) -> f32 {
    let value = value.trim();
    if let Some(v) = value.strip_suffix("deg") {
        return v.trim().parse().unwrap_or(0.0);
    }
    if let Some(v) = value.strip_suffix("turn") {
        return v.trim().parse::<f32>().unwrap_or(0.0) * 360.0;
    }
    if let Some(v) = value.strip_suffix("grad") {
        return v.trim().parse::<f32>().unwrap_or(0.0) * 0.9;
    }
    if let Some(v) = value.strip_suffix("rad") {
        return v.trim().parse::<f32>().unwrap_or(0.0).to_degrees();
    }
    parse_f32(value).unwrap_or(0.0)
}

/// `transform` 里的长度分量转像素（裸数字与 `px` 有效，其余取 0）。
pub(super) fn transform_length_px(value: &str) -> f32 {
    let value = value.trim();
    if let Some(v) = parse_f32(value) {
        return v;
    }
    match parse_dimension(value) {
        Dimension::Px(v) => v,
        _ => 0.0,
    }
}

/// 解析 `transform-origin`（关键词 `left/center/right/top/bottom` + 长度/百分比）。
pub(super) fn parse_transform_origin(value: &str) -> TransformOrigin {
    let mut origin = TransformOrigin::default();
    let mut x_set = false;
    let mut y_set = false;
    for part in split_whitespace_ignoring_parens(value) {
        let keyword = match part {
            "left" => Some((0.0, true)),
            "right" => Some((100.0, true)),
            "top" => Some((0.0, false)),
            "bottom" => Some((100.0, false)),
            "center" => Some((50.0, true)),
            _ => None,
        };
        if let Some((percent, horizontal)) = keyword {
            if horizontal {
                if !x_set {
                    origin.x = Dimension::Percent(percent);
                    x_set = true;
                } else if !y_set {
                    origin.y = Dimension::Percent(percent);
                    y_set = true;
                }
            } else if !y_set {
                origin.y = Dimension::Percent(percent);
                y_set = true;
            }
        } else {
            let dimension = parse_dimension(part);
            if !x_set {
                origin.x = dimension;
                x_set = true;
            } else if !y_set {
                origin.y = dimension;
                y_set = true;
            }
        }
    }
    origin
}

/// 依次遍历 `value` 里的 `name(inner)` 函数调用（忽略嵌套括号内的括号）。
pub(crate) fn for_each_css_function(value: &str, mut visit: impl FnMut(&str, &str)) {
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < value.len() {
        let Some(relative_open) = value[index..].find('(') else {
            break;
        };
        let open = index + relative_open;
        let mut name_start = open;
        while name_start > index
            && (bytes[name_start - 1].is_ascii_alphanumeric() || bytes[name_start - 1] == b'-')
        {
            name_start -= 1;
        }
        let name = &value[name_start..open];
        let start = open + 1;
        let mut depth = 1usize;
        let mut cursor = start;
        while cursor < value.len() && depth > 0 {
            match bytes[cursor] {
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            cursor += 1;
        }
        let closed = depth == 0;
        let inner = &value[start..if closed { cursor - 1 } else { value.len() }];
        visit(name, inner);
        index = if closed { cursor } else { value.len() };
    }
}

/// 解析 `backdrop-filter` 文本（`blur(24px) saturate(150%)` 等）。
pub(super) fn parse_backdrop_filter(value: &str) -> Option<BackdropFilter> {
    let value = value.trim();
    if value.is_empty() || value == "none" {
        return None;
    }
    let mut filter = BackdropFilter::default();
    for_each_css_function(value, |name, inner| match name {
        "blur" => {
            if let Some(blur) = parse_px(inner) {
                filter.blur = blur.max(0.0);
            }
        }
        "saturate" => {
            if let Some(amount) = parse_filter_amount(inner) {
                filter.saturate = amount.max(0.0);
            }
        }
        "brightness" => {
            if let Some(amount) = parse_filter_amount(inner) {
                filter.brightness = amount.max(0.0);
            }
        }
        _ => {}
    });
    if filter == BackdropFilter::default() {
        None
    } else {
        Some(filter)
    }
}

/// `filter` 函数参数：`150%` → `1.5`，`0.5` → `0.5`。
pub(super) fn parse_filter_amount(value: &str) -> Option<f32> {
    let value = value.trim();
    if let Some(percent) = value.strip_suffix('%') {
        return percent.trim().parse::<f32>().ok().map(|p| p / 100.0);
    }
    value.parse::<f32>().ok()
}

pub(super) fn parse_z_index(value: &str) -> Option<i32> {
    let value = value.trim();
    if value == "auto" {
        return None;
    }
    value.parse::<i32>().ok()
}

pub(super) fn parse_f32(value: &str) -> Option<f32> {
    value.trim().parse::<f32>().ok()
}

pub(super) fn parse_i32(value: &str) -> Option<i32> {
    value.trim().parse::<i32>().ok()
}

pub(super) fn parse_optional_align_items(value: &str) -> Option<AlignItems> {
    let value = value.trim();
    if value == "auto" {
        return None;
    }
    Some(parse_align_items(value))
}

pub(super) fn parse_optional_justify_content(value: &str) -> Option<JustifyContent> {
    let value = value.trim();
    if value == "auto" {
        return None;
    }
    Some(parse_justify_content(value))
}

/// Grid track 列表（`grid-template-*` / `grid-auto-*` / `grid-auto-flow`）：
/// 保留去掉首尾空白后的 CSS 文本；`none` 视为未设置。语法解析交给 taffy 模块。
pub(super) fn parse_grid_track_list(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value == "none" {
        return None;
    }
    Some(value.to_owned())
}

/// Grid 线位置（`grid-column-*` / `grid-row-*`）：`auto` 视为未设置。
pub(super) fn parse_grid_placement_text(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value == "auto" {
        return None;
    }
    Some(value.to_owned())
}
