//! HTML 表现属性 → [`ComputedStyle`]。
//!
//! 把 HTML 旧属性（`hidden` / `align` / `bgcolor` / `width` / `height` /
//! `cellspacing` / `cellpadding` / `border` / `<font>` 等）映射为位于作者 CSS
//! 之前的低优先级声明，集成在 [`super::computed::compute_style_from_cascade`]
//! 的初始样式与作者级联之间（作者样式可覆盖同名属性）。
//!
//! 未映射：`valign`、`lang`、SVG 专用表现属性（由 `domain::svg` 处理根尺寸）。

use super::computed::{BorderStyle, ComputedStyle, Dimension, Display, Rgba, Sides, TextAlign};
use crate::services::dom::{Document, NodeId};

/// 应用一个元素的表现属性提示（在作者样式级联之前调用）。
pub(crate) fn apply_presentational_hints(
    document: &Document,
    node: NodeId,
    tag: &str,
    style: &mut ComputedStyle,
) {
    let Some(element) = document.element(node) else {
        return;
    };
    let attributes = element.attributes();
    let attr = |name: &str| attributes.get(name).map(String::as_str);

    if attr("hidden").is_some() {
        style.display = Display::None;
    }

    if let Some(value) = attr("align") {
        match value.trim() {
            v if v.eq_ignore_ascii_case("left") => style.text_align = TextAlign::Left,
            v if v.eq_ignore_ascii_case("right") => style.text_align = TextAlign::Right,
            v if v.eq_ignore_ascii_case("center") => style.text_align = TextAlign::Center,
            _ => {}
        }
    }

    if matches!(
        tag,
        "body" | "marquee" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th"
    ) && let Some(color) = attr("bgcolor").and_then(parse_color_attr)
    {
        style.background_color = Some(color);
    }

    // `<input type=image>` 是唯一接受嵌入内容表现属性的 input。
    let is_image_input =
        tag == "input" && attr("type").is_some_and(|value| value.eq_ignore_ascii_case("image"));
    let is_embedded = is_image_input
        || matches!(
            tag,
            "iframe" | "embed" | "video" | "object" | "img" | "marquee"
        );
    let is_cell = matches!(tag, "td" | "th");
    let width_maps = is_embedded
        || matches!(
            tag,
            "table" | "col" | "colgroup" | "tr" | "td" | "th" | "hr"
        );
    let height_maps = is_embedded
        || matches!(
            tag,
            "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th"
        );

    if width_maps && let Some(value) = attr("width") {
        let ignoring_zero = is_cell || tag == "table";
        if let Some(dimension) = parse_size_attr(value, ignoring_zero) {
            style.width = dimension;
        }
    }
    if height_maps
        && let Some(value) = attr("height")
        && let Some(dimension) = parse_size_attr(value, is_cell)
    {
        style.height = dimension;
    }

    // hspace/vspace 只适用于 img/object/embed/marquee/input[type=image]。
    if is_image_input || matches!(tag, "embed" | "img" | "object" | "marquee") {
        if let Some(dimension) = attr("hspace").and_then(|value| parse_size_attr(value, false)) {
            style.margin.left = dimension.clone();
            style.margin.right = dimension;
        }
        if let Some(dimension) = attr("vspace").and_then(|value| parse_size_attr(value, false)) {
            style.margin.top = dimension.clone();
            style.margin.bottom = dimension;
        }
    }

    // `border` 仅映射在 img/object/input[type=image] 上（其它元素的 border 属性保留）。
    if (is_image_input || matches!(tag, "img" | "object"))
        && let Some(width) = attr("border").and_then(parse_pixels_attr)
    {
        style.border_width = Sides::all(width as f32);
        style.border_style = Sides::all(BorderStyle::Solid);
    }

    // `body` 的旧边距 / 文本颜色属性。
    if tag == "body" {
        if let Some(color) = attr("text").and_then(parse_color_attr) {
            style.color = color;
        }
        if let Some(margin) = attr("marginwidth").and_then(parse_pixels_attr) {
            let margin = Dimension::Px(margin as f32);
            style.margin.left = margin.clone();
            style.margin.right = margin;
        }
        if let Some(margin) = attr("marginheight").and_then(parse_pixels_attr) {
            let margin = Dimension::Px(margin as f32);
            style.margin.top = margin.clone();
            style.margin.bottom = margin;
        }
        if let Some(margin) = attr("leftmargin").and_then(parse_pixels_attr) {
            style.margin.left = Dimension::Px(margin as f32);
        }
        if let Some(margin) = attr("topmargin").and_then(parse_pixels_attr) {
            style.margin.top = Dimension::Px(margin as f32);
        }
    }

    // 表格属性：`cellspacing` → border-spacing；`cellpadding` → 单元格 padding。
    if tag == "table"
        && let Some(spacing) = attr("cellspacing").and_then(parse_pixels_attr)
    {
        let spacing = spacing as f32;
        style.border_spacing = [spacing, spacing];
    }
    if is_cell && let Some(padding) = table_cellpadding(document, node) {
        style.padding = Sides::all(Dimension::Px(padding as f32));
    }

    // `<hr>` 的 color/size（Solid hr 时 size 作为边框宽度的一半）。
    if tag == "hr" {
        let color_attr = attr("color");
        let is_solid_hr = color_attr.is_some() || attr("noshade").is_some();
        if let Some(color) = color_attr.and_then(parse_color_attr) {
            style.color = color;
        }
        if let Some(size) = attr("size").and_then(parse_pixels_attr) {
            if is_solid_hr {
                style.border_width = Sides::all(size as f32 / 2.0);
            } else if size == 1 {
                style.border_width.bottom = 0.0;
            } else if size > 1 {
                style.height = Dimension::Px((size - 2) as f32);
            }
        }
    }

    // `<font>` 的 color / face / size。
    if tag == "font" {
        if let Some(color) = attr("color").and_then(parse_color_attr) {
            style.color = color;
        }
        if let Some(face) = attr("face")
            && let Some(families) = super::computed::parse_font_family_list(face)
        {
            style.font_family = families.first().cloned();
            style.font_families = families;
        }
        if let Some(size) = attr("size").and_then(parse_legacy_font_size) {
            style.font_size = legacy_font_size_px(size);
            style.font_size_pending = None;
        }
    }
}

/// 单元格所属表格的 `cellpadding`：向上跳过行/行组找到第一个祖先，若是 table 取其属性。
fn table_cellpadding(document: &Document, cell: NodeId) -> Option<u32> {
    let mut ancestor = document.parent(cell).ok().flatten()?;
    loop {
        let element = document.element(ancestor)?;
        match element.tag_name() {
            "tr" | "tbody" | "thead" | "tfoot" => {
                ancestor = document.parent(ancestor).ok().flatten()?;
            }
            "table" => {
                return document
                    .get_attribute(ancestor, "cellpadding")
                    .and_then(parse_pixels_attr);
            }
            _ => return None,
        }
    }
}

/// HTML「解析旧式颜色值」规则（经 Stylo 实现），含空白值补 `000`（黑色）。
fn parse_color_attr(value: &str) -> Option<Rgba> {
    if value.is_empty() {
        return None;
    }
    let trimmed = value.trim_matches(|character: char| character.is_ascii_whitespace());
    let color = if trimmed.is_empty() {
        style::color::AbsoluteColor::BLACK
    } else {
        style::servo::attr::parse_legacy_color(value).ok()?
    };
    Some(super::typed::absolute_color_to_rgba(&color))
}

/// HTML「解析维度值」：无单位整数/小数 → px，`%` → 百分比。
/// `ignoring_zero` 对应规范里「ignoring zero」映射（0 值丢弃）。
fn parse_size_attr(value: &str, ignoring_zero: bool) -> Option<Dimension> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let (number, percent) = if let Some(number) = value.strip_suffix('%') {
        (number, true)
    } else if let Some(number) = value.strip_suffix("px") {
        (number, false)
    } else {
        (value, false)
    };
    let number = number.trim().parse::<f32>().ok()?;
    if !number.is_finite() || number < 0.0 || (ignoring_zero && number == 0.0) {
        return None;
    }
    Some(if percent {
        Dimension::Percent(number)
    } else {
        Dimension::Px(number)
    })
}

/// HTML「解析非负整数」：跳过前导空白，读取 ASCII 数字前缀（允许前导 `+`）。
fn parse_pixels_attr(value: &str) -> Option<u32> {
    let trimmed = value.trim_start_matches(|character: char| character.is_ascii_whitespace());
    let digits = trimmed.trim_start_matches('+');
    let end = digits
        .char_indices()
        .find_map(|(index, character)| (!character.is_ascii_digit()).then_some(index))
        .unwrap_or(digits.len());
    let digits = digits.get(..end)?;
    if digits.is_empty() {
        None
    } else {
        digits.parse::<u32>().ok()
    }
}

/// HTML `<font size>` 旧式字号：1..7（或缺省相对 3 的 `+n`/`-n`）。
fn parse_legacy_font_size(value: &str) -> Option<u8> {
    let trimmed = value.trim_start_matches(|character: char| character.is_ascii_whitespace());
    let (sign, rest) = if let Some(rest) = trimmed.strip_prefix('+') {
        (Some('+'), rest)
    } else if let Some(rest) = trimmed.strip_prefix('-') {
        (Some('-'), rest)
    } else {
        (None, trimmed)
    };
    let end = rest
        .char_indices()
        .find_map(|(index, character)| (!character.is_ascii_digit()).then_some(index))
        .unwrap_or(rest.len());
    let digits = rest.get(..end)?;
    if digits.is_empty() {
        return None;
    }
    let number = digits.parse::<i64>().unwrap_or(1_000_000);
    let size = match sign {
        Some('+') => number.saturating_add(3),
        Some('-') => 3_i64.saturating_sub(number),
        _ => number,
    };
    Some(size.clamp(1, 7) as u8)
}

/// `<font size=N>` → 绝对字号（px，xx-small..xxx-large 关键字阶梯）。
fn legacy_font_size_px(size: u8) -> f32 {
    match size {
        0 | 1 => 10.0,
        2 => 13.0,
        3 => 16.0,
        4 => 18.0,
        5 => 24.0,
        6 => 32.0,
        _ => 48.0,
    }
}

#[cfg(test)]
mod tests {
    use super::super::computed::compute_style;
    use super::super::parse_stylesheet;
    use super::*;

    fn style_of(document: &Document, id: &str, css: &str) -> ComputedStyle {
        let node = document.get_element_by_id(id).expect("element id");
        let sheet = parse_stylesheet(css);
        compute_style(document, node, &[&sheet], None)
    }

    #[test]
    fn maps_hidden_and_align_hints_below_author_css() {
        let document = Document::parse_html(
            "<html><body><div id=\"a\" hidden align=\"center\"></div></body></html>",
        );
        let style = style_of(&document, "a", "div { color: black; }");
        assert_eq!(style.display, Display::None);
        assert_eq!(style.text_align, TextAlign::Center);

        let overridden = style_of(&document, "a", "#a { display: flex; text-align: right; }");
        assert_eq!(overridden.display, Display::Flex);
        assert_eq!(overridden.text_align, TextAlign::Right);
    }

    #[test]
    fn maps_bgcolor_and_legacy_color_values() {
        let document = Document::parse_html(
            "<html><body bgcolor=\"#112233\"><table id=\"t\" bgcolor=\"red\"><tr><td id=\"c\" bgcolor=\"  \">x</td></tr></table></body></html>",
        );
        let body = style_of(&document, "t", "");
        assert_eq!(
            body.background_color,
            Some(Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            })
        );
        let cell = style_of(&document, "c", "td { background-color: #445566; }");
        assert_eq!(
            cell.background_color,
            Some(Rgba {
                r: 0x44,
                g: 0x55,
                b: 0x66,
                a: 255
            })
        );
    }

    #[test]
    fn maps_width_height_attributes_and_author_override() {
        let document = Document::parse_html(
            "<html><body><img id=\"i\" width=\"120\" height=\"80%\"><table id=\"t\"><tr><td id=\"c\" width=\"25%\">x</td></tr></table></body></html>",
        );
        let img = style_of(&document, "i", "");
        assert_eq!(img.width, Dimension::Px(120.0));
        assert_eq!(img.height, Dimension::Percent(80.0));
        let img_css = style_of(&document, "i", "img { width: 30px; height: auto; }");
        assert_eq!(img_css.width, Dimension::Px(30.0));
        assert_eq!(img_css.height, Dimension::Auto);

        let cell = style_of(&document, "c", "");
        assert_eq!(cell.width, Dimension::Percent(25.0));
    }

    #[test]
    fn maps_table_cellspacing_cellpadding_and_embedded_spacing() {
        let document = Document::parse_html(
            "<html><body><table id=\"t\" cellspacing=\"4\" cellpadding=\"6\"><tr><td id=\"c\">x</td></tr></table>\
             <img id=\"i\" hspace=\"10\" vspace=\"4\" border=\"2\"></body></html>",
        );
        let table = style_of(&document, "t", "");
        assert_eq!(table.border_spacing, [4.0, 4.0]);
        let cell = style_of(&document, "c", "");
        assert_eq!(cell.padding, Sides::all(Dimension::Px(6.0)));
        let img = style_of(&document, "i", "");
        assert_eq!(img.margin.left, Dimension::Px(10.0));
        assert_eq!(img.margin.right, Dimension::Px(10.0));
        assert_eq!(img.margin.top, Dimension::Px(4.0));
        assert_eq!(img.margin.bottom, Dimension::Px(4.0));
        assert_eq!(img.border_width, Sides::all(2.0));
        assert_eq!(img.border_style, Sides::all(BorderStyle::Solid));
    }

    #[test]
    fn legacy_attribute_parsers_handle_edge_inputs() {
        assert_eq!(parse_pixels_attr("  12  "), Some(12));
        assert_eq!(parse_pixels_attr("+12"), Some(12));
        assert_eq!(parse_pixels_attr("++12"), Some(12));
        assert_eq!(parse_pixels_attr("12px"), Some(12));
        assert_eq!(parse_pixels_attr(""), None);
        assert_eq!(parse_pixels_attr("+"), None);
        assert_eq!(parse_pixels_attr("-5"), None);
        assert_eq!(parse_pixels_attr("4294967296"), None);

        assert_eq!(parse_legacy_font_size("5"), Some(5));
        assert_eq!(parse_legacy_font_size("+2"), Some(5));
        assert_eq!(parse_legacy_font_size("-2"), Some(1));
        assert_eq!(parse_legacy_font_size("-0"), Some(3));
        assert_eq!(parse_legacy_font_size("8"), Some(7));
        assert_eq!(parse_legacy_font_size("0"), Some(1));
        assert_eq!(parse_legacy_font_size(" 3x"), Some(3));
        assert_eq!(parse_legacy_font_size("+999999999999999999999"), Some(7));
        assert_eq!(parse_legacy_font_size("-999999999999999999999"), Some(1));
        assert_eq!(parse_legacy_font_size(""), None);
        assert_eq!(parse_legacy_font_size("+"), None);
        assert_eq!(parse_legacy_font_size("foo"), None);

        assert_eq!(parse_size_attr("12", false), Some(Dimension::Px(12.0)));
        assert_eq!(
            parse_size_attr("80%", false),
            Some(Dimension::Percent(80.0))
        );
        assert_eq!(parse_size_attr("10px", false), Some(Dimension::Px(10.0)));
        assert_eq!(parse_size_attr("0", true), None);
        assert_eq!(parse_size_attr("0", false), Some(Dimension::Px(0.0)));
        assert_eq!(parse_size_attr("-5", false), None);
        assert_eq!(parse_size_attr("NaN%", false), None);
        assert_eq!(parse_size_attr("inf", false), None);
        assert_eq!(parse_size_attr("", false), None);

        assert_eq!(parse_color_attr(""), None);
        assert_eq!(
            parse_color_attr("   "),
            Some(Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 255
            })
        );
        assert_eq!(
            parse_color_attr("red"),
            Some(Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            })
        );
        assert_eq!(
            parse_color_attr("  red  "),
            Some(Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            })
        );
        assert_eq!(
            parse_color_attr("\t#00ff00\n"),
            Some(Rgba {
                r: 0,
                g: 255,
                b: 0,
                a: 255
            })
        );
    }

    #[test]
    fn skips_non_element_nodes_without_panicking() {
        let document = Document::parse_html("<html><body>text</body></html>");
        let text = document
            .preorder(document.document_node())
            .expect("preorder")
            .into_iter()
            .find(|id| {
                matches!(
                    document.node(*id).map(|node| node.kind()),
                    Some(crate::services::dom::NodeKind::Text(_))
                )
            })
            .expect("text node");
        let initial = ComputedStyle::initial();
        let mut style = initial.clone();
        apply_presentational_hints(&document, text, "div", &mut style);
        assert_eq!(style, initial);

        let mut style = initial.clone();
        apply_presentational_hints(&document, NodeId(999), "div", &mut style);
        assert_eq!(style, initial);
    }

    #[test]
    fn cellpadding_applies_when_cell_has_no_attributes() {
        let document = Document::parse_html(
            "<html><body><table cellpadding=\"7\"><tr><td>x</td></tr></table></body></html>",
        );
        let cell = document
            .preorder(document.document_node())
            .expect("preorder")
            .into_iter()
            .find(|id| {
                document
                    .element(*id)
                    .is_some_and(|element| element.tag_name() == "td")
            })
            .expect("td");
        let sheet = parse_stylesheet("");
        let style = compute_style(&document, cell, &[&sheet], None);
        assert_eq!(style.padding, Sides::all(Dimension::Px(7.0)));
    }

    #[test]
    fn hidden_attribute_presence_wins_even_with_false_value() {
        let document =
            Document::parse_html("<html><body><div id=\"h\" hidden=\"false\"></div></body></html>");
        let style = style_of(&document, "h", "");
        assert_eq!(style.display, Display::None);
    }

    #[test]
    fn maps_body_legacy_margins_and_font_tag() {
        let document = Document::parse_html(
            "<html><body id=\"b\" text=\"blue\" marginwidth=\"10\" topmargin=\"5\">\
             <font id=\"f\" color=\"#ff0000\" face=\"Arial, sans-serif\" size=\"5\">x</font></body></html>",
        );
        let body = style_of(&document, "b", "");
        assert_eq!(
            body.color,
            Rgba {
                r: 0,
                g: 0,
                b: 255,
                a: 255
            }
        );
        assert_eq!(body.margin.left, Dimension::Px(10.0));
        assert_eq!(body.margin.right, Dimension::Px(10.0));
        assert_eq!(body.margin.top, Dimension::Px(5.0));
        let font = style_of(&document, "f", "");
        assert_eq!(
            font.color,
            Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            }
        );
        assert_eq!(font.font_family.as_deref(), Some("Arial"));
        assert_eq!(font.font_families, vec!["Arial", "sans-serif"]);
        assert_eq!(font.font_size, 24.0);
    }
}
