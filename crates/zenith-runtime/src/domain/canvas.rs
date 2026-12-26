//! 画布 2D 命令模型：记录“画什么”，不含光栅化实现。
//!
//! 光栅化由 `services::canvas`（Vello/wgpu 或软件后端）完成。
//! 本模块只依赖 `std`，可在 domain 层单测中直接构造与断言。

/// RGBA 颜色，各分量取值 `[0.0, 1.0]`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

/// 将分量限制到 `[0.0, 1.0]`；NaN 原样保留。
#[inline]
const fn clamp01(v: f32) -> f32 {
    if v < 0.0 {
        0.0
    } else if v > 1.0 {
        1.0
    } else {
        v
    }
}

impl Color {
    pub const TRANSPARENT: Self = Self::new(0.0, 0.0, 0.0, 0.0);
    pub const BLACK: Self = Self::new(0.0, 0.0, 0.0, 1.0);
    pub const WHITE: Self = Self::new(1.0, 1.0, 1.0, 1.0);
    pub const RED: Self = Self::new(1.0, 0.0, 0.0, 1.0);
    pub const GREEN: Self = Self::new(0.0, 1.0, 0.0, 1.0);
    pub const BLUE: Self = Self::new(0.0, 0.0, 1.0, 1.0);

    #[inline]
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self {
            r: clamp01(r),
            g: clamp01(g),
            b: clamp01(b),
            a: clamp01(a),
        }
    }

    /// 由 8 位通道构造颜色。
    #[inline]
    pub const fn from_u8(r: u8, g: u8, b: u8, a: u8) -> Self {
        const INV: f32 = 1.0 / 255.0;
        Self::new(
            r as f32 * INV,
            g as f32 * INV,
            b as f32 * INV,
            a as f32 * INV,
        )
    }

    /// 乘上全局 alpha（用于 `globalAlpha`），结果 clamp 到 `[0.0, 1.0]`。
    #[inline]
    pub const fn with_alpha(mut self, alpha: f32) -> Self {
        self.a = clamp01(self.a * alpha);
        self
    }
}

/// 颜色停靠点（`offset` 取值 `[0.0, 1.0]`）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorStop {
    pub offset: f32,
    pub color: Color,
}

/// 填充 / 描边笔刷：纯色或线性渐变。
#[derive(Debug, Clone, PartialEq)]
pub enum Brush {
    Solid(Color),
    LinearGradient {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        stops: Vec<ColorStop>,
    },
}

impl From<Color> for Brush {
    fn from(color: Color) -> Self {
        Self::Solid(color)
    }
}

/// 轴对齐矩形（CSS 像素）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanvasRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl CanvasRect {
    #[inline]
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// 2D 仿射变换，六个数按 `[a, b, c, d, e, f]` 排列：
/// `x' = a*x + c*y + e`，`y' = b*x + d*y + f`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform(pub [f32; 6]);

impl Transform {
    pub const IDENTITY: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    /// 变换复合：返回 `self · other`（列向量约定），即对点先应用 `other`、
    /// 再应用 `self`。与画布矩阵语义一致：`translate` 后再 `scale` 的结果等价于
    /// `translation(10,20).then(scaling(2,3))` → `[2,0,0,3,10,20]`。
    #[inline]
    pub const fn then(self, other: Self) -> Self {
        let a = self.0;
        let b = other.0;
        Self([
            a[0] * b[0] + a[2] * b[1],
            a[1] * b[0] + a[3] * b[1],
            a[0] * b[2] + a[2] * b[3],
            a[1] * b[2] + a[3] * b[3],
            a[0] * b[4] + a[2] * b[5] + a[4],
            a[1] * b[4] + a[3] * b[5] + a[5],
        ])
    }

    #[inline]
    pub const fn translation(tx: f32, ty: f32) -> Self {
        Self([1.0, 0.0, 0.0, 1.0, tx, ty])
    }

    #[inline]
    pub const fn scaling(sx: f32, sy: f32) -> Self {
        Self([sx, 0.0, 0.0, sy, 0.0, 0.0])
    }
}

/// 路径段（对应 Canvas 2D 的路径 API 子集）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathCommand {
    MoveTo(f32, f32),
    LineTo(f32, f32),
    QuadTo {
        cx: f32,
        cy: f32,
        x: f32,
        y: f32,
    },
    CubicTo {
        c1x: f32,
        c1y: f32,
        c2x: f32,
        c2y: f32,
        x: f32,
        y: f32,
    },
    Close,
}

/// 文本水平对齐（Canvas `textAlign`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Start,
    End,
    Left,
    Right,
    Center,
}

/// 文本垂直基线（Canvas `textBaseline`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextBaseline {
    Alphabetic,
    Top,
    Middle,
    Bottom,
    Hanging,
}

/// 一段文本绘制命令。
#[derive(Debug, Clone, PartialEq)]
pub struct TextCommand {
    pub text: String,
    pub x: f32,
    pub y: f32,
    /// CSS font 简写，如 `10px system-ui`。
    pub font: String,
    pub align: TextAlign,
    pub baseline: TextBaseline,
    pub brush: Brush,
    pub alpha: f32,
    pub transform: Transform,
}

/// 解析 CSS 颜色字符串为 [`Color`]。
///
/// 支持 `#rgb` / `#rgba` / `#rrggbb` / `#rrggbbaa`、`rgb()` / `rgba()`：
/// 函数名不区分大小写，通道支持数值或百分比，逗号/空白/斜杠分隔，
/// alpha 支持第 4 参数或 `/` 后的数值/百分比。越界分量 clamp 到 `[0, 1]`；
/// 无法识别、含非有限数或参数个数非法时返回 `None`。
pub fn parse_css_color(input: &str) -> Option<Color> {
    let s = input.trim();
    if let Some(hex) = s.strip_prefix('#') {
        let hex = hex.as_bytes();
        let nib = |b: u8| -> Option<u8> {
            match b {
                b'0'..=b'9' => b.checked_sub(b'0'),
                b'a'..=b'f' => b.checked_sub(b'a').and_then(|v| v.checked_add(10)),
                b'A'..=b'F' => b.checked_sub(b'A').and_then(|v| v.checked_add(10)),
                _ => None,
            }
        };
        let pair =
            |hi: u8, lo: u8| -> Option<u8> { nib(hi)?.checked_mul(16)?.checked_add(nib(lo)?) };
        return match hex {
            [r, g, b] => Some(Color::from_u8(
                pair(*r, *r)?,
                pair(*g, *g)?,
                pair(*b, *b)?,
                255,
            )),
            [r, g, b, a] => Some(Color::from_u8(
                pair(*r, *r)?,
                pair(*g, *g)?,
                pair(*b, *b)?,
                pair(*a, *a)?,
            )),
            [r1, r2, g1, g2, b1, b2] => Some(Color::from_u8(
                pair(*r1, *r2)?,
                pair(*g1, *g2)?,
                pair(*b1, *b2)?,
                255,
            )),
            [r1, r2, g1, g2, b1, b2, a1, a2] => Some(Color::from_u8(
                pair(*r1, *r2)?,
                pair(*g1, *g2)?,
                pair(*b1, *b2)?,
                pair(*a1, *a2)?,
            )),
            _ => None,
        };
    }
    let (name, args) = s.split_once('(')?;
    let args = args.strip_suffix(')')?;
    let allow_alpha = if name.eq_ignore_ascii_case("rgb") {
        args.contains('/')
    } else if name.eq_ignore_ascii_case("rgba") {
        true
    } else {
        return None;
    };
    // 逗号、斜杠与空白统一作为分隔符；多余参数由后续检查拒绝。
    let mut parts = args
        .split(|c: char| c == ',' || c == '/' || c.is_ascii_whitespace())
        .filter(|t| !t.is_empty());
    let channel = |token: &str| -> Option<f32> {
        let v = if let Some(pct) = token.strip_suffix('%') {
            pct.trim().parse::<f32>().ok()? / 100.0
        } else {
            token.parse::<f32>().ok()? / 255.0
        };
        v.is_finite().then_some(v)
    };
    let alpha = |token: &str| -> Option<f32> {
        let v = if let Some(pct) = token.strip_suffix('%') {
            pct.trim().parse::<f32>().ok()? / 100.0
        } else {
            token.parse::<f32>().ok()?
        };
        v.is_finite().then_some(v)
    };
    let r = channel(parts.next()?)?;
    let g = channel(parts.next()?)?;
    let b = channel(parts.next()?)?;
    let a = match parts.next() {
        Some(token) if allow_alpha => alpha(token)?,
        Some(_) => return None,
        None => 1.0,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(Color::new(r, g, b, a))
}

/// 填充规则。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillRule {
    NonZero,
    EvenOdd,
}

/// 线端样式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineCap {
    Butt,
    Round,
    Square,
}

/// 折线连接样式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineJoin {
    Miter,
    Round,
    Bevel,
}

/// 描边样式。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineStyle {
    pub width: f32,
    pub cap: LineCap,
    pub join: LineJoin,
    pub miter_limit: f32,
}

impl Default for LineStyle {
    fn default() -> Self {
        Self {
            width: 1.0,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter_limit: 10.0,
        }
    }
}

/// 一条画布命令：录制的 2D 操作，携带当时的变换与全局 alpha。
#[derive(Debug, Clone, PartialEq)]
pub enum CanvasCommand {
    ClearRect {
        rect: CanvasRect,
    },
    FillRect {
        rect: CanvasRect,
        brush: Brush,
        transform: Transform,
        alpha: f32,
    },
    StrokeRect {
        rect: CanvasRect,
        brush: Brush,
        line: LineStyle,
        transform: Transform,
        alpha: f32,
    },
    FillPath {
        path: Vec<PathCommand>,
        brush: Brush,
        rule: FillRule,
        transform: Transform,
        alpha: f32,
    },
    StrokePath {
        path: Vec<PathCommand>,
        brush: Brush,
        line: LineStyle,
        transform: Transform,
        alpha: f32,
    },
    FillText(TextCommand),
    StrokeText(TextCommand),
}

/// 光栅化结果：`width * height * 4` 字节的预乘 alpha RGBA8 像素。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanvasImage {
    pub width: u32,
    pub height: u32,
    /// 预乘 alpha 的 RGBA8，行优先。
    pub rgba: Vec<u8>,
}

impl CanvasImage {
    #[inline]
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Self {
        Self {
            width,
            height,
            rgba,
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0 || self.rgba.is_empty()
    }
}

/// 画布后端错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanvasError {
    /// 后端无法初始化（如没有可用的 GPU 适配器）。
    Backend(String),
    /// 不支持的命令 / 笔刷。
    Unsupported(String),
    /// 尺寸非法。
    InvalidSize,
}

impl std::fmt::Display for CanvasError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Backend(what) => write!(f, "画布后端错误：{what}"),
            Self::Unsupported(what) => write!(f, "不支持的画布操作：{what}"),
            Self::InvalidSize => write!(f, "画布尺寸非法"),
        }
    }
}

impl std::error::Error for CanvasError {}

/// 画布命令模型的内存尺寸护栏：防止新增字段/变大变体把枚举撑大。
///
/// 现状：`TextCommand` = 128、`Brush` = 40、`CanvasCommand` = 136。
/// 若将来把 `TextCommand` / `LinearGradient` 装箱，可相应收紧上限。
const _: () = {
    assert!(core::mem::size_of::<Brush>() <= 40);
    assert!(core::mem::size_of::<TextCommand>() <= 128);
    assert!(core::mem::size_of::<CanvasCommand>() <= 136);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_then_is_other() {
        let t = Transform::translation(3.0, 4.0);
        assert_eq!(Transform::IDENTITY.then(t), t);
        assert_eq!(t.then(Transform::IDENTITY), t);
    }

    #[test]
    fn transform_composition_matches_manual_matrix() {
        // translate(10,20) then scale(2,3) -> [2,0,0,3,10,20]
        let composed = Transform::translation(10.0, 20.0).then(Transform::scaling(2.0, 3.0));
        assert_eq!(composed.0, [2.0, 0.0, 0.0, 3.0, 10.0, 20.0]);
    }

    #[test]
    fn color_from_u8_and_alpha() {
        let c = Color::from_u8(255, 128, 0, 255).with_alpha(0.5);
        assert!((c.r - 1.0).abs() < f32::EPSILON);
        assert!((c.a - 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn canvas_image_byte_length() {
        let img = CanvasImage::new(2, 3, vec![0; 24]);
        assert!(!img.is_empty());
        assert_eq!(img.rgba.len(), (img.width * img.height * 4) as usize);
    }
}
