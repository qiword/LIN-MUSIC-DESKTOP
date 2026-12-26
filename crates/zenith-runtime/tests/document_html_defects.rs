//! 针对 `domain/document_html.rs` 修改建议的验证测试。
//!
//! 断言「建议期望行为」以实测哪些成立；同时记录解析期的版本递增与分配量。

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use zenith_runtime::domain::{parse_markup, parse_xml};
use zenith_runtime::{Document, parse_html};

fn has_empty_comment(doc: &Document) -> bool {
    doc.preorder(doc.document_node())
        .unwrap()
        .iter()
        .any(|id| matches!(doc.node(*id).map(|n| n.kind()), Some(zenith_runtime::domain::NodeKind::Comment(s)) if s.is_empty()))
}

/// [缺点 3] `<!doctype>` 大小写敏感：小写 XHTML doctype 应走 XML 解析。
#[test]
fn p1_parse_markup_lowercase_xhtml_doctype() {
    let markup = r##"<!doctype html PUBLIC "-//W3C//DTD XHTML 1.0 Strict//EN"><root><child id="c">ok</child></root>"##;
    let doc = Document::from_markup(markup);
    let root = doc.document_element().expect("root");
    println!(
        "lowercase XHTML doctype root = {}",
        doc.element(root).unwrap().tag_name()
    );
    assert_eq!(
        doc.element(root).unwrap().tag_name(),
        "root",
        "若失败：小写 <!doctype> 未识别为 XHTML，被 html5ever 包装成 html/body"
    );
    assert_eq!(
        doc.get_attribute(doc.get_element_by_id("c").unwrap(), "id"),
        Some("c")
    );
}

/// [缺点 2] `<html` 前缀匹配过宽：`<html5 xmlns="...">` 不应被当作 XHTML。
#[test]
fn p2_root_element_has_xhtml_namespace_loose_prefix() {
    let markup = r##"<html5 xmlns="http://www.w3.org/1999/xhtml"><body><div id="x">ok</div></body></html5>"##;
    let doc = Document::from_markup(markup);
    let root = doc.document_element().expect("root");
    println!(
        "<html5 xmlns=...> root = {}",
        doc.element(root).unwrap().tag_name()
    );
    assert_eq!(
        doc.element(root).unwrap().tag_name(),
        "html",
        "若失败：<html5> 被误判为 <html> 并走 XML 解析"
    );
}

/// [缺点 6][7] `create_pi` 返回空 Comment，污染 DOM。
#[test]
fn p2_create_pi_empty_comment() {
    let doc = parse_xml(
        r##"<?xml version="1.0"?><?xml-stylesheet type="text/css" href="a.css"?><root><child>ok</child></root>"##,
    );
    println!("PI xml has_empty_comment = {}", has_empty_comment(&doc));
    assert!(
        !has_empty_comment(&doc),
        "若失败：处理指令产生了空的 Comment 节点"
    );
    let root = doc.document_element().expect("root");
    assert_eq!(doc.element(root).unwrap().tag_name(), "root");
}

/// [缺点 15] `parse_xml` 直接调用（不经 from_markup 嗅探）。
#[test]
fn p2_parse_xml_direct() {
    let doc = parse_xml(r##"<root id="r"><child data-k="v">ok</child></root>"##);
    let root = doc.document_element().expect("root");
    assert_eq!(doc.element(root).unwrap().tag_name(), "root");
    assert_eq!(doc.get_attribute(root, "id"), Some("r"));
    let child = doc.get_element_by_id("child").or_else(|| {
        doc.preorder(root)
            .unwrap()
            .into_iter()
            .find(|id| doc.element(*id).is_some_and(|e| e.tag_name() == "child"))
    });
    let child = child.expect("child");
    assert_eq!(doc.get_attribute(child, "data-k"), Some("v"));
    assert_eq!(doc.text_content(child).unwrap(), "ok");
}

/// [缺点 16] SVG 上下文片段解析。
#[test]
fn p2_parse_fragment_svg_context() {
    let mut doc = parse_html("<html><body><svg id=\"s\"></svg></body></html>");
    let svg = doc.get_element_by_id("s").expect("svg");
    let nodes =
        doc.parse_fragment_in_context(Some(svg), "<circle cx=\"1\" cy=\"2\" r=\"3\"></circle>");
    println!("svg fragment nodes = {nodes:?}");
    assert_eq!(nodes.len(), 1, "SVG 上下文应产出 1 个顶层节点");
    assert_eq!(doc.element(nodes[0]).unwrap().tag_name(), "circle");
    assert_eq!(doc.get_attribute(nodes[0], "cx"), Some("1"));
}

/// [缺点 17] 模板内容扁平化到 template 元素（当前语义记录）。
#[test]
fn p2_template_flatten_semantics() {
    let doc = parse_html("<template><span id=\"inside\">x</span></template>");
    let template = doc
        .preorder(doc.document_node())
        .unwrap()
        .into_iter()
        .find(|id| doc.element(*id).is_some_and(|e| e.tag_name() == "template"))
        .expect("template");
    let children = doc.children(template).unwrap();
    println!("template direct children = {children:?}");
    assert_eq!(
        children.len(),
        1,
        "当前语义：模板内容扁平化为 template 的子节点"
    );
}

/// [性能点 1] 解析期逐属性 `set_attribute` 造成的版本递增次数。
#[test]
fn p1_parse_attribute_revision_increments() {
    let html = r##"<html><body><div id="a" class="x y" data-i="1" title="t"><span a="1" b="2">hi</span></div></body></html>"##;
    let doc = parse_html(html);
    println!(
        "parse_html: nodes={}, revision={}, layout_revision={}, style_revision={}, state_revision={}",
        doc.len(),
        doc.revision(),
        doc.layout_revision(),
        doc.style_revision(),
        doc.state_revision()
    );
    // 7 个属性 + 挂载节点 + placeholder 更新都会推高版本号。
    assert!(
        doc.revision() >= doc.len() as u64,
        "解析期版本递增应至少与节点数同量级"
    );
}

/// [性能点 2] `append_parse_children` / `collect_fragment_nodes` 的 `Rc` 克隆量。
/// 记录解析分配次数，供去掉 clone 前后对比（全局分配计数由 benches/dom.rs 提供精确值）。
#[test]
fn p2_parse_alloc_and_version_baseline() {
    let html = "<html><body>".repeat(50)
        + &"<div id=\"x\" class=\"c\">text</div>".repeat(50)
        + "</body></html>";
    let doc = parse_html(&html);
    println!(
        "medium parse: len={}, revision={}, dirty_nodes_since(0)={}",
        doc.len(),
        doc.revision(),
        doc.dirty_nodes_since(0).len()
    );
    assert_eq!(doc.dirty_nodes_since(0).len(), doc.len());
}

/// [核实] 解析 `<input placeholder>` 时 `set_attributes_bulk` 是否保留
/// `placeholder_shown` 动态状态副作用。
#[test]
fn p1_parsed_input_placeholder_shown_state() {
    let doc = parse_html(
        r#"<html><body><input id="in" placeholder="hint"><input id="v" value="x" placeholder="hint"></body></html>"#,
    );
    let input = doc.get_element_by_id("in").expect("input");
    let valued = doc.get_element_by_id("v").expect("valued input");
    let state = doc.dynamic_state(input);
    let valued_state = doc.dynamic_state(valued);
    println!("placeholder input state = {state:?}, valued state = {valued_state:?}");
    assert!(
        state.placeholder_shown,
        "空 value + placeholder 应置 placeholder_shown"
    );
    assert!(
        !valued_state.placeholder_shown,
        "非空 value 不应置 placeholder_shown"
    );
}

/// [缺点 1] 运算符优先级：XHTML DOCTYPE + XHTML 字符串组合仍走 XML。
#[test]
fn p2_parse_markup_doctor_xhtml() {
    let doc = parse_markup(
        r##"<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Strict//EN"><root><a>ok</a></root>"##,
    );
    let root = doc.document_element().expect("root");
    assert_eq!(doc.element(root).unwrap().tag_name(), "root");
}
