//! `html5ever` 到 [`Document`] 的解析适配。
//!
//! 解析时用 `Rc<ParseNode>` 临时树接收 `TreeSink` 回调，结束后转换为 Arena 形式的
//! [`Document`]。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};

use html5ever::driver::parse_fragment_for_element;
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::tokenizer::TokenizerOpts;
use html5ever::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeBuilderOpts, TreeSink};
use html5ever::{Attribute, LocalName, ParseOpts, QualName, ns, parse_document};

use super::{Document, NodeId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParseKind {
    Document,
    Fragment,
    Element,
    Text,
    Comment,
    /// XML 处理指令：保留在临时树中，转换时跳过。
    ProcessingInstruction,
}

struct ParseNode {
    kind: ParseKind,
    qual_name: Option<QualName>,
    attrs: RefCell<BTreeMap<String, String>>,
    text: RefCell<String>,
    parent: RefCell<Option<Weak<ParseNode>>>,
    children: RefCell<Vec<Rc<ParseNode>>>,
}

impl ParseNode {
    fn new(kind: ParseKind, qual_name: Option<QualName>) -> Self {
        Self {
            kind,
            qual_name,
            attrs: RefCell::new(BTreeMap::new()),
            text: RefCell::new(String::new()),
            parent: RefCell::new(None),
            children: RefCell::new(Vec::new()),
        }
    }

    fn set_parent(&self, parent: Option<&Rc<ParseNode>>) {
        *self.parent.borrow_mut() = parent.map(Rc::downgrade);
    }

    fn parent_rc(&self) -> Option<Rc<ParseNode>> {
        self.parent.borrow().as_ref().and_then(Weak::upgrade)
    }
}

fn attr_map(attrs: Vec<Attribute>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for attribute in attrs {
        map.insert(
            attribute.name.local.to_string(),
            attribute.value.to_string(),
        );
    }
    map
}

fn detach(node: &Rc<ParseNode>) {
    let old_parent = node.parent_rc();
    if let Some(parent) = old_parent {
        parent
            .children
            .borrow_mut()
            .retain(|child| !Rc::ptr_eq(child, node));
    }
    *node.parent.borrow_mut() = None;
}

fn append_node(parent: &Rc<ParseNode>, node: &Rc<ParseNode>) {
    detach(node);
    node.set_parent(Some(parent));
    parent.children.borrow_mut().push(Rc::clone(node));
}

fn append_text(parent: &Rc<ParseNode>, text: StrTendril) {
    let last_text = {
        let children = parent.children.borrow();
        children
            .last()
            .filter(|child| child.kind == ParseKind::Text)
            .cloned()
    };
    if let Some(last) = last_text {
        last.text.borrow_mut().push_str(&text);
        return;
    }
    let node = Rc::new(ParseNode::new(ParseKind::Text, None));
    *node.text.borrow_mut() = text.to_string();
    append_node(parent, &node);
}

fn insert_before(parent: &Rc<ParseNode>, reference: &Rc<ParseNode>, node: &Rc<ParseNode>) {
    detach(node);
    node.set_parent(Some(parent));
    let mut children = parent.children.borrow_mut();
    let index = children
        .iter()
        .position(|child| Rc::ptr_eq(child, reference))
        .unwrap_or(children.len());
    children.insert(index, Rc::clone(node));
}

/// HTML 解析选项。
fn blitz_parse_opts() -> ParseOpts {
    ParseOpts {
        tokenizer: TokenizerOpts::default(),
        tree_builder: TreeBuilderOpts {
            exact_errors: false,
            scripting_enabled: false, // Enables parsing of <noscript> tags
            iframe_srcdoc: false,
            drop_doctype: true,
            quirks_mode: QuirksMode::NoQuirks,
        },
    }
}

fn parse_document_tree(html: &str) -> Rc<ParseNode> {
    let document = Rc::new(ParseNode::new(ParseKind::Document, None));
    let sink = HtmlSink {
        document: Rc::clone(&document),
    };
    parse_document(sink, blitz_parse_opts()).one(StrTendril::from(html))
}

/// 解析 HTML 文档为 [`Document`]。
pub fn parse_html(html: &str) -> Document {
    let tree = parse_document_tree(html);
    let mut document = Document::new();
    let root = document.document_node();
    append_parse_children(&mut document, root, &tree);
    document
}

/// 解析 XML / XHTML 文档。
pub fn parse_xml(xml: &str) -> Document {
    let document = Rc::new(ParseNode::new(ParseKind::Document, None));
    let sink = HtmlSink {
        document: Rc::clone(&document),
    };
    let tree =
        xml5ever::driver::parse_document(sink, Default::default()).one(StrTendril::from(xml));
    let mut out = Document::new();
    let root = out.document_node();
    append_parse_children(&mut out, root, &tree);
    out
}

/// 检测无 XML/DOCTYPE 声明但根 `<html>` 声明了 XHTML 命名空间的文档。
fn root_element_has_xhtml_namespace(html: &str) -> bool {
    let rest = html.trim_start_matches('\u{feff}').trim_start();
    let Some(rest) = rest.strip_prefix("<html") else {
        return false;
    };
    if !rest.starts_with(['>', ' ', '\t', '\n', '\r', '\x0c']) {
        return false;
    }
    let Some(tag_end) = rest.find('>') else {
        return false;
    };
    rest[..tag_end].contains("xmlns=\"http://www.w3.org/1999/xhtml\"")
        || rest[..tag_end].contains("xmlns='http://www.w3.org/1999/xhtml'")
}

/// 按内容嗅探 HTML / XHTML 后解析。
pub fn parse_markup(markup: &str) -> Document {
    let doctype = markup
        .get(..9)
        .is_some_and(|p| p.eq_ignore_ascii_case("<!DOCTYPE"));
    let is_xhtml_doc = markup.starts_with("<?xml")
        || (doctype
            && markup
                .lines()
                .next()
                .unwrap_or("")
                .as_bytes()
                .windows(5)
                .any(|w| w.eq_ignore_ascii_case(b"xhtml")))
        || root_element_has_xhtml_namespace(markup);
    if is_xhtml_doc {
        parse_xml(markup)
    } else {
        parse_html(markup)
    }
}

fn context_qual_name(tag: &str, is_svg: bool) -> QualName {
    let namespace = if is_svg { ns!(svg) } else { ns!(html) };
    QualName::new(None, namespace, LocalName::from(tag))
}

/// 按元素上下文解析 HTML 片段，将新建节点写入 `document` 并返回（未挂载）。
///
/// 以真实元素作为解析上下文（table/tr/td、select、style/script、template、svg 等的
/// 词法与插入模式不同于 body 包裹）。
pub fn parse_fragment_into(
    document: &mut Document,
    context_tag: &str,
    context_is_svg: bool,
    html: &str,
) -> Vec<NodeId> {
    let context = Rc::new(ParseNode::new(
        ParseKind::Element,
        Some(context_qual_name(context_tag, context_is_svg)),
    ));
    let document_rc = Rc::new(ParseNode::new(ParseKind::Document, None));
    let sink = HtmlSink {
        document: Rc::clone(&document_rc),
    };
    // context_element_allows_scripting = false。
    let tree = parse_fragment_for_element(sink, blitz_parse_opts(), context, false, None)
        .one(StrTendril::from(html));
    // html5ever 在片段解析时先创建一个 html 根元素并挂到文档节点，解析结果都是它的子节点。
    let Some(fragment_root) = tree
        .children
        .borrow()
        .iter()
        .find(|child| {
            child.kind == ParseKind::Element
                && child
                    .qual_name
                    .as_ref()
                    .is_some_and(|name| &*name.local == "html")
        })
        .cloned()
    else {
        return Vec::new();
    };
    let children = fragment_root.children.borrow();
    let mut out = Vec::new();
    for child in children.iter() {
        collect_fragment_nodes(document, child, &mut out);
    }
    out
}

/// 同 `append_parse_children`：递归期间不修改临时树，共享借用安全。
fn collect_fragment_nodes(document: &mut Document, node: &Rc<ParseNode>, out: &mut Vec<NodeId>) {
    match node.kind {
        ParseKind::Document | ParseKind::Fragment => {
            let children = node.children.borrow();
            for child in children.iter() {
                collect_fragment_nodes(document, child, out);
            }
        }
        _ => {
            if let Some(id) = convert_node_into(document, node) {
                out.push(id);
            }
        }
    }
}

struct HtmlSink {
    document: Rc<ParseNode>,
}

impl HtmlSink {
    fn template_fragment(&self, target: &Rc<ParseNode>) -> Rc<ParseNode> {
        if let Some(fragment) = target
            .children
            .borrow()
            .iter()
            .find(|child| child.kind == ParseKind::Fragment)
            .cloned()
        {
            return fragment;
        }
        let fragment = Rc::new(ParseNode::new(ParseKind::Fragment, None));
        append_node(target, &fragment);
        fragment
    }
}

impl TreeSink for HtmlSink {
    type Handle = Rc<ParseNode>;
    type Output = Rc<ParseNode>;
    type ElemName<'a>
        = &'a QualName
    where
        Self: 'a;

    fn finish(self) -> Self::Output {
        self.document
    }

    fn parse_error(&self, _msg: std::borrow::Cow<'static, str>) {}

    fn get_document(&self) -> Self::Handle {
        Rc::clone(&self.document)
    }

    #[expect(
        clippy::expect_used,
        reason = "TreeSink::elem_name 契约保证 target 为元素"
    )]
    fn elem_name<'a>(&'a self, target: &'a Self::Handle) -> Self::ElemName<'a> {
        target.qual_name.as_ref().expect("elem_name 只应对元素调用")
    }

    fn create_element(
        &self,
        name: QualName,
        attrs: Vec<Attribute>,
        flags: ElementFlags,
    ) -> Self::Handle {
        let node = Rc::new(ParseNode::new(ParseKind::Element, Some(name)));
        *node.attrs.borrow_mut() = attr_map(attrs);
        if flags.template {
            let fragment = Rc::new(ParseNode::new(ParseKind::Fragment, None));
            append_node(&node, &fragment);
        }
        node
    }

    fn create_comment(&self, text: StrTendril) -> Self::Handle {
        let node = Rc::new(ParseNode::new(ParseKind::Comment, None));
        *node.text.borrow_mut() = text.to_string();
        node
    }

    fn create_pi(&self, _target: StrTendril, _data: StrTendril) -> Self::Handle {
        Rc::new(ParseNode::new(ParseKind::ProcessingInstruction, None))
    }

    fn append(&self, parent: &Self::Handle, child: NodeOrText<Self::Handle>) {
        match child {
            NodeOrText::AppendNode(node) => append_node(parent, &node),
            NodeOrText::AppendText(text) => append_text(parent, text),
        }
    }

    fn append_based_on_parent_node(
        &self,
        element: &Self::Handle,
        prev_element: &Self::Handle,
        child: NodeOrText<Self::Handle>,
    ) {
        if element.parent_rc().is_some() {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    fn append_doctype_to_document(
        &self,
        _name: StrTendril,
        _public_id: StrTendril,
        _system_id: StrTendril,
    ) {
        // 轻量 DOM 暂不表示 DocumentType。
    }

    fn get_template_contents(&self, target: &Self::Handle) -> Self::Handle {
        self.template_fragment(target)
    }

    fn same_node(&self, x: &Self::Handle, y: &Self::Handle) -> bool {
        Rc::ptr_eq(x, y)
    }

    fn set_quirks_mode(&self, _mode: QuirksMode) {}

    fn append_before_sibling(&self, sibling: &Self::Handle, new_node: NodeOrText<Self::Handle>) {
        let Some(parent) = sibling.parent_rc() else {
            return;
        };
        match new_node {
            NodeOrText::AppendNode(node) => insert_before(&parent, sibling, &node),
            NodeOrText::AppendText(text) => {
                let previous = {
                    let children = parent.children.borrow();
                    let index = children
                        .iter()
                        .position(|child| Rc::ptr_eq(child, sibling))
                        .unwrap_or(0);
                    index
                        .checked_sub(1)
                        .and_then(|i| children.get(i))
                        .filter(|child| child.kind == ParseKind::Text)
                        .cloned()
                };
                if let Some(previous) = previous {
                    previous.text.borrow_mut().push_str(&text);
                    return;
                }
                let node = Rc::new(ParseNode::new(ParseKind::Text, None));
                *node.text.borrow_mut() = text.to_string();
                insert_before(&parent, sibling, &node);
            }
        }
    }

    fn add_attrs_if_missing(&self, target: &Self::Handle, attrs: Vec<Attribute>) {
        let mut map = target.attrs.borrow_mut();
        for (name, value) in attr_map(attrs) {
            map.entry(name).or_insert(value);
        }
    }

    fn remove_from_parent(&self, target: &Self::Handle) {
        detach(target);
    }

    fn reparent_children(&self, node: &Self::Handle, new_parent: &Self::Handle) {
        let children = std::mem::take(&mut *node.children.borrow_mut());
        let mut new_children = new_parent.children.borrow_mut();
        for child in children {
            child.set_parent(Some(new_parent));
            new_children.push(child);
        }
    }
}

/// 调用期间只遍历临时树，不修改任何 `ParseNode::children`，因此持有共享借用可递归。
fn append_parse_children(document: &mut Document, parent: NodeId, node: &Rc<ParseNode>) {
    let children = node.children.borrow();
    for child in children.iter() {
        match child.kind {
            // `<template>` 的模板内容片段：先落在 template 元素上，
            // `.content` 访问时再搬走。
            ParseKind::Document | ParseKind::Fragment => {
                append_parse_children(document, parent, child);
            }
            _ => {
                if let Some(id) = convert_node_into(document, child) {
                    document.append_child(parent, id).ok();
                }
            }
        }
    }
}

fn convert_node_into(document: &mut Document, node: &Rc<ParseNode>) -> Option<NodeId> {
    match node.kind {
        ParseKind::Document | ParseKind::Fragment => None,
        ParseKind::Element => {
            let tag = node
                .qual_name
                .as_ref()
                .map(|name| name.local.to_string())
                .unwrap_or_else(|| "div".to_owned());
            let id = document.create_element(&tag);
            document.set_attributes_bulk(id, &node.attrs.borrow());
            append_parse_children(document, id, node);
            Some(id)
        }
        ParseKind::Text => {
            let text = node.text.borrow().clone();
            if text.is_empty() {
                None
            } else {
                Some(document.create_text(text))
            }
        }
        ParseKind::Comment => Some(document.create_comment(node.text.borrow().clone())),
        ParseKind::ProcessingInstruction => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_basic_document_into_arena_dom() {
        let doc = parse_html(
            "<!DOCTYPE html><html><body><div id=\"app\" class=\"card active\">Hello <span>world</span></div></body></html>",
        );
        let html = doc.document_element().expect("html");
        assert_eq!(doc.element(html).expect("element").tag_name(), "html");

        let app = doc.get_element_by_id("app").expect("app");
        assert_eq!(doc.element(app).expect("element").tag_name(), "div");
        assert!(doc.has_class(app, "card"));
        assert!(doc.has_class(app, "active"));
        assert_eq!(doc.text_content(app).expect("text"), "Hello world");
    }

    #[test]
    fn decodes_entities_and_keeps_comments() {
        let doc = parse_html("<div>&amp; &lt; x<!-- note --></div>");
        let div = doc
            .preorder(doc.document_node())
            .expect("preorder")
            .into_iter()
            .find(|id| {
                doc.element(*id)
                    .is_some_and(|element| element.tag_name() == "div")
            })
            .expect("div");
        assert_eq!(doc.text_content(div).expect("text"), "& < x");
        let comments: Vec<_> = doc
            .children(div)
            .expect("children")
            .iter()
            .filter(|id| {
                matches!(
                    doc.node(**id).map(|n| n.kind()),
                    Some(super::super::NodeKind::Comment(_))
                )
            })
            .collect();
        assert_eq!(comments.len(), 1);
    }

    #[test]
    fn recovers_unclosed_markup() {
        let doc = parse_html("<div><p>unclosed");
        let p = doc
            .preorder(doc.document_node())
            .expect("preorder")
            .into_iter()
            .find(|id| doc.element(*id).is_some_and(|e| e.tag_name() == "p"))
            .expect("p");
        assert_eq!(doc.text_content(p).expect("text"), "unclosed");
    }

    #[test]
    fn parses_fragment_in_element_context() {
        // 片段按元素上下文解析：`<tr>` 上下文的 `<td>` 应保留为元素。
        let mut doc = Document::parse_html(
            "<html><body><table><tbody><tr id=\"row\"></tr></tbody></table></body></html>",
        );
        let row = doc.get_element_by_id("row").expect("row");
        let nodes = doc.parse_fragment_in_context(Some(row), "<td id=\"cell\">A</td><td>B</td>");
        assert_eq!(nodes.len(), 2);
        assert_eq!(doc.element(nodes[0]).expect("td").tag_name(), "td");
        assert_eq!(doc.get_attribute(nodes[0], "id"), Some("cell"));
        assert_eq!(doc.text_content(nodes[0]).expect("text"), "A");
        assert_eq!(doc.element(nodes[1]).expect("td").tag_name(), "td");
        assert_eq!(doc.text_content(nodes[1]).expect("text"), "B");
        assert_eq!(doc.parent(nodes[0]).expect("parent"), None);
        for &node in &nodes {
            doc.append_child(row, node).expect("append");
        }
        assert_eq!(doc.children(row).expect("children").len(), 2);
    }

    #[test]
    fn parses_fragment_without_context_as_body() {
        let mut doc = Document::new();
        let nodes = doc.parse_fragment("<p>a</p><p>b</p>");
        assert_eq!(nodes.len(), 2);
        assert_eq!(doc.element(nodes[0]).expect("p").tag_name(), "p");
        assert_eq!(doc.text_content(nodes[0]).expect("text"), "a");
        assert_eq!(doc.text_content(nodes[1]).expect("text"), "b");
        assert_eq!(doc.parent(nodes[0]).expect("parent"), None);
    }

    #[test]
    fn noscript_contents_are_parsed_as_nodes_when_scripting_disabled() {
        // scripting_enabled=false 时 <noscript> 内容按节点解析。
        let doc =
            parse_html("<html><body><noscript><p id=\"fallback\">x</p></noscript></body></html>");
        let fallback = doc.get_element_by_id("fallback").expect("noscript child");
        assert_eq!(doc.element(fallback).expect("p").tag_name(), "p");
    }

    #[test]
    fn markup_sniffing_parses_xml_and_html() {
        // XML 声明走 XML 解析，普通 HTML 走 HTML 解析。
        let xml =
            Document::from_markup("<?xml version=\"1.0\"?><root><child id=\"c\">ok</child></root>");
        let root = xml.document_element().expect("xml root");
        assert_eq!(xml.element(root).expect("root").tag_name(), "root");
        let child = xml.get_element_by_id("c").expect("child");
        assert_eq!(xml.text_content(child).expect("text"), "ok");
        assert_eq!(xml.parent(root).expect("parent"), Some(xml.document_node()));

        // 普通 HTML 仍走 HTML 解析（html/body 结构）。
        let html =
            Document::from_markup("<!DOCTYPE html><html><body><div id=\"a\">x</div></body></html>");
        let html_root = html.document_element().expect("html");
        assert_eq!(html.element(html_root).expect("html").tag_name(), "html");
        assert!(html.get_element_by_id("a").is_some());
    }

    #[test]
    fn flatten_template_contents() {
        let doc = parse_html("<template><span id=\"inside\">x</span></template>");
        let span = doc.get_element_by_id("inside").expect("span in template");
        assert_eq!(doc.element(span).expect("element").tag_name(), "span");
        assert!(
            doc.preorder(doc.document_node())
                .expect("preorder")
                .iter()
                .all(|id| doc.element(*id).is_none_or(|e| e.tag_name() != "#fragment"))
        );
    }
}
