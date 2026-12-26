//! CSS 级联（cascade）层。
//!
//! 在 [`super::matching`] 的选择器匹配之上，遍历样式表中的 `CssRule::Style`
//! 规则，按 CSS 级联优先级：
//!
//! 1. `!important`；
//! 2. 行内样式（同一 important 级别高于作者选择器）；
//! 3. 选择器 specificity；
//! 4. 源顺序（靠后者胜出）。
//!
//! 为每个元素产出「长手属性名 → 最终 CSS 值文本」的映射，供
//! [`super::computed`] 解析为强类型 [`super::computed::ComputedStyle`]。

use std::collections::{BTreeMap, HashMap};

use selectors::matching::{
    MatchingContext, MatchingForInvalidation, MatchingMode, NeedsSelectorFlags, SelectorCaches,
};
use style::context::QuirksMode;
use style::properties::{Importance, PropertyDeclarationBlock};
use style::selector_parser::PseudoElement;
use style::stylesheets::CssRule;

use super::ParsedStylesheet;
use super::matching::StyleElement;
use super::typed::{TypedDeclaration, extract_typed_declaration};
use crate::services::dom::{Document, NodeId};

/// 单个声明的级联优先级；字段顺序即比较顺序（`derive(Ord)`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Priority {
    important: bool,
    inline: bool,
    specificity: u32,
    order: u32,
}

/// 级联结果：长手属性名到最终 CSS 值文本（按属性名排序，便于确定性测试）。
///
/// 可静态转换的声明另存类型化值（`typed`），供 [`super::computed`] 优先消费。
/// `before` / `after` 保存伪元素的级联声明（若选择器匹配 `::before`/`::after`）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CascadedStyle {
    declarations: BTreeMap<String, String>,
    typed: BTreeMap<String, TypedDeclaration>,
    pub(crate) before: Option<Box<CascadedStyle>>,
    pub(crate) after: Option<Box<CascadedStyle>>,
    pub(crate) placeholder: Option<Box<CascadedStyle>>,
}

impl CascadedStyle {
    /// 取某个长手属性的最终值文本。
    pub fn get(&self, property: &str) -> Option<&str> {
        self.declarations.get(property).map(String::as_str)
    }

    /// 取某个长手属性的类型化值（若该声明可静态转换）。
    pub(crate) fn typed_get(&self, property: &str) -> Option<&TypedDeclaration> {
        self.typed.get(property)
    }

    /// 是否存在该属性。
    pub fn contains(&self, property: &str) -> bool {
        self.declarations.contains_key(property)
    }

    /// 迭代所有最终生效的（属性名, 值）对。
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.declarations
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }

    /// 生效属性数量。
    pub fn len(&self) -> usize {
        self.declarations.len()
    }

    /// 是否没有任何声明。
    pub fn is_empty(&self) -> bool {
        self.declarations.is_empty()
    }

    /// 从已展开的声明表构造（供自定义属性替换后的值表使用）。
    pub fn from_declarations(declarations: BTreeMap<String, String>) -> Self {
        Self {
            declarations,
            typed: BTreeMap::new(),
            before: None,
            after: None,
            placeholder: None,
        }
    }

    /// 同时携带文本表与类型化值表构造。
    pub(crate) fn from_parts(
        declarations: BTreeMap<String, String>,
        typed: BTreeMap<String, TypedDeclaration>,
    ) -> Self {
        Self {
            declarations,
            typed,
            before: None,
            after: None,
            placeholder: None,
        }
    }

    /// 拆出文本表与类型化值表（消费自身，供多样式表零拷贝合并）。
    pub(crate) fn into_parts(
        self,
    ) -> (BTreeMap<String, String>, BTreeMap<String, TypedDeclaration>) {
        (self.declarations, self.typed)
    }
}

/// 单个属性名当前胜出的声明（优先级 + 文本 + 可选的类型化值）。
struct WinningDeclaration {
    priority: Priority,
    value: String,
    typed: Option<TypedDeclaration>,
}

/// 把一段声明块按优先级写入级联表。
fn apply_block(
    block: &PropertyDeclarationBlock,
    base: Priority,
    cascade: &mut HashMap<String, WinningDeclaration>,
) {
    for (declaration, importance) in block.declaration_importance_iter() {
        let typed = extract_typed_declaration(declaration);
        let mut name = declaration.id().name().into_owned();
        let mut value = String::new();
        if declaration.to_css(&mut value).is_err() {
            value.clear();
        }
        if value.trim().is_empty() {
            // 含 `var()` 的简写声明：Stylo 的长手 `to_css` 为空，取回原始文本与来源简写名。
            if let Some((source_name, raw)) = declaration.unparsed_variable_declaration() {
                if !raw.trim().is_empty() {
                    name = source_name;
                    value = raw;
                }
            }
        }
        if value.trim().is_empty() && typed.is_none() {
            continue;
        }
        let priority = Priority {
            important: importance == Importance::Important,
            inline: base.inline,
            specificity: base.specificity,
            order: base.order,
        };
        match cascade.get(&name) {
            Some(current) if current.priority > priority => {}
            _ => {
                cascade.insert(
                    name,
                    WinningDeclaration {
                        priority,
                        value,
                        typed,
                    },
                );
            }
        }
    }
}

/// 选择器匹配的伪元素类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PseudoKind {
    None,
    Before,
    After,
    Placeholder,
    /// 其它伪元素（::selection 等）暂不支持。
    Unsupported,
}

/// 在给定匹配上下文里判断选择器是否匹配元素，并识别它针对的伪元素。
fn selector_matches(
    element: &StyleElement<'_>,
    selector: &selectors::parser::Selector<style::selector_parser::SelectorImpl>,
    caches: &mut SelectorCaches,
) -> PseudoKind {
    let pseudo = match selector.pseudo_element() {
        None => PseudoKind::None,
        Some(pe) if pe.is_before() => PseudoKind::Before,
        Some(pe) if pe.is_after() => PseudoKind::After,
        Some(pe) if matches!(pe, PseudoElement::Placeholder) => PseudoKind::Placeholder,
        Some(_) => PseudoKind::Unsupported,
    };
    // ForStatelessPseudoElement 只能用于带伪元素的 selector，普通 selector 用它会 panic。
    let mode = if pseudo == PseudoKind::None {
        MatchingMode::Normal
    } else {
        MatchingMode::ForStatelessPseudoElement
    };
    let mut context = MatchingContext::new(
        mode,
        None,
        caches,
        QuirksMode::NoQuirks,
        NeedsSelectorFlags::No,
        MatchingForInvalidation::No,
    );
    // 注意：`scope_element` 只在 `:scope` 伪类时生效；设为自身会改变语义，
    // 这里不设（与浏览器样式表规则匹配一致）。
    let matched = selectors::matching::matches_selector(selector, 0, None, *element, &mut context);
    if matched {
        pseudo
    } else {
        PseudoKind::Unsupported
    }
}

/// 计算一个元素经作者样式表（按传入顺序）与行内样式级联后的结果。
///
/// `viewport` 用于求值 `@media` 规则；不满足媒体条件的规则跳过。
pub fn cascade_style(
    document: &Document,
    node: NodeId,
    sheets: &[&ParsedStylesheet],
    viewport: (f32, f32),
) -> CascadedStyle {
    let Some(element) = StyleElement::new(document, node) else {
        return CascadedStyle::default();
    };
    let mut cascade: HashMap<String, WinningDeclaration> = HashMap::new();
    let mut before_cascade: HashMap<String, WinningDeclaration> = HashMap::new();
    let mut after_cascade: HashMap<String, WinningDeclaration> = HashMap::new();
    let mut placeholder_cascade: HashMap<String, WinningDeclaration> = HashMap::new();
    let mut order: u32 = 0;
    let mut caches = SelectorCaches::default();
    let media_viewport = super::MediaViewport::new(viewport.0, viewport.1);

    for sheet in sheets {
        let guard = sheet.stylesheet.shared_lock.read();
        let contents = sheet.stylesheet.contents.read_with(&guard);
        cascade_rules(
            &contents.rules(&guard),
            &guard,
            &element,
            &mut caches,
            &mut cascade,
            &mut before_cascade,
            &mut after_cascade,
            &mut placeholder_cascade,
            &mut order,
            media_viewport,
        );
    }

    // 行内样式：同一 important 级别下高于任何作者选择器。
    if let Some(inline_text) = document.get_attribute(node, "style") {
        let inline = super::parse_inline_style(inline_text);
        let base = Priority {
            important: false,
            inline: true,
            specificity: u32::MAX,
            order: u32::MAX,
        };
        apply_block(inline.block(), base, &mut cascade);
    }

    // CSS Animations 的当前帧：覆盖普通声明（含行内），但不覆盖 `!important`。
    if let Some(animation_text) = document.animation_style(node) {
        let animation = super::parse_inline_style(animation_text);
        let base = Priority {
            important: false,
            inline: true,
            specificity: u32::MAX,
            order: u32::MAX,
        };
        let mut animation_cascade: HashMap<String, WinningDeclaration> = HashMap::new();
        apply_block(animation.block(), base, &mut animation_cascade);
        for (name, declaration) in animation_cascade {
            let important_existing = cascade
                .get(&name)
                .is_some_and(|current| current.priority.important);
            if important_existing {
                continue;
            }
            cascade.insert(name, declaration);
        }
    }

    let to_style = |cascade: HashMap<String, WinningDeclaration>| {
        let mut declarations = BTreeMap::new();
        let mut typed = BTreeMap::new();
        for (name, entry) in cascade {
            declarations.insert(name.clone(), entry.value);
            if let Some(value) = entry.typed {
                typed.insert(name, value);
            }
        }
        CascadedStyle {
            declarations,
            typed,
            before: None,
            after: None,
            placeholder: None,
        }
    };
    // 伪元素只有在有声明时才生成（content 检查放到计算层）。
    let before = (!before_cascade.is_empty()).then(|| Box::new(to_style(before_cascade)));
    let after = (!after_cascade.is_empty()).then(|| Box::new(to_style(after_cascade)));
    let placeholder =
        (!placeholder_cascade.is_empty()).then(|| Box::new(to_style(placeholder_cascade)));
    let mut result = to_style(cascade);
    result.before = before;
    result.after = after;
    result.placeholder = placeholder;
    result
}

/// 递归级联规则列表；遇到 `Media` 规则先按视口求值，匹配则进入内层。
#[allow(clippy::too_many_arguments)]
fn cascade_rules(
    rules: &[CssRule],
    guard: &style::shared_lock::SharedRwLockReadGuard,
    element: &StyleElement<'_>,
    caches: &mut SelectorCaches,
    cascade: &mut HashMap<String, WinningDeclaration>,
    before_cascade: &mut HashMap<String, WinningDeclaration>,
    after_cascade: &mut HashMap<String, WinningDeclaration>,
    placeholder_cascade: &mut HashMap<String, WinningDeclaration>,
    order: &mut u32,
    viewport: super::MediaViewport,
) {
    for rule in rules {
        match rule {
            CssRule::Style(style_rule) => {
                let style_rule = style_rule.read_with(guard);
                let block = style_rule.block.read_with(guard);
                *order = order.wrapping_add(1);
                for selector in style_rule.selectors.slice() {
                    let target = selector_matches(element, selector, caches);
                    if target == PseudoKind::Unsupported {
                        continue;
                    }
                    let base = Priority {
                        important: false,
                        inline: false,
                        specificity: selector.specificity(),
                        order: *order,
                    };
                    match target {
                        PseudoKind::Before => apply_block(&block, base, &mut *before_cascade),
                        PseudoKind::After => apply_block(&block, base, &mut *after_cascade),
                        PseudoKind::Placeholder => {
                            apply_block(&block, base, &mut *placeholder_cascade)
                        }
                        PseudoKind::None => apply_block(&block, base, &mut *cascade),
                        PseudoKind::Unsupported => continue,
                    }
                }
            }
            CssRule::Media(media_rule) => {
                let rule = media_rule;
                let query = {
                    use stylo_traits::ToCss;
                    let list = rule.media_queries.read_with(guard);
                    let mut out = String::new();
                    for mq in &list.media_queries {
                        let mut text = String::new();
                        if mq
                            .to_css(&mut stylo_traits::CssWriter::new(&mut text))
                            .is_ok()
                        {
                            if !out.is_empty() {
                                out.push_str(", ");
                            }
                            out.push_str(text.trim());
                        }
                    }
                    out
                };
                if !super::media_matches(&query, viewport) {
                    continue;
                }
                let inner = rule.rules.read_with(guard);
                cascade_rules(
                    &inner.0,
                    guard,
                    element,
                    caches,
                    &mut *cascade,
                    &mut *before_cascade,
                    &mut *after_cascade,
                    &mut *placeholder_cascade,
                    order,
                    viewport,
                );
            }
            _ => {}
        }
    }
}

/// 预序列化声明块——分界线以上是 cascade 实现（见 `cascade_style`）。
#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::dom::Document;

    fn doc() -> (Document, NodeId) {
        let doc = Document::parse_html(
            "<html><body><div id=\"app\" class=\"card\"><span>Hi</span></div></body></html>",
        );
        let app = doc.get_element_by_id("app").expect("app");
        (doc, app)
    }

    #[test]
    fn pseudo_before_cascade_collected() {
        let (doc, app) = doc();
        let sheet = super::super::parse_stylesheet(
            "#app::before { content: ''; display: block; padding-bottom: 84%; width: 100%; }",
        );
        let cascaded = cascade_style(&doc, app, &[&sheet], (1280.0, 720.0));
        assert!(cascaded.before.is_some(), "::before 级联应被收集");
        let before = cascaded.before.as_ref().unwrap();
        assert_eq!(before.get("content"), Some("\"\""), "content 值");
        assert_eq!(before.get("padding-bottom"), Some("84%"));
        assert_eq!(before.get("display"), Some("block"));
    }

    #[test]
    fn specificity_wins() {
        let (doc, app) = doc();
        let sheet = super::super::parse_stylesheet("div { color: blue; } #app { color: red; }");
        let cascaded = cascade_style(&doc, app, &[&sheet], (1280.0, 720.0));
        assert_eq!(cascaded.get("color"), Some("red"));
    }

    #[test]
    fn later_rule_wins_on_tie() {
        let (doc, app) = doc();
        let sheet = super::super::parse_stylesheet("div { color: red; } div { color: blue; }");
        let cascaded = cascade_style(&doc, app, &[&sheet], (1280.0, 720.0));
        assert_eq!(cascaded.get("color"), Some("blue"));
    }

    #[test]
    fn important_beats_higher_specificity() {
        let (doc, app) = doc();
        let sheet =
            super::super::parse_stylesheet("div { color: red !important; } #app { color: blue; }");
        let cascaded = cascade_style(&doc, app, &[&sheet], (1280.0, 720.0));
        assert_eq!(cascaded.get("color"), Some("red"));
    }

    #[test]
    fn important_from_div_beats_normal_id() {
        let (doc, app) = doc();
        let sheet =
            super::super::parse_stylesheet("#app { color: blue; } div { color: red !important; }");
        let cascaded = cascade_style(&doc, app, &[&sheet], (1280.0, 720.0));
        assert_eq!(cascaded.get("color"), Some("red"));
    }

    #[test]
    fn inline_beats_author_stylesheet() {
        let doc = Document::parse_html(
            "<html><body><div id=\"app\" style=\"color: blue\"></div></body></html>",
        );
        let app = doc.get_element_by_id("app").expect("app");
        let sheet = super::super::parse_stylesheet("#app { color: red; }");
        let cascaded = cascade_style(&doc, app, &[&sheet], (1280.0, 720.0));
        assert_eq!(cascaded.get("color"), Some("blue"));
    }

    #[test]
    fn shorthands_expand_to_longhands() {
        let (doc, app) = doc();
        let sheet = super::super::parse_stylesheet("div { margin: 1px 2px 3px 4px; }");
        let cascaded = cascade_style(&doc, app, &[&sheet], (1280.0, 720.0));
        assert_eq!(cascaded.get("margin-top"), Some("1px"));
        assert_eq!(cascaded.get("margin-right"), Some("2px"));
        assert_eq!(cascaded.get("margin-bottom"), Some("3px"));
        assert_eq!(cascaded.get("margin-left"), Some("4px"));
    }
}
