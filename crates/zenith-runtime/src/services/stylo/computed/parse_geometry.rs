//! 长度、calc、rem/em 换算与字体相对单位解析。

use super::*;

/// 把值里的 `rem` / `em` 长度单位换算成 `px`。
///
/// 支持独立值与函数内部（`calc()` / `min()` 等）；非长度文本原样保留。
pub(super) fn resolve_font_relative_units(
    value: &str,
    root_font_size: f32,
    em_base: f32,
) -> String {
    if !value.contains("rem") && !value.contains("em") {
        return value.to_owned();
    }
    use std::fmt::Write as _;
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(value.len());
    let mut index = 0;
    while index < bytes.len() {
        let starts_number = bytes[index].is_ascii_digit()
            || (bytes[index] == b'.'
                && bytes
                    .get(index + 1)
                    .is_some_and(|byte| byte.is_ascii_digit()));
        if !starts_number {
            let Some(character) = value[index..].chars().next() else {
                break;
            };
            out.push(character);
            index += character.len_utf8();
            continue;
        }
        let number_start = index;
        while index < bytes.len() && (bytes[index].is_ascii_digit() || bytes[index] == b'.') {
            index += 1;
        }
        let number_text = &value[number_start..index];
        let unit_start = index;
        while index < bytes.len() && bytes[index].is_ascii_alphabetic() {
            index += 1;
        }
        let unit = &value[unit_start..index];
        match (number_text.parse::<f32>(), unit) {
            (Ok(number), "rem") => {
                if write!(out, "{}px", number * root_font_size).is_err() {
                    // `String` 的 `fmt::Write` 无失败路径。
                }
            }
            (Ok(number), "em") => {
                if write!(out, "{}px", number * em_base).is_err() {
                    // `String` 的 `fmt::Write` 无失败路径。
                }
            }
            _ => {
                out.push_str(number_text);
                out.push_str(unit);
            }
        }
    }
    out
}

pub fn parse_dimension(value: &str) -> Dimension {
    let value = value.trim();
    if value == "auto" || value.is_empty() {
        return Dimension::Auto;
    }
    if let Some(inner) = strip_function(value, "calc") {
        return eval_calc_dimension(inner).unwrap_or(Dimension::Auto);
    }
    if let Some(inner) = strip_function(value, "min") {
        return parse_min_max_dimension(inner, false).unwrap_or(Dimension::Auto);
    }
    if let Some(inner) = strip_function(value, "max") {
        return parse_min_max_dimension(inner, true).unwrap_or(Dimension::Auto);
    }
    if let Some(inner) = strip_function(value, "clamp") {
        return parse_clamp_dimension(inner).unwrap_or(Dimension::Auto);
    }
    if let Some(percent) = value.strip_suffix('%')
        && let Ok(parsed) = percent.trim().parse::<f32>()
    {
        return Dimension::Percent(parsed);
    }
    if let Some(vw) = value.strip_suffix("vw")
        && let Ok(parsed) = vw.trim().parse::<f32>()
    {
        return Dimension::Vw(parsed);
    }
    if let Some(vh) = value.strip_suffix("vh")
        && let Ok(parsed) = vh.trim().parse::<f32>()
    {
        return Dimension::Vh(parsed);
    }
    // Stylo math 函数里的裸表达式由线性 calc 求值器处理。
    if let Some(dimension) = eval_calc_dimension(value) {
        return dimension;
    }
    match parse_px(value) {
        Some(px) => Dimension::Px(px),
        None => Dimension::Auto,
    }
}

/// 去掉外层函数名与括号：`calc(...)` → `...`。
pub(super) fn strip_function<'a>(value: &'a str, name: &str) -> Option<&'a str> {
    let rest = value.trim().strip_prefix(name)?.trim_start();
    let rest = rest.strip_prefix('(')?;
    rest.strip_suffix(')').map(str::trim)
}

/// 按顶层逗号拆分函数参数（忽略嵌套括号内的逗号）。
pub(super) fn split_dimension_args(inner: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (index, ch) in inner.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(inner[start..index].trim());
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(inner[start..].trim());
    parts
}

pub(super) fn parse_min_max_dimension(inner: &str, is_max: bool) -> Option<Dimension> {
    let mut values = Vec::new();
    for part in split_dimension_args(inner) {
        let dimension = parse_dimension(part);
        if matches!(dimension, Dimension::Auto) {
            return None;
        }
        values.push(dimension);
    }
    if values.is_empty() {
        return None;
    }
    if values.len() == 1 {
        return values.pop();
    }
    Some(if is_max {
        Dimension::Max(values)
    } else {
        Dimension::Min(values)
    })
}

pub(super) fn parse_clamp_dimension(inner: &str) -> Option<Dimension> {
    let parts = split_dimension_args(inner);
    if parts.len() != 3 {
        return None;
    }
    let min = parse_dimension(parts[0]);
    let preferred = parse_dimension(parts[1]);
    let max = parse_dimension(parts[2]);
    if [&min, &preferred, &max]
        .iter()
        .any(|dimension| matches!(dimension, Dimension::Auto))
    {
        return None;
    }
    Some(Dimension::Clamp {
        min: Box::new(min),
        preferred: Box::new(preferred),
        max: Box::new(max),
    })
}

pub(super) fn parse_px(value: &str) -> Option<f32> {
    let value = value.trim();
    if let Some(inner) = strip_function(value, "calc") {
        return match eval_calc_dimension(inner)? {
            Dimension::Px(px) => Some(px),
            Dimension::Calc {
                px,
                percent: 0.0,
                vw: 0.0,
                vh: 0.0,
            } => Some(px),
            _ => None,
        };
    }
    let number = value.strip_suffix("px").map(str::trim).unwrap_or(value);
    number.parse::<f32>().ok()
}

/// 线性 `calc()` 值：`number + px + percent% + vw*vw + vh*vh`。
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct CalcValue {
    number: f32,
    px: f32,
    percent: f32,
    vw: f32,
    vh: f32,
}

impl CalcValue {
    fn is_pure_number(self) -> bool {
        self.px == 0.0 && self.percent == 0.0 && self.vw == 0.0 && self.vh == 0.0
    }

    fn scale(self, factor: f32) -> Self {
        Self {
            number: self.number * factor,
            px: self.px * factor,
            percent: self.percent * factor,
            vw: self.vw * factor,
            vh: self.vh * factor,
        }
    }

    fn add(self, other: Self) -> Self {
        Self {
            number: self.number + other.number,
            px: self.px + other.px,
            percent: self.percent + other.percent,
            vw: self.vw + other.vw,
            vh: self.vh + other.vh,
        }
    }

    fn subtract(self, other: Self) -> Self {
        self.add(other.scale(-1.0))
    }
}

pub(super) struct CalcParser<'a> {
    input: &'a str,
    position: usize,
}

impl<'a> CalcParser<'a> {
    fn skip_ws(&mut self) {
        let bytes = self.input.as_bytes();
        while self.position < bytes.len() && bytes[self.position].is_ascii_whitespace() {
            self.position += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.input.as_bytes().get(self.position).copied()
    }

    fn parse_expr(&mut self) -> Option<CalcValue> {
        let mut value = self.parse_term()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'+') => {
                    self.position += 1;
                    value = value.add(self.parse_term()?);
                }
                Some(b'-') => {
                    self.position += 1;
                    value = value.subtract(self.parse_term()?);
                }
                _ => break,
            }
        }
        Some(value)
    }

    fn parse_term(&mut self) -> Option<CalcValue> {
        let mut value = self.parse_factor()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'*') => {
                    self.position += 1;
                    let right = self.parse_factor()?;
                    value = if value.is_pure_number() {
                        right.scale(value.number)
                    } else if right.is_pure_number() {
                        value.scale(right.number)
                    } else {
                        return None;
                    };
                }
                Some(b'/') => {
                    self.position += 1;
                    let right = self.parse_factor()?;
                    if !right.is_pure_number() || right.number == 0.0 {
                        return None;
                    }
                    value = value.scale(1.0 / right.number);
                }
                _ => break,
            }
        }
        Some(value)
    }

    fn parse_factor(&mut self) -> Option<CalcValue> {
        self.skip_ws();
        match self.peek()? {
            b'(' => {
                self.position += 1;
                let value = self.parse_expr()?;
                self.skip_ws();
                if self.peek() != Some(b')') {
                    return None;
                }
                self.position += 1;
                Some(value)
            }
            b'+' => {
                self.position += 1;
                self.parse_factor()
            }
            b'-' => {
                self.position += 1;
                Some(self.parse_factor()?.scale(-1.0))
            }
            _ => self.parse_number(),
        }
    }

    fn parse_number(&mut self) -> Option<CalcValue> {
        let start = self.position;
        let bytes = self.input.as_bytes();
        while self.position < bytes.len()
            && (bytes[self.position].is_ascii_digit() || bytes[self.position] == b'.')
        {
            self.position += 1;
        }
        if self.position == start {
            return None;
        }
        let number = self.input[start..self.position].parse::<f32>().ok()?;
        let unit_start = self.position;
        if self.peek() == Some(b'%') {
            self.position += 1;
            return Some(CalcValue {
                percent: number,
                ..CalcValue::default()
            });
        }
        while self.position < bytes.len() && bytes[self.position].is_ascii_alphabetic() {
            self.position += 1;
        }
        let unit = &self.input[unit_start..self.position];
        let mut value = CalcValue::default();
        match unit {
            "" => value.number = number,
            "px" => value.px = number,
            "vw" => value.vw = number,
            "vh" => value.vh = number,
            _ => return None,
        }
        Some(value)
    }
}

/// 求值一个 `calc()` 表达式，折叠成线性 [`Dimension`]。
pub(super) fn eval_calc_dimension(expr: &str) -> Option<Dimension> {
    let mut parser = CalcParser {
        input: expr,
        position: 0,
    };
    let value = parser.parse_expr()?;
    parser.skip_ws();
    if parser.position != parser.input.len() {
        return None;
    }
    Some(calc_to_dimension(value))
}

pub(super) fn dimension_to_calc(dimension: &Dimension) -> CalcValue {
    match dimension {
        Dimension::Auto => CalcValue::default(),
        Dimension::Px(px) => CalcValue {
            px: *px,
            ..CalcValue::default()
        },
        Dimension::Percent(percent) => CalcValue {
            percent: *percent,
            ..CalcValue::default()
        },
        Dimension::Vw(vw) => CalcValue {
            vw: *vw,
            ..CalcValue::default()
        },
        Dimension::Vh(vh) => CalcValue {
            vh: *vh,
            ..CalcValue::default()
        },
        Dimension::Calc {
            px,
            percent,
            vw,
            vh,
        } => CalcValue {
            number: 0.0,
            px: *px,
            percent: *percent,
            vw: *vw,
            vh: *vh,
        },
        // 非线性项无法合并到线性 calc；平移合并场景中按 0 处理。
        Dimension::Min(_) | Dimension::Max(_) | Dimension::Clamp { .. } => CalcValue::default(),
    }
}

pub(super) fn add_dimensions(left: &Dimension, right: &Dimension) -> Dimension {
    // 初始零值 + x 直接保留 x（保留 min/max/clamp 表达式）。
    if matches!(left, Dimension::Px(0.0)) {
        return right.clone();
    }
    if matches!(right, Dimension::Px(0.0)) {
        return left.clone();
    }
    calc_to_dimension(dimension_to_calc(left).add(dimension_to_calc(right)))
}

pub(super) fn calc_to_dimension(value: CalcValue) -> Dimension {
    let px = value.px + value.number;
    if value.percent == 0.0 && value.vw == 0.0 && value.vh == 0.0 {
        return Dimension::Px(px);
    }
    if px == 0.0 && value.vw == 0.0 && value.vh == 0.0 {
        return Dimension::Percent(value.percent);
    }
    if px == 0.0 && value.percent == 0.0 && value.vh == 0.0 {
        return Dimension::Vw(value.vw);
    }
    if px == 0.0 && value.percent == 0.0 && value.vw == 0.0 {
        return Dimension::Vh(value.vh);
    }
    Dimension::Calc {
        px,
        percent: value.percent,
        vw: value.vw,
        vh: value.vh,
    }
}
