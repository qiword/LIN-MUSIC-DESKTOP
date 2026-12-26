//! Canvas 命令的 JSON 线格式：JS 侧录制 → 一次 flush → Rust 解析为 [`CanvasCommand`]。
//!
//! 每条命令自包含（带样式/变换/alpha），因此 Rust 无需维护状态机。
//!
//! 线格式（数字为 f32，变换为 `[a,b,c,d,e,f]`）：
//! - `["fr", x,y,w,h, style, alpha, t...]` fillRect
//! - `["sr", x,y,w,h, style, lineWidth, cap, join, alpha, t...]` strokeRect
//! - `["cr", x,y,w,h]` clearRect
//! - `["fp", path, style, rule, alpha, t...]` fillPath
//! - `["sp", path, style, lineWidth, cap, join, alpha, t...]` strokePath
//! - `["ft"|"st", text, x,y, font, align, baseline, style, alpha, t...]` fill/strokeText
//!
//! `style` 是颜色字符串（`"#rrggbb"` / `"rgba(...)"`）或渐变对象
//! `{"g":"linear","x0":..,"y0":..,"x1":..,"y1":..,"stops":[[offset,color],...]}`。
//! `path` 是 `[[op,...args],...]`，op ∈ `M L Q C Z`。

use serde_json::Value;

use crate::domain::canvas::{
    Brush, CanvasCommand, CanvasRect, Color, ColorStop, FillRule, LineCap, LineJoin, LineStyle,
    PathCommand, TextAlign, TextBaseline, TextCommand, Transform, parse_css_color,
};

/// 解析 JSON 命令数组；无法识别的命令/参数会被跳过（尽力而为），
/// 单条坏命令不会中断整帧绘制。
pub fn parse_commands(json: &str) -> Result<Vec<CanvasCommand>, String> {
    let root: Value = serde_json::from_str(json).map_err(|e| format!("命令 JSON 解析失败：{e}"))?;
    let array = root
        .as_array()
        .ok_or_else(|| "命令顶层必须是数组".to_owned())?;
    let mut out = Vec::with_capacity(array.len());
    for item in array {
        if let Some(cmd) = parse_one(item) {
            out.push(cmd);
        }
    }
    Ok(out)
}

fn num(v: Option<&Value>) -> Option<f32> {
    let n = v?.as_f64()? as f32;
    n.is_finite().then_some(n)
}

fn text_str(v: Option<&Value>) -> Option<&str> {
    v?.as_str()
}

fn text(v: Option<&Value>) -> Option<String> {
    text_str(v).map(str::to_owned)
}

fn alpha(v: Option<&Value>) -> f32 {
    num(v).unwrap_or(1.0).clamp(0.0, 1.0)
}

fn transform(args: &[Value], start: usize) -> Transform {
    let mut m = Transform::IDENTITY.0;
    for (i, slot) in m.iter_mut().enumerate() {
        if let Some(n) = num(args.get(start + i)) {
            *slot = n;
        }
    }
    Transform(m)
}

fn brush(v: Option<&Value>) -> Option<Brush> {
    let v = v?;
    if let Some(s) = v.as_str() {
        return parse_css_color(s).map(Brush::Solid);
    }
    let obj = v.as_object()?;
    if obj.get("g").and_then(|g| g.as_str()) != Some("linear") {
        return None;
    }
    let stops = obj.get("stops")?.as_array()?;
    if stops.len() < 2 {
        return None;
    }
    let mut parsed = Vec::with_capacity(stops.len());
    for stop in stops {
        let pair = stop.as_array()?;
        let offset = num(pair.first())?;
        let color = parse_css_color(pair.get(1)?.as_str()?)?;
        parsed.push(ColorStop { offset, color });
    }
    if parsed.len() < 2 {
        return None;
    }
    Some(Brush::LinearGradient {
        x0: num(obj.get("x0"))?,
        y0: num(obj.get("y0"))?,
        x1: num(obj.get("x1"))?,
        y1: num(obj.get("y1"))?,
        stops: parsed,
    })
}

fn line_style(args: &[Value], width_idx: usize, cap_idx: usize, join_idx: usize) -> LineStyle {
    let width = num(args.get(width_idx)).unwrap_or(1.0);
    let cap = match text_str(args.get(cap_idx)) {
        Some("round") => LineCap::Round,
        Some("square") => LineCap::Square,
        _ => LineCap::Butt,
    };
    let join = match text_str(args.get(join_idx)) {
        Some("round") => LineJoin::Round,
        Some("bevel") => LineJoin::Bevel,
        _ => LineJoin::Miter,
    };
    LineStyle {
        width,
        cap,
        join,
        miter_limit: 10.0,
    }
}

fn path(v: Option<&Value>) -> Option<Vec<PathCommand>> {
    let arr = v?.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for seg in arr {
        let s = seg.as_array()?;
        let op = s.first()?.as_str()?;
        let cmd = match op {
            "M" => PathCommand::MoveTo(num(s.get(1))?, num(s.get(2))?),
            "L" => PathCommand::LineTo(num(s.get(1))?, num(s.get(2))?),
            "Q" => PathCommand::QuadTo {
                cx: num(s.get(1))?,
                cy: num(s.get(2))?,
                x: num(s.get(3))?,
                y: num(s.get(4))?,
            },
            "C" => PathCommand::CubicTo {
                c1x: num(s.get(1))?,
                c1y: num(s.get(2))?,
                c2x: num(s.get(3))?,
                c2y: num(s.get(4))?,
                x: num(s.get(5))?,
                y: num(s.get(6))?,
            },
            "Z" => PathCommand::Close,
            _ => return None,
        };
        out.push(cmd);
    }
    Some(out)
}

fn fill_rule(v: Option<&Value>) -> FillRule {
    if text_str(v) == Some("evenodd") {
        FillRule::EvenOdd
    } else {
        FillRule::NonZero
    }
}

fn align(v: Option<&Value>) -> TextAlign {
    match text_str(v) {
        Some("end") | Some("right") => TextAlign::End,
        Some("center") => TextAlign::Center,
        Some("left") => TextAlign::Left,
        _ => TextAlign::Start,
    }
}

fn baseline(v: Option<&Value>) -> TextBaseline {
    match text_str(v) {
        Some("top") => TextBaseline::Top,
        Some("middle") => TextBaseline::Middle,
        Some("bottom") => TextBaseline::Bottom,
        Some("hanging") => TextBaseline::Hanging,
        _ => TextBaseline::Alphabetic,
    }
}

fn parse_one(v: &Value) -> Option<CanvasCommand> {
    let a = v.as_array()?;
    let op = a.first()?.as_str()?;
    match op {
        "cr" => Some(CanvasCommand::ClearRect {
            rect: CanvasRect::new(
                num(a.get(1))?,
                num(a.get(2))?,
                num(a.get(3))?,
                num(a.get(4))?,
            ),
        }),
        "fr" => Some(CanvasCommand::FillRect {
            rect: CanvasRect::new(
                num(a.get(1))?,
                num(a.get(2))?,
                num(a.get(3))?,
                num(a.get(4))?,
            ),
            brush: brush(a.get(5))?,
            alpha: alpha(a.get(6)),
            transform: transform(a, 7),
        }),
        "sr" => Some(CanvasCommand::StrokeRect {
            rect: CanvasRect::new(
                num(a.get(1))?,
                num(a.get(2))?,
                num(a.get(3))?,
                num(a.get(4))?,
            ),
            brush: brush(a.get(5))?,
            line: line_style(a, 6, 7, 8),
            alpha: alpha(a.get(9)),
            transform: transform(a, 10),
        }),
        "fp" => Some(CanvasCommand::FillPath {
            path: path(a.get(1))?,
            brush: brush(a.get(2))?,
            rule: fill_rule(a.get(3)),
            alpha: alpha(a.get(4)),
            transform: transform(a, 5),
        }),
        "sp" => Some(CanvasCommand::StrokePath {
            path: path(a.get(1))?,
            brush: brush(a.get(2))?,
            line: line_style(a, 3, 4, 5),
            alpha: alpha(a.get(6)),
            transform: transform(a, 7),
        }),
        "ft" | "st" => {
            let cmd = TextCommand {
                text: text(a.get(1))?,
                x: num(a.get(2))?,
                y: num(a.get(3))?,
                font: text(a.get(4)).unwrap_or_else(|| "10px sans-serif".to_owned()),
                align: align(a.get(5)),
                baseline: baseline(a.get(6)),
                brush: brush(a.get(7)).unwrap_or(Brush::Solid(Color::BLACK)),
                alpha: alpha(a.get(8)),
                transform: transform(a, 9),
            };
            if op == "ft" {
                Some(CanvasCommand::FillText(cmd))
            } else {
                Some(CanvasCommand::StrokeText(cmd))
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::panic)]
    use super::*;

    #[test]
    fn parses_fill_rect() {
        let cmds = parse_commands(r##"[["fr",1,2,3,4,"#ff0000",0.5,1,0,0,1,10,20]]"##).unwrap();
        assert_eq!(cmds.len(), 1);
        match &cmds[0] {
            CanvasCommand::FillRect {
                brush,
                alpha,
                transform,
                ..
            } => {
                assert_eq!(*brush, Brush::Solid(Color::RED));
                assert_eq!(*alpha, 0.5);
                assert_eq!(*transform, Transform([1.0, 0.0, 0.0, 1.0, 10.0, 20.0]));
            }
            _ => panic!("期望 FillRect"),
        }
    }

    #[test]
    fn parses_gradient_path_and_text() {
        let json = r##"[
            ["fp",[["M",0,0],["L",10,0],["L",10,10],["Z"]],{"g":"linear","x0":0,"y0":0,"x1":10,"y1":0,"stops":[[0,"#f00"],[1,"#0f0"]]},"nonzero",1],
            ["ft","hi",5,12,"10px sans-serif","center","alphabetic","#000",1]
        ]"##;
        let cmds = parse_commands(json).unwrap();
        assert_eq!(cmds.len(), 2);
        assert!(matches!(cmds[0], CanvasCommand::FillPath { .. }));
        assert!(matches!(cmds[1], CanvasCommand::FillText(_)));
    }

    #[test]
    fn bad_command_is_skipped() {
        let cmds = parse_commands(r##"[["zzz"],["cr",0,0,1,1]]"##).unwrap();
        assert_eq!(cmds.len(), 1);
    }
}
