//! 颜色解析（hex/rgb/color-mix）。

use super::*;

pub fn parse_color(value: &str) -> Option<Rgba> {
    let value = value.trim();
    if let Some(hex) = value.strip_prefix('#') {
        return parse_hex_color(hex);
    }
    if let Some(inner) = value
        .strip_prefix("rgb(")
        .or_else(|| value.strip_prefix("rgba("))
        .and_then(|s| s.strip_suffix(')'))
    {
        return parse_rgb_function(inner);
    }
    if let Some(inner) = strip_function(value, "color-mix") {
        return parse_color_mix(inner);
    }
    for (name, color) in NAMED_COLORS {
        if value.eq_ignore_ascii_case(name) {
            return Some(color);
        }
    }
    None
}

/// 命名颜色（大小写不敏感匹配，无分配）。
const NAMED_COLORS: [(&str, Rgba); 12] = [
    ("transparent", Rgba::TRANSPARENT),
    ("black", Rgba::BLACK),
    ("white", Rgba::WHITE),
    (
        "red",
        Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        },
    ),
    (
        "lime",
        Rgba {
            r: 0,
            g: 128,
            b: 0,
            a: 255,
        },
    ),
    (
        "green",
        Rgba {
            r: 0,
            g: 128,
            b: 0,
            a: 255,
        },
    ),
    (
        "blue",
        Rgba {
            r: 0,
            g: 0,
            b: 255,
            a: 255,
        },
    ),
    (
        "yellow",
        Rgba {
            r: 255,
            g: 255,
            b: 0,
            a: 255,
        },
    ),
    (
        "gray",
        Rgba {
            r: 128,
            g: 128,
            b: 128,
            a: 255,
        },
    ),
    (
        "grey",
        Rgba {
            r: 128,
            g: 128,
            b: 128,
            a: 255,
        },
    ),
    (
        "orange",
        Rgba {
            r: 255,
            g: 165,
            b: 0,
            a: 255,
        },
    ),
    (
        "purple",
        Rgba {
            r: 128,
            g: 0,
            b: 128,
            a: 255,
        },
    ),
];

/// 解析 `color-mix(in srgb, <color> <p>?, <color> <p>?)`。
///
/// 仅支持 `srgb`；按 CSS Color 5 的预乘 alpha 插值计算：两个百分比省略则各 50%，
/// 缺一个则取 `100% - 另一个`；和小于 100% 时剩余部分按透明色计入。
pub(super) fn parse_color_mix(inner: &str) -> Option<Rgba> {
    let args = split_dimension_args(inner);
    if args.len() != 3 {
        return None;
    }
    let mut space_tokens = args[0].split_whitespace();
    if space_tokens.next()? != "in"
        || space_tokens.next()? != "srgb"
        || space_tokens.next().is_some()
    {
        return None;
    }
    let (first, first_percent) = parse_color_mix_part(args[1])?;
    let (second, second_percent) = parse_color_mix_part(args[2])?;
    let (weight_first, weight_second) = match (first_percent, second_percent) {
        (None, None) => (50.0, 50.0),
        (Some(first), None) => (first, 100.0 - first),
        (None, Some(second)) => (100.0 - second, second),
        (Some(first), Some(second)) => {
            let sum = first + second;
            if sum <= 0.0 {
                return None;
            }
            if (sum - 100.0).abs() > 1e-4 {
                (first / sum * 100.0, second / sum * 100.0)
            } else {
                (first, second)
            }
        }
    };
    let weight_first = weight_first.max(0.0) / 100.0;
    let weight_second = weight_second.max(0.0) / 100.0;
    let alpha_first = f32::from(first.a) / 255.0;
    let alpha_second = f32::from(second.a) / 255.0;
    let alpha = alpha_first * weight_first + alpha_second * weight_second;
    if alpha <= 0.0 {
        return Some(Rgba::TRANSPARENT);
    }
    let channel = |a: u8, b: u8| -> u8 {
        let premultiplied = (f32::from(a) / 255.0) * alpha_first * weight_first
            + (f32::from(b) / 255.0) * alpha_second * weight_second;
        (premultiplied / alpha * 255.0).round().clamp(0.0, 255.0) as u8
    };
    Some(Rgba {
        r: channel(first.r, second.r),
        g: channel(first.g, second.g),
        b: channel(first.b, second.b),
        a: (alpha * 255.0).round().clamp(0.0, 255.0) as u8,
    })
}

/// 解析 color-mix 的一个颜色参数：`<color>` 与可选百分比（任意顺序）。
pub(super) fn parse_color_mix_part(part: &str) -> Option<(Rgba, Option<f32>)> {
    let tokens = split_whitespace_ignoring_parens(part);
    if tokens.is_empty() {
        return None;
    }
    let mut percent = None;
    let mut color_tokens = Vec::new();
    for token in tokens {
        if let Some(percent_text) = token.strip_suffix('%')
            && let Ok(value) = percent_text.trim().parse::<f32>()
        {
            percent = Some(value);
            continue;
        }
        color_tokens.push(token);
    }
    if color_tokens.is_empty() {
        return None;
    }
    let color = parse_color(&color_tokens.join(" "))?;
    Some((color, percent))
}

pub(super) fn parse_hex_color(hex: &str) -> Option<Rgba> {
    let mut digits = [0u8; 8];
    let mut count = 0usize;
    for byte in hex.bytes() {
        let slot = digits.get_mut(count)?;
        *slot = hex_digit(byte)?;
        count += 1;
    }
    match count {
        3 => Some(Rgba {
            r: digits[0] * 17,
            g: digits[1] * 17,
            b: digits[2] * 17,
            a: 255,
        }),
        4 => Some(Rgba {
            r: digits[0] * 17,
            g: digits[1] * 17,
            b: digits[2] * 17,
            a: digits[3] * 17,
        }),
        6 => Some(Rgba {
            r: digits[0] * 16 + digits[1],
            g: digits[2] * 16 + digits[3],
            b: digits[4] * 16 + digits[5],
            a: 255,
        }),
        8 => Some(Rgba {
            r: digits[0] * 16 + digits[1],
            g: digits[2] * 16 + digits[3],
            b: digits[4] * 16 + digits[5],
            a: digits[6] * 16 + digits[7],
        }),
        _ => None,
    }
}

pub(super) fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(super) fn parse_rgb_function(inner: &str) -> Option<Rgba> {
    let mut parts = inner.split([',', '/']).map(str::trim);
    let channel = |part: &str| -> Option<u8> {
        if let Some(percent) = part.strip_suffix('%') {
            let value = percent.trim().parse::<f32>().ok()?;
            Some((value.clamp(0.0, 100.0) / 100.0 * 255.0).round() as u8)
        } else {
            let value = part.parse::<f32>().ok()?;
            Some(value.clamp(0.0, 255.0).round() as u8)
        }
    };
    let r = channel(parts.next()?)?;
    let g = channel(parts.next()?)?;
    let b = channel(parts.next()?)?;
    let a = match parts.next() {
        Some(part) => {
            if let Some(percent) = part.strip_suffix('%') {
                (percent.trim().parse::<f32>().ok()?.clamp(0.0, 100.0) / 100.0 * 255.0).round()
                    as u8
            } else {
                (part.parse::<f32>().ok()?.clamp(0.0, 1.0) * 255.0).round() as u8
            }
        }
        None => 255,
    };
    Some(Rgba { r, g, b, a })
}
