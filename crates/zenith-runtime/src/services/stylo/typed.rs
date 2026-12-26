//! Stylo 类型化声明的抽取与转换。
//!
//! 从 Stylo 的 `PropertyDeclaration` 直接取出 specified 值并映射为自有类型，
//! 避免「样式 → 文本 → 再解析」的往返。无法直接映射时返回 `None`，
//! 调用方回退到文本解析路径。

use style::color::ColorSpace;
use style::properties::PropertyDeclaration;
use style::values::specified;
use style::values::specified::LengthUnit;
use style::values::specified::length::NoCalcLength;

use super::computed::{
    BorderStyle, BoxShadow, Dimension, Rgba, TextAlign, TextShadow, TextTransform,
};

/// 类型化的单条 `box-shadow`；`color: None` 表示 `currentColor`。
#[derive(Clone, Debug, PartialEq)]
pub struct TypedBoxShadow {
    pub offset_x: f32,
    pub offset_y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Option<Rgba>,
    pub inset: bool,
}

impl TypedBoxShadow {
    /// 结合元素最终 `color` 得到绘制用的 [`BoxShadow`]。
    pub fn into_box_shadow(self, current_color: Rgba) -> BoxShadow {
        BoxShadow {
            offset_x: self.offset_x,
            offset_y: self.offset_y,
            blur: self.blur,
            spread: self.spread,
            color: self.color.unwrap_or(current_color),
            inset: self.inset,
        }
    }
}

/// 类型化的单条 `text-shadow`；`color: None` 表示 `currentColor`。
#[derive(Clone, Debug, PartialEq)]
pub struct TypedTextShadow {
    pub offset_x: f32,
    pub offset_y: f32,
    pub blur: f32,
    pub color: Option<Rgba>,
}

impl TypedTextShadow {
    /// 结合元素最终 `color` 得到绘制用的 [`TextShadow`]。
    pub fn into_text_shadow(self, current_color: Rgba) -> TextShadow {
        TextShadow {
            offset_x: self.offset_x,
            offset_y: self.offset_y,
            blur: self.blur,
            color: self.color.unwrap_or(current_color),
        }
    }
}

/// 单个声明从 Stylo 指定值直接转换来的类型化结果。
#[derive(Clone, Debug, PartialEq)]
pub enum TypedDeclaration {
    /// `box-shadow` 列表（CSS 顺序：首项在最上层）。
    BoxShadow(Vec<TypedBoxShadow>),
    /// `text-shadow` 列表（CSS 顺序：首项在最上层）。
    TextShadow(Vec<TypedTextShadow>),
    /// 单个角的 `border-*-style`。
    BorderStyle(BorderStyle),
    /// 颜色长手（`color` / `background-color` / `border-*-color`）；
    /// `None` 表示 `currentColor`。
    Color(Option<Rgba>),
    /// `font-size`（`px` / `%` / `vw` / `vh` / calc/clamp 折叠结果）。
    FontSize(Dimension),
    /// 单个角的 `border-*-radius`：水平、垂直半径。
    CornerRadius(Dimension, Dimension),
    /// `text-align`。
    TextAlign(TextAlign),
    /// `text-transform`。
    TextTransform(TextTransform),
    /// `aspect-ratio`（`width / height`；`None` 表示 `auto`/无比例）。
    AspectRatio(Option<f32>),
    /// 尺寸类长手（`width` / `height` / `margin-*` / `padding-*` / `top` 等 /
    /// `*-gap` / `flex-basis` / `border-*-radius`）。
    Dimension(Dimension),
}

/// 尝试把一个 Stylo 声明抽成类型化值；不支持或需要计算上下文时返回 `None`。
pub fn extract_typed_declaration(declaration: &PropertyDeclaration) -> Option<TypedDeclaration> {
    match declaration {
        PropertyDeclaration::BoxShadow(value) => value
            .0
            .iter()
            .map(typed_box_shadow)
            .collect::<Option<Vec<_>>>()
            .map(TypedDeclaration::BoxShadow),
        PropertyDeclaration::TextShadow(value) => value
            .0
            .iter()
            .map(typed_text_shadow)
            .collect::<Option<Vec<_>>>()
            .map(TypedDeclaration::TextShadow),
        PropertyDeclaration::BorderTopStyle(style)
        | PropertyDeclaration::BorderRightStyle(style)
        | PropertyDeclaration::BorderBottomStyle(style)
        | PropertyDeclaration::BorderLeftStyle(style) => {
            Some(TypedDeclaration::BorderStyle(map_border_style(*style)))
        }
        PropertyDeclaration::Color(value) => color_typed(&value.0).map(TypedDeclaration::Color),
        PropertyDeclaration::BackgroundColor(color) => {
            color_typed(color).map(TypedDeclaration::Color)
        }
        PropertyDeclaration::BorderTopColor(color)
        | PropertyDeclaration::BorderRightColor(color)
        | PropertyDeclaration::BorderBottomColor(color)
        | PropertyDeclaration::BorderLeftColor(color)
        | PropertyDeclaration::TextDecorationColor(color) => {
            color_typed(color).map(TypedDeclaration::Color)
        }
        PropertyDeclaration::FontSize(value) => {
            font_size_dimension(value).map(TypedDeclaration::FontSize)
        }
        PropertyDeclaration::Width(value)
        | PropertyDeclaration::Height(value)
        | PropertyDeclaration::MinWidth(value)
        | PropertyDeclaration::MinHeight(value) => map_size(value).map(TypedDeclaration::Dimension),
        PropertyDeclaration::MaxWidth(value) | PropertyDeclaration::MaxHeight(value) => {
            map_max_size(value).map(TypedDeclaration::Dimension)
        }
        PropertyDeclaration::MarginTop(value)
        | PropertyDeclaration::MarginRight(value)
        | PropertyDeclaration::MarginBottom(value)
        | PropertyDeclaration::MarginLeft(value) => {
            map_margin(value).map(TypedDeclaration::Dimension)
        }
        PropertyDeclaration::PaddingTop(value)
        | PropertyDeclaration::PaddingRight(value)
        | PropertyDeclaration::PaddingBottom(value)
        | PropertyDeclaration::PaddingLeft(value) => {
            length_percentage_dimension(&value.0).map(TypedDeclaration::Dimension)
        }
        PropertyDeclaration::Top(value)
        | PropertyDeclaration::Right(value)
        | PropertyDeclaration::Bottom(value)
        | PropertyDeclaration::Left(value) => map_inset(value).map(TypedDeclaration::Dimension),
        PropertyDeclaration::RowGap(value) | PropertyDeclaration::ColumnGap(value) => {
            map_gap(value).map(TypedDeclaration::Dimension)
        }
        PropertyDeclaration::FlexBasis(value) => {
            map_flex_basis(value).map(TypedDeclaration::Dimension)
        }
        PropertyDeclaration::BorderTopLeftRadius(value)
        | PropertyDeclaration::BorderTopRightRadius(value)
        | PropertyDeclaration::BorderBottomRightRadius(value)
        | PropertyDeclaration::BorderBottomLeftRadius(value) => {
            let width = length_percentage_dimension(&value.0.width.0);
            let height = length_percentage_dimension(&value.0.height.0);
            match (width, height) {
                (Some(width), Some(height)) => Some(TypedDeclaration::CornerRadius(width, height)),
                _ => None,
            }
        }
        PropertyDeclaration::TextAlign(value) => {
            map_text_align(value).map(TypedDeclaration::TextAlign)
        }
        PropertyDeclaration::TextTransform(value) => {
            map_text_transform(value).map(TypedDeclaration::TextTransform)
        }
        PropertyDeclaration::AspectRatio(value) => {
            map_aspect_ratio(value).map(TypedDeclaration::AspectRatio)
        }
        _ => None,
    }
}

fn map_size(value: &specified::Size) -> Option<Dimension> {
    match value {
        specified::Size::LengthPercentage(lp) => length_percentage_dimension(&lp.0),
        specified::Size::Auto => Some(Dimension::Auto),
        _ => None,
    }
}

fn map_max_size(value: &specified::MaxSize) -> Option<Dimension> {
    match value {
        specified::MaxSize::LengthPercentage(lp) => length_percentage_dimension(&lp.0),
        specified::MaxSize::None => Some(Dimension::Auto),
        _ => None,
    }
}

fn map_margin(value: &specified::Margin) -> Option<Dimension> {
    match value {
        specified::Margin::LengthPercentage(lp) => length_percentage_dimension(lp),
        specified::Margin::Auto => Some(Dimension::Auto),
        _ => None,
    }
}

fn map_inset(value: &specified::Inset) -> Option<Dimension> {
    match value {
        specified::Inset::LengthPercentage(lp) => length_percentage_dimension(lp),
        specified::Inset::Auto => Some(Dimension::Auto),
        _ => None,
    }
}

fn map_gap(value: &specified::length::NonNegativeLengthPercentageOrNormal) -> Option<Dimension> {
    match value {
        specified::length::NonNegativeLengthPercentageOrNormal::LengthPercentage(lp) => {
            length_percentage_dimension(&lp.0)
        }
        specified::length::NonNegativeLengthPercentageOrNormal::Normal => Some(Dimension::Auto),
    }
}

fn map_flex_basis(value: &specified::FlexBasis) -> Option<Dimension> {
    match value {
        specified::FlexBasis::Size(size) => map_size(size),
        specified::FlexBasis::Content => None,
    }
}

fn typed_text_shadow(shadow: &specified::SimpleShadow) -> Option<TypedTextShadow> {
    let offset_x = length_px(&shadow.horizontal)?;
    let offset_y = length_px(&shadow.vertical)?;
    let blur = match &shadow.blur {
        Some(blur) => length_px(&blur.0)?,
        None => 0.0,
    };
    let color = match &shadow.color {
        None => None,
        Some(color) => color_typed(color)?,
    };
    Some(TypedTextShadow {
        offset_x,
        offset_y,
        blur,
        color,
    })
}

fn typed_box_shadow(shadow: &specified::BoxShadow) -> Option<TypedBoxShadow> {
    let offset_x = length_px(&shadow.base.horizontal)?;
    let offset_y = length_px(&shadow.base.vertical)?;
    let blur = match &shadow.base.blur {
        Some(blur) => length_px(&blur.0)?,
        None => 0.0,
    };
    let spread = match &shadow.spread {
        Some(spread) => length_px(spread)?,
        None => 0.0,
    };
    let color = match &shadow.base.color {
        None => None,
        Some(color) => color_typed(color)?,
    };
    Some(TypedBoxShadow {
        offset_x,
        offset_y,
        blur,
        spread,
        color,
        inset: shadow.inset,
    })
}

/// 把 `specified::Color` 映射为 `Rgba`；外层 `None` 表示无法静态转换（回落文本）。
/// 内层 `None` 表示 `currentColor`。
fn color_typed(color: &specified::Color) -> Option<Option<Rgba>> {
    match color {
        specified::Color::CurrentColor => Some(None),
        specified::Color::Absolute(absolute) => Some(Some(absolute_color_to_rgba(&absolute.color))),
        _ => None,
    }
}

pub(super) fn absolute_color_to_rgba(color: &style::color::AbsoluteColor) -> Rgba {
    let srgb = color.to_color_space(ColorSpace::Srgb);
    let [r, g, b] = srgb.components.to_array();
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgba {
        r: channel(r),
        g: channel(g),
        b: channel(b),
        a: channel(srgb.alpha),
    }
}

fn map_aspect_ratio(value: &specified::AspectRatio) -> Option<Option<f32>> {
    use style::values::generics::position::PreferredRatio;
    match &value.ratio {
        PreferredRatio::None => Some(None),
        PreferredRatio::Ratio(ratio) => {
            let width = ratio.0.0.get()?;
            let height = ratio.1.0.get()?;
            if width > 0.0 && height > 0.0 {
                Some(Some(width / height))
            } else {
                Some(None)
            }
        }
    }
}

fn map_text_align(value: &specified::TextAlign) -> Option<TextAlign> {
    use specified::TextAlign as S;
    use specified::TextAlignKeyword as K;
    match value {
        S::Keyword(keyword) => Some(match keyword {
            K::Start => TextAlign::Start,
            K::End => TextAlign::End,
            K::Left => TextAlign::Left,
            K::Right => TextAlign::Right,
            K::Center => TextAlign::Center,
            K::Justify => TextAlign::Justify,
            K::MozCenter => TextAlign::Center,
            K::MozLeft => TextAlign::Left,
            K::MozRight => TextAlign::Right,
        }),
        // `match-parent` / `-moz-center-or-inherit` 需父样式上下文，交回文本路径。
        _ => None,
    }
}

fn map_text_transform(value: &specified::TextTransform) -> Option<TextTransform> {
    use specified::text::TextTransformCase as C;
    Some(match value.case() {
        C::None => TextTransform::None,
        C::Uppercase => TextTransform::Uppercase,
        C::Lowercase => TextTransform::Lowercase,
        C::Capitalize => TextTransform::Capitalize,
        // `math-auto` 暂不变换。
        C::MathAuto => TextTransform::None,
    })
}

fn map_border_style(style: specified::BorderStyle) -> BorderStyle {
    match style {
        specified::BorderStyle::Hidden => BorderStyle::Hidden,
        specified::BorderStyle::None => BorderStyle::None,
        specified::BorderStyle::Inset => BorderStyle::Inset,
        specified::BorderStyle::Groove => BorderStyle::Groove,
        specified::BorderStyle::Outset => BorderStyle::Outset,
        specified::BorderStyle::Ridge => BorderStyle::Ridge,
        specified::BorderStyle::Dotted => BorderStyle::Dotted,
        specified::BorderStyle::Dashed => BorderStyle::Dashed,
        specified::BorderStyle::Solid => BorderStyle::Solid,
        specified::BorderStyle::Double => BorderStyle::Double,
    }
}

/// 只处理绝对单位与纯绝对长度 calc（其余返回 `None` 交给文本路径）。
fn length_px(length: &specified::Length) -> Option<f32> {
    length.to_computed_pixel_length_without_context().ok()
}

fn font_size_dimension(value: &specified::FontSize) -> Option<Dimension> {
    match value {
        specified::FontSize::Length(length) => length_percentage_dimension(length),
        // 关键字 / smaller / larger 由文本路径处理。
        _ => None,
    }
}

fn length_percentage_dimension(value: &specified::LengthPercentage) -> Option<Dimension> {
    match value {
        specified::LengthPercentage::Length(length) => no_calc_length_dimension(length),
        specified::LengthPercentage::Percentage(percent) => {
            Some(Dimension::Percent(percent.get() * 100.0))
        }
        specified::LengthPercentage::Calc(calc) => {
            // calc()/min()/max()/clamp() 表达式交回现有线性求值器。
            let text = calc_expression_text(calc)?;
            let dimension = super::computed::parse_dimension(&text);
            if matches!(dimension, Dimension::Auto) {
                None
            } else {
                Some(dimension)
            }
        }
    }
}

fn calc_expression_text(calc: &specified::CalcLengthPercentage) -> Option<String> {
    use stylo_traits::{CssWriter, ToCss};
    let mut text = String::new();
    let mut writer = CssWriter::new(&mut text);
    calc.to_css(&mut writer).ok()?;
    Some(text)
}

fn no_calc_length_dimension(length: &NoCalcLength) -> Option<Dimension> {
    let value = length.unitless_value();
    match length.length_unit() {
        LengthUnit::Px => Some(Dimension::Px(value)),
        LengthUnit::Vw => Some(Dimension::Vw(value)),
        LengthUnit::Vh => Some(Dimension::Vh(value)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::panic)]
    use super::*;
    use crate::services::dom::Document;
    use crate::services::stylo::{cascade_style, parse_stylesheet};

    fn typed_for(css: &str, property: &str) -> Option<TypedDeclaration> {
        let doc = Document::parse_html("<html><body><div id=\"app\"></div></body></html>");
        let app = doc.get_element_by_id("app").expect("app");
        let sheet = parse_stylesheet(css);
        let cascaded = cascade_style(&doc, app, &[&sheet], (1280.0, 720.0));
        cascaded.typed_get(property).cloned()
    }

    #[test]
    fn extracts_typed_text_shadow_list() {
        let typed = typed_for(
            "div { text-shadow: rgba(0, 0, 0, 0.5) 0 2px 8px, 1px 1px #ffffff; }",
            "text-shadow",
        );
        let Some(TypedDeclaration::TextShadow(list)) = typed else {
            panic!("expected typed text-shadow");
        };
        assert_eq!(list.len(), 2);
        assert_eq!(
            (list[0].offset_x, list[0].offset_y, list[0].blur),
            (0.0, 2.0, 8.0)
        );
        assert_eq!(
            list[0].color,
            Some(Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 128
            })
        );
        assert_eq!(
            list[1].color,
            Some(Rgba {
                r: 255,
                g: 255,
                b: 255,
                a: 255
            })
        );
    }

    #[test]
    fn extracts_typed_box_shadow_list_with_inset_and_current_color() {
        let typed = typed_for(
            "div { box-shadow: 0 8px 32px rgba(0, 0, 0, 0.5), inset 0 1px 0 #ffffff; }",
            "box-shadow",
        );
        let Some(TypedDeclaration::BoxShadow(list)) = typed else {
            panic!("expected typed box-shadow");
        };
        assert_eq!(list.len(), 2);
        assert_eq!(
            (
                list[0].offset_x,
                list[0].offset_y,
                list[0].blur,
                list[0].spread
            ),
            (0.0, 8.0, 32.0, 0.0)
        );
        assert!(!list[0].inset);
        assert_eq!(
            list[0].color,
            Some(Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 128
            })
        );
        assert!(list[1].inset);
        assert_eq!(
            (list[1].offset_x, list[1].offset_y, list[1].blur),
            (0.0, 1.0, 0.0)
        );
        assert_eq!(
            list[1].color,
            Some(Rgba {
                r: 255,
                g: 255,
                b: 255,
                a: 255
            })
        );

        // 省略颜色 → currentColor（None）。
        let typed = typed_for("div { box-shadow: 0 2px 4px; }", "box-shadow");
        let Some(TypedDeclaration::BoxShadow(list)) = typed else {
            panic!("expected typed box-shadow");
        };
        assert_eq!(list[0].color, None);
    }

    #[test]
    fn extracts_full_border_style_enum() {
        for (keyword, expected) in [
            ("solid", BorderStyle::Solid),
            ("dashed", BorderStyle::Dashed),
            ("dotted", BorderStyle::Dotted),
            ("double", BorderStyle::Double),
            ("groove", BorderStyle::Groove),
            ("ridge", BorderStyle::Ridge),
            ("inset", BorderStyle::Inset),
            ("outset", BorderStyle::Outset),
            ("none", BorderStyle::None),
            ("hidden", BorderStyle::Hidden),
        ] {
            let css = format!("div {{ border-top-style: {keyword}; }}");
            assert_eq!(
                typed_for(&css, "border-top-style"),
                Some(TypedDeclaration::BorderStyle(expected)),
                "keyword {keyword}"
            );
        }
    }

    #[test]
    fn extracts_typed_colors_including_transparent_and_current_color() {
        let typed = typed_for("div { color: rgb(18, 52, 86); }", "color");
        assert_eq!(
            typed,
            Some(TypedDeclaration::Color(Some(Rgba {
                r: 18,
                g: 52,
                b: 86,
                a: 255
            })))
        );
        let typed = typed_for("div { background-color: transparent; }", "background-color");
        assert_eq!(
            typed,
            Some(TypedDeclaration::Color(Some(Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 0
            })))
        );
        let typed = typed_for(
            "div { border-left-color: currentColor; }",
            "border-left-color",
        );
        assert_eq!(typed, Some(TypedDeclaration::Color(None)));
    }

    #[test]
    fn extracts_typed_dimensions_for_sizing_box_model_and_radius() {
        assert_eq!(
            typed_for("div { width: 120px; }", "width"),
            Some(TypedDeclaration::Dimension(Dimension::Px(120.0)))
        );
        assert_eq!(
            typed_for("div { height: auto; }", "height"),
            Some(TypedDeclaration::Dimension(Dimension::Auto))
        );
        assert_eq!(
            typed_for("div { max-width: none; }", "max-width"),
            Some(TypedDeclaration::Dimension(Dimension::Auto))
        );
        assert_eq!(
            typed_for("div { margin-left: 12.5%; }", "margin-left"),
            Some(TypedDeclaration::Dimension(Dimension::Percent(12.5)))
        );
        assert_eq!(
            typed_for("div { margin-top: auto; }", "margin-top"),
            Some(TypedDeclaration::Dimension(Dimension::Auto))
        );
        assert_eq!(
            typed_for("div { padding-right: 8px; }", "padding-right"),
            Some(TypedDeclaration::Dimension(Dimension::Px(8.0)))
        );
        assert_eq!(
            typed_for("div { top: 10px; }", "top"),
            Some(TypedDeclaration::Dimension(Dimension::Px(10.0)))
        );
        assert_eq!(
            typed_for("div { row-gap: 6px; }", "row-gap"),
            Some(TypedDeclaration::Dimension(Dimension::Px(6.0)))
        );
        assert_eq!(
            typed_for("div { flex-basis: 50%; }", "flex-basis"),
            Some(TypedDeclaration::Dimension(Dimension::Percent(50.0)))
        );
        assert_eq!(
            typed_for(
                "div { border-top-left-radius: 12px; }",
                "border-top-left-radius"
            ),
            Some(TypedDeclaration::CornerRadius(
                Dimension::Px(12.0),
                Dimension::Px(12.0)
            ))
        );
        assert_eq!(
            typed_for(
                "div { border-top-left-radius: 12px 4px; }",
                "border-top-left-radius"
            ),
            Some(TypedDeclaration::CornerRadius(
                Dimension::Px(12.0),
                Dimension::Px(4.0)
            ))
        );
        assert_eq!(
            typed_for("div { width: calc(100% - 20px); }", "width"),
            Some(TypedDeclaration::Dimension(Dimension::Calc {
                px: -20.0,
                percent: 100.0,
                vw: 0.0,
                vh: 0.0,
            }))
        );
    }

    #[test]
    fn extracts_typed_font_size_px_percent_and_math() {
        assert_eq!(
            typed_for("div { font-size: 20px; }", "font-size"),
            Some(TypedDeclaration::FontSize(Dimension::Px(20.0)))
        );
        assert_eq!(
            typed_for("div { font-size: 150%; }", "font-size"),
            Some(TypedDeclaration::FontSize(Dimension::Percent(150.0)))
        );
        assert_eq!(
            typed_for("div { font-size: 3.5vw; }", "font-size"),
            Some(TypedDeclaration::FontSize(Dimension::Vw(3.5)))
        );
        let typed = typed_for("div { font-size: clamp(12px, 2vw, 16px); }", "font-size");
        let Some(TypedDeclaration::FontSize(Dimension::Clamp {
            min,
            preferred,
            max,
        })) = typed
        else {
            panic!("expected clamp font-size, got {typed:?}");
        };
        assert_eq!(*min, Dimension::Px(12.0));
        assert_eq!(*preferred, Dimension::Vw(2.0));
        assert_eq!(*max, Dimension::Px(16.0));
    }

    #[test]
    fn extracts_aspect_ratio_and_auto() {
        let Some(TypedDeclaration::AspectRatio(Some(ratio))) =
            typed_for("div { aspect-ratio: 16 / 9; }", "aspect-ratio")
        else {
            panic!("expected aspect-ratio");
        };
        assert!((ratio - 16.0 / 9.0).abs() < 1e-6);
        assert_eq!(
            typed_for("div { aspect-ratio: auto; }", "aspect-ratio"),
            Some(TypedDeclaration::AspectRatio(None))
        );
    }
}
