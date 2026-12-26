//! SVG 固有尺寸模型。
//!
//! 规则：
//! - `width` / `height` 属性提供**固有尺寸**（0 也算“有”，值为 0）；
//! - `viewBox` 只提供**宽高比**，不当尺寸用；
//! - 属性缺失（默认 `100%`）不算固有尺寸，用默认尺寸 300×150 补齐。

use crate::domain::document::{Document, NodeId};

/// SVG `width` / `height` 属性的语义。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SvgLength {
    /// 属性缺失；SVG 规范等价于 `100%`，不算固有尺寸。
    Auto,
    /// 百分比：不算固有尺寸，只按可用宽度解析。
    Percent(f32),
    /// 绝对值（数字 / px）：算固有尺寸，0 也是“有”（值为 0）。
    Absolute(f32),
}

impl SvgLength {
    /// 是否存在固有尺寸。
    pub fn is_intrinsic(&self) -> bool {
        matches!(self, Self::Absolute(_))
    }

    /// 固有尺寸的值（百分比 / 缺失返回 0）。
    pub fn intrinsic_value(&self) -> f32 {
        match self {
            Self::Absolute(v) => *v,
            _ => 0.0,
        }
    }

    /// 解析属性值：`23px` / `23` / `50%` / 缺失。
    pub fn parse(value: Option<&str>) -> Self {
        let Some(text) = value.map(str::trim) else {
            return Self::Auto;
        };
        if let Some(percent) = text.strip_suffix('%') {
            return percent
                .parse::<f32>()
                .ok()
                .filter(|v| v.is_finite())
                .map(Self::Percent)
                .unwrap_or(Self::Auto);
        }
        // CSS 单位大小写不敏感；末尾两字节为 ASCII 时切掉 `px` 后缀。
        let number = match text.len().checked_sub(2) {
            Some(cut)
                if text
                    .as_bytes()
                    .get(cut..)
                    .is_some_and(|suffix| suffix.eq_ignore_ascii_case(b"px")) =>
            {
                text.get(..cut).unwrap_or(text)
            }
            _ => text,
        };
        number
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .map(Self::Absolute)
            .unwrap_or(Self::Auto)
    }
}

/// 一棵 SVG 的自然尺寸输入。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SvgIntrinsic {
    pub width: SvgLength,
    pub height: SvgLength,
    /// viewBox 的 (w, h)，只用于比例。
    pub view_box: Option<(f32, f32)>,
}

/// 无固有尺寸时的默认 SVG 尺寸（300×150）。
pub const SVG_DEFAULT_SIZE: (f32, f32) = (300.0, 150.0);

impl SvgIntrinsic {
    /// 从 DOM 属性解析（含 viewBox 大小写归一）。
    pub fn from_document(document: &Document, node: NodeId) -> Self {
        let view_box = document
            .get_attribute(node, "viewBox")
            .or_else(|| document.get_attribute(node, "viewbox"))
            .and_then(parse_view_box);
        Self {
            width: SvgLength::parse(document.get_attribute(node, "width")),
            height: SvgLength::parse(document.get_attribute(node, "height")),
            view_box,
        }
    }

    /// 固有尺寸对 (w, h)：缺失维度用默认值补齐；合法的 0 不被默认值覆盖。
    pub fn intrinsic_size(&self, default: (f32, f32)) -> (f32, f32) {
        let w = if self.width.is_intrinsic() {
            self.width.intrinsic_value()
        } else {
            default.0
        };
        let h = if self.height.is_intrinsic() {
            self.height.intrinsic_value()
        } else {
            default.1
        };
        (w, h)
    }

    /// 宽高比：优先用 w>0 && h>0 的固有尺寸，否则用 viewBox；
    /// 宽或高为 0 是退化比例，改用 viewBox。
    pub fn aspect_ratio(&self) -> Option<f32> {
        let (w, h) = (self.width.intrinsic_value(), self.height.intrinsic_value());
        if w > 0.0 && h > 0.0 {
            Some(w / h)
        } else {
            self.view_box
                .filter(|(vw, vh)| *vw > 0.0 && *vh > 0.0)
                .map(|(vw, vh)| vw / vh)
        }
    }
}

/// 解析 viewBox="minx miny width height"，要求至少 4 个有限数且 w/h > 0。
pub fn parse_view_box(text: &str) -> Option<(f32, f32)> {
    let mut parts = text
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse::<f32>().ok().filter(|v| v.is_finite()));
    let _min_x = parts.next()?;
    let _min_y = parts.next()?;
    let w = parts.next()?;
    let h = parts.next()?;
    (w > 0.0 && h > 0.0).then_some((w, h))
}

/// 最终 used 尺寸（像素）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SvgUsedSize {
    pub width: f32,
    pub height: f32,
}

/// 从固有尺寸推导 used 尺寸，优先级：
/// 1. CSS 明确的 width/height；
/// 2. 百分比属性（按可用宽度解析）；
/// 3. 固有尺寸；
/// 4. 缺失维度用默认尺寸（300×150）补齐；
/// 5. 单边为 0 时用宽高比从另一边补全。
#[inline]
pub fn resolve_svg_used_size(
    intrinsic: &SvgIntrinsic,
    css_width: Option<f32>,
    css_height: Option<f32>,
    available_width: f32,
    default: (f32, f32),
) -> SvgUsedSize {
    resolve_svg_used_size_xy(
        intrinsic,
        css_width,
        css_height,
        available_width,
        None,
        default,
    )
}

/// 同 [`resolve_svg_used_size`]，但百分比高度按 `available_height`（None 时回退到 `available_width`）。
/// 用于父级高度 definite 时百分比高度相对父级高度解析的场景。
pub fn resolve_svg_used_size_xy(
    intrinsic: &SvgIntrinsic,
    css_width: Option<f32>,
    css_height: Option<f32>,
    available_width: f32,
    available_height: Option<f32>,
    default: (f32, f32),
) -> SvgUsedSize {
    let height_basis = available_height.unwrap_or(available_width);
    let mut w = css_width;
    let mut h = css_height;
    if w.is_none()
        && let SvgLength::Percent(p) = intrinsic.width
    {
        w = Some(available_width * p / 100.0);
    }
    if h.is_none()
        && let SvgLength::Percent(p) = intrinsic.height
    {
        h = Some(height_basis * p / 100.0);
    }
    if w.is_none() && intrinsic.width.is_intrinsic() {
        w = Some(intrinsic.width.intrinsic_value());
    }
    if h.is_none() && intrinsic.height.is_intrinsic() {
        h = Some(intrinsic.height.intrinsic_value());
    }
    let (dw, dh) = intrinsic.intrinsic_size(default);
    let mut w = w.unwrap_or(dw);
    let mut h = h.unwrap_or(dh);
    let ratio = intrinsic.aspect_ratio();
    if w <= 0.0
        && h > 0.0
        && let Some(r) = ratio
    {
        w = h * r;
    }
    if h <= 0.0
        && w > 0.0
        && let Some(r) = ratio
    {
        h = w / r;
    }
    SvgUsedSize {
        width: w.max(0.0),
        height: h.max(0.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn intrinsic(w: Option<&str>, h: Option<&str>, vb: Option<&str>) -> SvgIntrinsic {
        SvgIntrinsic {
            width: SvgLength::parse(w),
            height: SvgLength::parse(h),
            view_box: vb.and_then(parse_view_box),
        }
    }

    #[test]
    fn svg_length_types() {
        assert_eq!(SvgLength::parse(Some("23px")), SvgLength::Absolute(23.0));
        assert_eq!(SvgLength::parse(Some("23")), SvgLength::Absolute(23.0));
        assert_eq!(SvgLength::parse(Some("0px")), SvgLength::Absolute(0.0));
        assert_eq!(SvgLength::parse(Some("50%")), SvgLength::Percent(50.0));
        assert_eq!(SvgLength::parse(None), SvgLength::Auto);
        assert!(SvgLength::parse(Some("0px")).is_intrinsic());
        assert!(!SvgLength::parse(Some("50%")).is_intrinsic());
        assert!(!SvgLength::parse(None).is_intrinsic());
    }

    #[test]
    fn view_box_only_yields_ratio_not_size() {
        // viewBox 425 不能当尺寸：width/height 缺失时用默认值。
        let i = intrinsic(None, None, Some("0 0 425.2 425.2"));
        let used = resolve_svg_used_size(&i, None, None, 640.0, SVG_DEFAULT_SIZE);
        assert_eq!(
            used.width, 300.0,
            "无 width 属性 → 默认 300，不是 viewBox 425"
        );
        assert_eq!(used.height, 150.0);
        assert!((i.aspect_ratio().unwrap() - 1.0).abs() < 0.01);
    }

    #[test]
    fn zero_px_uses_viewbox_ratio_from_other_dimension() {
        // width=0 / height=0 时两边都 0，不撑成 425；单边给值时用 viewBox 比例补全。
        let i = intrinsic(Some("0px"), Some("0px"), Some("0 0 425.2 425.2"));
        assert_eq!(i.intrinsic_size(SVG_DEFAULT_SIZE), (0.0, 0.0));
        let used = resolve_svg_used_size(&i, None, None, 640.0, SVG_DEFAULT_SIZE);
        assert_eq!(used.width, 0.0, "0px+0px 不能撑成 425 巨大图标");
        assert_eq!(used.height, 0.0);

        // 单边 CSS 给宽 23 → 高用 viewBox 比例 (1:1) 补成 23。
        let used = resolve_svg_used_size(&i, Some(23.0), None, 640.0, SVG_DEFAULT_SIZE);
        assert_eq!(used.width, 23.0);
        assert!((used.height - 23.0).abs() < 0.01);
    }

    #[test]
    fn explicit_px_size_wins() {
        let i = intrinsic(Some("23px"), Some("23px"), Some("0 0 425.2 425.2"));
        let used = resolve_svg_used_size(&i, None, None, 640.0, SVG_DEFAULT_SIZE);
        assert_eq!(used.width, 23.0);
        assert_eq!(used.height, 23.0);
    }

    #[test]
    fn percent_resolves_against_available_width() {
        let i = intrinsic(Some("50%"), Some("50%"), None);
        let used = resolve_svg_used_size(&i, None, None, 200.0, SVG_DEFAULT_SIZE);
        assert_eq!(used.width, 100.0);
        assert_eq!(used.height, 100.0);
    }

    #[test]
    fn aspect_ratio_from_explicit_size_takes_precedence() {
        let i = intrinsic(Some("40px"), Some("20px"), Some("0 0 1 1"));
        assert!((i.aspect_ratio().unwrap() - 2.0).abs() < 0.01);
    }

    #[test]
    fn css_size_overrides_attribute() {
        let i = intrinsic(Some("23px"), Some("23px"), None);
        let used = resolve_svg_used_size(&i, Some(50.0), Some(60.0), 640.0, SVG_DEFAULT_SIZE);
        assert_eq!(used.width, 50.0);
        assert_eq!(used.height, 60.0);
    }
}
