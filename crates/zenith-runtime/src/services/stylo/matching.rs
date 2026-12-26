//! Stylo 选择器匹配层。
//!
//! 把 Arena [`Document`] 的节点包装为 [`StyleElement`]，实现 `selectors::Element`，
//! 从而可以：
//!
//! - 用 Stylo 的 `SelectorParser` 解析选择器并匹配元素；
//! - 遍历 `ParsedStylesheet` 的 `CssRule::Style`，收集匹配的声明块。
//!
//! 这是从「CSS 解析」走向「真实样式级联/ComputedValues」的中间层。

use selectors::attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint};
use selectors::bloom::BloomFilter;
use selectors::matching::{ElementSelectorFlags, MatchingContext};
use selectors::{Element, OpaqueElement};
use style::context::QuirksMode;
use style::dom_apis::element_matches;
use style::selector_parser::{NonTSPseudoClass, SelectorImpl as ServoSelectorImpl};
use style::stylesheets::CssRule;

use super::ParsedStylesheet;
use crate::services::dom::{Document, ElementData, Node, NodeId, NodeKind};

/// 包装 `Document` 中一个元素节点，实现 `selectors::Element`。
#[derive(Clone, Copy, Debug)]
pub struct StyleElement<'a> {
    document: &'a Document,
    id: NodeId,
    node: &'a Node,
    element: &'a ElementData,
}

impl<'a> StyleElement<'a> {
    /// 构造元素引用；`id` 不是元素节点时返回 `None`。
    pub fn new(document: &'a Document, id: NodeId) -> Option<Self> {
        let node = document.node(id)?;
        let NodeKind::Element(element) = node.kind() else {
            return None;
        };
        Some(Self {
            document,
            id,
            node,
            element,
        })
    }

    /// 对应的节点 id。
    pub fn node_id(&self) -> NodeId {
        self.id
    }

    fn element_data(&self) -> &'a ElementData {
        self.element
    }

    fn parent_node_id(&self) -> Option<NodeId> {
        self.document.parent(self.id).ok().flatten()
    }

    fn sibling_element(&self, forward: bool) -> Option<Self> {
        let parent = self.parent_node_id()?;
        let siblings = self.document.children(parent).ok()?;
        let index = siblings.iter().position(|id| *id == self.id)?;
        if forward {
            siblings
                .get(index + 1..)
                .and_then(|tail| tail.iter().find_map(|id| self.element_sibling(*id)))
        } else {
            siblings
                .get(..index)
                .and_then(|head| head.iter().rev().find_map(|id| self.element_sibling(*id)))
        }
    }

    fn element_sibling(&self, id: NodeId) -> Option<Self> {
        Self::new(self.document, id)
    }

    fn descendant_has_focus(&self) -> bool {
        let Ok(children) = self.document.children(self.id) else {
            return false;
        };
        let mut stack: Vec<NodeId> = children.to_vec();
        while let Some(id) = stack.pop() {
            if self.document.element(id).is_some() {
                if self.document.dynamic_state(id).focus {
                    return true;
                }
                if let Ok(children) = self.document.children(id) {
                    stack.extend(children.iter().copied());
                }
            }
        }
        false
    }
}

fn placeholder_shown_from_dom(document: &Document, id: NodeId) -> bool {
    let Some(element) = document.element(id) else {
        return false;
    };
    let tag = element.tag_name();
    if !matches!(tag, "input" | "textarea") {
        return false;
    }
    let placeholder = document.get_attribute(id, "placeholder").unwrap_or("");
    if placeholder.is_empty() {
        return false;
    }
    if !document.get_attribute(id, "value").unwrap_or("").is_empty() {
        return false;
    }
    if tag == "textarea" {
        document
            .text_content(id)
            .map(|text| text.is_empty())
            .unwrap_or(true)
    } else {
        true
    }
}

/// `:checked` 的 DOM 兜底：静态 `checked` 属性（JS 动态翻转经 `setChecked` 桥接写入
/// `ElementDynamicState::checked`，这里只兜住 HTML 初始属性）。
fn checked_from_dom(document: &Document, id: NodeId) -> bool {
    document.get_attribute(id, "checked").is_some()
}

impl Element for StyleElement<'_> {
    type Impl = ServoSelectorImpl;

    fn opaque(&self) -> OpaqueElement {
        OpaqueElement::new(self.node)
    }

    fn parent_element(&self) -> Option<Self> {
        let parent = self.parent_node_id()?;
        self.element_sibling(parent)
    }

    fn parent_node_is_shadow_root(&self) -> bool {
        false
    }

    fn containing_shadow_host(&self) -> Option<Self> {
        None
    }

    fn is_pseudo_element(&self) -> bool {
        false
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.sibling_element(false)
    }

    fn next_sibling_element(&self) -> Option<Self> {
        self.sibling_element(true)
    }

    fn first_element_child(&self) -> Option<Self> {
        let children = self.document.children(self.id).ok()?;
        children.iter().find_map(|id| self.element_sibling(*id))
    }

    fn is_html_element_in_html_document(&self) -> bool {
        true
    }

    fn has_local_name(
        &self,
        local_name: &<Self::Impl as selectors::SelectorImpl>::BorrowedLocalName,
    ) -> bool {
        let name: &str = local_name;
        self.element_data().tag_name() == name
    }

    fn has_namespace(
        &self,
        ns: &<Self::Impl as selectors::SelectorImpl>::BorrowedNamespaceUrl,
    ) -> bool {
        let ns: &str = ns;
        ns.is_empty() || ns == "http://www.w3.org/1999/xhtml"
    }

    fn is_same_type(&self, other: &Self) -> bool {
        self.element_data().tag_name() == other.element_data().tag_name()
    }

    fn attr_matches(
        &self,
        _ns: &NamespaceConstraint<&<Self::Impl as selectors::SelectorImpl>::NamespaceUrl>,
        local_name: &<Self::Impl as selectors::SelectorImpl>::LocalName,
        operation: &AttrSelectorOperation<&<Self::Impl as selectors::SelectorImpl>::AttrValue>,
    ) -> bool {
        let name: &str = &local_name.0;
        let Some(value) = self.document.get_attribute(self.id, name) else {
            return false;
        };
        operation.eval_str(value)
    }

    fn match_non_ts_pseudo_class(
        &self,
        pc: &<Self::Impl as selectors::SelectorImpl>::NonTSPseudoClass,
        _context: &mut MatchingContext<Self::Impl>,
    ) -> bool {
        let state = self.document.dynamic_state(self.id);
        match pc {
            NonTSPseudoClass::Hover => state.hover,
            NonTSPseudoClass::Focus | NonTSPseudoClass::FocusVisible => state.focus,
            NonTSPseudoClass::FocusWithin => state.focus || self.descendant_has_focus(),
            NonTSPseudoClass::Active => state.active,
            NonTSPseudoClass::Checked => state.checked || checked_from_dom(self.document, self.id),
            NonTSPseudoClass::PlaceholderShown => {
                state.placeholder_shown || placeholder_shown_from_dom(self.document, self.id)
            }
            _ => false,
        }
    }

    fn match_pseudo_element(
        &self,
        _pe: &<Self::Impl as selectors::SelectorImpl>::PseudoElement,
        _context: &mut MatchingContext<Self::Impl>,
    ) -> bool {
        false
    }

    fn apply_selector_flags(&self, _flags: ElementSelectorFlags) {}

    fn is_link(&self) -> bool {
        false
    }

    fn is_html_slot_element(&self) -> bool {
        false
    }

    fn has_id(
        &self,
        id: &<Self::Impl as selectors::SelectorImpl>::Identifier,
        case_sensitivity: CaseSensitivity,
    ) -> bool {
        let Some(attr) = self.document.get_attribute(self.id, "id") else {
            return false;
        };
        let expected: &str = &id.0;
        case_sensitivity.eq(attr.as_bytes(), expected.as_bytes())
    }

    fn has_class(
        &self,
        name: &<Self::Impl as selectors::SelectorImpl>::Identifier,
        case_sensitivity: CaseSensitivity,
    ) -> bool {
        let Some(attr) = self.document.get_attribute(self.id, "class") else {
            return false;
        };
        let expected: &str = &name.0;
        attr.split_whitespace()
            .any(|class| case_sensitivity.eq(class.as_bytes(), expected.as_bytes()))
    }

    fn has_custom_state(
        &self,
        _name: &<Self::Impl as selectors::SelectorImpl>::Identifier,
    ) -> bool {
        false
    }

    fn imported_part(
        &self,
        _name: &<Self::Impl as selectors::SelectorImpl>::Identifier,
    ) -> Option<<Self::Impl as selectors::SelectorImpl>::Identifier> {
        None
    }

    fn is_part(&self, _name: &<Self::Impl as selectors::SelectorImpl>::Identifier) -> bool {
        false
    }

    fn is_empty(&self) -> bool {
        let Ok(children) = self.document.children(self.id) else {
            return true;
        };
        children
            .iter()
            .all(|child| match self.document.node(*child).map(|n| n.kind()) {
                Some(NodeKind::Element(_)) => false,
                Some(NodeKind::Text(text)) => text.is_empty(),
                _ => true,
            })
    }

    fn is_root(&self) -> bool {
        self.document.document_element() == Some(self.id)
    }

    fn add_element_unique_hashes(&self, _filter: &mut BloomFilter) -> bool {
        false
    }
}

/// 用 Stylo 的选择器解析器解析一个选择器，并在指定元素上匹配。
pub fn matches_selector(document: &Document, node: NodeId, selector: &str) -> Result<bool, String> {
    let Some(element) = StyleElement::new(document, node) else {
        return Err(format!("节点 {node:?} 不是元素"));
    };
    let url_data = super::base_url_data();
    let selector_list = style::selector_parser::SelectorParser::parse_author_origin_no_namespace(
        selector, &url_data,
    )
    .map_err(|error| format!("{error:?}"))?;
    Ok(element_matches(
        &element,
        &selector_list,
        QuirksMode::NoQuirks,
    ))
}

impl ParsedStylesheet {
    /// 返回该样式表中所有匹配指定元素的样式规则声明块（按规则出现顺序）。
    pub fn matching_declarations(
        &self,
        document: &Document,
        node: NodeId,
    ) -> Vec<style::properties::PropertyDeclarationBlock> {
        let Some(element) = StyleElement::new(document, node) else {
            return Vec::new();
        };
        let guard = self.stylesheet.shared_lock.read();
        let contents = self.stylesheet.contents.read_with(&guard);
        let mut matched = Vec::new();
        for rule in contents.rules(&guard) {
            let CssRule::Style(style_rule) = rule else {
                continue;
            };
            let style_rule = style_rule.read_with(&guard);
            if element_matches(&element, &style_rule.selectors, QuirksMode::NoQuirks) {
                matched.push(style_rule.block.read_with(&guard).clone());
            }
        }
        matched
    }

    /// 匹配指定元素的样式规则数量。
    pub fn matching_rule_count(&self, document: &Document, node: NodeId) -> usize {
        self.matching_declarations(document, node).len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_doc() -> (Document, NodeId) {
        let doc = Document::parse_html(
            "<html><body><div id=\"app\" class=\"card active\"><span class=\"label\">Hi</span></div></body></html>",
        );
        let app = doc.get_element_by_id("app").expect("app");
        (doc, app)
    }

    #[test]
    fn matches_id_class_and_combinators() {
        let (doc, app) = test_doc();
        assert!(matches_selector(&doc, app, "#app").expect("parse"));
        assert!(matches_selector(&doc, app, "div.card.active").expect("parse"));
        assert!(matches_selector(&doc, app, "body > div").expect("parse"));
        assert!(matches_selector(&doc, app, "html div").expect("parse"));
        assert!(!matches_selector(&doc, app, "span").expect("parse"));
        assert!(!matches_selector(&doc, app, ".card.missing").expect("parse"));
    }

    #[test]
    fn matches_attribute_selectors_and_pseudo() {
        let (doc, app) = test_doc();
        assert!(matches_selector(&doc, app, "[id=\"app\"]").expect("parse"));
        assert!(matches_selector(&doc, app, "[class~=\"active\"]").expect("parse"));
        assert!(matches_selector(&doc, app, "[id^=\"ap\"]").expect("parse"));
        assert!(matches_selector(&doc, app, "div:not(.missing)").expect("parse"));
        let label = doc.get_element_by_id("app").expect("app");
        let _ = label;
    }

    #[test]
    fn matches_stylesheet_rules_and_collects_declarations() {
        let (doc, app) = test_doc();
        let sheet = super::super::parse_stylesheet(
            "body { color: black; } div.card { color: red; display: flex; } .missing { color: blue; }",
        );
        let declarations = sheet.matching_declarations(&doc, app);
        assert_eq!(declarations.len(), 1, "只有 div.card 应匹配");
        assert_eq!(sheet.matching_rule_count(&doc, app), 1);
        assert_eq!(declarations[0].declarations().len(), 2);
    }

    #[test]
    fn malformed_selector_recovers_without_panic() {
        let (doc, app) = test_doc();
        // Stylo 的选择器解析器采用 CSS 错误恢复策略：畸形选择器可能被恢复或丢弃，
        // 但不得 panic，且不会错误地匹配。
        let matched = matches_selector(&doc, app, "div[unclosed");
        assert!(!matched.unwrap_or(false));
    }

    #[test]
    fn escaped_identifiers_and_attribute_names_match_dom_values() {
        let doc = Document::parse_html(
            r#"<html><body><div id="a.b" class="x:y" data:k="v"></div></body></html>"#,
        );
        let node = doc.get_element_by_id("a.b").expect("a.b");
        assert!(matches_selector(&doc, node, r"#a\.b").expect("parse"));
        assert!(matches_selector(&doc, node, r".x\:y").expect("parse"));
        assert!(matches_selector(&doc, node, r#"[data\:k="v"]"#).expect("parse"));
    }

    #[test]
    fn dynamic_pseudo_classes_track_dom_state() {
        let mut doc = Document::parse_html(
            r#"<html><body>
                <input id="in" placeholder="p">
                <textarea id="ta" placeholder="p">hello</textarea>
                <div id="wrap"><input id="inner"></div>
                <input id="chk" type="checkbox" checked>
                <input id="unchk" type="checkbox">
            </body></html>"#,
        );
        let input = doc.get_element_by_id("in").expect("in");
        let ta = doc.get_element_by_id("ta").expect("ta");
        let wrap = doc.get_element_by_id("wrap").expect("wrap");
        let inner = doc.get_element_by_id("inner").expect("inner");
        let chk = doc.get_element_by_id("chk").expect("chk");
        let unchk = doc.get_element_by_id("unchk").expect("unchk");

        assert!(matches_selector(&doc, input, ":placeholder-shown").expect("parse"));
        assert!(
            !matches_selector(&doc, ta, ":placeholder-shown").expect("parse"),
            "textarea 已有文本时不应显示 placeholder"
        );
        doc.set_text_content(ta, "").expect("clear textarea");
        assert!(matches_selector(&doc, ta, ":placeholder-shown").expect("parse"));
        let text = doc.create_text("typed");
        doc.append_child(ta, text).expect("append text");
        assert!(
            !matches_selector(&doc, ta, ":placeholder-shown").expect("parse"),
            "追加文本后不应显示 placeholder"
        );
        doc.remove_child(ta, text).expect("remove text");
        assert!(matches_selector(&doc, ta, ":placeholder-shown").expect("parse"));

        doc.set_attribute(input, "value", "x").expect("set value");
        assert!(!matches_selector(&doc, input, ":placeholder-shown").expect("parse"));
        doc.remove_attribute(input, "value").expect("remove value");
        assert!(matches_selector(&doc, input, ":placeholder-shown").expect("parse"));

        assert!(matches_selector(&doc, chk, ":checked").expect("parse"));
        assert!(!matches_selector(&doc, unchk, ":checked").expect("parse"));
        doc.set_dynamic_state(unchk, |state| state.checked = true);
        assert!(matches_selector(&doc, unchk, ":checked").expect("parse"));

        assert!(!matches_selector(&doc, wrap, ":focus-within").expect("parse"));
        doc.set_dynamic_state(inner, |state| state.focus = true);
        assert!(matches_selector(&doc, wrap, ":focus-within").expect("parse"));
        assert!(matches_selector(&doc, inner, ":focus-within").expect("parse"));
    }

    #[test]
    fn non_element_node_reports_error_without_panicking() {
        let doc = Document::parse_html("<html><body>hello</body></html>");
        let text = doc
            .preorder(doc.document_node())
            .expect("preorder")
            .into_iter()
            .find(|id| matches!(doc.node(*id).map(|n| n.kind()), Some(NodeKind::Text(_))))
            .expect("text node");
        assert!(doc.element(text).is_none());

        assert!(matches_selector(&doc, text, "div").is_err());
        let sheet = super::super::parse_stylesheet("div { color: red; }");
        assert!(sheet.matching_declarations(&doc, text).is_empty());
        assert_eq!(sheet.matching_rule_count(&doc, text), 0);
    }
}
