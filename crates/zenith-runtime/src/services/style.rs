//! 样式计算服务：将样式表 + 行内样式级联成每个元素的 [`ComputedStyle`]。
//!
//! 依赖方向：`services::style` 依赖 `domain`（DOM / 样式纯值）与 `services::stylo`；
//! 布局与样式缓存都调用 [`compute_all_styles`]。

use std::sync::Arc;

use crate::domain::document::{Document, NodeId};
use crate::services::stylo::{
    CompiledSheet, ComputedStyle, ParsedStylesheet, cascade_inline_only, compiled_sheet,
    compute_style_from_cascade, merge_cascaded_into,
};

/// 为每个元素计算样式（沿 DOM 前序，带父元素继承）。
///
/// 使用预编译扁平规则表（[`CompiledSheet`]）：选择器分桶、候选规则共用匹配上下文。
pub fn compute_all_styles(
    document: &Document,
    sheets: &[&ParsedStylesheet],
    viewport: (f32, f32),
) -> Vec<Option<ComputedStyle>> {
    let compiled: Vec<Arc<CompiledSheet>> =
        sheets.iter().map(|sheet| compiled_sheet(sheet)).collect();
    let mut styles: Vec<Option<ComputedStyle>> = vec![None; document.len()];
    let order = document
        .preorder(document.document_node())
        .unwrap_or_default();
    for node in order {
        if document.element(node).is_none() {
            continue;
        }
        let parent_style = nearest_ancestor_element(document, node)
            .and_then(|parent| styles.get(parent.0 as usize))
            .and_then(|style| style.as_ref());
        let cascaded = if let Some(first) = compiled.first() {
            let mut merged = first.cascade_for(document, node, viewport);
            for sheet in &compiled[1..] {
                merge_cascaded_into(&mut merged, sheet.cascade_for(document, node, viewport));
            }
            merged
        } else {
            // 无样式表时仍要应用行内 `style` 属性。
            cascade_inline_only(document, node)
        };
        let style = compute_style_from_cascade(document, node, &cascaded, parent_style);
        styles[node.0 as usize] = Some(style);
    }
    styles
}

/// 最近的祖先元素（跳过文本/注释节点）。
pub fn nearest_ancestor_element(document: &Document, node: NodeId) -> Option<NodeId> {
    let mut current = document.parent(node).ok().flatten();
    while let Some(id) = current {
        if document.element(id).is_some() {
            return Some(id);
        }
        current = document.parent(id).ok().flatten();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::stylo::{Display, Rgba, parse_stylesheet};

    #[test]
    fn compute_all_styles_applies_cascade_and_inheritance() {
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"color: rgb(1, 2, 3)\"><span id=\"b\">x</span></div></body></html>",
        );
        let sheet = parse_stylesheet("span { font-weight: bold; } div { display: flex; }");
        let styles = compute_all_styles(&document, &[&sheet], (800.0, 600.0));
        let a = document.get_element_by_id("a").expect("a");
        let b = document.get_element_by_id("b").expect("b");
        let a_style = styles[a.0 as usize].as_ref().expect("a style");
        let b_style = styles[b.0 as usize].as_ref().expect("b style");
        assert_eq!(
            a_style.color,
            Rgba {
                r: 1,
                g: 2,
                b: 3,
                a: 255
            }
        );
        assert_eq!(a_style.display, Display::Flex);
        assert_eq!(b_style.color, a_style.color, "子元素应继承父元素颜色");
        assert_eq!(b_style.font_weight, 700.0);
    }

    #[test]
    fn later_sheet_overrides_earlier_sheet_and_typed_values() {
        let document = Document::parse_html("<html><body><div id=\"a\">x</div></body></html>");
        let first = parse_stylesheet("div { color: red; font-weight: bold; }");
        let second = parse_stylesheet("div { color: blue; }");
        let styles = compute_all_styles(&document, &[&first, &second], (800.0, 600.0));
        let a = document.get_element_by_id("a").expect("a");
        let style = styles[a.0 as usize].as_ref().expect("style");
        // 后一张表的 color 覆盖前一张（blue）。
        assert_eq!(
            style.color,
            Rgba {
                r: 0,
                g: 0,
                b: 255,
                a: 255
            }
        );
        // 前一张表的 font-weight 保留（后一张未声明）。
        assert_eq!(style.font_weight, 700.0);
    }

    #[test]
    fn inline_style_overrides_sheets() {
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"color: rgb(9, 8, 7)\">x</div></body></html>",
        );
        let sheet = parse_stylesheet("div { color: rgb(1, 1, 1); }");
        let styles = compute_all_styles(&document, &[&sheet], (800.0, 600.0));
        let a = document.get_element_by_id("a").expect("a");
        let style = styles[a.0 as usize].as_ref().expect("style");
        assert_eq!(
            style.color,
            Rgba {
                r: 9,
                g: 8,
                b: 7,
                a: 255
            }
        );
    }

    #[test]
    fn styled_elements_without_sheets_still_apply_inline_attribute() {
        let document = Document::parse_html(
            "<html><body><div id=\"a\" style=\"display: flex\">x</div></body></html>",
        );
        let styles = compute_all_styles(&document, &[], (800.0, 600.0));
        let a = document.get_element_by_id("a").expect("a");
        let style = styles[a.0 as usize].as_ref().expect("style");
        assert_eq!(style.display, Display::Flex);
    }

    #[test]
    fn nearest_ancestor_skips_text_nodes() {
        let document = Document::parse_html("<html><body><div id=\"a\">text</div></body></html>");
        let div = document.get_element_by_id("a").expect("a");
        let body = document.get_element_by_id("body").or_else(|| {
            document
                .preorder(document.document_node())
                .unwrap_or_default()
                .into_iter()
                .find(|node| {
                    document
                        .element(*node)
                        .is_some_and(|element| element.tag_name() == "body")
                })
        });
        let body = body.expect("body");
        assert_eq!(nearest_ancestor_element(&document, div), Some(body));
        // body 的最近元素祖先是 html；document 节点没有元素祖先。
        let html = document
            .preorder(document.document_node())
            .unwrap_or_default()
            .into_iter()
            .find(|node| {
                document
                    .element(*node)
                    .is_some_and(|element| element.tag_name() == "html")
            })
            .expect("html");
        assert_eq!(nearest_ancestor_element(&document, body), Some(html));
        assert_eq!(
            nearest_ancestor_element(&document, document.document_node()),
            None
        );
    }
}
