//! `Document::serialize_outer_html` 的转义与 `<use>` 展开语义测试。
//!
//! 锁住 P0 优化（流式转义、`<use>` 属性透传不再克隆）后的输出行为。

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use zenith_runtime::{Document, parse_html};

fn serialize_by_id(doc: &Document, id: &str) -> String {
    let node = doc.get_element_by_id(id).expect("missing id");
    doc.serialize_outer_html(node)
}

#[test]
fn text_and_attribute_escaping() {
    let doc = parse_html(
        r#"<div id="x" data-a="a&amp;b" data-b="&lt;x&gt;" data-c="q&quot;u">text &lt;tag&gt; &amp; more</div>"#,
    );
    let html = serialize_by_id(&doc, "x");
    assert!(
        html.contains("data-a=\"a&amp;b\""),
        "属性 & 应转义为 &amp;: {html}"
    );
    assert!(
        html.contains("data-b=\"&lt;x>\""),
        "属性里 < 转义、> 不转义（与浏览器一致）: {html}"
    );
    assert!(
        html.contains("data-c=\"q&quot;u\""),
        "属性 \" 应转义为 &quot;: {html}"
    );
    assert!(
        html.contains("text &lt;tag&gt; &amp; more"),
        "文本 & < > 应转义: {html}"
    );
}

#[test]
fn svg_use_expands_symbol_with_escaped_attrs() {
    let doc = parse_html(
        r##"<svg id="root" viewBox="0 0 24 24">
            <symbol id="s" viewBox="0 0 10 10" fill="currentColor"><path d="M0 0"></path></symbol>
            <use href="#s" x="1" y="2" width="10" height="20"></use>
        </svg>"##,
    );
    let html = serialize_by_id(&doc, "root");
    assert!(html.contains("<svg"), "symbol 应以嵌套 svg 展开: {html}");
    assert!(
        html.contains("width=\"10\"") && html.contains("height=\"20\""),
        "use 的 width/height 透传: {html}"
    );
    assert!(
        html.contains("viewBox=\"0 0 10 10\""),
        "symbol 的 viewBox 透传: {html}"
    );
    assert!(
        html.contains("fill=\"currentColor\""),
        "目标 symbol 的表现属性应透传: {html}"
    );
}

#[test]
fn svg_use_expands_g_with_translate_wrapper() {
    let doc = parse_html(
        r##"<svg id="root">
            <g id="g1" fill="red"><path d="M0 0"></path></g>
            <use href="#g1" x="3" y="4"></use>
        </svg>"##,
    );
    let html = serialize_by_id(&doc, "root");
    assert!(
        html.contains("translate(3,4)"),
        "带 x/y 的 g 应包 translate: {html}"
    );
    assert!(html.contains("fill=\"red\""), "g 的表现属性应透传: {html}");
}

#[test]
fn svg_use_missing_target_emits_empty_use() {
    let doc = parse_html(r##"<svg id="root"><use href="#nope"></use></svg>"##);
    let html = serialize_by_id(&doc, "root");
    assert!(html.contains("<use/>"), "找不到目标应输出空 use: {html}");
}

#[test]
fn set_text_content_replaces_children_and_keeps_capacity() {
    let mut doc = Document::new();
    let div = doc.create_element("div");
    doc.append_child(doc.document_node(), div).unwrap();
    let a = doc.create_text("a");
    doc.append_child(div, a).unwrap();
    doc.set_text_content(div, "new").unwrap();
    assert_eq!(doc.text_content(div).unwrap(), "new");
    assert_eq!(doc.children(div).unwrap().len(), 1);
    assert_eq!(doc.parent(a).unwrap(), None, "被摘除节点的 parent 应清空");
    doc.set_text_content(div, "").unwrap();
    assert!(doc.children(div).unwrap().is_empty());
}

#[test]
fn set_text_data_same_text_does_not_bump_revision() {
    let mut doc = Document::new();
    let div = doc.create_element("div");
    doc.append_child(doc.document_node(), div).unwrap();
    let t = doc.create_text("same");
    doc.append_child(div, t).unwrap();
    let before = doc.revision();
    doc.set_text_data(t, "same").unwrap();
    assert_eq!(doc.revision(), before, "相同文本不应递增 revision");
    doc.set_text_data(t, "changed").unwrap();
    assert!(doc.revision() > before, "变更文本应递增 revision");
}
