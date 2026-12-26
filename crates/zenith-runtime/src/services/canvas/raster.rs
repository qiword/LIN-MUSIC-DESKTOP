//! 软件光栅化后端：Canvas 命令 → SVG → 预乘 RGBA8（默认后端，无 GPU 依赖）。
//!
//! 复用 [`crate::services::image::render_svg_data`]（resvg/tiny-skia），获得抗锯齿路径、
//! 线性渐变、虚线、仿射变换与文本；坐标系同样 y 轴向下，变换矩阵直接透传。
//! 与 Vello 后端可互换。

use std::fmt::Write as _;

use crate::domain::canvas::{
    Brush, CanvasCommand, CanvasError, CanvasImage, Color, FillRule, LineCap, LineJoin, LineStyle,
    PathCommand, TextAlign, TextBaseline, Transform,
};
use crate::services::image::render_svg_data;

/// 把命令序列光栅化为预乘 RGBA8 图像。
pub fn rasterize(
    commands: &[CanvasCommand],
    width: u32,
    height: u32,
) -> Result<CanvasImage, CanvasError> {
    if width == 0 || height == 0 {
        return Err(CanvasError::InvalidSize);
    }

    let svg = to_svg(commands, width, height);
    let rgba = render_svg_data(svg.as_bytes(), width, height, 1.0)
        .ok_or_else(|| CanvasError::Backend("SVG 光栅化失败".to_owned()))?;
    Ok(CanvasImage::new(width, height, rgba))
}

fn fmt_into(out: &mut String, n: f32) {
    if n.is_finite() {
        write!(out, "{n:.3}").ok();
    } else {
        out.push('0');
    }
}

fn write_color_css(out: &mut String, c: Color, alpha: f32) {
    let a = (c.a * alpha).clamp(0.0, 1.0);
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    if (a - 1.0).abs() < 1e-6 {
        write!(out, "#{r:02x}{g:02x}{b:02x}").ok();
    } else {
        out.push_str("rgba(");
        write!(out, "{r},{g},{b},").ok();
        fmt_into(out, a);
        out.push(')');
    }
}

fn write_stop(defs: &mut String, stop: &crate::domain::canvas::ColorStop, alpha: f32) {
    defs.push_str("<stop offset=\"");
    fmt_into(defs, stop.offset.clamp(0.0, 1.0));
    defs.push_str("\" stop-color=\"");
    write_color_css(defs, stop.color, alpha);
    defs.push_str("\"/>");
}

/// 笔刷 → SVG paint 定义 + 渐变 `<defs>`；渐变已按 offset 排序时跳过排序分配。
fn write_brush_paint(
    out: &mut String,
    brush: &Brush,
    alpha: f32,
    defs: &mut String,
    next_id: &mut u32,
) {
    match brush {
        Brush::Solid(color) => write_color_css(out, *color, alpha),
        Brush::LinearGradient {
            x0,
            y0,
            x1,
            y1,
            stops,
        } => {
            let id = *next_id;
            *next_id += 1;
            write!(out, "url(#g{id})").ok();
            write!(
                defs,
                "<linearGradient id=\"g{id}\" gradientUnits=\"userSpaceOnUse\" x1=\""
            )
            .ok();
            fmt_into(defs, *x0);
            defs.push_str("\" y1=\"");
            fmt_into(defs, *y0);
            defs.push_str("\" x2=\"");
            fmt_into(defs, *x1);
            defs.push_str("\" y2=\"");
            fmt_into(defs, *y1);
            defs.push_str("\">");
            if stops.windows(2).all(|w| w[0].offset <= w[1].offset) {
                for stop in stops {
                    write_stop(defs, stop, alpha);
                }
            } else {
                let mut sorted: Vec<_> = stops.iter().collect();
                sorted.sort_by(|a, b| a.offset.total_cmp(&b.offset));
                for stop in sorted {
                    write_stop(defs, stop, alpha);
                }
            }
            defs.push_str("</linearGradient>");
        }
    }
}

fn write_transform_attr(out: &mut String, t: Transform) {
    let [a, b, c, d, e, f] = t.0;
    if a == 1.0 && b == 0.0 && c == 0.0 && d == 1.0 && e == 0.0 && f == 0.0 {
        return;
    }
    out.push_str(" transform=\"matrix(");
    for (i, v) in [a, b, c, d, e, f].iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        fmt_into(out, *v);
    }
    out.push_str(")\"");
}

fn write_path_d(out: &mut String, path: &[PathCommand]) {
    for seg in path {
        match *seg {
            PathCommand::MoveTo(x, y) => {
                out.push('M');
                fmt_into(out, x);
                out.push(' ');
                fmt_into(out, y);
                out.push(' ');
            }
            PathCommand::LineTo(x, y) => {
                out.push('L');
                fmt_into(out, x);
                out.push(' ');
                fmt_into(out, y);
                out.push(' ');
            }
            PathCommand::QuadTo { cx, cy, x, y } => {
                out.push('Q');
                for v in [cx, cy, x, y] {
                    fmt_into(out, v);
                    out.push(' ');
                }
            }
            PathCommand::CubicTo {
                c1x,
                c1y,
                c2x,
                c2y,
                x,
                y,
            } => {
                out.push('C');
                for v in [c1x, c1y, c2x, c2y, x, y] {
                    fmt_into(out, v);
                    out.push(' ');
                }
            }
            PathCommand::Close => out.push('Z'),
        }
    }
}

fn write_stroke_attrs(out: &mut String, line: &LineStyle) {
    let cap = match line.cap {
        LineCap::Butt => "butt",
        LineCap::Round => "round",
        LineCap::Square => "square",
    };
    let join = match line.join {
        LineJoin::Miter => "miter",
        LineJoin::Round => "round",
        LineJoin::Bevel => "bevel",
    };
    out.push_str("stroke-width=\"");
    fmt_into(out, line.width);
    write!(
        out,
        "\" stroke-linecap=\"{cap}\" stroke-linejoin=\"{join}\" stroke-miterlimit=\""
    )
    .ok();
    fmt_into(out, line.miter_limit);
    out.push('"');
}

fn write_escape_text(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
}

fn anchor(align: TextAlign) -> &'static str {
    match align {
        TextAlign::Start | TextAlign::Left => "start",
        TextAlign::End | TextAlign::Right => "end",
        TextAlign::Center => "middle",
    }
}

fn dominant_baseline(baseline: TextBaseline) -> Option<&'static str> {
    match baseline {
        TextBaseline::Alphabetic => None,
        TextBaseline::Top => Some("text-before-edge"),
        TextBaseline::Middle => Some("central"),
        TextBaseline::Bottom => Some("text-after-edge"),
        TextBaseline::Hanging => Some("hanging"),
    }
}

/// 把命令序列转成完整 SVG 文档字符串。
pub fn to_svg(commands: &[CanvasCommand], width: u32, height: u32) -> String {
    let mut defs = String::new();
    let mut body = String::new();
    let mut next_id = 1u32;
    let mut mask_count = 0u32;

    for command in commands {
        match command {
            CanvasCommand::ClearRect { rect } => {
                // SVG 无擦除语义：用 mask 把此前绘制的内容在清除区域置为透明。
                // Canvas 规范中负宽高表示反向矩形，规范化为正宽高。
                let (rx, rw) = if rect.width < 0.0 {
                    (rect.x + rect.width, -rect.width)
                } else {
                    (rect.x, rect.width)
                };
                let (ry, rh) = if rect.height < 0.0 {
                    (rect.y + rect.height, -rect.height)
                } else {
                    (rect.y, rect.height)
                };
                let id = mask_count;
                mask_count += 1;
                write!(
                    defs,
                    "<mask id=\"c{id}\" maskUnits=\"userSpaceOnUse\" mask-type=\"luminance\" x=\"0\" y=\"0\" width=\"{width}\" height=\"{height}\"><rect x=\"0\" y=\"0\" width=\"{width}\" height=\"{height}\" fill=\"#fff\"/><rect x=\""
                )
                .ok();
                fmt_into(&mut defs, rx);
                defs.push_str("\" y=\"");
                fmt_into(&mut defs, ry);
                defs.push_str("\" width=\"");
                fmt_into(&mut defs, rw);
                defs.push_str("\" height=\"");
                fmt_into(&mut defs, rh);
                defs.push_str("\" fill=\"#000\"/></mask>");
                // 新 mask 必须作用于此前所有已绘制内容（含更早的 mask 组）。
                let mut wrapped = String::with_capacity(body.len() + 48);
                write!(wrapped, "<g mask=\"url(#c{id})\">").ok();
                wrapped.push_str(&body);
                wrapped.push_str("</g>");
                body = wrapped;
            }
            CanvasCommand::FillRect {
                rect,
                brush,
                transform,
                alpha,
            } => {
                body.push_str("<rect x=\"");
                fmt_into(&mut body, rect.x);
                body.push_str("\" y=\"");
                fmt_into(&mut body, rect.y);
                body.push_str("\" width=\"");
                fmt_into(&mut body, rect.width);
                body.push_str("\" height=\"");
                fmt_into(&mut body, rect.height);
                body.push_str("\" fill=\"");
                write_brush_paint(&mut body, brush, *alpha, &mut defs, &mut next_id);
                body.push('"');
                write_transform_attr(&mut body, *transform);
                body.push_str("/>");
            }
            CanvasCommand::StrokeRect {
                rect,
                brush,
                line,
                transform,
                alpha,
            } => {
                body.push_str("<rect x=\"");
                fmt_into(&mut body, rect.x);
                body.push_str("\" y=\"");
                fmt_into(&mut body, rect.y);
                body.push_str("\" width=\"");
                fmt_into(&mut body, rect.width);
                body.push_str("\" height=\"");
                fmt_into(&mut body, rect.height);
                body.push_str("\" fill=\"none\" stroke=\"");
                write_brush_paint(&mut body, brush, *alpha, &mut defs, &mut next_id);
                body.push_str("\" ");
                write_stroke_attrs(&mut body, line);
                write_transform_attr(&mut body, *transform);
                body.push_str("/>");
            }
            CanvasCommand::FillPath {
                path,
                brush,
                rule,
                transform,
                alpha,
            } => {
                let fill_rule = match rule {
                    FillRule::NonZero => "nonzero",
                    FillRule::EvenOdd => "evenodd",
                };
                body.push_str("<path d=\"");
                write_path_d(&mut body, path);
                body.push_str("\" fill=\"");
                write_brush_paint(&mut body, brush, *alpha, &mut defs, &mut next_id);
                write!(body, "\" fill-rule=\"{fill_rule}\"").ok();
                write_transform_attr(&mut body, *transform);
                body.push_str(" stroke=\"none\"/>");
            }
            CanvasCommand::StrokePath {
                path,
                brush,
                line,
                transform,
                alpha,
            } => {
                body.push_str("<path d=\"");
                write_path_d(&mut body, path);
                body.push_str("\" fill=\"none\" stroke=\"");
                write_brush_paint(&mut body, brush, *alpha, &mut defs, &mut next_id);
                body.push_str("\" ");
                write_stroke_attrs(&mut body, line);
                write_transform_attr(&mut body, *transform);
                body.push_str("/>");
            }
            CanvasCommand::FillText(text) | CanvasCommand::StrokeText(text) => {
                let is_stroke = matches!(command, CanvasCommand::StrokeText(_));
                body.push_str("<text x=\"");
                fmt_into(&mut body, text.x);
                body.push_str("\" y=\"");
                fmt_into(&mut body, text.y);
                body.push_str("\" style=\"font: ");
                write_escape_text(&mut body, &text.font);
                write!(body, ";\" text-anchor=\"{}\"", anchor(text.align)).ok();
                if let Some(b) = dominant_baseline(text.baseline) {
                    write!(body, " dominant-baseline=\"{b}\"").ok();
                }
                if is_stroke {
                    body.push_str(" fill=\"none\" stroke=\"");
                } else {
                    body.push_str(" fill=\"");
                }
                write_brush_paint(&mut body, &text.brush, text.alpha, &mut defs, &mut next_id);
                if is_stroke {
                    body.push_str("\" stroke-width=\"1.000\"");
                } else {
                    body.push_str("\" stroke=\"none\"");
                }
                write_transform_attr(&mut body, text.transform);
                body.push('>');
                write_escape_text(&mut body, &text.text);
                body.push_str("</text>");
            }
        }
    }

    let mut svg = String::with_capacity(defs.len() + body.len() + 256);
    write!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\"><defs>"
    )
    .ok();
    svg.push_str(&defs);
    svg.push_str("</defs>");
    svg.push_str(&body);
    svg.push_str("</svg>");
    svg
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::canvas::CanvasRect;

    #[test]
    fn fill_rect_becomes_svg_rect() {
        let svg = to_svg(
            &[CanvasCommand::FillRect {
                rect: CanvasRect::new(1.0, 2.0, 3.0, 4.0),
                brush: Brush::Solid(Color::RED),
                transform: Transform::IDENTITY,
                alpha: 1.0,
            }],
            10,
            10,
        );
        assert!(svg.contains("<rect x=\"1.000\" y=\"2.000\" width=\"3.000\" height=\"4.000\""));
        assert!(svg.contains("fill=\"#ff0000\""));
    }

    #[test]
    fn linear_gradient_emits_defs() {
        let svg = to_svg(
            &[CanvasCommand::FillRect {
                rect: CanvasRect::new(0.0, 0.0, 10.0, 10.0),
                brush: Brush::LinearGradient {
                    x0: 0.0,
                    y0: 0.0,
                    x1: 10.0,
                    y1: 0.0,
                    stops: vec![
                        crate::domain::canvas::ColorStop {
                            offset: 0.0,
                            color: Color::RED,
                        },
                        crate::domain::canvas::ColorStop {
                            offset: 1.0,
                            color: Color::GREEN,
                        },
                    ],
                },
                transform: Transform::IDENTITY,
                alpha: 1.0,
            }],
            10,
            10,
        );
        assert!(svg.contains("<linearGradient"));
        assert!(svg.contains("url(#g1)"));
    }

    #[test]
    fn rasterize_produces_premultiplied_rgba() {
        let image = rasterize(
            &[CanvasCommand::FillRect {
                rect: CanvasRect::new(0.0, 0.0, 10.0, 10.0),
                brush: Brush::Solid(Color::RED),
                transform: Transform::IDENTITY,
                alpha: 1.0,
            }],
            10,
            10,
        )
        .expect("光栅化");
        assert_eq!(image.rgba.len(), 10 * 10 * 4);
        assert_eq!(&image.rgba[0..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn parse_hex_and_rgba_colors() {
        let parse = crate::domain::canvas::parse_css_color;
        assert_eq!(parse("#f00").unwrap(), Color::RED);
        let c = parse("rgba(255, 0, 0, 0.5)").unwrap();
        assert!((c.a - 0.5).abs() < 1e-6);
    }
}
