#![allow(clippy::panic)]

use super::*;
use crate::services::stylo::parse_stylesheet;

fn doc() -> (Document, NodeId) {
    let doc = Document::parse_html(
        "<html><body><div id=\"app\" class=\"card\"><span id=\"label\">Hi</span></div></body></html>",
    );
    let app = doc.get_element_by_id("app").expect("app");
    (doc, app)
}

#[test]
fn parses_font_family_and_line_height() {
    assert_eq!(
        parse_font_family("\"JetBrains Mono\", monospace"),
        Some("JetBrains Mono".to_owned())
    );
    assert_eq!(
        parse_font_family("sans-serif"),
        Some("sans-serif".to_owned())
    );
    assert_eq!(parse_font_family("   "), None);
    assert_eq!(parse_line_height("normal"), LineHeight::Normal);
    assert_eq!(parse_line_height("1.5"), LineHeight::Number(1.5));
    assert_eq!(parse_line_height("150%"), LineHeight::Number(1.5));
    assert_eq!(parse_line_height("20px"), LineHeight::Px(20.0));
}

#[test]
fn computes_font_family_and_line_height_from_css() {
    let (doc, app) = doc();
    let sheet =
        parse_stylesheet("div { font-family: \"JetBrains Mono\", monospace; line-height: 1.5; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.font_family.as_deref(), Some("JetBrains Mono"));
    assert_eq!(style.line_height, LineHeight::Number(1.5));
}

#[test]
fn computes_hover_and_focus_pseudo_classes() {
    let (mut doc, app) = doc();
    let sheet = parse_stylesheet(
        "#app { color: rgb(1, 1, 1); } #app:hover { color: rgb(2, 2, 2); } #app:focus { font-size: 20px; }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(
        style.color,
        Rgba {
            r: 1,
            g: 1,
            b: 1,
            a: 255
        }
    );
    assert_eq!(style.font_size, 16.0);

    doc.set_dynamic_state(app, |state| state.hover = true);
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(
        style.color,
        Rgba {
            r: 2,
            g: 2,
            b: 2,
            a: 255
        }
    );

    doc.set_dynamic_state(app, |state| state.focus = true);
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.font_size, 20.0);
}

#[test]
fn computes_placeholder_shown_and_focus_within() {
    let mut doc = Document::parse_html(
        "<html><body><div id=\"wrap\"><input id=\"host\" placeholder=\"Host\"></div></body></html>",
    );
    let host = doc.get_element_by_id("host").expect("host");
    let wrap = doc.get_element_by_id("wrap").expect("wrap");
    let sheet = parse_stylesheet(
        "input { color: rgb(1, 2, 3); } input:placeholder-shown { color: rgb(4, 5, 6); } div:focus-within { font-size: 18px; }",
    );
    let style = compute_style(&doc, host, &[&sheet], None);
    assert_eq!(
        style.color,
        Rgba {
            r: 4,
            g: 5,
            b: 6,
            a: 255
        }
    );
    let wrap_style = compute_style(&doc, wrap, &[&sheet], None);
    assert_eq!(wrap_style.font_size, 16.0);

    doc.set_dynamic_state(host, |state| state.focus = true);
    let wrap_style = compute_style(&doc, wrap, &[&sheet], None);
    assert_eq!(wrap_style.font_size, 18.0);

    let _ = doc.set_attribute(host, "value", "x");
    let style = compute_style(&doc, host, &[&sheet], None);
    assert_eq!(
        style.color,
        Rgba {
            r: 1,
            g: 2,
            b: 3,
            a: 255
        }
    );
}

#[test]
fn parses_direction_float_clear_contain_and_grid_areas() {
    let doc = Document::parse_html("<html><body><div id=\"a\"></div></body></html>");
    let a = doc.get_element_by_id("a").expect("a");
    let sheet = parse_stylesheet(
        "#a { direction: rtl; float: inline-start; clear: inline-end; contain: paint; grid-template-areas: \"head head\" \"nav main\"; }",
    );
    let style = compute_style(&doc, a, &[&sheet], None);
    assert_eq!(style.direction, Direction::Rtl);
    assert_eq!(style.float, Float::Right);
    assert_eq!(style.clear, Clear::Left);
    assert!(!style.contain_layout && style.contain_paint);
    assert_eq!(
        style.grid_template_areas.as_deref(),
        Some("\"head head\" \"nav main\"")
    );
}

#[test]
fn inline_float_is_blockified() {
    let doc = Document::parse_html("<html><body><span id=\"s\"></span></body></html>");
    let span = doc.get_element_by_id("s").expect("s");
    let sheet = parse_stylesheet("#s { float: right; }");
    let style = compute_style(&doc, span, &[&sheet], None);
    assert_eq!(style.float, Float::Right);
    assert_eq!(style.display, Display::Block);
}

#[test]
fn parses_will_change_and_contain_containing_block_flags() {
    let doc =
        Document::parse_html("<html><body><div id=\"a\"></div><div id=\"b\"></div></body></html>");
    let a = doc.get_element_by_id("a").expect("a");
    let b = doc.get_element_by_id("b").expect("b");
    let sheet = parse_stylesheet(
        "#a { will-change: transform, opacity; } #b { contain: layout paint; perspective: 500px; }",
    );
    let a_style = compute_style(&doc, a, &[&sheet], None);
    let b_style = compute_style(&doc, b, &[&sheet], None);
    assert!(a_style.will_change_containing_block);
    assert!(!a_style.perspective_containing_block);
    assert!(!a_style.contain_layout && !a_style.contain_paint);
    assert!(b_style.contain_layout && b_style.contain_paint);
    assert!(b_style.perspective_containing_block);
}

#[test]
fn parses_hex_and_rgb_colors() {
    assert_eq!(
        parse_color("#ff0000"),
        Some(Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255
        })
    );
    assert_eq!(
        parse_color("#0f08"),
        Some(Rgba {
            r: 0,
            g: 255,
            b: 0,
            a: 136
        })
    );
    assert_eq!(
        parse_color("rgb(17, 34, 51)"),
        Some(Rgba {
            r: 17,
            g: 34,
            b: 51,
            a: 255
        })
    );
    assert_eq!(
        parse_color("rgba(10, 20, 30, 0.5)"),
        Some(Rgba {
            r: 10,
            g: 20,
            b: 30,
            a: 128
        })
    );
    assert_eq!(parse_color("rebeccapurple"), None);
    // 命名色大小写不敏感；非法 hex 长度拒绝。
    assert_eq!(parse_color("RED"), parse_color("red"));
    assert_eq!(parse_color("Red"), parse_color("red"));
    assert_eq!(parse_color("GREY"), parse_color("grey"));
    assert_eq!(parse_color("TRANSPARENT"), parse_color("transparent"));
    assert_eq!(parse_color("Black"), parse_color("black"));
    assert_eq!(parse_color("WHITE"), parse_color("white"));
    assert_eq!(parse_color("#ff000"), None);
    assert_eq!(parse_color("#ff00000000"), None);
}

#[test]
fn parses_dimensions() {
    assert_eq!(parse_dimension("auto"), Dimension::Auto);
    assert_eq!(parse_dimension("12px"), Dimension::Px(12.0));
    assert_eq!(parse_dimension("50%"), Dimension::Percent(50.0));
    assert_eq!(parse_dimension("0"), Dimension::Px(0.0));
}

#[test]
fn resolves_rem_and_em_font_relative_units() {
    // rem 相对根字号（html 16px），em 相对元素自身字号。
    let doc = Document::parse_html(
        "<html><body><div id=\"app\" style=\"font-size: 20px; padding: .9375rem .5rem .75rem; margin: 0 .4em\"></div></body></html>",
    );
    let html = doc.document_element().expect("html");
    let app = doc.get_element_by_id("app").expect("app");
    let sheet = parse_stylesheet("html { font-size: 16px; }");
    let root_style = compute_style(&doc, html, &[&sheet], None);
    assert_eq!(root_style.root_font_size, 16.0);
    let style = compute_style(&doc, app, &[&sheet], Some(&root_style));
    assert_eq!(style.padding.top, Dimension::Px(15.0));
    assert_eq!(style.padding.right, Dimension::Px(8.0));
    assert_eq!(style.padding.bottom, Dimension::Px(12.0));
    assert_eq!(style.margin.left, Dimension::Px(8.0));

    // 字号自身用 rem：.875rem → 14px，且它的 em 基准是自身字号。
    let doc = Document::parse_html(
        "<html><body><div id=\"app\" style=\"font-size: .875rem; margin: 1em\"></div></body></html>",
    );
    let html = doc.document_element().expect("html");
    let app = doc.get_element_by_id("app").expect("app");
    let root_style = compute_style(&doc, html, &[&sheet], None);
    let style = compute_style(&doc, app, &[&sheet], Some(&root_style));
    assert_eq!(style.font_size, 14.0);
    assert_eq!(style.margin.top, Dimension::Px(14.0));

    // calc() 内的 rem/em 同样换算。
    assert_eq!(
        resolve_font_relative_units("calc(100% - .9375rem)", 16.0, 16.0),
        "calc(100% - 15px)"
    );
    assert_eq!(
        resolve_font_relative_units("min(2em, 30px)", 16.0, 14.0),
        "min(28px, 30px)"
    );
    // 不含 rem/em 的值原样保留；含 em 子串的非长度标识也应原样保留。
    assert_eq!(
        resolve_font_relative_units("10px solid #f00", 16.0, 16.0),
        "10px solid #f00"
    );
    assert_eq!(
        resolve_font_relative_units("system-ui", 16.0, 16.0),
        "system-ui"
    );
    assert_eq!(resolve_font_relative_units("1.5rem", 16.0, 16.0), "24px");
}

#[test]
fn parses_list_style_shorthand_and_inherits() {
    let doc2 =
        Document::parse_html("<html><body><ul id=\"u\"><li id=\"a\">a</li></ul></body></html>");
    let u = doc2.get_element_by_id("u").unwrap();
    let a = doc2.get_element_by_id("a").unwrap();
    let sheet = parse_stylesheet(
        "ul { list-style: initial; } li { } ul.none { list-style: none; } ol { list-style: decimal; }",
    );
    let s_u = compute_style(&doc2, u, &[&sheet], None);
    assert_eq!(s_u.list_style_type, ListStyleType::Disc);
    assert_eq!(s_u.list_style_position, ListStylePosition::Outside);
    let s_a = compute_style(&doc2, a, &[&sheet], Some(&s_u));
    assert_eq!(
        s_a.list_style_type,
        ListStyleType::Disc,
        "list-style-type 应继承"
    );

    let doc3 =
        Document::parse_html("<html><body><ol id=\"o\"><li id=\"b\">b</li></ol></body></html>");
    let o = doc3.get_element_by_id("o").unwrap();
    let b = doc3.get_element_by_id("b").unwrap();
    let sheet3 = parse_stylesheet("ol { list-style: decimal; }");
    let s_o = compute_style(&doc3, o, &[&sheet3], None);
    assert_eq!(s_o.list_style_type, ListStyleType::Decimal);
    let s_b = compute_style(&doc3, b, &[&sheet3], Some(&s_o));
    assert_eq!(s_b.list_style_type, ListStyleType::Decimal);

    let doc4 =
        Document::parse_html("<html><body><ul id=\"u\"><li id=\"a\">a</li></ul></body></html>");
    let u4 = doc4.get_element_by_id("u").unwrap();
    let a4 = doc4.get_element_by_id("a").unwrap();
    let sheet4 = parse_stylesheet("ul { list-style: none; }");
    let s_u4 = compute_style(&doc4, u4, &[&sheet4], None);
    assert_eq!(s_u4.list_style_type, ListStyleType::None);
    let s_a4 = compute_style(&doc4, a4, &[&sheet4], Some(&s_u4));
    assert_eq!(s_a4.list_style_type, ListStyleType::None);

    // 显式 `display: list-item` 保留 ListItem（供 marker 判定）。
    let sheet5 = parse_stylesheet("ul { display: list-item; }");
    assert_eq!(
        compute_style(&doc4, u4, &[&sheet5], None).display,
        Display::ListItem
    );
}

#[test]
fn initial_display_by_tag() {
    assert_eq!(
        ComputedStyle::initial_display_for_tag("div"),
        Display::Block
    );
    assert_eq!(
        ComputedStyle::initial_display_for_tag("span"),
        Display::Inline
    );
    assert_eq!(
        ComputedStyle::initial_display_for_tag("button"),
        Display::InlineBlock
    );
    assert_eq!(
        ComputedStyle::initial_display_for_tag("script"),
        Display::None
    );
}

#[test]
fn computes_style_from_cascade_and_inline() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet(
        "div { display: flex; color: rgb(255, 0, 0); margin: 1px 2px; padding: 3px; width: 50%; font-size: 20px; background-color: #112233; border-radius: 4px; opacity: 0.5; flex-direction: column; }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.display, Display::Flex);
    assert_eq!(
        style.color,
        Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255
        }
    );
    assert_eq!(style.margin.top, Dimension::Px(1.0));
    assert_eq!(style.margin.left, Dimension::Px(2.0));
    assert_eq!(style.padding.bottom, Dimension::Px(3.0));
    assert_eq!(style.width, Dimension::Percent(50.0));
    assert_eq!(style.font_size, 20.0);
    assert_eq!(
        style.background_color,
        Some(Rgba {
            r: 17,
            g: 34,
            b: 51,
            a: 255
        })
    );
    assert_eq!(
        style.border_radius,
        [
            Dimension::Px(4.0),
            Dimension::Px(4.0),
            Dimension::Px(4.0),
            Dimension::Px(4.0)
        ]
    );
    assert_eq!(style.opacity, 0.5);
    assert_eq!(style.flex_direction, FlexDirection::Column);
}

#[test]
fn inherits_color_and_font_size_from_parent() {
    let (doc, app) = doc();
    let label = doc.get_element_by_id("label").expect("label");
    let sheet = parse_stylesheet("div { color: rgb(0, 128, 0); font-size: 20px; }");
    let parent = compute_style(&doc, app, &[&sheet], None);
    let child = compute_style(&doc, label, &[&sheet], Some(&parent));
    assert_eq!(
        child.color,
        Rgba {
            r: 0,
            g: 128,
            b: 0,
            a: 255
        }
    );
    assert_eq!(child.font_size, 20.0);
}

#[test]
fn inherits_font_family_and_line_height_from_parent() {
    let (doc, app) = doc();
    let label = doc.get_element_by_id("label").expect("label");
    let sheet = parse_stylesheet(
        "div { font-family: \"JetBrains Mono\"; line-height: 1.5; } span { color: red; }",
    );
    let parent = compute_style(&doc, app, &[&sheet], None);
    let child = compute_style(&doc, label, &[&sheet], Some(&parent));
    assert_eq!(child.font_family.as_deref(), Some("JetBrains Mono"));
    assert_eq!(child.line_height, LineHeight::Number(1.5));
}

#[test]
fn computes_inset_and_grid_longhands() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet(
        "div { top: 4px; right: 8px; bottom: 10%; left: 2px; \
             align-self: center; align-content: space-between; \
             justify-items: end; justify-self: start; order: 3; flex-basis: 50%; \
             grid-template-columns: repeat(2, 1fr) 100px; grid-template-rows: auto 1fr; \
             grid-auto-columns: 40px; grid-auto-rows: minmax(0, 1fr); \
             grid-auto-flow: column dense; \
             grid-column-start: 1; grid-column-end: span 2; \
             grid-row-start: 2; grid-row-end: 4; }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.inset.top, Dimension::Px(4.0));
    assert_eq!(style.inset.right, Dimension::Px(8.0));
    assert_eq!(style.inset.bottom, Dimension::Percent(10.0));
    assert_eq!(style.inset.left, Dimension::Px(2.0));
    assert_eq!(style.flex_basis, Dimension::Percent(50.0));
    assert_eq!(style.order, 3);
    assert_eq!(style.align_self, Some(AlignItems::Center));
    assert_eq!(style.align_content, Some(JustifyContent::SpaceBetween));
    assert_eq!(style.justify_items, Some(AlignItems::End));
    assert_eq!(style.justify_self, Some(AlignItems::Start));
    let columns = style.grid_template_columns.as_deref().expect("columns");
    assert!(columns.contains("repeat(2"), "columns={columns}");
    assert!(columns.ends_with("100px"), "columns={columns}");
    let rows = style.grid_template_rows.as_deref().expect("rows");
    assert!(rows.contains("auto") && rows.contains("1fr"), "rows={rows}");
    assert_eq!(style.grid_auto_columns.as_deref(), Some("40px"));
    let auto_rows = style.grid_auto_rows.as_deref().expect("auto rows");
    assert!(auto_rows.contains("minmax("), "auto_rows={auto_rows}");
    let flow = style.grid_auto_flow.as_deref().expect("auto flow");
    assert!(
        flow.contains("column") && flow.contains("dense"),
        "flow={flow}"
    );
    assert_eq!(style.grid_column_start.as_deref(), Some("1"));
    assert_eq!(style.grid_column_end.as_deref(), Some("span 2"));
    assert_eq!(style.grid_row_start.as_deref(), Some("2"));
    assert_eq!(style.grid_row_end.as_deref(), Some("4"));
}

#[test]
fn resolves_custom_properties_through_var_and_calc() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet(
        ":root { --accent: #ff0000; --pad: 8px; --scale: 2; --radius: calc(4px * var(--scale)); } \
             div { color: var(--accent); padding: var(--pad); border-radius: var(--radius); font-size: calc(10px * var(--scale, 1)); }",
    );
    let html = doc.document_element().expect("html");
    let root_style = compute_style(&doc, html, &[&sheet], None);
    let style = compute_style(&doc, app, &[&sheet], Some(&root_style));
    assert_eq!(
        style.color,
        Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255
        }
    );
    assert_eq!(style.padding.left, Dimension::Px(8.0));
    assert_eq!(
        style.border_radius,
        [
            Dimension::Px(8.0),
            Dimension::Px(8.0),
            Dimension::Px(8.0),
            Dimension::Px(8.0)
        ]
    );
    assert_eq!(style.font_size, 20.0);
}

#[test]
fn parses_viewport_units_and_calc_dimensions() {
    assert_eq!(parse_dimension("100vw"), Dimension::Vw(100.0));
    assert_eq!(parse_dimension("50vh"), Dimension::Vh(50.0));
    assert_eq!(
        parse_dimension("calc(100% - 32px)"),
        Dimension::Calc {
            px: -32.0,
            percent: 100.0,
            vw: 0.0,
            vh: 0.0,
        }
    );
    assert_eq!(parse_dimension("calc(8px * 2)"), Dimension::Px(16.0));
    assert_eq!(
        parse_dimension("calc(100vw - 120px)"),
        Dimension::Calc {
            px: -120.0,
            percent: 0.0,
            vw: 100.0,
            vh: 0.0,
        }
    );
    assert_eq!(parse_dimension("var(--x)"), Dimension::Auto);
}

#[test]
fn parses_background_and_percent_border_radius() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet(
        "div { background-image: url('../Theme/Picture/Fluent-1.png'); background-size: cover; background-position: center; border-radius: 50%; }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(
        style.background_image.as_deref(),
        Some("../Theme/Picture/Fluent-1.png")
    );
    assert_eq!(style.background_size, BackgroundSize::Cover);
    assert_eq!(
        style.background_position,
        (
            BackgroundPosition::Percent(50.0),
            BackgroundPosition::Percent(50.0)
        )
    );
    assert_eq!(
        style.border_radius,
        [
            Dimension::Percent(50.0),
            Dimension::Percent(50.0),
            Dimension::Percent(50.0),
            Dimension::Percent(50.0)
        ]
    );
    assert_eq!(style.border_radius_y, style.border_radius);
}

#[test]
fn parses_background_position_offsets_and_longhands() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet("div { background-position: 18% 100%; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(
        style.background_position,
        (
            BackgroundPosition::Percent(18.0),
            BackgroundPosition::Percent(100.0)
        )
    );

    let sheet = parse_stylesheet("div { background-position: center; }");
    assert_eq!(
        compute_style(&doc, app, &[&sheet], None).background_position,
        (
            BackgroundPosition::Percent(50.0),
            BackgroundPosition::Percent(50.0)
        )
    );

    // 单值百分比：y 居中。
    let sheet = parse_stylesheet("div { background-position: 25%; }");
    assert_eq!(
        compute_style(&doc, app, &[&sheet], None).background_position,
        (
            BackgroundPosition::Percent(25.0),
            BackgroundPosition::Percent(50.0)
        )
    );

    // 关键字排序（top left 等价 left top）。
    let sheet = parse_stylesheet("div { background-position: top left; }");
    assert_eq!(
        compute_style(&doc, app, &[&sheet], None).background_position,
        (
            BackgroundPosition::Percent(0.0),
            BackgroundPosition::Percent(0.0)
        )
    );

    // calc 混合 + 像素。
    let sheet = parse_stylesheet("div { background-position: calc(100% - 15px) 14px; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(
        style.background_position,
        (
            BackgroundPosition::Calc {
                px: -15.0,
                percent: 100.0
            },
            BackgroundPosition::Px(14.0)
        )
    );

    // 长手分别设置：`right 10px` = 100% - 10px。
    let sheet = parse_stylesheet(
        "div { background-position-x: right 10px; background-position-y: bottom; }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(
        style.background_position,
        (
            BackgroundPosition::Calc {
                px: -10.0,
                percent: 100.0
            },
            BackgroundPosition::Percent(100.0)
        )
    );

    // 默认 0% 0%。
    let sheet = parse_stylesheet("div { color: red; }");
    assert_eq!(
        compute_style(&doc, app, &[&sheet], None).background_position,
        (
            BackgroundPosition::Percent(0.0),
            BackgroundPosition::Percent(0.0)
        )
    );
}

#[test]
fn parses_elliptical_border_radius_axes() {
    let (doc, app) = doc();
    // 简写 `10px / 20px` 展开为每个角 horizontal 10px / vertical 20px。
    let sheet = parse_stylesheet("div { border-radius: 10px / 20px; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(
        style.border_radius,
        [
            Dimension::Px(10.0),
            Dimension::Px(10.0),
            Dimension::Px(10.0),
            Dimension::Px(10.0)
        ]
    );
    assert_eq!(
        style.border_radius_y,
        [
            Dimension::Px(20.0),
            Dimension::Px(20.0),
            Dimension::Px(20.0),
            Dimension::Px(20.0)
        ]
    );

    // 单角长手：`border-top-left-radius: 5px 15px`。
    let sheet = parse_stylesheet("div { border-top-left-radius: 5px 15px; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.border_radius[0], Dimension::Px(5.0));
    assert_eq!(style.border_radius_y[0], Dimension::Px(15.0));
    assert_eq!(style.border_radius[1], Dimension::Px(0.0));
    assert_eq!(style.border_radius_y[1], Dimension::Px(0.0));
}

#[test]
fn keeps_gradient_background_image_text() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet(
        "div { background-image: linear-gradient(135deg, #ff0000 0%, #0000ff 100%); }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    let gradient = style.background_gradient.as_deref().expect("gradient");
    assert!(gradient.contains("linear-gradient("), "gradient={gradient}");
    assert!(style.background_image.is_none());
}

#[test]
fn parses_border_shorthand_and_longhands() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet("div { border: 1px solid #ff0000; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.border_style.top, BorderStyle::Solid);
    assert_eq!(style.border_width.top, 1.0);
    assert_eq!(
        style.border_color.top,
        Some(Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255
        })
    );
    assert_eq!(style.border_width.left, 1.0);

    let sheet = parse_stylesheet("div { border: none; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.border_style.top, BorderStyle::None);
}

#[test]
fn parses_and_simplifies_min_max_clamp_dimensions() {
    let min = parse_dimension("min(420px, calc(100vw - 120px))");
    assert!(matches!(min, Dimension::Min(_)));
    let mut dimension = min.clone();
    simplify_dimension(&mut dimension, (1280.0, 720.0));
    assert_eq!(dimension, Dimension::Px(420.0));
    let mut dimension = min;
    simplify_dimension(&mut dimension, (400.0, 720.0));
    assert_eq!(dimension, Dimension::Px(280.0));

    let mut clamp = parse_dimension("clamp(30px, 3.2vw, 46px)");
    simplify_dimension(&mut clamp, (1000.0, 720.0));
    assert_eq!(clamp, Dimension::Px(32.0));

    let mixed = parse_dimension("min(100%, 460px)");
    assert!(mixed.has_percent());
    assert_eq!(mixed.resolve_px(300.0), Some(300.0));
    assert_eq!(mixed.resolve_px(800.0), Some(460.0));
}

#[test]
fn parses_visibility_and_translate_transform() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet(
        "div { visibility: hidden; transform: translate(10px, 20%) translateX(-5px); }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.visibility, Visibility::Hidden);
    assert_eq!(style.translate.x, Dimension::Px(5.0));
    assert_eq!(style.translate.y, Dimension::Percent(20.0));
}

#[test]
fn parses_cursor_inherits_and_matches_servo_ua_defaults() {
    let doc = Document::parse_html(
        "<html><body><input id=\"text\"><input id=\"check\" type=\"checkbox\"><textarea id=\"area\"></textarea><button id=\"btn\">go</button><a id=\"link\" href=\"#x\">l</a><div id=\"outer\"><span id=\"inner\"></span></div><div id=\"ptr\"></div></body></html>",
    );
    let sheet = parse_stylesheet(
        "#outer { cursor: pointer; } #inner { cursor: unset; } #ptr { cursor: text; }",
    );
    let text_input = doc.get_element_by_id("text").expect("text input");
    let check_input = doc.get_element_by_id("check").expect("checkbox");
    let area = doc.get_element_by_id("area").expect("textarea");
    let button = doc.get_element_by_id("btn").expect("button");
    let link = doc.get_element_by_id("link").expect("link");
    let outer = doc.get_element_by_id("outer").expect("outer");
    let inner = doc.get_element_by_id("inner").expect("inner");
    let ptr = doc.get_element_by_id("ptr").expect("ptr");

    let text_style = compute_style(&doc, text_input, &[&sheet], None);
    assert_eq!(text_style.cursor, CursorKind::Text);
    let check_style = compute_style(&doc, check_input, &[&sheet], None);
    assert_eq!(check_style.cursor, CursorKind::Default);
    let area_style = compute_style(&doc, area, &[&sheet], None);
    assert_eq!(area_style.cursor, CursorKind::Text);
    let button_style = compute_style(&doc, button, &[&sheet], None);
    assert_eq!(button_style.cursor, CursorKind::Default);
    let link_style = compute_style(&doc, link, &[&sheet], None);
    assert_eq!(link_style.cursor, CursorKind::Pointer);

    let outer_style = compute_style(&doc, outer, &[&sheet], None);
    assert_eq!(outer_style.cursor, CursorKind::Pointer);
    let inner_style = compute_style(&doc, inner, &[&sheet], Some(&outer_style));
    assert_eq!(
        inner_style.cursor,
        CursorKind::Pointer,
        "cursor 是继承属性，unset 保留继承值"
    );
    let ptr_style = compute_style(&doc, ptr, &[&sheet], None);
    assert_eq!(ptr_style.cursor, CursorKind::Text);
}

#[test]
fn child_selector_applies_position() {
    let doc = Document::parse_html(
        "<html><body><div id=\"parent\" class=\"HGd4Q\"><div id=\"child\" class=\"view-container\">x</div></div></body></html>",
    );
    let sheet =
        parse_stylesheet(".HGd4Q>.view-container{position:absolute!important;top:0;left:0}");
    let parent = doc.get_element_by_id("parent").expect("parent");
    let child = doc.get_element_by_id("child").expect("child");
    let parent_style = compute_style(&doc, parent, &[&sheet], None);
    let style = compute_style(&doc, child, &[&sheet], Some(&parent_style));
    assert_eq!(style.position, crate::domain::style::Position::Absolute);
}

#[test]
fn parses_pointer_events_and_inherits() {
    let doc = Document::parse_html(
        "<html><body><div id=\"outer\"><div id=\"inner\"></div></div><div id=\"reset\"></div><div id=\"auto\"></div></body></html>",
    );
    let sheet = parse_stylesheet(
        "#outer { pointer-events: none; } #inner {} #reset { pointer-events: initial; } #auto { pointer-events: auto; }",
    );
    let outer = doc.get_element_by_id("outer").expect("outer");
    let inner = doc.get_element_by_id("inner").expect("inner");
    let reset = doc.get_element_by_id("reset").expect("reset");
    let auto = doc.get_element_by_id("auto").expect("auto");
    let outer_style = compute_style(&doc, outer, &[&sheet], None);
    assert_eq!(outer_style.pointer_events, PointerEvents::None);
    let inner_style = compute_style(&doc, inner, &[&sheet], Some(&outer_style));
    assert_eq!(
        inner_style.pointer_events,
        PointerEvents::None,
        "pointer-events 应可从祖先继承"
    );
    let reset_style = compute_style(&doc, reset, &[&sheet], Some(&outer_style));
    assert_eq!(
        reset_style.pointer_events,
        PointerEvents::Auto,
        "pointer-events: initial 应恢复为 auto"
    );
    let auto_style = compute_style(&doc, auto, &[&sheet], Some(&outer_style));
    assert_eq!(auto_style.pointer_events, PointerEvents::Auto);
}

#[test]
fn parses_user_select_used_value_and_inheritance() {
    let doc = Document::parse_html(
        "<html><body><div id=\"outer\"><div id=\"inner\"></div><div id=\"text\"></div><div id=\"all\"><div id=\"allChild\"></div></div></div><div id=\"webkit\"></div><input id=\"field\"><div id=\"host\" contenteditable=\"true\"><div id=\"hostChild\"></div></div></body></html>",
    );
    let sheet = parse_stylesheet(
        "#outer { user-select: none; } #text { user-select: text; } #all { user-select: all; } #webkit { -webkit-user-select: none; } #field { user-select: none; } #host { user-select: none; } #hostChild { user-select: auto; }",
    );
    let root = ComputedStyle::initial();
    let get = |id: &str| doc.get_element_by_id(id).expect(id);
    let outer = compute_style(&doc, get("outer"), &[&sheet], Some(&root));
    assert_eq!(outer.user_select, UserSelect::None);
    assert!(!outer.user_select.allows_text_cursor());

    let inner = compute_style(&doc, get("inner"), &[&sheet], Some(&outer));
    assert_eq!(
        inner.user_select,
        UserSelect::None,
        "user-select: auto 跟随父级 none"
    );
    let text = compute_style(&doc, get("text"), &[&sheet], Some(&outer));
    assert_eq!(text.user_select, UserSelect::Text);
    let all = compute_style(&doc, get("all"), &[&sheet], Some(&outer));
    assert_eq!(all.user_select, UserSelect::All);
    let all_child = compute_style(&doc, get("allChild"), &[&sheet], Some(&all));
    assert_eq!(
        all_child.user_select,
        UserSelect::All,
        "user-select: auto 在父级 all 下保持 all"
    );
    let webkit = compute_style(&doc, get("webkit"), &[&sheet], Some(&root));
    assert_eq!(
        webkit.user_select,
        UserSelect::None,
        "-webkit-user-select 别名生效"
    );

    let field = compute_style(&doc, get("field"), &[&sheet], Some(&outer));
    assert_eq!(
        field.user_select,
        UserSelect::Contain,
        "可编辑文本控件忽略 user-select: none，used value 恒为 contain"
    );
    let host = compute_style(&doc, get("host"), &[&sheet], Some(&root));
    assert_eq!(host.user_select, UserSelect::Contain);
    let host_child = compute_style(&doc, get("hostChild"), &[&sheet], Some(&host));
    assert_eq!(
        host_child.user_select,
        UserSelect::Text,
        "editing host 内 auto 子元素回落 text"
    );
}

#[test]
fn button_defaults_to_centered_text_align() {
    let doc = Document::parse_html("<html><body><button id=\"b\">x</button></body></html>");
    let btn = doc.get_element_by_id("b").expect("button");
    let parent = ComputedStyle {
        text_align: TextAlign::Right,
        ..ComputedStyle::default()
    };
    let style = compute_style(&doc, btn, &[], Some(&parent));
    assert_eq!(style.text_align, TextAlign::Center);
    let sheet = parse_stylesheet("button { text-align: left; }");
    let style = compute_style(&doc, btn, &[&sheet], Some(&parent));
    assert_eq!(style.text_align, TextAlign::Left);
}

#[test]
fn parses_webkit_app_region_and_inherits_no_drag_override() {
    let doc = Document::parse_html(
        "<html><body><div id=\"bar\"><div id=\"inner\"><button id=\"ctl\">x</button></div></div></body></html>",
    );
    let bar = doc.get_element_by_id("bar").expect("bar");
    let inner = doc.get_element_by_id("inner").expect("inner");
    let ctl = doc.get_element_by_id("ctl").expect("ctl");
    let sheet = parse_stylesheet(
        "#bar { -webkit-app-region: drag; } #ctl { -webkit-app-region: no-drag; }",
    );
    let bar_style = compute_style(&doc, bar, &[&sheet], None);
    assert_eq!(bar_style.app_region, AppRegion::Drag);
    let inner_style = compute_style(&doc, inner, &[&sheet], Some(&bar_style));
    assert_eq!(inner_style.app_region, AppRegion::Drag);
    let ctl_style = compute_style(&doc, ctl, &[&sheet], Some(&inner_style));
    assert_eq!(ctl_style.app_region, AppRegion::NoDrag);

    // 行内样式同样生效（解析前经同一改写）。
    let doc = Document::parse_html(
        "<html><body><div id=\"inline\" style=\"-webkit-app-region: drag\"></div></body></html>",
    );
    let inline = doc.get_element_by_id("inline").expect("inline");
    let inline_style = compute_style(&doc, inline, &[], None);
    assert_eq!(inline_style.app_region, AppRegion::Drag);
}

#[test]
fn parses_scale_and_rotate_transform_matrix() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet("div { transform: scale(2, 3); }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.transform.matrix, [2.0, 0.0, 0.0, 3.0, 0.0, 0.0]);

    let sheet = parse_stylesheet("div { transform: rotate(90deg); }");
    let style = compute_style(&doc, app, &[&sheet], None);
    let m = style.transform.matrix;
    assert!(m[0].abs() < 1e-4, "cos(90°) ≈ 0");
    assert!((m[1] - 1.0).abs() < 1e-4, "sin(90°) ≈ 1");
    assert!((m[2] + 1.0).abs() < 1e-4, "-sin(90°) ≈ -1");
    assert!(m[3].abs() < 1e-4, "cos(90°) ≈ 0");
}

#[test]
fn parses_transform_origin_keywords_and_lengths() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet("div { transform-origin: top left; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.transform_origin.x, Dimension::Percent(0.0));
    assert_eq!(style.transform_origin.y, Dimension::Percent(0.0));

    let sheet = parse_stylesheet("div { transform-origin: 10px 20px; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.transform_origin.x, Dimension::Px(10.0));
    assert_eq!(style.transform_origin.y, Dimension::Px(20.0));

    let sheet = parse_stylesheet("div { transform-origin: right bottom; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.transform_origin.x, Dimension::Percent(100.0));
    assert_eq!(style.transform_origin.y, Dimension::Percent(100.0));
}

#[test]
fn parses_translate_y_calc_and_ignores_other_functions() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet("div { transform: translateY(calc(100% + 140px)) scale(0.92); }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.translate.x, Dimension::Px(0.0));
    assert_eq!(
        style.translate.y,
        Dimension::Calc {
            px: 140.0,
            percent: 100.0,
            vw: 0.0,
            vh: 0.0,
        }
    );
}

#[test]
fn parses_box_shadows_with_multiple_layers_and_inset() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet(
        "div { box-shadow: 0 8px 32px rgba(0, 0, 0, 0.5), inset 0 1px 0 rgba(255, 255, 255, 0.25); }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.box_shadows.len(), 2);
    let first = &style.box_shadows[0];
    assert_eq!(
        (first.offset_x, first.offset_y, first.blur, first.spread),
        (0.0, 8.0, 32.0, 0.0)
    );
    assert!(!first.inset);
    assert_eq!(
        first.color,
        Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 128
        }
    );
    let second = &style.box_shadows[1];
    assert!(second.inset);
    assert_eq!(
        (second.offset_x, second.offset_y, second.blur, second.spread),
        (0.0, 1.0, 0.0, 0.0)
    );
    assert_eq!(
        second.color,
        Rgba {
            r: 255,
            g: 255,
            b: 255,
            a: 64
        }
    );

    let sheet = parse_stylesheet("div { box-shadow: none; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert!(style.box_shadows.is_empty());
}

#[test]
fn inherits_border_radius_and_font_shorthand_keyword() {
    let (doc, app) = doc();
    let label = doc.get_element_by_id("label").expect("label");
    let sheet = parse_stylesheet(
        "div { border-radius: 20px; font-size: 20px; line-height: 1.5; } span { border-radius: inherit; font: inherit; }",
    );
    let parent = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(
        parent.border_radius,
        [
            Dimension::Px(20.0),
            Dimension::Px(20.0),
            Dimension::Px(20.0),
            Dimension::Px(20.0)
        ]
    );
    let child = compute_style(&doc, label, &[&sheet], Some(&parent));
    assert_eq!(child.border_radius, parent.border_radius);
    assert_eq!(child.font_size, 20.0);
    assert_eq!(child.line_height, LineHeight::Number(1.5));
}

#[test]
fn parses_color_mix_in_srgb() {
    // 50/50 混合：预乘 alpha 插值。
    assert_eq!(
        parse_color("color-mix(in srgb, rgb(255, 0, 0) 50%, rgb(0, 0, 255) 50%)"),
        Some(Rgba {
            r: 128,
            g: 0,
            b: 128,
            a: 255
        })
    );
    // 与 transparent 混合：alpha 降为 28%，颜色保持纯红。
    assert_eq!(
        parse_color("color-mix(in srgb, rgb(255, 0, 0) 28%, transparent)"),
        Some(Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 71
        })
    );
    // 省略一个百分比 → 自动取剩余；两者都省略 → 各 50%。
    assert_eq!(
        parse_color("color-mix(in srgb, rgb(0, 0, 0) 25%, rgb(255, 255, 255))"),
        Some(Rgba {
            r: 191,
            g: 191,
            b: 191,
            a: 255
        })
    );
    // 不支持的颜色空间 → None。
    assert_eq!(parse_color("color-mix(in oklab, red, blue)"), None);
}

#[test]
fn parses_outline_longhands() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet(
        "div { outline: 2px solid rgba(0, 120, 212, 0.55); outline-offset: 1px; }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.outline_width, 2.0);
    assert_eq!(style.outline_style, BorderStyle::Solid);
    assert_eq!(
        style.outline_color,
        Some(Rgba {
            r: 0,
            g: 120,
            b: 212,
            a: 140
        })
    );
    assert_eq!(style.outline_offset, 1.0);

    let sheet = parse_stylesheet("div { outline: none; outline-offset: -2px; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.outline_style, BorderStyle::None);
    assert_eq!(style.outline_offset, -2.0);
}

#[test]
fn parses_white_space_longhands_and_text_overflow() {
    let (doc, app) = doc();
    let sheet =
        parse_stylesheet("div { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.white_space, WhiteSpace::NoWrap);
    assert!(style.text_overflow_ellipsis);
    assert_eq!(style.overflow_x, Overflow::Hidden);

    let sheet = parse_stylesheet("div { white-space: pre; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.white_space, WhiteSpace::Pre);

    let sheet = parse_stylesheet("div { white-space: pre-wrap; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.white_space, WhiteSpace::PreWrap);

    let sheet = parse_stylesheet("div { white-space: normal; text-overflow: clip; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.white_space, WhiteSpace::Normal);
    assert!(!style.text_overflow_ellipsis);
}

#[test]
fn parses_text_shadow_and_letter_spacing() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet(
        "div { color: rgb(255, 0, 0); text-shadow: 0 2px 8px rgba(0, 0, 0, 0.3), 0 1px 0; letter-spacing: 0.5px; }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.text_shadows.len(), 2);
    assert_eq!(
        (
            style.text_shadows[0].offset_x,
            style.text_shadows[0].offset_y,
            style.text_shadows[0].blur
        ),
        (0.0, 2.0, 8.0)
    );
    // 缺省颜色取 currentColor。
    assert_eq!(
        style.text_shadows[1].color,
        Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255
        }
    );
    assert_eq!(style.letter_spacing, 0.5);

    let sheet = parse_stylesheet("div { font-size: 20px; letter-spacing: 0.1em; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert!((style.letter_spacing - 2.0).abs() < 0.001);
}

#[test]
fn parses_backdrop_filter_blur_and_saturate() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet(
        "div { --blur: 24px; backdrop-filter: blur(var(--blur)) saturate(150%); }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(
        style.backdrop_filter,
        Some(BackdropFilter {
            blur: 24.0,
            saturate: 1.5,
            brightness: 1.0,
        })
    );

    let sheet = parse_stylesheet("div { backdrop-filter: none; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.backdrop_filter, None);

    let sheet = parse_stylesheet("div { backdrop-filter: blur(10px); }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(
        style.backdrop_filter,
        Some(BackdropFilter {
            blur: 10.0,
            saturate: 1.0,
            brightness: 1.0,
        })
    );
}

#[test]
fn inline_style_overrides_stylesheet() {
    let doc = Document::parse_html(
        "<html><body><div id=\"app\" style=\"display: block; color: blue\"></div></body></html>",
    );
    let app = doc.get_element_by_id("app").expect("app");
    let sheet = parse_stylesheet("div { display: flex; color: red; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.display, Display::Block);
    assert_eq!(
        style.color,
        Rgba {
            r: 0,
            g: 0,
            b: 255,
            a: 255
        }
    );
}

#[test]
fn parses_text_decoration_and_propagates_to_descendants() {
    let doc = Document::parse_html(
        "<html><body><div id=\"parent\"><span id=\"child\">x</span></div></body></html>",
    );
    let parent = doc.get_element_by_id("parent").expect("parent");
    let child = doc.get_element_by_id("child").expect("child");
    let sheet = parse_stylesheet(
        "div { color: rgb(255, 0, 0); text-decoration: underline dotted rgb(0, 0, 255); text-decoration-thickness: 2px; text-underline-offset: 3px; }",
    );
    let parent_style = compute_style(&doc, parent, &[&sheet], None);
    assert_eq!(parent_style.text_decorations.len(), 1);
    let decoration = &parent_style.text_decorations[0];
    assert!(decoration.lines.underline);
    assert!(!decoration.lines.line_through);
    assert_eq!(decoration.style, TextDecorationStyle::Dotted);
    assert_eq!(
        decoration.color,
        Rgba {
            r: 0,
            g: 0,
            b: 255,
            a: 255
        }
    );
    assert_eq!(decoration.thickness, Some(2.0));
    assert_eq!(decoration.underline_offset, Some(3.0));

    // 后代继承传播来的装饰；自身 `text-decoration: none` 不清除祖先装饰。
    let child_style = compute_style(&doc, child, &[&sheet], Some(&parent_style));
    assert_eq!(child_style.text_decorations, parent_style.text_decorations);

    let cleared = parse_stylesheet("span { text-decoration: none; }");
    let child_style = compute_style(&doc, child, &[&sheet, &cleared], Some(&parent_style));
    assert_eq!(child_style.text_decorations, parent_style.text_decorations);
}

#[test]
fn text_decoration_defaults_color_to_current_color_and_styles() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet(
        "div { color: red; text-decoration-line: line-through; text-decoration-style: wavy; }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.text_decorations.len(), 1);
    let decoration = &style.text_decorations[0];
    assert!(decoration.lines.line_through);
    assert_eq!(decoration.style, TextDecorationStyle::Wavy);
    assert_eq!(
        decoration.color,
        Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255
        }
    );
    assert_eq!(decoration.thickness, None);
    assert_eq!(decoration.underline_offset, None);

    // `text-decoration-thickness` 百分比相对 font-size。
    let sheet = parse_stylesheet(
        "div { font-size: 20px; text-decoration: overline; text-decoration-thickness: 10%; }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.text_decorations[0].thickness, Some(2.0));
    assert!(style.text_decorations[0].lines.overline);

    // 无装饰线属性 → 无装饰。
    let sheet = parse_stylesheet("div { color: blue; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert!(style.text_decorations.is_empty());
}

#[test]
fn parses_line_clamp_and_webkit_alias() {
    let (doc, app) = doc();
    let sheet = parse_stylesheet("div { line-clamp: 3; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.line_clamp, Some(3));

    // `-webkit-line-clamp` 是 `line-clamp` 的 legacy 简写。
    let sheet = parse_stylesheet("div { -webkit-line-clamp: 2; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.line_clamp, Some(2));

    let sheet = parse_stylesheet("div { line-clamp: none; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.line_clamp, None);

    let sheet = parse_stylesheet("div { -webkit-line-clamp: none; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.line_clamp, None);
}

#[test]
fn parses_text_align_and_text_transform_with_inheritance() {
    let (doc, app) = doc();
    let label = doc.get_element_by_id("label").expect("label");
    let sheet = parse_stylesheet("div { text-align: center; text-transform: uppercase; }");
    let parent = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(parent.text_align, TextAlign::Center);
    assert_eq!(parent.text_transform, TextTransform::Uppercase);

    // 两项都是继承属性。
    let child = compute_style(&doc, label, &[&sheet], Some(&parent));
    assert_eq!(child.text_align, TextAlign::Center);
    assert_eq!(child.text_transform, TextTransform::Uppercase);

    // 其他关键字。
    for (value, expected) in [
        ("left", TextAlign::Left),
        ("right", TextAlign::Right),
        ("start", TextAlign::Start),
        ("end", TextAlign::End),
        ("justify", TextAlign::Justify),
        ("-webkit-center", TextAlign::Center),
    ] {
        let sheet = parse_stylesheet(&format!("div {{ text-align: {value}; }}"));
        let style = compute_style(&doc, app, &[&sheet], None);
        assert_eq!(style.text_align, expected, "text-align: {value}");
    }

    let sheet = parse_stylesheet("div { text-transform: capitalize; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.text_transform, TextTransform::Capitalize);

    let sheet = parse_stylesheet("div { text-transform: lowercase; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.text_transform, TextTransform::Lowercase);

    let sheet = parse_stylesheet("div { text-transform: none; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.text_transform, TextTransform::None);
}

#[test]
fn parses_font_variant_numeric_and_inherits() {
    let (doc, app) = doc();
    let label = doc.get_element_by_id("label").expect("label");
    let sheet = parse_stylesheet("div { font-variant-numeric: tabular-nums; }");
    let parent = compute_style(&doc, app, &[&sheet], None);
    assert!(parent.font_variant_numeric.tabular_nums);
    assert!(!parent.font_variant_numeric.proportional_nums);
    assert!(!parent.font_variant_numeric.is_none());

    // 继承属性。
    let child = compute_style(&doc, label, &[&sheet], Some(&parent));
    assert_eq!(child.font_variant_numeric, parent.font_variant_numeric);

    // 多关键字组合。
    let sheet =
        parse_stylesheet("div { font-variant-numeric: lining-nums tabular-nums slashed-zero; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert!(style.font_variant_numeric.lining_nums);
    assert!(style.font_variant_numeric.tabular_nums);
    assert!(style.font_variant_numeric.slashed_zero);
    assert!(!style.font_variant_numeric.ordinal);
    assert!(!style.font_variant_numeric.oldstyle_nums);

    // none / normal → 全不开。
    for value in ["none", "normal"] {
        let sheet = parse_stylesheet(&format!("div {{ font-variant-numeric: {value}; }}"));
        let style = compute_style(&doc, app, &[&sheet], None);
        assert!(style.font_variant_numeric.is_none(), "value={value}");
    }
}

#[test]
fn parses_font_weight_keywords_relative_and_inherits() {
    let (doc, app) = doc();
    let label = doc.get_element_by_id("label").expect("label");
    let sheet = parse_stylesheet("div { font-weight: 600; }");
    let parent = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(parent.font_weight, 600.0);

    // 继承到子元素。
    let child = compute_style(&doc, label, &[&sheet], Some(&parent));
    assert_eq!(child.font_weight, 600.0);

    // 关键字与相对值（相对继承的 600）。
    let sheet = parse_stylesheet("span { font-weight: bold; }");
    assert_eq!(
        compute_style(&doc, label, &[&sheet], Some(&parent)).font_weight,
        700.0
    );
    let sheet = parse_stylesheet("span { font-weight: normal; }");
    assert_eq!(
        compute_style(&doc, label, &[&sheet], Some(&parent)).font_weight,
        400.0
    );
    let sheet = parse_stylesheet("span { font-weight: bolder; }");
    assert_eq!(
        compute_style(&doc, label, &[&sheet], Some(&parent)).font_weight,
        900.0
    );
    // CSS Fonts 4：`bolder` 对 ≥550 的继承字重映射到 900（不是保留更大的值）。
    for inherited in [700.0, 800.0, 950.0, 1000.0] {
        let mut parent = ComputedStyle::initial();
        parent.font_weight = inherited;
        assert_eq!(
            compute_style(&doc, label, &[&sheet], Some(&parent)).font_weight,
            900.0,
            "inherited={inherited}"
        );
    }
    let sheet = parse_stylesheet("span { font-weight: lighter; }");
    assert_eq!(
        compute_style(&doc, label, &[&sheet], Some(&parent)).font_weight,
        400.0
    );

    // 合法数值边界。
    let sheet = parse_stylesheet("div { font-weight: 1000; }");
    assert_eq!(
        compute_style(&doc, app, &[&sheet], None).font_weight,
        1000.0
    );
    let sheet = parse_stylesheet("div { font-weight: 1; }");
    assert_eq!(compute_style(&doc, app, &[&sheet], None).font_weight, 1.0);
    // 超出范围的值在解析阶段被舍入（Stylo 行为）或忽略，最终保持在合法范围。
    let sheet = parse_stylesheet("div { font-weight: 1200; }");
    let clamped = compute_style(&doc, app, &[&sheet], None).font_weight;
    assert!((1.0..=1000.0).contains(&clamped), "clamped={clamped}");

    // `font` 简写展开会设置 font-weight。
    let sheet = parse_stylesheet("div { font: bold 16px sans-serif; }");
    assert_eq!(compute_style(&doc, app, &[&sheet], None).font_weight, 700.0);
}

#[test]
fn parses_aspect_ratio_forms_and_does_not_inherit() {
    let (doc, app) = doc();
    let label = doc.get_element_by_id("label").expect("label");
    let sheet = parse_stylesheet("div { aspect-ratio: 16 / 10; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    let ratio = style.aspect_ratio.expect("ratio");
    assert!((ratio - 1.6).abs() < 1e-4, "ratio={ratio}");

    let sheet = parse_stylesheet("div { aspect-ratio: 1; }");
    assert_eq!(
        compute_style(&doc, app, &[&sheet], None).aspect_ratio,
        Some(1.0)
    );

    let sheet = parse_stylesheet("div { aspect-ratio: 2 / 1; }");
    assert_eq!(
        compute_style(&doc, app, &[&sheet], None).aspect_ratio,
        Some(2.0)
    );

    let sheet = parse_stylesheet("div { aspect-ratio: auto 4 / 3; }");
    let ratio = compute_style(&doc, app, &[&sheet], None)
        .aspect_ratio
        .expect("ratio");
    assert!((ratio - 4.0 / 3.0).abs() < 1e-4, "ratio={ratio}");

    for value in ["auto", "none"] {
        let sheet = parse_stylesheet(&format!("div {{ aspect-ratio: {value}; }}"));
        assert_eq!(
            compute_style(&doc, app, &[&sheet], None).aspect_ratio,
            None,
            "value={value}"
        );
    }

    // 非继承属性：子元素保持默认 None。
    let sheet = parse_stylesheet("div { aspect-ratio: 2 / 1; }");
    let parent = compute_style(&doc, app, &[&sheet], None);
    let child = compute_style(&doc, label, &[&sheet], Some(&parent));
    assert_eq!(child.aspect_ratio, None);
}

#[test]
fn parses_word_break_and_overflow_wrap_with_inheritance() {
    let (doc, app) = doc();
    let label = doc.get_element_by_id("label").expect("label");
    for (value, expected) in [
        ("normal", WordBreak::Normal),
        ("break-all", WordBreak::BreakAll),
        ("keep-all", WordBreak::KeepAll),
        ("break-word", WordBreak::BreakWord),
    ] {
        let sheet = parse_stylesheet(&format!("div {{ word-break: {value}; }}"));
        let style = compute_style(&doc, app, &[&sheet], None);
        assert_eq!(style.word_break, expected, "word-break: {value}");
    }
    for (value, expected) in [
        ("normal", OverflowWrap::Normal),
        ("break-word", OverflowWrap::BreakWord),
        ("anywhere", OverflowWrap::Anywhere),
    ] {
        let sheet = parse_stylesheet(&format!("div {{ overflow-wrap: {value}; }}"));
        let style = compute_style(&doc, app, &[&sheet], None);
        assert_eq!(style.overflow_wrap, expected, "overflow-wrap: {value}");
    }
    // `word-wrap` 是 `overflow-wrap` 的别名。
    let sheet = parse_stylesheet("div { word-wrap: break-word; }");
    assert_eq!(
        compute_style(&doc, app, &[&sheet], None).overflow_wrap,
        OverflowWrap::BreakWord
    );
    // 两者均为继承属性。
    let sheet = parse_stylesheet("div { word-break: break-all; overflow-wrap: anywhere; }");
    let parent = compute_style(&doc, app, &[&sheet], None);
    let child = compute_style(&doc, label, &[&sheet], Some(&parent));
    assert_eq!(child.word_break, WordBreak::BreakAll);
    assert_eq!(child.overflow_wrap, OverflowWrap::Anywhere);
}

#[test]
fn parses_font_style_and_width_with_inheritance_and_font_shorthand() {
    let (doc, app) = doc();
    let label = doc.get_element_by_id("label").expect("label");
    let sheet = parse_stylesheet("div { font-style: italic; font-width: condensed; }");
    let parent = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(parent.font_style, FontStyle::Italic);
    assert_eq!(parent.font_stretch, 75.0);
    // 两者均为继承属性。
    let child = compute_style(&doc, label, &[&sheet], Some(&parent));
    assert_eq!(child.font_style, FontStyle::Italic);
    assert_eq!(child.font_stretch, 75.0);

    for (value, expected) in [
        ("normal", FontStyle::Normal),
        ("italic", FontStyle::Italic),
        ("oblique", FontStyle::Oblique),
        ("oblique 14deg", FontStyle::Oblique),
    ] {
        let sheet = parse_stylesheet(&format!("div {{ font-style: {value}; }}"));
        assert_eq!(
            compute_style(&doc, app, &[&sheet], None).font_style,
            expected,
            "font-style: {value}"
        );
    }

    // `font-stretch` 是 `font-width` 的别名。
    for (value, expected) in [
        ("normal", 100.0_f32),
        ("ultra-condensed", 50.0),
        ("condensed", 75.0),
        ("expanded", 125.0),
        ("ultra-expanded", 200.0),
        ("120%", 120.0),
        ("90%", 90.0),
    ] {
        let sheet = parse_stylesheet(&format!("div {{ font-stretch: {value}; }}"));
        assert_eq!(
            compute_style(&doc, app, &[&sheet], None).font_stretch,
            expected,
            "font-stretch: {value}"
        );
    }

    // `font` 简写展开会设置 font-style。
    let sheet = parse_stylesheet("div { font: italic 700 16px 'JetBrains Mono'; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.font_style, FontStyle::Italic);
    assert_eq!(style.font_weight, 700.0);
}

#[test]
fn parses_object_fit_keywords_and_is_not_inherited() {
    let (doc, app) = doc();
    let label = doc.get_element_by_id("label").expect("label");
    for (value, expected) in [
        ("fill", ObjectFit::Fill),
        ("contain", ObjectFit::Contain),
        ("cover", ObjectFit::Cover),
        ("none", ObjectFit::None),
        ("scale-down", ObjectFit::ScaleDown),
    ] {
        let sheet = parse_stylesheet(&format!("div {{ object-fit: {value}; }}"));
        let style = compute_style(&doc, app, &[&sheet], None);
        assert_eq!(style.object_fit, expected, "object-fit: {value}");
    }
    // 初始值 fill；非继承属性。
    let sheet = parse_stylesheet("div { object-fit: cover; }");
    let parent = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(parent.object_fit, ObjectFit::Cover);
    let child = compute_style(&doc, label, &[&sheet], Some(&parent));
    assert_eq!(child.object_fit, ObjectFit::Fill);
}

#[test]
fn parses_clip_path_inset_circle_ellipse_and_ignores_polygon() {
    use crate::services::stylo::{BackgroundPosition, ClipPath, Dimension, ShapeRadius};
    let (doc, app) = doc();

    // inset：百分比四边。
    let sheet = parse_stylesheet("div { clip-path: inset(0 50% 0 0); }");
    let style = compute_style(&doc, app, &[&sheet], None);
    match &style.clip_path {
        Some(ClipPath::Inset {
            top,
            right,
            bottom,
            left,
            round_x,
            round_y,
        }) => {
            assert_eq!(top, &Dimension::Px(0.0));
            assert_eq!(right, &Dimension::Percent(50.0));
            assert_eq!(bottom, &Dimension::Px(0.0));
            assert_eq!(left, &Dimension::Px(0.0));
            for index in 0..4 {
                assert_eq!(round_x[index], Dimension::Px(0.0));
                assert_eq!(round_y[index], Dimension::Px(0.0));
            }
        }
        other => panic!("expected inset clip-path, got {other:?}"),
    }

    // inset + round 简写。
    let sheet = parse_stylesheet("div { clip-path: inset(0 round 16px); }");
    let style = compute_style(&doc, app, &[&sheet], None);
    match &style.clip_path {
        Some(ClipPath::Inset {
            round_x, round_y, ..
        }) => {
            for index in 0..4 {
                assert_eq!(round_x[index], Dimension::Px(16.0));
                assert_eq!(round_y[index], Dimension::Px(16.0));
            }
        }
        other => panic!("expected rounded inset, got {other:?}"),
    }

    // circle(40px at 25% 75%)。
    let sheet = parse_stylesheet("div { clip-path: circle(40px at 25% 75%); }");
    let style = compute_style(&doc, app, &[&sheet], None);
    match &style.clip_path {
        Some(ClipPath::Circle { center, radius }) => {
            assert_eq!(
                *center,
                (
                    BackgroundPosition::Percent(25.0),
                    BackgroundPosition::Percent(75.0),
                )
            );
            assert_eq!(*radius, ShapeRadius::Length(Dimension::Px(40.0)));
        }
        other => panic!("expected circle clip-path, got {other:?}"),
    }

    // 省略半径时默认为 closest-side。
    let sheet = parse_stylesheet("div { clip-path: circle(); }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert!(matches!(
        style.clip_path,
        Some(ClipPath::Circle {
            radius: ShapeRadius::ClosestSide,
            ..
        })
    ));

    // ellipse(20px 30px at 50% 50%)。
    let sheet = parse_stylesheet("div { clip-path: ellipse(20px 30px at 50% 50%); }");
    let style = compute_style(&doc, app, &[&sheet], None);
    match &style.clip_path {
        Some(ClipPath::Ellipse {
            radius_x, radius_y, ..
        }) => {
            assert_eq!(*radius_x, ShapeRadius::Length(Dimension::Px(20.0)));
            assert_eq!(*radius_y, ShapeRadius::Length(Dimension::Px(30.0)));
        }
        other => panic!("expected ellipse clip-path, got {other:?}"),
    }

    // polygon / none 目前不参与裁剪。
    let sheet = parse_stylesheet("div { clip-path: polygon(50% 0, 100% 100%, 0 100%); }");
    assert!(
        compute_style(&doc, app, &[&sheet], None)
            .clip_path
            .is_none()
    );
    let sheet = parse_stylesheet("div { clip-path: none; }");
    assert!(
        compute_style(&doc, app, &[&sheet], None)
            .clip_path
            .is_none()
    );
}

#[test]
fn parses_multi_layer_background_lists_and_cycles() {
    use crate::services::stylo::{
        BackgroundPosition, BackgroundRepeat, BackgroundRepeatKeyword, BackgroundSize, Dimension,
    };
    let (doc, app) = doc();
    let sheet = parse_stylesheet(
        "div { background-image: linear-gradient(90deg, red 0%, blue 100%), url('a.png'), none; background-size: 200% 100%, cover; background-repeat: no-repeat, repeat-x; background-position: calc(100% - 15px) 14px, center 52%; }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.background_layers.len(), 3, "三层背景（含 none 占位）");
    assert_eq!(style.background_image, None);
    assert!(
        style
            .background_gradient
            .as_deref()
            .is_some_and(|value| value.contains("linear-gradient(")),
        "首层渐变保留原文: {:?}",
        style.background_gradient
    );

    let first = &style.background_layers[0];
    assert!(first.gradient.is_some() && first.image.is_none());
    assert_eq!(
        first.size,
        BackgroundSize::Explicit {
            width: Dimension::Percent(200.0),
            height: Dimension::Percent(100.0),
        }
    );
    assert_eq!(first.repeat, BackgroundRepeat::no_repeat());
    assert_eq!(
        first.position,
        (
            BackgroundPosition::Calc {
                px: -15.0,
                percent: 100.0,
            },
            BackgroundPosition::Px(14.0),
        )
    );

    let second = &style.background_layers[1];
    assert_eq!(second.image.as_deref(), Some("a.png"));
    assert_eq!(second.size, BackgroundSize::Cover);
    assert_eq!(
        second.repeat,
        BackgroundRepeat {
            horizontal: BackgroundRepeatKeyword::Repeat,
            vertical: BackgroundRepeatKeyword::NoRepeat,
        }
    );
    assert_eq!(
        second.position,
        (
            BackgroundPosition::Percent(50.0),
            BackgroundPosition::Percent(52.0),
        )
    );

    // 第三层 `none`：尺寸/重复/位置按列表循环取第 1 项。
    let third = &style.background_layers[2];
    assert!(third.image.is_none() && third.gradient.is_none());
    assert_eq!(third.size, first.size);
    assert_eq!(third.repeat, first.repeat);
    assert_eq!(third.position, first.position);
}

#[test]
fn parses_background_repeat_and_explicit_size() {
    use crate::services::stylo::{
        BackgroundPosition, BackgroundRepeat, BackgroundRepeatKeyword, BackgroundSize, Dimension,
    };
    let (doc, app) = doc();

    // 单值关键字与单轴值。
    let sheet = parse_stylesheet(
        "div { background-image: url('a.png'); background-size: 5px 10%; background-repeat: repeat-x; }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(
        style.background_size,
        BackgroundSize::Explicit {
            width: Dimension::Px(5.0),
            height: Dimension::Percent(10.0),
        }
    );
    assert_eq!(
        style.background_repeat,
        BackgroundRepeat {
            horizontal: BackgroundRepeatKeyword::Repeat,
            vertical: BackgroundRepeatKeyword::NoRepeat,
        }
    );

    // `background` 简写展开 `background-repeat` 与 `background-size`。
    let sheet = parse_stylesheet("div { background: url('a.png') center / cover no-repeat; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.background_size, BackgroundSize::Cover);
    assert_eq!(style.background_repeat, BackgroundRepeat::no_repeat());
    assert_eq!(style.background_image.as_deref(), Some("a.png"));
    assert_eq!(
        style.background_position,
        (
            BackgroundPosition::Percent(50.0),
            BackgroundPosition::Percent(50.0),
        )
    );

    // 默认两轴 `repeat`。
    let sheet = parse_stylesheet("div { color: red; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.background_repeat, BackgroundRepeat::default());
    assert_eq!(style.background_size, BackgroundSize::Auto);

    // 多背景层：取第一层的尺寸与重复。
    let sheet = parse_stylesheet(
        "div { background-size: 180% 50%, cover; background-repeat: repeat-y, no-repeat; }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(
        style.background_size,
        BackgroundSize::Explicit {
            width: Dimension::Percent(180.0),
            height: Dimension::Percent(50.0),
        }
    );
    assert_eq!(
        style.background_repeat,
        BackgroundRepeat {
            horizontal: BackgroundRepeatKeyword::NoRepeat,
            vertical: BackgroundRepeatKeyword::Repeat,
        }
    );

    // 两值 `space round` 与单值尺寸（另一轴 auto）。
    let sheet = parse_stylesheet("div { background-repeat: space round; background-size: 40px; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(
        style.background_repeat,
        BackgroundRepeat {
            horizontal: BackgroundRepeatKeyword::Space,
            vertical: BackgroundRepeatKeyword::Round,
        }
    );
    assert_eq!(
        style.background_size,
        BackgroundSize::Explicit {
            width: Dimension::Px(40.0),
            height: Dimension::Auto,
        }
    );
}

#[test]
fn parses_object_position_and_text_indent() {
    use crate::services::stylo::{BackgroundPosition, Dimension, ObjectPosition};
    let (doc, app) = doc();
    let label = doc.get_element_by_id("label").expect("label");

    let sheet = parse_stylesheet("div { object-position: right center; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(
        style.object_position,
        ObjectPosition {
            x: BackgroundPosition::Percent(100.0),
            y: BackgroundPosition::Percent(50.0),
        }
    );
    let sheet = parse_stylesheet("div { object-position: center bottom; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(
        style.object_position,
        ObjectPosition {
            x: BackgroundPosition::Percent(50.0),
            y: BackgroundPosition::Percent(100.0),
        }
    );
    // object-position 非继承，默认 50% 50%。
    let sheet = parse_stylesheet("div { object-position: right top; }");
    let parent = compute_style(&doc, app, &[&sheet], None);
    let child = compute_style(&doc, label, &[&sheet], Some(&parent));
    assert_eq!(child.object_position, ObjectPosition::default());

    // text-indent: em 按当前字号换算，非继承？不——它继承。
    let sheet = parse_stylesheet("div { font-size: 20px; text-indent: 0.12em; }");
    let parent = compute_style(&doc, app, &[&sheet], None);
    match parent.text_indent {
        Dimension::Px(px) => assert!((px - 2.4).abs() < 0.001, "px={px}"),
        ref other => panic!("expected Px text-indent, got {other:?}"),
    }
    let child = compute_style(&doc, label, &[&sheet], Some(&parent));
    assert_eq!(child.text_indent, parent.text_indent);

    let sheet = parse_stylesheet("div { text-indent: 12px; }");
    assert_eq!(
        compute_style(&doc, app, &[&sheet], None).text_indent,
        Dimension::Px(12.0)
    );
    let sheet = parse_stylesheet("div { text-indent: 10%; }");
    assert_eq!(
        compute_style(&doc, app, &[&sheet], None).text_indent,
        Dimension::Percent(10.0)
    );
}

#[test]
fn parses_box_sizing_and_is_not_inherited() {
    let (doc, app) = doc();
    let label = doc.get_element_by_id("label").expect("label");
    let sheet = parse_stylesheet("div { box-sizing: border-box; }");
    let parent = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(parent.box_sizing, BoxSizing::BorderBox);
    // 非继承：子元素保持默认 content-box。
    let child = compute_style(&doc, label, &[&sheet], Some(&parent));
    assert_eq!(child.box_sizing, BoxSizing::ContentBox);

    let sheet = parse_stylesheet("div { box-sizing: content-box; }");
    assert_eq!(
        compute_style(&doc, app, &[&sheet], None).box_sizing,
        BoxSizing::ContentBox
    );
}

#[test]
fn parses_word_spacing_font_kerning_and_feature_settings() {
    use crate::services::stylo::{FontFeatureSetting, FontKerning};
    let (doc, app) = doc();
    let label = doc.get_element_by_id("label").expect("label");
    let sheet = parse_stylesheet(
        "div { font-size: 20px; word-spacing: 0.5em; font-kerning: none; font-feature-settings: \"tnum\" 1, \"ss01\" off; }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert!(
        (style.word_spacing - 10.0).abs() < 0.001,
        "{}",
        style.word_spacing
    );
    assert_eq!(style.font_kerning, FontKerning::None);
    assert_eq!(
        style.font_feature_settings,
        vec![
            FontFeatureSetting {
                tag: *b"tnum",
                value: 1,
            },
            FontFeatureSetting {
                tag: *b"ss01",
                value: 0,
            },
        ]
    );
    let child = compute_style(&doc, label, &[&sheet], Some(&style));
    assert_eq!(child.word_spacing, style.word_spacing);
    assert_eq!(child.font_kerning, style.font_kerning);
    assert_eq!(child.font_feature_settings, style.font_feature_settings);

    let sheet = parse_stylesheet(
        "div { font-kerning: normal; word-spacing: 7px; font-feature-settings: normal; }",
    );
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.font_kerning, FontKerning::Normal);
    assert_eq!(style.word_spacing, 7.0);
    assert!(style.font_feature_settings.is_empty());

    let sheet = parse_stylesheet("div { color: red; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.font_kerning, FontKerning::Auto);
    assert_eq!(style.word_spacing, 0.0);
    assert!(style.font_feature_settings.is_empty());
}

#[test]
fn parses_mix_blend_mode_and_is_not_inherited() {
    use crate::domain::style::BlendMode;
    let (doc, app) = doc();
    let label = doc.get_element_by_id("label").expect("label");
    let sheet = parse_stylesheet("div { mix-blend-mode: screen; }");
    let style = compute_style(&doc, app, &[&sheet], None);
    assert_eq!(style.mix_blend_mode, BlendMode::Screen);
    let child = compute_style(&doc, label, &[&sheet], Some(&style));
    assert_eq!(child.mix_blend_mode, BlendMode::Normal);

    for (value, expected) in [
        ("normal", BlendMode::Normal),
        ("multiply", BlendMode::Multiply),
        ("soft-light", BlendMode::SoftLight),
        ("color-dodge", BlendMode::ColorDodge),
        ("luminosity", BlendMode::Luminosity),
        ("plus-lighter", BlendMode::PlusLighter),
    ] {
        let sheet = parse_stylesheet(&format!("div {{ mix-blend-mode: {value}; }}"));
        let style = compute_style(&doc, app, &[&sheet], None);
        assert_eq!(style.mix_blend_mode, expected, "{value}");
    }
}

#[test]
fn parses_table_ua_defaults_border_properties_and_display_values() {
    let document = Document::parse_html(
        "<html><body><table id=\"t\"><colgroup id=\"colgroup\"><col id=\"col\"></colgroup>\
             <thead id=\"thead\"><tr id=\"tr\"><th id=\"th\">h</th></tr></thead>\
             <tbody id=\"tbody\"><tr><td id=\"td\">d</td></tr></tbody>\
             <tfoot id=\"tfoot\"></tfoot><caption id=\"caption\">c</caption></table></body></html>",
    );
    let sheet = parse_stylesheet(
        "table { border-collapse: collapse; border-spacing: 2px 4px; table-layout: fixed; }",
    );
    let table = document.get_element_by_id("t").unwrap();
    let style = compute_style(&document, table, &[&sheet], None);
    assert_eq!(style.display, Display::Table);
    assert_eq!(style.border_collapse, BorderCollapse::Collapse);
    assert_eq!(style.border_spacing, [2.0, 4.0]);
    assert_eq!(style.table_layout, TableLayout::Fixed);

    let expected = [
        ("thead", Display::TableHeaderGroup),
        ("tbody", Display::TableRowGroup),
        ("tfoot", Display::TableFooterGroup),
        ("tr", Display::TableRow),
        ("th", Display::TableCell),
        ("td", Display::TableCell),
        ("colgroup", Display::TableColumnGroup),
        ("col", Display::TableColumn),
        ("caption", Display::TableCaption),
    ];
    for (id, display) in expected {
        let node = document.get_element_by_id(id).unwrap();
        let node_style = compute_style(&document, node, &[&sheet], Some(&style));
        assert_eq!(node_style.display, display, "{id}");
    }
    // border-collapse / border-spacing 继承；table-layout 不继承。
    let th = document.get_element_by_id("th").unwrap();
    let th_style = compute_style(&document, th, &[&sheet], Some(&style));
    assert_eq!(th_style.border_collapse, BorderCollapse::Collapse);
    assert_eq!(th_style.border_spacing, [2.0, 4.0]);
    assert_eq!(th_style.table_layout, TableLayout::Auto);

    // 显式 display 关键字（两值序列化与单值内部表格类型）。
    let doc = Document::parse_html("<html><body><div id=\"x\"></div></body></html>");
    let x = doc.get_element_by_id("x").unwrap();
    for (value, display) in [
        ("table", Display::Table),
        ("inline-table", Display::InlineTable),
        ("table-row-group", Display::TableRowGroup),
        ("table-header-group", Display::TableHeaderGroup),
        ("table-footer-group", Display::TableFooterGroup),
        ("table-row", Display::TableRow),
        ("table-cell", Display::TableCell),
        ("table-column", Display::TableColumn),
        ("table-column-group", Display::TableColumnGroup),
        ("table-caption", Display::TableCaption),
    ] {
        let sheet = parse_stylesheet(&format!("#x {{ display: {value}; }}"));
        let parsed = compute_style(&doc, x, &[&sheet], None);
        assert_eq!(parsed.display, display, "{value}");
    }
}
