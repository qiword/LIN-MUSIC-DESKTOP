use super::*;
use crate::services::layout::LayoutTree;
use crate::services::stylo::parse_stylesheet;
use crate::services::text::TextEngine;

fn find_box<'a>(tree: &'a LayoutBox, node: NodeId) -> Option<&'a LayoutBox> {
    if tree.node == node {
        return Some(tree);
    }
    for child in &tree.children {
        if let Some(found) = find_box(child, node) {
            return Some(found);
        }
    }
    None
}

fn layout_html(html: &str, css: &str, width: f32, height: f32) -> (Document, LayoutTree) {
    let document = Document::parse_html(html);
    let sheet = parse_stylesheet(css);
    let tree = layout_document(&document, &[&sheet], width, height, None, None);
    (document, tree)
}

#[test]
fn pseudo_before_padding_bottom_expands_parent_height() {
    // ::before + padding-bottom:84% 撑高父级 li（aspect-ratio hack）。
    let (document, tree) = layout_html(
        "<html><body><ul><li id=\"item\"><a id=\"link\">x</a></li></ul></body></html>",
        "html, body { margin: 0; padding: 0; } ul { width: 100px; } \
             #item { position: relative; } \
             #item::before { content: ''; display: block; width: 100%; padding-bottom: 84%; } \
             #link { position: absolute; inset: 0; }",
        400.0,
        300.0,
    );
    let item = document.get_element_by_id("item").unwrap();
    let link = document.get_element_by_id("link").unwrap();
    let root = tree.root.as_ref().unwrap();
    let item_box = find_box(root, item).expect("li 盒");
    let link_box = find_box(root, link).expect("a 盒");
    // li 高度应被 ::before 的 padding-bottom:84% 撑开（≥ 宽度*0.84），不能是 0。
    // （含默认行盒等次要高度，故只校验下限与相关性。）
    assert!(
        item_box.rect.height >= 100.0 * 0.84,
        "li 高度应被 ::before 撑开到 ≥84，实际 {}",
        item_box.rect.height
    );
    // 关键回归点：li 高度非 0（修复前 ::before 被跳过 → li 高 0）。
    assert!(item_box.rect.height > 0.0);
    let _ = link_box;
}

#[test]
fn pseudo_before_survives_incremental_sync() {
    // 回归：点击侧栏触发 Vue class 更新 → 增量 sync_node(item) 不能丢 ::before
    // 生成盒，否则靠 ::before{padding-bottom:84%} 撑高的 <li> 会塌成 0 高、图标消失。
    let mut document = Document::parse_html(
        "<html><body><ul><li id=\"item\" class=\"a\"><a id=\"link\">x</a></li></ul></body></html>",
    );
    let sheet = parse_stylesheet(
        "html, body { margin: 0; padding: 0; } ul { width: 100px; } \
             #item { position: relative; } \
             #item::before { content: ''; display: block; width: 100%; padding-bottom: 84%; } \
             #link { position: absolute; inset: 0; }",
    );
    let mut session = LayoutSession::new();
    // 首帧：全量构建。
    let tree = session.layout(&document, &[&sheet], 400.0, 300.0, None, None);
    let item = document.get_element_by_id("item").unwrap();
    let h0 = find_box(tree.root.as_ref().unwrap(), item)
        .expect("首帧 li 盒")
        .rect
        .height;
    assert!(
        h0 >= 100.0 * 0.84,
        "首帧 li 高度应被 ::before 撑开，实际 {h0}"
    );

    // 改 class 触发增量同步：dirty 节点正是带 ::before 的 <li>。
    document.set_attribute(item, "class", "b").unwrap();
    let tree = session.layout(&document, &[&sheet], 400.0, 300.0, None, None);
    let h1 = find_box(tree.root.as_ref().unwrap(), item)
        .expect("增量同步后 li 盒")
        .rect
        .height;
    assert!(
        h1 >= 100.0 * 0.84,
        "增量同步后 li 高度应保持 ≥84（::before 被丢会塌成 0），实际 {h1}"
    );
}

#[test]
fn svg_percent_size_in_flex_button_expands_height() {
    // 回归：图标 svg 用百分比尺寸 + viewBox、父级按钮高度 auto 时，
    // 百分比维度不能被 taffy 解析成 0（否则 svg 0×0、按钮塌成 0 高）。
    for (label, svg_attrs, expect_h) in [
        ("width100", "width=\"100%\"", 24.0),
        ("height80", "height=\"80%\"", 19.0),
        ("abs24", "width=\"24\" height=\"24\"", 24.0),
    ] {
        let html = format!(
            "<html><body><button id=\"btn\"><svg id=\"s1\" {} viewBox=\"0 0 24 24\"><use/></svg></button></body></html>",
            svg_attrs
        );
        let css = "html,body{margin:0;padding:0} #btn{width:24px;display:flex;flex-flow:column;align-items:center;justify-content:center}";
        let (document, tree) = layout_html(&html, css, 400.0, 300.0);
        let btn = document.get_element_by_id("btn").unwrap();
        let s1 = document.get_element_by_id("s1").unwrap();
        let root = tree.root.as_ref().unwrap();
        let btn_h = find_box(root, btn).expect("按钮盒").rect.height;
        let svg = find_box(root, s1).expect("svg 盒").rect;
        assert!(
            svg.width > 0.0 && svg.height > 0.0,
            "{label}: svg 不能是 0×0，实际 {}×{}",
            svg.width,
            svg.height
        );
        assert!(
            (btn_h - expect_h).abs() < 1.0,
            "{label}: 按钮高度应 ≈{expect_h}，实际 {btn_h}"
        );
    }
}

#[test]
fn svg_height_percent_with_definite_parent_height() {
    // 搜索框放大镜：svg height="100%" + viewBox，父级 button height:100%、width auto
    // （flex:none 由内容决定），form 高度确定。复刻真实 CSS 层级。
    let (document, tree) = layout_html(
        "<html><body><div id=\"form\"><div id=\"fill\"></div><button id=\"btn\"><svg id=\"s\" height=\"100%\" viewBox=\"0 0 30.239 30.239\"><use/></svg></button></div></body></html>",
        "html,body{margin:0;padding:0} #form{height:28px;display:flex} #fill{flex:auto;min-width:0} #btn{flex:none;height:100%;padding:6px 7px}",
        400.0,
        300.0,
    );
    let btn = document.get_element_by_id("btn").unwrap();
    let s = document.get_element_by_id("s").unwrap();
    let root = tree.root.as_ref().unwrap();
    let btn_rect = find_box(root, btn).expect("按钮盒").rect;
    let svg_rect = find_box(root, s).expect("svg 盒").rect;
    assert!(
        svg_rect.width > 0.0 && svg_rect.height > 0.0,
        "放大镜 svg 不能是 0×0，实际 {}×{}",
        svg_rect.width,
        svg_rect.height
    );
    // 父级按钮由内容撑开（padding 7×2 + svg），不再是 14×40 的塌陷宽度。
    assert!(
        btn_rect.width >= svg_rect.width + 14.0 - 0.5,
        "按钮宽度应含 svg，实际 {}",
        btn_rect.width
    );
}

#[test]
fn input_placeholder_in_flex_container_renders_text_line() {
    // 空值时也应生成灰色 placeholder 文本行。
    let (document, tree) = layout_html(
        "<html><body><div id=\"form\"><input id=\"inp\" placeholder=\"Search for something...\"></div></body></html>",
        "html,body{margin:0;padding:0} #form{display:flex;height:28px} #inp{flex:auto;min-width:0;padding:0 5px}",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().unwrap();
    let inp = document.get_element_by_id("inp").unwrap();
    let inp_box = find_box(root, inp).expect("input 盒");
    let texts: Vec<&str> = inp_box.text_lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(
        texts,
        vec!["Search for something..."],
        "placeholder 文本行应生成，实际 {texts:?}"
    );
}

#[test]
fn input_value_renders_text_and_replaces_placeholder() {
    // `<input value="...">` 应渲染当前值（普通文本色），不再显示 placeholder。
    let (document, tree) = layout_html(
        "<html><body><input id=\"inp\" placeholder=\"Search\" value=\"hello\"></body></html>",
        "html,body{margin:0;padding:0} #inp{font-size:10px;line-height:13px;padding:7px 8px;border:0;color:rgb(9,8,7)}",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().unwrap();
    let inp = document.get_element_by_id("inp").unwrap();
    let inp_box = find_box(root, inp).expect("input 盒");
    let texts: Vec<&str> = inp_box
        .text_lines
        .iter()
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(texts, vec!["hello"], "有值时应渲染值文本而非 placeholder");
    let line = &inp_box.text_lines[0];
    assert_eq!(
        (line.color.r, line.color.g, line.color.b),
        (9, 8, 7),
        "值文本应使用 input 自身 color"
    );
}

#[test]
fn input_value_incremental_update_swaps_placeholder_and_value() {
    // 回归：输入字符只改 value 属性，不改 CSS 样式；增量布局必须重渲染文本行。
    let mut document =
        Document::parse_html("<html><body><input id=\"inp\" placeholder=\"Type\"></body></html>");
    let sheet = parse_stylesheet(
        "html,body{margin:0;padding:0} #inp{font-size:10px;line-height:13px;padding:7px 8px;border:0;color:rgb(1,2,3)}",
    );
    let mut session = LayoutSession::new();
    let inp = document.get_element_by_id("inp").unwrap();
    {
        let tree = session.layout(&document, &[&sheet], 400.0, 300.0, None, None);
        let b = find_box(tree.root.as_ref().unwrap(), inp).expect("首帧 input 盒");
        let texts: Vec<&str> = b.text_lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, vec!["Type"]);
    }
    document.set_attribute(inp, "value", "abc").unwrap();
    {
        let tree = session.layout(&document, &[&sheet], 400.0, 300.0, None, None);
        let b = find_box(tree.root.as_ref().unwrap(), inp).expect("输入后 input 盒");
        let texts: Vec<&str> = b.text_lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, vec!["abc"], "value 变化后应渲染值文本");
    }
    document.set_attribute(inp, "value", "").unwrap();
    {
        let tree = session.layout(&document, &[&sheet], 400.0, 300.0, None, None);
        let b = find_box(tree.root.as_ref().unwrap(), inp).expect("清空后 input 盒");
        let texts: Vec<&str> = b.text_lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, vec!["Type"], "清空后应回退 placeholder");
    }
}

#[test]
fn input_gets_text_intrinsic_height_and_placeholder_centering() {
    // 空值文本 input 没有子节点，不能塌成 padding-only 高度；内容高度应至少
    // 包含 line-height，且 placeholder 在内容盒内垂直居中。
    let (document, tree) = layout_html(
        "<html><body><div id=\"row\"><input id=\"host\" placeholder=\"Host\"></div></body></html>",
        "html,body{margin:0;padding:0} #row{width:200px} #host{font-size:10px;line-height:13px;padding:7px 8px;border:0}",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().unwrap();
    let host = document.get_element_by_id("host").unwrap();
    let host_box = find_box(root, host).expect("input 盒");
    assert!(
        host_box.rect.height >= 26.5,
        "input 高度应包含行高 + padding，实际 {}",
        host_box.rect.height
    );
    let line = host_box.text_lines.first().expect("placeholder 文本行");
    assert!(
        line.top_offset >= 6.5 && line.top_offset <= 20.5,
        "placeholder 应落在 padding 盒内，实际 top={}",
        line.top_offset
    );
}

#[test]
fn stretched_input_placeholder_is_vertically_centered() {
    // flex 行默认 stretch：输入框被父级拉到 50px 时，placeholder 不应仍贴 padding-top。
    let (document, tree) = layout_html(
        "<html><body><div id=\"row\"><input id=\"host\" placeholder=\"Host\"></div></body></html>",
        "html,body{margin:0;padding:0} #row{display:flex;width:200px;height:50px} #host{font-size:10px;line-height:13px;padding:7px 8px;border:0}",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().unwrap();
    let host = document.get_element_by_id("host").unwrap();
    let host_box = find_box(root, host).expect("input 盒");
    assert!(
        (host_box.rect.height - 50.0).abs() < 0.6,
        "flex stretch 应把 input 拉到父级高度，实际 {}",
        host_box.rect.height
    );
    let line = host_box.text_lines.first().expect("placeholder 文本行");
    assert!(
        line.top_offset > 15.0 && line.top_offset < 22.0,
        "placeholder 应垂直居中，实际 top={}",
        line.top_offset
    );
}

#[test]
fn textarea_gets_rows_and_cols_intrinsic_size() {
    let (document, tree) = layout_html(
        "<html><body><textarea id=\"ta\" rows=\"3\" cols=\"10\"></textarea></body></html>",
        "html,body{margin:0;padding:0} #ta{font-size:10px;line-height:13px;border:0}",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().unwrap();
    let ta = document.get_element_by_id("ta").unwrap();
    let ta_box = find_box(root, ta).expect("textarea 盒");
    assert!(
        ta_box.rect.height >= 38.5,
        "textarea 高度应按 rows 计算，实际 {}",
        ta_box.rect.height
    );
    assert!(
        ta_box.rect.width >= 58.5 && ta_box.rect.width <= 61.5,
        "textarea 宽度应按 cols 计算，实际 {}",
        ta_box.rect.width
    );
}

#[test]
fn input_placeholder_uses_placeholder_pseudo_color() {
    // ::placeholder 有独立计算样式；color 优先于 input 自身色。
    let (document, tree) = layout_html(
        "<html><body><div id=\"row\"><input id=\"host\" placeholder=\"Host\"></div></body></html>",
        "html,body{margin:0;padding:0} input::placeholder{color:rgb(1, 2, 3)} #row{width:200px} #host{font-size:10px;line-height:13px;padding:7px 8px;border:0;color:rgb(77,175,124)}",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().unwrap();
    let host = document.get_element_by_id("host").unwrap();
    let host_box = find_box(root, host).expect("input 盒");
    let line = host_box.text_lines.first().expect("placeholder 文本行");
    assert_eq!(line.color.r, 1, "placeholder 应使用 ::placeholder 颜色");
    assert_eq!(line.color.g, 2);
    assert_eq!(line.color.b, 3);
}

#[test]
fn layout_session_rounds_boxes_to_device_pixel_grid() {
    // 盒边缘按设备像素取整，相邻盒共享同一取整边。
    let document = Document::parse_html(
        "<html><body><div id=\"row\"><div id=\"a\">a</div><div id=\"b\">b</div><div id=\"c\">c</div></div></body></html>",
    );
    let sheet = parse_stylesheet(
        "html,body{margin:0;padding:0} #row{display:flex;width:100px;height:10px} #a,#b,#c{flex:1}",
    );
    let mut session = LayoutSession::new();
    session.set_scale(2.0);
    let tree = session.layout(&document, &[&sheet], 100.0, 10.0, None, None);
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    let b = find_box(root, document.get_element_by_id("b").unwrap()).expect("b");
    let c = find_box(root, document.get_element_by_id("c").unwrap()).expect("c");
    // 2x 设备像素：所有边缘坐标 × 2 必须是整数（吸附到 0.5 CSS 网格）。
    for rect in [a.rect, b.rect, c.rect] {
        assert!((rect.x * 2.0).fract().abs() < 1e-3, "x={}", rect.x);
        assert!((rect.width * 2.0).fract().abs() < 1e-3, "w={}", rect.width);
    }
    // 相邻盒边缘对齐（不留缝/不重叠），总宽仍 100。
    assert!((a.rect.x + a.rect.width - b.rect.x).abs() < 1e-3);
    assert!((b.rect.x + b.rect.width - c.rect.x).abs() < 1e-3);
    assert!((c.rect.x + c.rect.width - 100.0).abs() < 1e-3);
}

#[test]
fn taffy_table_percent_columns_and_auto_column_fill_width() {
    // 百分比列宽 + auto 列吃剩余宽度（表头 th 用 width:5%/20% + 无宽度列）。
    let (document, tree) = layout_html(
        "<html><body><div id=\"wrap\"><table id=\"t\"><thead><tr><th id=\"c1\">#</th><th id=\"c2\">name</th><th id=\"c3\">singer</th></tr></thead></table></div></body></html>",
        "html, body { margin: 0; padding: 0; } #wrap { width: 400px; } \n             #t { width: 100%; border-collapse: collapse; border-spacing: 0; } \n             #c1 { width: 5%; } #c3 { width: 20%; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let table = document.get_element_by_id("t").unwrap();
    let c1 = document.get_element_by_id("c1").unwrap();
    let c2 = document.get_element_by_id("c2").unwrap();
    let c3 = document.get_element_by_id("c3").unwrap();
    let table_box = find_box(root, table).expect("table box");
    let c1_box = find_box(root, c1).expect("c1 box");
    let c2_box = find_box(root, c2).expect("c2 box");
    let c3_box = find_box(root, c3).expect("c3 box");
    // 行/行组不生成布局盒：表格直属子盒只有 3 个单元格。
    assert_eq!(table_box.children.len(), 3);
    let close = |a: f32, b: f32| (a - b).abs() < 0.6;
    assert!(
        close(table_box.rect.width, 400.0),
        "table w={}",
        table_box.rect.width
    );
    assert!(close(c1_box.rect.x, 0.0), "c1 x={}", c1_box.rect.x);
    assert!(close(c1_box.rect.width, 20.0), "c1 w={}", c1_box.rect.width);
    assert!(close(c2_box.rect.x, 20.0), "c2 x={}", c2_box.rect.x);
    assert!(
        close(c2_box.rect.width, 300.0),
        "c2 w={}",
        c2_box.rect.width
    );
    assert!(close(c3_box.rect.x, 320.0), "c3 x={}", c3_box.rect.x);
    assert!(close(c3_box.rect.width, 80.0), "c3 w={}", c3_box.rect.width);
}

#[test]
fn taffy_table_rowspan_and_colspan_place_cells_in_grid() {
    let (document, tree) = layout_html(
        "<html><body><table id=\"t\"><tbody>\n             <tr><td id=\"a\" rowspan=\"2\" style=\"width:100px\">a</td><td id=\"b\">b</td></tr>\n             <tr><td id=\"c\">c</td></tr></tbody></table></body></html>",
        "html, body { margin: 0; padding: 0; } #t { width: 300px; border-collapse: collapse; border-spacing: 0; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let table = document.get_element_by_id("t").unwrap();
    let a = document.get_element_by_id("a").unwrap();
    let b = document.get_element_by_id("b").unwrap();
    let c = document.get_element_by_id("c").unwrap();
    let table_box = find_box(root, table).expect("table box");
    let a = find_box(root, a).expect("a box");
    let b = find_box(root, b).expect("b box");
    let c = find_box(root, c).expect("c box");
    let close = |x: f32, y: f32| (x - y).abs() < 0.6;
    assert_eq!(table_box.children.len(), 3);
    assert!(close(a.rect.x, 0.0), "a x={}", a.rect.x);
    assert!(close(a.rect.width, 100.0), "a w={}", a.rect.width);
    assert!(close(b.rect.x, 100.0), "b x={}", b.rect.x);
    assert!(close(b.rect.width, 200.0), "b w={}", b.rect.width);
    // 第二行的 c 应跳过被 rowspan 占用的第 0 列，落在 b 所在列。
    assert!(
        close(c.rect.x, b.rect.x),
        "c x={} b x={}",
        c.rect.x,
        b.rect.x
    );
    assert!(
        (c.rect.y - (b.rect.y + b.rect.height)).abs() < 0.6,
        "c y={} b bottom={}",
        c.rect.y,
        b.rect.y + b.rect.height
    );
    // 跨两行的 a 高度应覆盖两行。
    assert!(
        a.rect.height >= b.rect.height + c.rect.height - 0.6,
        "a h={}",
        a.rect.height
    );
}

#[test]
fn taffy_table_colspan_spans_multiple_columns() {
    let (document, tree) = layout_html(
        "<html><body><table id=\"t\"><tbody>\n             <tr><td id=\"a\">a</td><td id=\"b\">b</td></tr>\n             <tr><td id=\"wide\" colspan=\"2\">wide</td></tr></tbody></table></body></html>",
        "html, body { margin: 0; padding: 0; } #t { width: 300px; border-collapse: collapse; border-spacing: 0; } #a { width: 100px; } #b { width: 50px; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    let b = find_box(root, document.get_element_by_id("b").unwrap()).expect("b");
    let wide = find_box(root, document.get_element_by_id("wide").unwrap()).expect("wide");
    assert!((a.rect.width - 100.0).abs() < 0.6, "a w={}", a.rect.width);
    assert!((b.rect.x - 100.0).abs() < 0.6, "b x={}", b.rect.x);
    assert!((wide.rect.x - 0.0).abs() < 0.6, "wide x={}", wide.rect.x);
    assert!(wide.rect.width >= 149.0, "wide w={}", wide.rect.width);
    assert!(wide.rect.y > a.rect.y);
}

#[test]
fn taffy_table_separate_border_spacing_adds_edge_and_cell_gaps() {
    let (document, tree) = layout_html(
        "<html><body><table id=\"t\"><tbody>\n             <tr><td id=\"a\">a</td><td id=\"b\">b</td></tr>\n             <tr><td id=\"c\">c</td><td id=\"d\">d</td></tr></tbody></table></body></html>",
        "html, body { margin: 0; padding: 0; } #t { width: 200px; border-collapse: separate; border-spacing: 10px 5px; } #a { width: 50px; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    let b = find_box(root, document.get_element_by_id("b").unwrap()).expect("b");
    let c = find_box(root, document.get_element_by_id("c").unwrap()).expect("c");
    let close = |x: f32, y: f32| (x - y).abs() < 0.6;
    // 外围 spacing 加成表格 padding：首单元格距表边 10/5。
    assert!(close(a.rect.x, 10.0), "a x={}", a.rect.x);
    assert!(close(a.rect.y, 5.0), "a y={}", a.rect.y);
    assert!(close(a.rect.width, 50.0), "a w={}", a.rect.width);
    // 列间 spacing 10。
    assert!(
        close(b.rect.x, a.rect.x + a.rect.width + 10.0),
        "b x={}",
        b.rect.x
    );
    // 行间 spacing 5。
    assert!(close(c.rect.x, 10.0), "c x={}", c.rect.x);
    assert!(
        close(c.rect.y, a.rect.y + a.rect.height + 5.0),
        "c y={}",
        c.rect.y
    );
}

#[test]
fn taffy_table_orders_header_body_footer_rows() {
    let (document, tree) = layout_html(
        "<html><body><table id=\"t\"><tfoot><tr><td id=\"foot\">f</td></tr></tfoot>\n             <tbody><tr><td id=\"body\">b</td></tr></tbody>\n             <thead><tr><td id=\"head\">h</td></tr></thead></table></body></html>",
        "html, body { margin: 0; padding: 0; } #t { width: 200px; border-collapse: collapse; border-spacing: 0; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let table = document.get_element_by_id("t").unwrap();
    let head = document.get_element_by_id("head").unwrap();
    let body = document.get_element_by_id("body").unwrap();
    let foot = document.get_element_by_id("foot").unwrap();
    let table_box = find_box(root, table).expect("table");
    let head_box = find_box(root, head).expect("head");
    let body_box = find_box(root, body).expect("body");
    let foot_box = find_box(root, foot).expect("foot");
    let order: Vec<NodeId> = table_box.children.iter().map(|child| child.node).collect();
    assert_eq!(order, vec![head, body, foot]);
    assert!(head_box.rect.y < body_box.rect.y);
    assert!(body_box.rect.y < foot_box.rect.y);
}

#[test]
fn taffy_table_incremental_update_rebuilds_layout() {
    let mut document = Document::parse_html(
        "<html><body><table id=\"t\"><tr><td id=\"a\" style=\"width:50px\">a</td><td id=\"b\">b</td></tr></table></body></html>",
    );
    let sheet = parse_stylesheet(
        "html, body { margin: 0; padding: 0; } #t { width: 200px; border-collapse: collapse; border-spacing: 0; }",
    );
    let mut session = LayoutSession::new();
    let tree = session.layout(&document, &[&sheet], 400.0, 300.0, None, None);
    let a = document.get_element_by_id("a").unwrap();
    let b = document.get_element_by_id("b").unwrap();
    let root = tree.root.as_ref().expect("root");
    assert!((find_box(root, a).unwrap().rect.width - 50.0).abs() < 0.6);
    assert!((find_box(root, b).unwrap().rect.x - 50.0).abs() < 0.6);

    // 修改首行单元格宽度：存在表格时回退全量重建，必须反映新列宽。
    document.set_attribute(a, "style", "width: 80px").unwrap();
    let after = session
        .layout(&document, &[&sheet], 400.0, 300.0, None, None)
        .clone();
    let full = layout_document(&document, &[&sheet], 400.0, 300.0, None, None);
    let after_root = after.root.as_ref().expect("after root");
    let full_root = full.root.as_ref().expect("full root");
    let after_a = find_box(after_root, a).unwrap();
    let after_b = find_box(after_root, b).unwrap();
    assert_eq!(after_a.rect, find_box(full_root, a).unwrap().rect);
    assert_eq!(after_b.rect, find_box(full_root, b).unwrap().rect);
    assert!(
        (after_a.rect.width - 80.0).abs() < 0.6,
        "a w={}",
        after_a.rect.width
    );
    assert!(
        (after_b.rect.x - 80.0).abs() < 0.6,
        "b x={}",
        after_b.rect.x
    );
}

#[test]
fn taffy_list_item_generates_marker_lines() {
    // display:list-item 按 list-style-type 生成标记；outside 标记在边框盒外左侧。
    let (document, tree) = layout_html(
        "<html><body><ul id=\"u\"><li id=\"a\">a</li><li id=\"b\">b</li></ul></body></html>",
        "html, body { margin: 0; padding: 0; } #u { list-style: decimal; } #a, #b { padding-left: 12px; }",
        200.0,
        200.0,
    );
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    let b = find_box(root, document.get_element_by_id("b").unwrap()).expect("b");
    let a_marker: Vec<&str> = a.text_lines.iter().map(|l| l.text.as_str()).collect();
    let b_marker: Vec<&str> = b.text_lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(a_marker, vec!["1. "]);
    assert_eq!(b_marker, vec!["2. "]);
    assert!(
        a.text_lines[0].indent_offset < 0.0,
        "outside 标记应在边框盒外左侧，indent={}",
        a.text_lines[0].indent_offset
    );
}

#[test]
fn taffy_list_style_none_has_no_marker() {
    let (document, tree) = layout_html(
        "<html><body><ul id=\"u\"><li id=\"a\">a</li></ul></body></html>",
        "html, body { margin: 0; padding: 0; } #u { list-style: none; }",
        200.0,
        200.0,
    );
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    assert!(a.text_lines.is_empty(), "list-style:none 不应生成标记");
}

#[test]
fn taffy_css_order_sorts_flex_children_stably() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"row\"><div id=\"a\" style=\"width:20px;height:10px;order:2\"></div><div id=\"b\" style=\"width:30px;height:10px;order:1\"></div><div id=\"c\" style=\"width:40px;height:10px;order:1\"></div></div></body></html>",
        "html, body { margin: 0; padding: 0; } #row { display: flex; width: 300px; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let row = find_box(root, document.get_element_by_id("row").unwrap()).expect("row");
    let order: Vec<&str> = row
        .children
        .iter()
        .filter_map(|child| document.get_attribute(child.node, "id"))
        .collect();
    assert_eq!(
        order,
        vec!["b", "c", "a"],
        "order 排序应稳定：相同 order 保持 DOM 顺序"
    );
    let x_of = |id: &str| {
        let node = document.get_element_by_id(id).unwrap();
        find_box(root, node).expect(id).rect.x
    };
    assert!((x_of("b") - 0.0).abs() < 0.6, "b x={}", x_of("b"));
    assert!((x_of("c") - 30.0).abs() < 0.6, "c x={}", x_of("c"));
    assert!((x_of("a") - 70.0).abs() < 0.6, "a x={}", x_of("a"));
}

#[test]
fn taffy_select_lays_out_only_selected_option() {
    let (document, tree) = layout_html(
        "<html><body><select id=\"s1\"><option id=\"o1\">one</option><option id=\"o2\" selected>two</option><option id=\"o3\">three</option></select><select id=\"s2\"><option id=\"p1\">a</option><option id=\"p2\">b</option></select></body></html>",
        "html, body { margin: 0; padding: 0; } #s1, #s2 { display: block; width: 120px; height: 30px; } option { display: block; width: 100px; height: 8px; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    assert!(
        find_box(root, document.get_element_by_id("o2").unwrap()).is_some(),
        "selected option 应被布局"
    );
    assert!(
        find_box(root, document.get_element_by_id("o1").unwrap()).is_none(),
        "未选中的 option 不应布局"
    );
    assert!(find_box(root, document.get_element_by_id("o3").unwrap()).is_none());
    assert!(
        find_box(root, document.get_element_by_id("p1").unwrap()).is_some(),
        "无 selected 时应布局第一个 option"
    );
    assert!(find_box(root, document.get_element_by_id("p2").unwrap()).is_none());
}

#[test]
fn taffy_list_item_honors_ol_start() {
    let (document, tree) = layout_html(
        "<html><body><ol id=\"o\" start=\"5\"><li id=\"a\">a</li><li id=\"b\">b</li></ol></body></html>",
        "html, body { margin: 0; padding: 0; } #o { list-style: decimal; }",
        200.0,
        200.0,
    );
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    let b = find_box(root, document.get_element_by_id("b").unwrap()).expect("b");
    let a_marker: Vec<&str> = a.text_lines.iter().map(|l| l.text.as_str()).collect();
    let b_marker: Vec<&str> = b.text_lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(a_marker, vec!["5. "]);
    assert_eq!(b_marker, vec!["6. "]);
}

#[test]
fn paint_order_negative_z_before_flow_and_positive_after() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"p\"><div id=\"neg\" style=\"position: relative; z-index: -1; width: 10px; height: 10px\"></div><div id=\"flow\" style=\"width: 10px; height: 10px\"></div><div id=\"pos\" style=\"position: relative; z-index: 1; width: 10px; height: 10px\"></div></div></body></html>",
        "html, body { margin: 0; padding: 0; } #p { position: relative; width: 100px; height: 30px; }",
        200.0,
        200.0,
    );
    let root = tree.root.as_ref().expect("root");
    fn walk(document: &Document, b: &LayoutBox, out: &mut Vec<String>) {
        if let Some(id) = document.get_attribute(b.node, "id") {
            out.push(id.to_owned());
        }
        for c in &b.children {
            walk(document, c, out);
        }
    }
    let mut ids = Vec::new();
    walk(&document, root, &mut ids);
    let neg = ids.iter().position(|id| id == "neg").expect("neg");
    let flow = ids.iter().position(|id| id == "flow").expect("flow");
    let pos = ids.iter().position(|id| id == "pos").expect("pos");
    assert!(
        neg < flow && flow < pos,
        "绘制顺序应为 neg→flow→pos，实际 {ids:?}"
    );
}

#[test]
fn taffy_alignment_mapping_covers_all_keywords() {
    for (value, expected) in [
        (AlignItems::FlexStart, TaffyAlignItems::FLEX_START),
        (AlignItems::FlexEnd, TaffyAlignItems::FLEX_END),
        (AlignItems::Center, TaffyAlignItems::CENTER),
        (AlignItems::Stretch, TaffyAlignItems::STRETCH),
        (AlignItems::Baseline, TaffyAlignItems::BASELINE),
        (AlignItems::Start, TaffyAlignItems::START),
        (AlignItems::End, TaffyAlignItems::END),
    ] {
        assert_eq!(to_taffy_align_items(value), expected);
    }
    for (value, expected) in [
        (JustifyContent::FlexStart, TaffyJustifyContent::FLEX_START),
        (JustifyContent::FlexEnd, TaffyJustifyContent::FLEX_END),
        (JustifyContent::Center, TaffyJustifyContent::CENTER),
        (
            JustifyContent::SpaceBetween,
            TaffyJustifyContent::SPACE_BETWEEN,
        ),
        (
            JustifyContent::SpaceAround,
            TaffyJustifyContent::SPACE_AROUND,
        ),
        (
            JustifyContent::SpaceEvenly,
            TaffyJustifyContent::SPACE_EVENLY,
        ),
        (JustifyContent::Start, TaffyJustifyContent::START),
        (JustifyContent::End, TaffyJustifyContent::END),
        (JustifyContent::Stretch, TaffyJustifyContent::STRETCH),
    ] {
        assert_eq!(to_taffy_justify_content(value), expected);
        assert_eq!(to_taffy_align_content(value), expected);
    }
}

#[test]
fn grid_columns_split_available_width() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"grid\"><div id=\"a\">A</div><div id=\"b\">B</div></div></body></html>",
        "html, body { margin: 0; padding: 0; } #grid { display: grid; grid-template-columns: 1fr 1fr; width: 200px; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let grid = find_box(root, document.get_element_by_id("grid").unwrap()).expect("grid");
    assert!(
        (grid.rect.width - 200.0).abs() <= 1.0,
        "grid width = {}",
        grid.rect.width
    );
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    let b = find_box(root, document.get_element_by_id("b").unwrap()).expect("b");
    assert!(
        (a.rect.width - 100.0).abs() <= 1.0,
        "a width = {}",
        a.rect.width
    );
    assert!(
        (b.rect.width - 100.0).abs() <= 1.0,
        "b width = {}",
        b.rect.width
    );
    assert!((a.rect.x - grid.rect.x).abs() <= 1.0);
    assert!(
        (b.rect.x - (a.rect.x + 100.0)).abs() <= 1.0,
        "b.x = {}",
        b.rect.x
    );
}

#[test]
fn absolute_inset_positions_child_from_parent_padding_box() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"host\"><div id=\"child\">X</div></div></body></html>",
        "html, body { margin: 0; padding: 0; } #host { position: relative; width: 200px; height: 100px; } #child { position: absolute; right: 10px; bottom: 10px; width: 20px; height: 20px; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let host = find_box(root, document.get_element_by_id("host").unwrap()).expect("host");
    let child = find_box(root, document.get_element_by_id("child").unwrap()).expect("child");
    assert!((child.rect.width - 20.0).abs() <= 0.01);
    assert!((child.rect.height - 20.0).abs() <= 0.01);
    assert!(
        (child.rect.x - (host.rect.x + 200.0 - 10.0 - 20.0)).abs() <= 1.0,
        "child.x = {} host.x = {}",
        child.rect.x,
        host.rect.x
    );
    assert!(
        (child.rect.y - (host.rect.y + 100.0 - 10.0 - 20.0)).abs() <= 1.0,
        "child.y = {} host.y = {}",
        child.rect.y,
        host.rect.y
    );
}

#[test]
fn fixed_child_is_positioned_against_viewport() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"floating\">X</div></body></html>",
        "html, body { margin: 0; padding: 0; } #floating { position: fixed; right: 16px; bottom: 24px; width: 40px; height: 30px; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let floating =
        find_box(root, document.get_element_by_id("floating").unwrap()).expect("floating");
    assert!(
        (floating.rect.x - (400.0 - 16.0 - 40.0)).abs() <= 1.0,
        "x = {}",
        floating.rect.x
    );
    assert!(
        (floating.rect.y - (300.0 - 24.0 - 30.0)).abs() <= 1.0,
        "y = {}",
        floating.rect.y
    );
}

#[test]
fn transformed_static_ancestor_contains_absolute_child() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"host\"><div id=\"child\">X</div></div></body></html>",
        "html, body { margin: 0; padding: 0; } #host { width: 200px; height: 100px; transform: translateX(30px); } #child { position: absolute; right: 10px; bottom: 10px; width: 20px; height: 20px; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let host = find_box(root, document.get_element_by_id("host").unwrap()).expect("host");
    let child = find_box(root, document.get_element_by_id("child").unwrap()).expect("child");
    assert!(
        ((child.rect.x - host.rect.x) - 170.0).abs() <= 1.0,
        "child.x={} host.x={}",
        child.rect.x,
        host.rect.x
    );
    assert!(
        ((child.rect.y - host.rect.y) - 70.0).abs() <= 1.0,
        "child.y={} host.y={}",
        child.rect.y,
        host.rect.y
    );
}

#[test]
fn transformed_ancestor_contains_fixed_child() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"host\"><div id=\"fixed\">X</div></div></body></html>",
        "html, body { margin: 0; padding: 0; } #host { width: 200px; height: 100px; transform: translateX(30px); } #fixed { position: fixed; right: 10px; bottom: 10px; width: 20px; height: 20px; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let host = find_box(root, document.get_element_by_id("host").unwrap()).expect("host");
    let fixed = find_box(root, document.get_element_by_id("fixed").unwrap()).expect("fixed");
    assert!(
        ((fixed.rect.x - host.rect.x) - 170.0).abs() <= 1.0,
        "fixed.x={} host.x={}",
        fixed.rect.x,
        host.rect.x
    );
    assert!(
        ((fixed.rect.y - host.rect.y) - 70.0).abs() <= 1.0,
        "fixed.y={} host.y={}",
        fixed.rect.y,
        host.rect.y
    );
}

#[test]
fn filter_ancestor_contains_fixed_child() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"host\"><div id=\"fixed\">X</div></div></body></html>",
        "html, body { margin: 0; padding: 0; } #host { width: 200px; height: 100px; filter: blur(1px); } #fixed { position: fixed; left: 10px; top: 10px; width: 20px; height: 20px; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let host = find_box(root, document.get_element_by_id("host").unwrap()).expect("host");
    let fixed = find_box(root, document.get_element_by_id("fixed").unwrap()).expect("fixed");
    assert!(
        ((fixed.rect.x - host.rect.x) - 10.0).abs() <= 1.0,
        "fixed.x={} host.x={}",
        fixed.rect.x,
        host.rect.x
    );
    assert!(
        ((fixed.rect.y - host.rect.y) - 10.0).abs() <= 1.0,
        "fixed.y={} host.y={}",
        fixed.rect.y,
        host.rect.y
    );
}

#[test]
fn direction_rtl_reverses_flex_row() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"row\"><div id=\"a\"></div><div id=\"b\"></div></div></body></html>",
        "html, body { margin: 0; padding: 0; } #row { display: flex; direction: rtl; width: 200px; height: 20px; } #a, #b { width: 40px; height: 10px; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    let b = find_box(root, document.get_element_by_id("b").unwrap()).expect("b");
    assert!(
        a.rect.x > b.rect.x,
        "RTL flex row 应反向放置: a.x={} b.x={}",
        a.rect.x,
        b.rect.x
    );
}

#[test]
fn float_and_clear_affect_block_layout() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"row\"><div id=\"a\"></div><div id=\"b\"></div><div id=\"c\"></div></div></body></html>",
        "html, body { margin: 0; padding: 0; } #row { width: 200px; } #a { float: right; width: 50px; height: 20px; } #b { width: 30px; height: 10px; } #c { clear: right; width: 30px; height: 10px; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let row = find_box(root, document.get_element_by_id("row").unwrap()).expect("row");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    let c = find_box(root, document.get_element_by_id("c").unwrap()).expect("c");
    assert!(
        (a.rect.x + a.rect.width - (row.rect.x + row.rect.width)).abs() <= 1.0,
        "right float 应贴右侧: a.right={} row.right={}",
        a.rect.x + a.rect.width,
        row.rect.x + row.rect.width
    );
    assert!(
        c.rect.y >= a.rect.y + a.rect.height - 1.0,
        "clear:right 应移到 float 下方: c.y={} a.bottom={}",
        c.rect.y,
        a.rect.y + a.rect.height
    );
}

#[test]
fn maps_direction_contain_float_clear_to_taffy() {
    let mut style = ComputedStyle::initial();
    style.direction = Direction::Rtl;
    style.contain_layout = true;
    style.contain_paint = true;
    style.float = Float::Right;
    style.clear = Clear::Both;
    let taffy = map_style(&style, (800.0, 600.0));
    assert_eq!(taffy.direction, taffy::style::Direction::Rtl);
    assert_eq!(taffy.float, taffy::style::Float::Right);
    assert_eq!(taffy.clear, taffy::style::Clear::Both);
    assert_eq!(
        taffy.contain,
        taffy::style::Contain::LAYOUT | taffy::style::Contain::PAINT
    );
}

#[test]
fn maps_grid_line_names_and_template_areas() {
    let mut style = ComputedStyle::initial();
    style.display = Display::Grid;
    style.grid_template_columns = Some("[start] 1fr [mid] 1fr [end]".to_owned());
    style.grid_template_rows = Some("[top] auto [bottom]".to_owned());
    style.grid_template_areas = Some("\"head head\" \"nav main\"".to_owned());
    let taffy = map_style(&style, (800.0, 600.0));
    assert_eq!(
        taffy.grid_template_column_names,
        vec![
            vec!["start".to_owned()],
            vec!["mid".to_owned()],
            vec!["end".to_owned()]
        ]
    );
    assert_eq!(
        taffy.grid_template_row_names,
        vec![vec!["top".to_owned()], vec!["bottom".to_owned()]]
    );
    let areas = taffy.grid_template_areas.expect("areas");
    assert_eq!((areas.row_count, areas.column_count), (2, 2));
    let head = areas
        .areas
        .iter()
        .find(|area| area.name == "head")
        .expect("head");
    assert_eq!(
        (
            head.row_start,
            head.row_end,
            head.column_start,
            head.column_end
        ),
        (1, 2, 1, 3)
    );
    let main = areas
        .areas
        .iter()
        .find(|area| area.name == "main")
        .expect("main");
    assert_eq!(
        (
            main.row_start,
            main.row_end,
            main.column_start,
            main.column_end
        ),
        (2, 3, 2, 3)
    );
}

#[test]
fn flex_row_gap_and_justify_center() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"row\"><div id=\"a\"></div><div id=\"b\"></div></div></body></html>",
        "html, body { margin: 0; padding: 0; } #row { display: flex; justify-content: center; gap: 10px; width: 200px; height: 50px; } #a, #b { width: 40px; height: 20px; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let row = find_box(root, document.get_element_by_id("row").unwrap()).expect("row");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    let b = find_box(root, document.get_element_by_id("b").unwrap()).expect("b");
    // used = 40 + 10 + 40 = 90; free = 110; start offset = 55。
    assert!(
        (a.rect.x - (row.rect.x + 55.0)).abs() <= 1.0,
        "a.x = {}",
        a.rect.x
    );
    assert!(
        (b.rect.x - (a.rect.x + 50.0)).abs() <= 1.0,
        "b.x = {}",
        b.rect.x
    );
}

#[test]
fn translate_shifts_box_and_children_while_visibility_marks_hidden() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"parent\"><div id=\"child\">X</div><div id=\"hidden\"></div></div></body></html>",
        "html, body { margin: 0; padding: 0; } #parent { width: 100px; height: 40px; } #child { width: 100px; transform: translateX(-50%); } #hidden { visibility: hidden; width: 10px; height: 10px; }",
        200.0,
        100.0,
    );
    let root = tree.root.as_ref().expect("root");
    let child = find_box(root, document.get_element_by_id("child").unwrap()).expect("child");
    assert!((child.rect.width - 100.0).abs() <= 1.0);
    assert!(
        (child.rect.x + 50.0).abs() <= 1.0,
        "child.x = {}",
        child.rect.x
    );
    let hidden = find_box(root, document.get_element_by_id("hidden").unwrap()).expect("hidden");
    assert!(!hidden.visible, "visibility: hidden 应标记 visible=false");
}

#[test]
fn min_max_clamp_dimensions_and_border_resolve() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"wide\"><div id=\"a\"></div></div><div id=\"narrow\"><div id=\"b\"></div></div><div id=\"vw\"></div><div id=\"clamp\"></div><div id=\"bordered\"></div></body></html>",
        "html, body { margin: 0; padding: 0; } #wide { width: 800px; } #narrow { width: 300px; } #a, #b { width: min(100%, 460px); height: 10px; } #vw { width: min(420px, calc(100vw - 120px)); height: 10px; } #clamp { width: clamp(30px, 3.2vw, 46px); height: 10px; } #bordered { width: 50px; height: 20px; border: 2px solid rgb(255, 0, 0); }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let find = |id: &str| find_box(root, document.get_element_by_id(id).unwrap()).expect(id);
    let a = find("a");
    let b = find("b");
    let vw = find("vw");
    let clamp = find("clamp");
    let bordered = find("bordered");
    assert!((a.rect.width - 460.0).abs() <= 1.0, "a = {}", a.rect.width);
    assert!((b.rect.width - 300.0).abs() <= 1.0, "b = {}", b.rect.width);
    assert!(
        (vw.rect.width - 280.0).abs() <= 1.0,
        "vw = {}",
        vw.rect.width
    );
    assert!(
        (clamp.rect.width - 30.0).abs() <= 1.0,
        "clamp = {}",
        clamp.rect.width
    );
    assert_eq!(bordered.border[0].width, 2.0);
    assert_eq!(bordered.border[1].width, 2.0);
    assert_eq!(
        bordered.border[0].color,
        crate::services::stylo::Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255
        }
    );
}

#[test]
fn text_leaf_is_measured_and_shaped() {
    let mut engine = TextEngine::new();
    let font = engine
        .load_font_file(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/fonts/JetBrainsMono-Regular.ttf"),
        )
        .expect("load test font");
    let document = Document::parse_html(
        "<html><body><div id=\"text\" style=\"font-size: 20px\">Hello</div></body></html>",
    );
    let sheet = parse_stylesheet("html, body { margin: 0; padding: 0; } #text { width: 120px; }");
    let tree = layout_document(
        &document,
        &[&sheet],
        200.0,
        100.0,
        Some(&engine),
        Some(font),
    );
    let root = tree.root.as_ref().expect("root");
    let text = find_box(root, document.get_element_by_id("text").unwrap()).expect("text");
    assert!(
        (text.rect.width - 120.0).abs() <= 1.0,
        "width = {}",
        text.rect.width
    );
    assert!(text.rect.height > 0.0, "text height = {}", text.rect.height);
    // 文本子节点应产出字形行。
    let text_child = text.children.first().expect("text child");
    assert!(!text_child.text_lines.is_empty(), "text child has lines");
    assert!(
        text_child.text_lines[0]
            .glyphs
            .iter()
            .any(|glyph| glyph.x_advance > 0.0)
    );
}

#[test]
fn taffy_text_align_centers_text_child() {
    let mut engine = TextEngine::new();
    let font = engine
        .load_font_file(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/fonts/JetBrainsMono-Regular.ttf"),
        )
        .expect("load test font");
    let document = Document::parse_html(
        "<html><body><div id=\"text\" style=\"font-size: 20px; text-align: center\">Hi</div></body></html>",
    );
    let sheet = parse_stylesheet("html, body { margin: 0; padding: 0; } #text { width: 200px; }");
    let tree = layout_document(
        &document,
        &[&sheet],
        400.0,
        200.0,
        Some(&engine),
        Some(font),
    );
    let root = tree.root.as_ref().expect("root");
    let text = find_box(root, document.get_element_by_id("text").unwrap()).expect("text");
    let child = text.children.first().expect("text child");
    let expected = (200.0 - child.rect.width) / 2.0;
    assert!(
        (child.rect.x - expected).abs() <= 1.0,
        "child.x = {} width = {} expected {}",
        child.rect.x,
        child.rect.width,
        expected
    );
}

#[test]
fn taffy_aspect_ratio_derives_height() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"a\"></div></body></html>",
        "html, body { margin: 0; padding: 0; } #a { width: 200px; aspect-ratio: 2 / 1; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    assert!(
        (a.rect.width - 200.0).abs() <= 1.0,
        "width={}",
        a.rect.width
    );
    assert!(
        (a.rect.height - 100.0).abs() <= 1.0,
        "height={}",
        a.rect.height
    );
}

#[test]
fn taffy_box_sizing_border_box_includes_padding() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"a\"></div></body></html>",
        "html, body { margin: 0; padding: 0; } #a { width: 100px; height: 40px; padding: 10px; box-sizing: border-box; }",
        400.0,
        300.0,
    );
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    assert!(
        (a.rect.width - 100.0).abs() <= 1.0,
        "width={}",
        a.rect.width
    );
    assert!(
        (a.rect.height - 40.0).abs() <= 1.0,
        "height={}",
        a.rect.height
    );
    assert!(
        (a.content_rect.width - 80.0).abs() <= 1.0,
        "content width={}",
        a.content_rect.width
    );
}

#[test]
fn taffy_children_paint_order_follows_z_index() {
    // `z-index != 0` 的定位子盒是层叠上下文根，提升到最近层叠上下文根并按 z 升序。
    let (document, tree) = layout_html(
        "<html><body><div id=\"parent\"><div id=\"high\" style=\"position: relative; z-index: 10; width: 10px; height: 10px\"></div><div id=\"low\" style=\"position: relative; z-index: 1; width: 10px; height: 10px\"></div></div></body></html>",
        "html, body { margin: 0; padding: 0; }",
        200.0,
        200.0,
    );
    let root = tree.root.as_ref().expect("root");
    let parent = find_box(root, document.get_element_by_id("parent").unwrap()).expect("parent");
    // 定位 + z-index 的子盒已提升出静态父盒。
    assert!(parent.children.is_empty(), "z-index 子盒应提升出静态父盒");
    let mut ids: Vec<String> = Vec::new();
    fn walk(document: &Document, b: &LayoutBox, out: &mut Vec<String>) {
        if let Some(id) = document.get_attribute(b.node, "id") {
            out.push(id.to_owned());
        }
        for c in &b.children {
            walk(document, c, out);
        }
    }
    walk(&document, root, &mut ids);
    let low = ids.iter().position(|id| id == "low").expect("low");
    let high = ids.iter().position(|id| id == "high").expect("high");
    assert!(low < high, "z=1 应先于 z=10 绘制，实际 {ids:?}");
}

#[test]
fn paint_order_ignores_z_index_on_static_and_hoists_positioned() {
    // 静态非 flex/grid 子项的 z-index 不建层叠上下文；定位后代提升到最近层根，
    // 按定位层级 2 排在文档流之后。
    let (document, tree) = layout_html(
        "<html><body><div id=\"p\"><div id=\"a\" style=\"z-index: 10\">a</div><div id=\"b\">b</div><div id=\"abs\" style=\"position: absolute; left: 0; top: 0\">x</div></div></body></html>",
        "html, body { margin: 0; padding: 0; } #p { position: relative; width: 100px; height: 20px; } #a, #b { width: 50px; height: 10px; } #abs { width: 5px; height: 5px; }",
        200.0,
        200.0,
    );
    let root = tree.root.as_ref().expect("root");
    let p = find_box(root, document.get_element_by_id("p").unwrap()).expect("p");
    let ids: Vec<&str> = p
        .children
        .iter()
        .filter_map(|c| document.get_attribute(c.node, "id"))
        .collect();
    // 静态 z-index 不生效（仍按树序 a→b）；定位 abs 在层根 p 内以层级 2 排在流内容后。
    assert_eq!(ids, vec!["a", "b", "abs"]);
}

#[test]
fn taffy_text_indent_shifts_first_text_line() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"a\">hello</div></body></html>",
        "html, body { margin: 0; padding: 0; } #a { font-size: 20px; text-indent: 0.12em; }",
        400.0,
        200.0,
    );
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    let child = a.children.first().expect("text child");
    assert!(!child.text_lines.is_empty());
    assert!(
        (child.text_lines[0].indent_offset - 2.4).abs() < 0.01,
        "indent_offset={}",
        child.text_lines[0].indent_offset
    );
}
#[test]
fn inline_text_and_inline_element_share_a_line() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"a\">hello <strong id=\"s\">world</strong> tail</div></body></html>",
        "html, body { margin: 0; padding: 0; } #a { font-size: 16px; width: 400px; }",
        400.0,
        200.0,
    );
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    assert_eq!(
        a.children.len(),
        3,
        "children: {:?}",
        a.children.iter().map(|c| c.node).collect::<Vec<_>>()
    );
    let lead = &a.children[0];
    let strong = find_box(root, document.get_element_by_id("s").unwrap()).expect("strong");
    let tail = &a.children[2];
    // 同一行：三个盒顶边一致、水平依次排列。
    assert!(
        (lead.rect.y - strong.rect.y).abs() < 0.01,
        "lead.y={} strong.y={}",
        lead.rect.y,
        strong.rect.y
    );
    assert!((tail.rect.y - strong.rect.y).abs() < 0.01);
    assert!(lead.rect.x < strong.rect.x);
    assert!(lead.rect.x + lead.rect.width <= strong.rect.x + 0.01);
    assert!(strong.rect.x + strong.rect.width <= tail.rect.x + 0.01);
    assert!(strong.rect.width > 0.0 && strong.rect.height > 0.0);
    assert_eq!(strong.children.len(), 1, "strong 内文本子盒");
}

#[test]
fn inline_br_starts_a_new_line() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"a\">one<br>two</div></body></html>",
        "html, body { margin: 0; padding: 0; } #a { font-size: 16px; width: 200px; }",
        300.0,
        200.0,
    );
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    assert_eq!(a.children.len(), 2);
    let first = &a.children[0];
    let second = &a.children[1];
    assert!(
        second.rect.y >= first.rect.y + first.rect.height - 0.01,
        "first.y={} h={} second.y={}",
        first.rect.y,
        first.rect.height,
        second.rect.y
    );
}

#[test]
fn inline_replaced_svg_gets_intrinsic_size_on_text_line() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"a\">x<svg id=\"i\" width=\"20\" height=\"10\"></svg>y</div></body></html>",
        "html, body { margin: 0; padding: 0; } #a { font-size: 16px; width: 200px; }",
        300.0,
        200.0,
    );
    let root = tree.root.as_ref().expect("root");
    let svg = find_box(root, document.get_element_by_id("i").unwrap()).expect("svg");
    assert!(
        (svg.rect.width - 20.0).abs() < 0.01,
        "svg width={}",
        svg.rect.width
    );
    assert!(
        (svg.rect.height - 10.0).abs() < 0.01,
        "svg height={}",
        svg.rect.height
    );
    assert!(svg.svg.is_some());
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    let text_boxes: Vec<&LayoutBox> = a
        .children
        .iter()
        .filter(|c| c.text_lines.len() == 1 && c.text.is_some())
        .collect();
    assert!(text_boxes.len() >= 2, "x 与 y 两个文本盒");
    // svg 与同一行的文本盒垂直范围重叠。
    let x_box = text_boxes[0];
    assert!(
        svg.rect.y < x_box.rect.y + x_box.rect.height
            && svg.rect.y + svg.rect.height > x_box.rect.y,
        "svg.y={} text.y={} text.h={}",
        svg.rect.y,
        x_box.rect.y,
        x_box.rect.height
    );
}

#[test]
fn inline_cjk_wraps_without_spaces() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"a\">中文测试文本很长需要折行展示</div></body></html>",
        "html, body { margin: 0; padding: 0; } #a { font-size: 16px; width: 100px; }",
        300.0,
        200.0,
    );
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    let text_box = &a.children[0];
    assert!(
        text_box.text_lines.len() >= 2,
        "CJK 无空格应折行: lines={}",
        text_box.text_lines.len()
    );
    for line in &text_box.text_lines {
        assert!(line.width <= 100.0 + 0.51, "line.width={}", line.width);
    }
}

#[test]
fn inline_mixed_block_and_inline_children_wrap_inline_run_in_anonymous_block() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"a\"><div id=\"b\">B</div>tail</div></body></html>",
        "html, body { margin: 0; padding: 0; } #a { width: 200px; } #b { height: 20px; background-color: rgb(1, 2, 3); }",
        300.0,
        200.0,
    );
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    assert_eq!(a.children.len(), 2, "块子盒 + 匿名块盒");
    let b = &a.children[0];
    let anonymous = &a.children[1];
    assert_eq!(b.node, document.get_element_by_id("b").unwrap());
    assert_ne!(anonymous.node, b.node);
    assert!(
        (anonymous.rect.y - (b.rect.y + b.rect.height)).abs() < 0.01,
        "anonymous.y={} b.bottom={}",
        anonymous.rect.y,
        b.rect.y + b.rect.height
    );
    assert!(!anonymous.children.is_empty(), "匿名块里应有行内子盒");
}

#[test]
fn focused_text_input_caret_tracks_selection_and_color() {
    let mut document = Document::parse_html(
        "<html><body><input id=\"inp\" value=\"abc\" style=\"display:block;width:200px;height:30px;font-size:10px;line-height:13px;padding:7px 8px;border:0;color:rgb(1,2,3)\"></body></html>",
    );
    let inp = document.get_element_by_id("inp").expect("input");
    let sheet = parse_stylesheet("html, body { margin: 0; padding: 0; }");
    let caret_at_layout = |document: &Document| {
        let tree = layout_document(document, &[&sheet], 300.0, 200.0, None, None);
        let root = tree.root.as_ref().expect("root");
        find_box(root, inp).expect("input 盒").caret
    };
    assert!(caret_at_layout(&document).is_none(), "未聚焦无 caret");
    document.set_text_selection(inp, 0, 0);
    let caret0 = caret_at_layout(&document).expect("caret@0");
    assert!(
        (caret0.x - 8.0).abs() < 0.6,
        "caret 应在内容盒左缘，x={}",
        caret0.x
    );
    assert_eq!((caret0.color.r, caret0.color.g, caret0.color.b), (1, 2, 3));
    assert!(
        caret0.height >= 12.0,
        "caret 高度应取行盒，实际 {}",
        caret0.height
    );
    assert!(caret0.y > 6.0, "caret 应在内容盒内居中，y={}", caret0.y);

    document.set_text_selection(inp, 2, 2);
    let caret2 = caret_at_layout(&document).expect("caret@2");
    assert!(caret2.x > caret0.x + 5.0, "caret 应随前缀测量宽度右移");
    document.set_text_selection(inp, 3, 3);
    let caret3 = caret_at_layout(&document).expect("caret@3");
    assert!(caret3.x > caret2.x, "光标越往后 x 越大");

    // 非空选区：高亮覆盖 start..end；caret 画在 focus 端（forward=end / backward=start）。
    document.set_text_selection_focus(inp, 1, 3, 3);
    let forward = caret_at_layout(&document).expect("forward 选区");
    assert!(
        (forward.x - caret3.x).abs() < 0.01,
        "forward focus 应在 end"
    );
    let highlight = forward.selection.expect("选区高亮");
    assert!(
        highlight.width > 5.0,
        "选区应覆盖两个字符宽度以上，实际 {}",
        highlight.width
    );
    assert!(highlight.height > 0.0 && highlight.x > caret0.x);
    document.set_text_selection_focus(inp, 1, 3, 1);
    let backward = caret_at_layout(&document).expect("backward 选区");
    assert!(backward.x < forward.x, "backward focus 应在 start");
    assert!(backward.selection.is_some(), "backward 选区同样有高亮");

    // line-height(33px) 大于输入框 height(28px) 时，caret 必须裁在内容盒内。
    let mut clamp_doc = Document::parse_html(
        "<html><body><input id=\"c\" value=\"\" style=\"display:block;width:120px;height:28px;padding:0;border:0;line-height:33px\"></body></html>",
    );
    let c = clamp_doc.get_element_by_id("c").expect("input c");
    clamp_doc.set_text_selection(c, 0, 0);
    let tree = layout_document(&clamp_doc, &[&sheet], 300.0, 200.0, None, None);
    let root = tree.root.as_ref().expect("root");
    let caret = find_box(root, c).expect("c 盒").caret.expect("c caret");
    assert!(
        caret.height <= 28.0 + 0.01,
        "caret 高度应夹在内容盒内，实际 {}",
        caret.height
    );
    assert!(
        caret.y >= 0.0 && caret.y + caret.height <= 28.0 + 0.01,
        "caret 不得溢出行盒"
    );
}

#[test]
fn inline_nowrap_overflow_adds_ellipsis() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"a\">hello world this is long</div></body></html>",
        "html, body { margin: 0; padding: 0; } #a { font-size: 16px; width: 60px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }",
        300.0,
        200.0,
    );
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    let text_box = &a.children[0];
    assert_eq!(text_box.text_lines.len(), 1, "nowrap 单行");
    let line = &text_box.text_lines[0];
    assert!(line.text.ends_with('…'), "text={:?}", line.text);
    assert!(line.width <= 60.0 + 0.51, "line.width={}", line.width);
}

#[test]
fn inline_line_clamp_truncates_lines_with_ellipsis() {
    let (document, tree) = layout_html(
        "<html><body><div id=\"a\">一二三四五六七八九十一二三四五六七八九十</div></body></html>",
        "html, body { margin: 0; padding: 0; } #a { font-size: 16px; width: 80px; line-clamp: 2; }",
        300.0,
        200.0,
    );
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    let text_box = &a.children[0];
    let mut tops: Vec<f32> = text_box
        .text_lines
        .iter()
        .map(|line| line.top_offset)
        .collect();
    tops.sort_by(|a, b| a.partial_cmp(b).unwrap());
    tops.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    assert_eq!(tops.len(), 2, "line-clamp 2 行, tops={tops:?}");
    assert!(
        text_box
            .text_lines
            .iter()
            .any(|line| line.text.ends_with('…')),
        "最后一行应有省略号"
    );
}

#[test]
fn scrollbar_appears_for_overflowing_auto_container_and_tracks_scroll() {
    let html = r#"<html><body style="margin:0;padding:0"><div id="box" style="width:200px;height:100px;overflow-y:auto"><div id="inner" style="height:400px"></div></div></body></html>"#;
    let (mut document, tree) = layout_html(html, "", 400.0, 400.0);
    let box_id = document.get_element_by_id("box").unwrap();
    let root = tree.root.as_ref().unwrap();
    let box_node = find_box(root, box_id).expect("box");
    let bar = box_node.scrollbar.expect("溢出时应生成滚动条");
    assert!(
        bar.track.width > 0.0 && bar.track.height > 0.0,
        "轨道应有尺寸: {:?}",
        bar.track
    );
    assert!(
        bar.thumb.height > 0.0 && bar.thumb.height < bar.track.height,
        "滑块应短于轨道: {:?}",
        bar.thumb
    );
    // 顶部：滑块在轨道顶端。
    assert!((bar.thumb.y - bar.track.y).abs() < 0.5, "初始滑块应贴顶");

    // 滚动到一半：滑块下移，且仍在轨道内。
    let max_scroll = 400.0 - 100.0;
    document.set_scroll_offset(box_id, 0.0, max_scroll / 2.0);
    let no_sheets: [&ParsedStylesheet; 0] = [];
    let tree2 = layout_document(&document, &no_sheets, 400.0, 400.0, None, None);
    let box_node2 = find_box(tree2.root.as_ref().unwrap(), box_id).expect("box2");
    let bar2 = box_node2.scrollbar.expect("滚动条");
    assert!(
        bar2.thumb.y > bar.thumb.y,
        "滚动后滑块应下移: {:?} vs {:?}",
        bar2.thumb,
        bar.thumb
    );
    assert!(
        bar2.thumb.y + bar2.thumb.height <= bar2.track.y + bar2.track.height + 0.5,
        "滑块不应超出轨道"
    );
}

#[test]
fn layout_session_scroll_only_fast_path_translates_content_and_thumb() {
    let mut document = Document::parse_html(
        r#"<html><body style="margin:0;padding:0"><div id="box" style="width:200px;height:100px;overflow-y:auto"><div id="inner" style="height:400px"></div></div><div id="tail" style="height:20px"></div></body></html>"#,
    );
    let sheet = parse_stylesheet("");
    let mut session = LayoutSession::new();
    let tree = session.layout(&document, &[&sheet], 400.0, 400.0, None, None);
    let box_id = document.get_element_by_id("box").unwrap();
    let inner_id = document.get_element_by_id("inner").unwrap();
    let tail_id = document.get_element_by_id("tail").unwrap();
    let root = tree.root.as_ref().unwrap();
    let inner_y0 = find_box(root, inner_id).unwrap().rect.y;
    let tail_y0 = find_box(root, tail_id).unwrap().rect.y;
    let thumb_y0 = find_box(root, box_id)
        .unwrap()
        .scrollbar
        .expect("滚动条")
        .thumb
        .y;

    // 只改滚动偏移（layout_revision 不变）→ 走平移快路径：
    // 滚动容器内子盒按差值上移，滑块按新偏移重定位，容器外兄弟不动。
    document.set_scroll_offset(box_id, 0.0, 150.0);
    let tree2 = session.layout(&document, &[&sheet], 400.0, 400.0, None, None);
    let root2 = tree2.root.as_ref().unwrap();
    let inner_y1 = find_box(root2, inner_id).unwrap().rect.y;
    let tail_y1 = find_box(root2, tail_id).unwrap().rect.y;
    let thumb_y1 = find_box(root2, box_id)
        .unwrap()
        .scrollbar
        .expect("滚动条")
        .thumb
        .y;
    assert!(
        (inner_y0 - inner_y1 - 150.0).abs() < 0.01,
        "滚动内容应上移 150px：{inner_y0} -> {inner_y1}"
    );
    assert!(
        (tail_y0 - tail_y1).abs() < 0.01,
        "滚动容器外的兄弟盒不应移动：{tail_y0} -> {tail_y1}"
    );
    assert!(
        thumb_y1 > thumb_y0 + 1.0,
        "滑块应随滚动下移：{thumb_y0} -> {thumb_y1}"
    );

    // 继续滚动：按与已应用偏移的差值继续平移。
    document.set_scroll_offset(box_id, 0.0, 250.0);
    let tree3 = session.layout(&document, &[&sheet], 400.0, 400.0, None, None);
    let inner_y2 = find_box(tree3.root.as_ref().unwrap(), inner_id)
        .unwrap()
        .rect
        .y;
    assert!(
        (inner_y0 - inner_y2 - 250.0).abs() < 0.01,
        "二次滚动应按差值继续平移：{inner_y0} -> {inner_y2}"
    );
}

#[test]
fn no_scrollbar_when_content_fits_or_overflow_hidden() {
    let html = r#"<html><body style="margin:0;padding:0"><div id="fit" style="width:200px;height:100px;overflow-y:auto"><div style="height:50px"></div></div><div id="hidden" style="width:200px;height:100px;overflow-y:hidden"><div style="height:400px"></div></div></body></html>"#;
    let (document, tree) = layout_html(html, "", 400.0, 400.0);
    let root = tree.root.as_ref().unwrap();
    let fit = document.get_element_by_id("fit").unwrap();
    let hidden = document.get_element_by_id("hidden").unwrap();
    assert!(
        find_box(root, fit).unwrap().scrollbar.is_none(),
        "内容不溢出不应有滚动条"
    );
    assert!(
        find_box(root, hidden).unwrap().scrollbar.is_none(),
        "overflow:hidden 不应有滚动条"
    );
}

#[test]
fn img_auto_size_uses_intrinsic_dimensions_and_max_constraints() {
    use std::cell::RefCell;
    use std::rc::Rc;

    // 主播放栏封面：容器 41×41 的 flex，img 只给了 max-width/max-height:100%。
    let document = Document::parse_html(
        "<html><body><div id=\"p\"><img id=\"i\" src=\"https://example.com/cover.png\"></div></body></html>",
    );
    let sheet = parse_stylesheet(
        "html, body { margin: 0; padding: 0; } \
         #p { width: 41px; height: 41px; display: flex; flex-flow: row nowrap; justify-content: center; } \
         #i { max-width: 100%; max-height: 100%; }",
    );
    let mut session = LayoutSession::new();
    let sizes: Rc<RefCell<_>> = session.image_intrinsic_sizes();
    let url = "https://example.com/cover.png";
    let img_id = document.get_element_by_id("i").unwrap();

    // 未知固有尺寸：img 宽 0（等待宿主解析），并把 URL 登记为 pending。
    let tree = session.layout(&document, &[&sheet], 200.0, 100.0, None, None);
    let box0 = find_box(tree.root.as_ref().unwrap(), img_id).unwrap();
    assert_eq!(
        box0.rect.width, 0.0,
        "未知固有尺寸时 img 宽为 0（等待下载）"
    );
    assert_eq!(sizes.borrow_mut().take_pending(), vec![url.to_owned()]);

    // 回写自然尺寸（300×300）→ 递增代际 → 同一 DOM 布局应重算，
    // img 受 max-width/max-height 约束为 41×41（修复封面 0 宽不可见）。
    sizes.borrow_mut().resolve(url, Some((300.0, 300.0)));
    let tree = session.layout(&document, &[&sheet], 200.0, 100.0, None, None);
    let img = find_box(tree.root.as_ref().unwrap(), img_id).unwrap();
    assert!(
        (img.rect.width - 41.0).abs() < 0.5,
        "宽应被 max-width:100% 约束为 41，实际 {}",
        img.rect.width
    );
    assert!(
        (img.rect.height - 41.0).abs() < 0.5,
        "高应被 max-height:100% 约束为 41，实际 {}",
        img.rect.height
    );
}

#[test]
fn img_auto_size_preserves_aspect_ratio_when_clamped() {
    let document = Document::parse_html(
        "<html><body><div id=\"p\"><img id=\"i\" src=\"https://example.com/wide.png\"></div></body></html>",
    );
    let sheet = parse_stylesheet(
        "html, body { margin: 0; padding: 0; } \
         #p { width: 41px; height: 41px; display: flex; flex-flow: row nowrap; justify-content: center; align-items: center; } \
         #i { max-width: 100%; }",
    );
    let mut session = LayoutSession::new();
    session
        .image_intrinsic_sizes()
        .borrow_mut()
        .resolve("https://example.com/wide.png", Some((300.0, 150.0)));
    let img_id = document.get_element_by_id("i").unwrap();
    let tree = session.layout(&document, &[&sheet], 200.0, 100.0, None, None);
    let img = find_box(tree.root.as_ref().unwrap(), img_id).unwrap();
    assert!(
        (img.rect.width - 41.0).abs() < 0.5,
        "宽应被 max-width:100% 约束为 41，实际 {}",
        img.rect.width
    );
    // 20.5 经设备像素取整后为 21。
    assert!(
        (img.rect.height - 20.5).abs() < 1.0,
        "高应按 2:1 宽高比推导为 20.5，实际 {}",
        img.rect.height
    );
}

#[test]
fn layout_document_with_style_cache_matches_layout_document() {
    let document = Document::parse_html(
        "<html><body><div id=\"a\" style=\"width:min(100%, 460px);height:calc(100vw - 120px)\">x</div></body></html>",
    );
    let sheet = parse_stylesheet("html, body { margin: 0; }");
    let mut cache = crate::services::stylo::StyleCache::new();
    let _ = cache.styles(&document, &[&sheet], (600.0, 300.0));
    let cached = super::layout_session::layout_document_impl(
        &document,
        &[&sheet],
        600.0,
        300.0,
        None,
        None,
        Some(&mut cache),
    );
    let full = layout_document(&document, &[&sheet], 600.0, 300.0, None, None);
    let a = document.get_element_by_id("a").unwrap();
    let cached_box = find_box(cached.root.as_ref().unwrap(), a).unwrap();
    let full_box = find_box(full.root.as_ref().unwrap(), a).unwrap();
    assert_eq!(cached_box.rect, full_box.rect);
}

#[test]
fn plan_children_trims_leading_and_trailing_whitespace() {
    let document = Document::parse_html(
        "<html><body><div id=\"root\">   <span id=\"a\">a</span>   </div></body></html>",
    );
    let sheet = parse_stylesheet("html, body { margin: 0; }");
    let mut cache = crate::services::stylo::StyleCache::new();
    let styles = cache.styles(&document, &[&sheet], (400.0, 300.0));
    let context = LayoutContext {
        document: &document,
        styles,
        text_engine: None,
        default_font: None,
        image_sizes: None,
    };
    let root = document.get_element_by_id("root").unwrap();
    let style = context.style_of(root).unwrap();
    let plan = plan_children(&context, root, style);
    let runs: Vec<&[NodeId]> = plan
        .iter()
        .filter_map(|item| match item {
            ChildPlan::Run(children) => Some(children.as_slice()),
            ChildPlan::Dom(_) => None,
        })
        .collect();
    assert_eq!(runs.len(), 1, "应合并为一条 inline run");
    let span = document.get_element_by_id("a").unwrap();
    assert_eq!(runs[0], &[span], "首尾空白文本节点应被裁剪");
}

#[test]
fn taffy_table_col_span_sets_column_widths() {
    let (document, tree) = layout_html(
        "<html><body><table id=\"t\"><col span=\"2\" style=\"width:50px\"><tbody><tr><td id=\"a\">a</td><td id=\"b\">b</td></tr></tbody></table></body></html>",
        "html, body { margin: 0; padding: 0; } #t { width: 100px; border-collapse: collapse; } td { height: 10px; }",
        200.0,
        200.0,
    );
    let root = tree.root.as_ref().expect("root");
    let a = find_box(root, document.get_element_by_id("a").unwrap()).expect("a");
    let b = find_box(root, document.get_element_by_id("b").unwrap()).expect("b");
    assert!(
        (a.rect.width - 50.0).abs() < 0.5,
        "a width={}",
        a.rect.width
    );
    assert!(
        (b.rect.width - 50.0).abs() < 0.5,
        "b width={}",
        b.rect.width
    );
    assert!(b.rect.x > a.rect.x + 40.0);
}
