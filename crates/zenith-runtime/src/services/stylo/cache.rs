//! 样式计算缓存：规则预编译与按 DOM 版本失效的整表样式缓存。
//!
//! 不改变选择器匹配语义（仍由 Stylo 的 `matches_selector` 判定，只做剪枝与复用）：
//!
//! 1. [`CompiledSheet`]：声明块预序列化，选择器按最右复合选择器分桶（tag/id/class），
//!    每次匹配只给候选规则建一次 `MatchingContext`；
//! 2. [`StyleCache`]：DOM（`Document::revision()`）与视口未变时直接复用上一帧
//!    `Vec<Option<ComputedStyle>>`，否则重算但复用 `CompiledSheet`。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use style::context::QuirksMode;
use style::properties::{Importance, PropertyDeclarationBlock};
use style::stylesheets::CssRule;

use super::ParsedStylesheet;
use super::cascade::CascadedStyle;
use super::matching::StyleElement;
use super::typed::TypedDeclaration;
use crate::domain::document::ElementDynamicState;
use crate::services::dom::{Document, NodeId};
use crate::services::stylo::computed::ComputedStyle;

/// 单条声明的编译结果（文本 + 类型化值）。
#[derive(Clone, Debug)]
pub struct CompiledDeclaration {
    pub name: String,
    pub value: String,
    pub typed: Option<TypedDeclaration>,
    pub important: bool,
}

/// 编译后的单条规则（一个选择器对应一条）。
pub struct CompiledRule {
    /// 规则序号（级联 source order）。
    pub order: u32,
    /// 选择器特异性。
    pub specificity: u32,
    /// 选择器在最右复合选择器上的静态索引键。
    pub key: SelectorKey,
    /// 声明列表（预序列化）。
    pub declarations: Vec<CompiledDeclaration>,
    /// 该规则是否可用（false = 伪元素规则，跳过）。
    pub usable: bool,
    /// 所在 `@media` 的媒体查询文本（顶层为 `None`；嵌套媒体用 `and` 拼接）。
    pub media: Option<String>,
    /// 选择器（`ThinArc` 内部，克隆仅增引用计数）。
    pub stylo_selector: SelectorImpl,
    /// 该规则针对的伪元素（Before/After/None）。
    pub(crate) pseudo: super::cascade::PseudoKind,
}

type SelectorImpl = selectors::parser::Selector<style::selector_parser::SelectorImpl>;

/// 选择器静态索引键：用左剪枝跳过明显不匹配的规则。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectorKey {
    Tag(String),
    Id(String),
    Class(String),
    Any,
}

/// 编译后的样式表。
/// 进程级布局耗时诊断开关：环境变量只读一次。
fn profile_layout_enabled() -> bool {
    use std::sync::LazyLock;
    static PROFILE: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("ZEN_PROFILE_LAYOUT").is_some());
    *PROFILE
}

pub struct CompiledSheet {
    /// 每条选择器一条规则（按样式表出现顺序）。
    pub rules: Vec<CompiledRule>,
    /// 索引键 → 规则下标列表。
    pub buckets: HashMap<String, Vec<usize>>,
    /// 无静态键的规则下标。
    pub fallback: Vec<usize>,
    /// 含「祖先/兄弟动态伪类」规则的主体静态键（如 `.btn:hover svg` 的 `svg`）：
    /// 动态状态变化时重算这些主体。主体为 `:is()`/`:where()` 时递归展开取内部
    /// 复合选择器键（如 `:is(.a:hover, .b:hover)` → Class(a)/Class(b)）。
    pub state_subject_keys: Vec<SelectorKey>,
    /// 主体无法静态分桶的「祖先/兄弟动态伪类」规则下标（状态变化时逐节点精确匹配）。
    pub state_unkeyable_rules: Vec<usize>,
    /// 是否存在含组合器（后代/子/兄弟）的选择器：祖先/兄弟结构变化需纳入重算判据。
    pub has_descendant_rules: bool,
    /// 是否存在位置敏感的选择器（`:nth-*`/`:first-child`/`:only-child`/`:empty` 等）：
    /// 祖先/兄弟的子节点清单变化会让受影响子树重算。
    pub has_position_sensitive_rules: bool,
}

impl CompiledSheet {
    /// 编译一张样式表（结果按指针缓存，见 [`compiled_sheet`]）。
    ///
    /// 递归展开 `@media`：内层规则带上媒体查询文本，匹配时按当前视口求值。
    pub fn compile(sheet: &ParsedStylesheet) -> Self {
        let mut rules = Vec::new();
        let mut buckets: HashMap<String, Vec<usize>> = HashMap::new();
        let mut fallback = Vec::new();
        let mut order: u32 = 0;
        let guard = sheet.stylesheet().shared_lock.read();
        let contents = sheet.stylesheet().contents.read_with(&guard);
        compile_rules(
            contents.rules(&guard),
            &guard,
            None,
            &mut order,
            &mut rules,
            &mut buckets,
            &mut fallback,
        );
        let mut state_subject_keys: Vec<SelectorKey> = Vec::new();
        let mut state_unkeyable_rules: Vec<usize> = Vec::new();
        for (rule_index, rule) in rules.iter().enumerate() {
            if !is_state_dependent_selector(&rule.stylo_selector) {
                continue;
            }
            let keys = subject_static_keys(&rule.stylo_selector);
            if keys.is_empty() {
                state_unkeyable_rules.push(rule_index);
                continue;
            }
            for key in keys {
                if !state_subject_keys.contains(&key) {
                    state_subject_keys.push(key);
                }
            }
        }
        let has_descendant_rules = rules.iter().any(|rule| {
            use selectors::parser::Component;
            rule.stylo_selector
                .iter_raw_match_order()
                .any(|component| matches!(component, Component::Combinator(_)))
        });
        let has_position_sensitive_rules = rules.iter().any(|rule| {
            rule.stylo_selector
                .iter_raw_match_order()
                .any(selector_component_is_position_sensitive)
        });
        Self {
            rules,
            buckets,
            fallback,
            state_subject_keys,
            state_unkeyable_rules,
            has_descendant_rules,
            has_position_sensitive_rules,
        }
    }

    fn selector_of<'a>(&'a self, rule: &'a CompiledRule) -> &'a SelectorImpl {
        &rule.stylo_selector
    }

    /// 规则分布统计：`(总规则数, fallback规则数, 最大桶大小)`（诊断用）。
    pub fn stats(&self) -> (usize, usize, usize) {
        let max_bucket = self
            .buckets
            .values()
            .map(|list| list.len())
            .max()
            .unwrap_or(0);
        (self.rules.len(), self.fallback.len(), max_bucket)
    }

    /// 对一个元素做级联：先按静态键剪枝，再用 Stylo 完整匹配候选规则。
    ///
    /// `viewport` 用于求值 `@media` 规则；不满足媒体条件的规则跳过。
    pub fn cascade_for(
        &self,
        document: &Document,
        node: NodeId,
        viewport: (f32, f32),
    ) -> CascadedStyle {
        let Some(element) = StyleElement::new(document, node) else {
            return CascadedStyle::default();
        };
        let mut cascade: HashMap<String, Winning> = HashMap::new();
        let mut before_cascade: HashMap<String, Winning> = HashMap::new();
        let mut after_cascade: HashMap<String, Winning> = HashMap::new();
        let mut placeholder_cascade: HashMap<String, Winning> = HashMap::new();

        // 候选规则：fallback ∪ tag 桶 ∪ id 桶 ∪ class 桶（去重 + 保持规则顺序）。
        let mut candidate_indices: Vec<usize> = Vec::with_capacity(self.fallback.len() + 8);
        candidate_indices.extend_from_slice(&self.fallback);
        // 复用同一个键缓冲，避免每个桶键都格式化分配 `String`。
        let mut key = String::with_capacity(64);
        if let Some(tag) = document.element(node).map(|element| element.tag_name()) {
            key.clear();
            key.push('T');
            key.push(':');
            key.push_str(tag);
            if let Some(list) = self.buckets.get(&key) {
                candidate_indices.extend_from_slice(list);
            }
        }
        if let Some(id) = document.get_attribute(node, "id") {
            key.clear();
            key.push('#');
            key.push_str(id);
            if let Some(list) = self.buckets.get(&key) {
                candidate_indices.extend_from_slice(list);
            }
        }
        if let Some(classes) = document.get_attribute(node, "class") {
            for class in classes.split_whitespace() {
                key.clear();
                key.push('.');
                key.push_str(class);
                if let Some(list) = self.buckets.get(&key) {
                    candidate_indices.extend_from_slice(list);
                }
            }
        }
        candidate_indices.sort_unstable();
        candidate_indices.dedup();

        let mut caches = selectors::matching::SelectorCaches::default();
        let media_viewport = super::MediaViewport::new(viewport.0, viewport.1);
        for index in candidate_indices {
            let rule = &self.rules[index];
            if !rule.usable
                && rule.pseudo != super::cascade::PseudoKind::Before
                && rule.pseudo != super::cascade::PseudoKind::After
                && rule.pseudo != super::cascade::PseudoKind::Placeholder
            {
                continue;
            }
            if let Some(media) = &rule.media
                && !super::media_matches(media, media_viewport)
            {
                continue;
            }
            let selector = self.selector_of(rule);
            if !selector_matches(&element, selector, rule.pseudo, &mut caches) {
                continue;
            }
            let out = match rule.pseudo {
                super::cascade::PseudoKind::Before => &mut before_cascade,
                super::cascade::PseudoKind::After => &mut after_cascade,
                super::cascade::PseudoKind::Placeholder => &mut placeholder_cascade,
                _ => &mut cascade,
            };
            for declaration in &rule.declarations {
                let priority = (declaration.important, false, rule.specificity, rule.order);
                offer(
                    out,
                    declaration.name.clone(),
                    declaration.value.clone(),
                    declaration.typed.clone(),
                    priority,
                );
            }
        }

        // 行内样式：同一 important 级别下高于任何作者选择器。
        if let Some(inline_text) = document.get_attribute(node, "style") {
            let inline = super::parse_inline_style(inline_text);
            for (declaration, importance) in inline.block().declaration_importance_iter() {
                apply_declaration(
                    &mut cascade,
                    declaration,
                    importance == Importance::Important,
                    true,
                    u32::MAX,
                    u32::MAX,
                );
            }
        }

        // CSS Animations 的当前帧：覆盖普通声明（含行内），但不覆盖 `!important`。
        if let Some(animation_text) = document.animation_style(node) {
            let animation = super::parse_inline_style(animation_text);
            let mut animation_cascade: HashMap<String, Winning> = HashMap::new();
            for (declaration, _importance) in animation.block().declaration_importance_iter() {
                apply_declaration(
                    &mut animation_cascade,
                    declaration,
                    false,
                    true,
                    u32::MAX,
                    u32::MAX,
                );
            }
            for (name, declaration) in animation_cascade {
                let important_existing =
                    cascade.get(&name).is_some_and(|current| current.priority.0);
                if important_existing {
                    continue;
                }
                cascade.insert(name, declaration);
            }
        }

        let to_style = |cascade: HashMap<String, Winning>| {
            let mut declarations = std::collections::BTreeMap::new();
            let mut typed = std::collections::BTreeMap::new();
            for (name, entry) in cascade {
                declarations.insert(name.clone(), entry.value);
                if let Some(value) = entry.typed {
                    typed.insert(name, value);
                }
            }
            CascadedStyle::from_parts(declarations, typed)
        };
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
}

fn selector_matches(
    element: &StyleElement<'_>,
    selector: &SelectorImpl,
    pseudo: super::cascade::PseudoKind,
    caches: &mut selectors::matching::SelectorCaches,
) -> bool {
    use selectors::matching::{
        MatchingContext, MatchingForInvalidation, MatchingMode, NeedsSelectorFlags,
    };
    let mode = if pseudo == super::cascade::PseudoKind::None {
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
    selectors::matching::matches_selector(selector, 0, None, *element, &mut context)
}

/// 递归展开规则列表：`Style` 规则按选择器拆成 `CompiledRule`；`Media` 规则
/// 把媒体查询文本带到内层规则上（嵌套媒体用 `and` 拼接）。
#[allow(clippy::too_many_arguments)]
fn compile_rules(
    rules: &[CssRule],
    guard: &style::shared_lock::SharedRwLockReadGuard,
    media: Option<&str>,
    order: &mut u32,
    out: &mut Vec<CompiledRule>,
    buckets: &mut HashMap<String, Vec<usize>>,
    fallback: &mut Vec<usize>,
) {
    for rule in rules {
        match rule {
            CssRule::Style(style_rule) => {
                let style_rule = style_rule.read_with(guard);
                *order = order.wrapping_add(1);
                let block = style_rule.block.read_with(guard);
                let declarations = compile_block(block);
                for selector in style_rule.selectors.slice() {
                    let pseudo = match selector.pseudo_element() {
                        None => super::cascade::PseudoKind::None,
                        Some(pe) if pe.is_before() => super::cascade::PseudoKind::Before,
                        Some(pe) if pe.is_after() => super::cascade::PseudoKind::After,
                        Some(style::selector_parser::PseudoElement::Placeholder) => {
                            super::cascade::PseudoKind::Placeholder
                        }
                        Some(_) => super::cascade::PseudoKind::Unsupported,
                    };
                    // 伪元素规则也需作为候选（放 fallback），匹配时按 pseudo 分流。
                    let usable = !selector.has_pseudo_element();
                    let key = if usable {
                        classify_selector(selector)
                    } else {
                        SelectorKey::Any
                    };
                    let index = out.len();
                    if usable {
                        match &key {
                            SelectorKey::Tag(tag) => {
                                buckets.entry(format!("T:{tag}")).or_default().push(index)
                            }
                            SelectorKey::Id(id) => {
                                buckets.entry(format!("#{id}")).or_default().push(index)
                            }
                            SelectorKey::Class(class) => {
                                buckets.entry(format!(".{class}")).or_default().push(index)
                            }
                            SelectorKey::Any => fallback.push(index),
                        }
                    } else if pseudo == super::cascade::PseudoKind::Before
                        || pseudo == super::cascade::PseudoKind::After
                        || pseudo == super::cascade::PseudoKind::Placeholder
                    {
                        fallback.push(index);
                    }
                    out.push(CompiledRule {
                        order: *order,
                        specificity: selector.specificity(),
                        key,
                        declarations: declarations.clone(),
                        usable,
                        media: media.map(|m| m.to_owned()),
                        stylo_selector: selector.clone(),
                        pseudo,
                    });
                }
            }
            CssRule::Media(media_rule) => {
                let rule = media_rule;
                let query_text = media_queries_text(rule.media_queries.read_with(guard));
                let combined = match (media, query_text.is_empty()) {
                    (Some(outer), false) => format!("({outer}) and ({query_text})"),
                    (Some(outer), true) => outer.to_owned(),
                    (None, false) => query_text,
                    (None, true) => continue,
                };
                let inner = rule.rules.read_with(guard);
                compile_rules(
                    &inner.0,
                    guard,
                    Some(&combined),
                    order,
                    out,
                    buckets,
                    fallback,
                );
            }
            _ => {}
        }
    }
}

/// 把 `MediaList` 序列化成媒体查询文本（逗号分隔）。
fn media_queries_text(list: &style::media_queries::MediaList) -> String {
    use stylo_traits::ToCss;
    let mut out = String::new();
    for query in &list.media_queries {
        let mut text = String::new();
        if query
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
}

/// 预序列化声明块。
fn compile_block(block: &PropertyDeclarationBlock) -> Vec<CompiledDeclaration> {
    let mut out = Vec::with_capacity(block.declarations().len());
    for (declaration, importance) in block.declaration_importance_iter() {
        let typed = super::typed::extract_typed_declaration(declaration);
        let mut name = declaration.id().name().into_owned();
        let mut value = String::new();
        if declaration.to_css(&mut value).is_err() {
            value.clear();
        }
        if value.trim().is_empty()
            && let Some((source_name, raw)) = declaration.unparsed_variable_declaration()
            && !raw.trim().is_empty()
        {
            name = source_name;
            value = raw;
        }
        if value.trim().is_empty() && typed.is_none() {
            continue;
        }
        out.push(CompiledDeclaration {
            name,
            value,
            typed,
            important: importance == Importance::Important,
        });
    }
    out
}

/// 用最右复合选择器判定静态索引键。
fn classify_selector(selector: &SelectorImpl) -> SelectorKey {
    use selectors::parser::Component;
    // 组合器（后代 / 子 / 兄弟）规则的主体可能在左侧也可能在右侧，静态分桶容易
    // 漏掉（例如 `.parent>.child` 曾归到父 class 桶，子元素级联时永远拿不到）。
    // 这类规则统一放 fallback，保证候选完整；数量远少于普通 class 规则。
    let mut tag: Option<String> = None;
    let mut id: Option<String> = None;
    let mut class: Option<String> = None;
    for component in selector.iter_raw_match_order() {
        match component {
            Component::Combinator(_) => return SelectorKey::Any,
            Component::LocalName(local) => tag = Some(local.name.0.to_string()),
            Component::ID(value) => id = Some(value.0.to_string()),
            Component::Class(value) => {
                if class.is_none() {
                    class = Some(value.0.to_string());
                }
            }
            Component::ExplicitUniversalType
            | Component::ExplicitAnyNamespace
            | Component::ExplicitNoNamespace
            | Component::NonTSPseudoClass(_)
            | Component::Slotted(_) => {}
            // 属性、:is/:not/:has、:nth、关系选择器等无法静态判定。
            _ => return SelectorKey::Any,
        }
    }
    if let Some(id) = id {
        return SelectorKey::Id(id);
    }
    if let Some(class) = class {
        return SelectorKey::Class(class);
    }
    if let Some(tag) = tag {
        return SelectorKey::Tag(tag);
    }
    SelectorKey::Any
}

/// 动态伪类（:hover/:focus/...）是否出现在祖先/兄弟复合选择器上（即某条规则
/// 「靠祖先/兄弟的态」起作用）。判断只看 `iter_raw_match_order`：右到左，
/// 主体复合选择器在前，第一个组合器之后才算祖先/兄弟。
fn is_state_dependent_selector(selector: &SelectorImpl) -> bool {
    use selectors::parser::Component;
    use style::selector_parser::NonTSPseudoClass;
    let mut seen_combinator = false;
    for component in selector.iter_raw_match_order() {
        match component {
            Component::Combinator(_) => seen_combinator = true,
            Component::NonTSPseudoClass(pc)
                if seen_combinator
                    && matches!(
                        pc,
                        NonTSPseudoClass::Hover
                            | NonTSPseudoClass::Focus
                            | NonTSPseudoClass::FocusVisible
                            | NonTSPseudoClass::FocusWithin
                            | NonTSPseudoClass::Active
                            | NonTSPseudoClass::PlaceholderShown
                            | NonTSPseudoClass::Checked
                    ) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// 主体（最右复合选择器）的静态键集合：供「状态变化时哪些节点需要重算」的静态分桶使用。
///
/// `:is()`/`:where()` 递归展开内部复合选择器键（如 `:is(.a:hover, .b:hover)` →
/// `[Class(a), Class(b)]`）；`:not(.x)` 内部为反例，跳过。返回空表示无法静态分桶
/// （如 `*:hover`），调用方记入 `state_unkeyable_rules` 走精确匹配兜底。
fn subject_static_keys(selector: &SelectorImpl) -> Vec<SelectorKey> {
    use selectors::parser::Component;
    let mut keys: Vec<SelectorKey> = Vec::new();
    for component in selector.iter_raw_match_order() {
        if matches!(component, Component::Combinator(_)) {
            break;
        }
        match component {
            Component::LocalName(local) => {
                let key = SelectorKey::Tag(local.name.0.to_string());
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
            Component::ID(value) => {
                let key = SelectorKey::Id(value.0.to_string());
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
            Component::Class(value) => {
                let key = SelectorKey::Class(value.0.to_string());
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
            Component::Is(list) | Component::Where(list) | Component::Negation(list) => {
                // 主体是 `:is(...)`/`:where(...)` 时递归展开内部复合选择器，收集静态键。
                for inner in list.slice() {
                    collect_subject_keys(inner, &mut keys);
                }
            }
            _ => {}
        }
    }
    keys
}

/// 递归取内层复合选择器的静态键（处理 `:is` 内嵌套 `:not`/`:is` 与带组合器的相对选择器）。
fn collect_subject_keys(selector: &SelectorImpl, out: &mut Vec<SelectorKey>) {
    use selectors::parser::Component;
    for component in selector.iter_raw_match_order() {
        if matches!(component, Component::Combinator(_)) {
            break;
        }
        match component {
            Component::LocalName(local) => {
                let key = SelectorKey::Tag(local.name.0.to_string());
                if !out.contains(&key) {
                    out.push(key);
                }
            }
            Component::ID(value) => {
                let key = SelectorKey::Id(value.0.to_string());
                if !out.contains(&key) {
                    out.push(key);
                }
            }
            Component::Class(value) => {
                let key = SelectorKey::Class(value.0.to_string());
                if !out.contains(&key) {
                    out.push(key);
                }
            }
            Component::Is(list) | Component::Where(list) | Component::Negation(list) => {
                for inner in list.slice() {
                    collect_subject_keys(inner, out);
                }
            }
            _ => {}
        }
    }
}

/// 按 `(样式表地址, 规则数)` 缓存编译结果。
type CompiledSheetKey = (usize, usize);
type CompiledSheetCache = HashMap<CompiledSheetKey, Arc<CompiledSheet>>;
static COMPILED: OnceLock<Mutex<CompiledSheetCache>> = OnceLock::new();

/// 取（或编译）某张样式表的扁平规则表。
pub fn compiled_sheet(sheet: &ParsedStylesheet) -> Arc<CompiledSheet> {
    let map = COMPILED.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (sheet.id() as usize, sheet.rule_count());
    let mut guard = map.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(found) = guard.get(&key) {
        return Arc::clone(found);
    }
    let compiled = Arc::new(CompiledSheet::compile(sheet));
    guard.insert(key, Arc::clone(&compiled));
    compiled
}

/// 无样式表时：只做行内 `style` 属性的级联。
pub fn cascade_inline_only(document: &Document, node: NodeId) -> CascadedStyle {
    let mut cascade: HashMap<String, Winning> = HashMap::new();
    if let Some(inline_text) = document.get_attribute(node, "style") {
        let inline = super::parse_inline_style(inline_text);
        for (declaration, importance) in inline.block().declaration_importance_iter() {
            apply_declaration(
                &mut cascade,
                declaration,
                importance == Importance::Important,
                true,
                u32::MAX,
                u32::MAX,
            );
        }
    }
    let mut declarations = std::collections::BTreeMap::new();
    let mut typed = std::collections::BTreeMap::new();
    for (name, entry) in cascade {
        declarations.insert(name.clone(), entry.value);
        if let Some(value) = entry.typed {
            typed.insert(name, value);
        }
    }
    CascadedStyle::from_parts(declarations, typed)
}

/// 级联胜出项。
struct Winning {
    priority: (bool, bool, u32, u32),
    value: String,
    typed: Option<TypedDeclaration>,
}

fn offer(
    cascade: &mut HashMap<String, Winning>,
    name: String,
    value: String,
    typed: Option<TypedDeclaration>,
    priority: (bool, bool, u32, u32),
) {
    match cascade.get(&name) {
        Some(current) if current.priority > priority => {}
        _ => {
            cascade.insert(
                name,
                Winning {
                    priority,
                    value,
                    typed,
                },
            );
        }
    }
}

fn apply_declaration(
    cascade: &mut HashMap<String, Winning>,
    declaration: &style::properties::PropertyDeclaration,
    important: bool,
    inline: bool,
    specificity: u32,
    order: u32,
) {
    let typed = super::typed::extract_typed_declaration(declaration);
    let mut name = declaration.id().name().into_owned();
    let mut value = String::new();
    if declaration.to_css(&mut value).is_err() {
        value.clear();
    }
    if value.trim().is_empty()
        && let Some((source_name, raw)) = declaration.unparsed_variable_declaration()
        && !raw.trim().is_empty()
    {
        name = source_name;
        value = raw;
    }
    if value.trim().is_empty() && typed.is_none() {
        return;
    }
    offer(
        cascade,
        name,
        value,
        typed,
        (important, inline, specificity, order),
    );
}

/// 跨帧样式缓存：按 DOM 版本 + 视口 + 样式表集合失效，支持按元素签名增量重算。
///
/// 首次或全局失效时整表重算；之后只重算元素匹配签名变化的元素，其余复用上帧
/// `ComputedStyle`。签名覆盖自身 tag+属性、父元素签名链、父元素子元素清单哈希。
pub struct StyleCache {
    revision: u64,
    /// 上次计算样式时的动态状态版本（hover/focus/active/placeholder）。
    state_revision: u64,
    viewport: (f32, f32),
    sheets_ptr: (usize, usize),
    styles: Vec<Option<ComputedStyle>>,
    /// 每个节点的匹配签名（与 `styles` 同索引）。
    signatures: Vec<u64>,
    /// 每个节点的「自身结构签名」（不含祖先链）：区分「自身变了」与「祖先/兄弟变了」。
    structural: Vec<u64>,
    /// 每个节点的上一次动态状态（hover/focus/active/checked…）。
    dynamic: Vec<ElementDynamicState>,
    /// 上一次增量重算实际重算的节点数（测试/诊断用）。
    last_recomputed: usize,
    /// 上一次 [`Self::styles`] 计算中计算样式实际变化的元素节点。
    ///
    /// 包含受祖先动态伪类影响的主体（如 `.row:hover .actions`）：
    /// 它们不在 `Document` 的 dirty 列表里，但 taffy 增量布局必须同步。
    last_changed_nodes: Vec<NodeId>,
    /// 每个节点解析出的动画参数（`animation-*` 声明；无动画为 None）。
    animation_specs: Vec<Option<crate::services::stylo::AnimationSpec>>,
    /// 每个节点的计算样式是否含视口依赖维度（`vw`/`vh`/`calc(vw)`）。
    /// 视口变化且未跨 `@media` 断点时，只重算这些节点（以及其后代，含继承），
    /// 其余节点直接复用现有 `ComputedStyle`——把 1032 个元素的整表级联
    /// （~95ms）降到只处理真正依赖视口的少数节点。
    viewport_dependent: Vec<bool>,
    /// 复用缓冲：视口变化时「翻转的 `@media` 规则 → 命中节点」的受影响标记
    /// （按 styles 索引）。`mem::take` 取出用完归还，避免每次 resize 重新分配。
    reuse_viewport_affected: Vec<bool>,
    /// 复用缓冲：翻转的 `@media` 规则列表 `(编译表下标, 规则下标)`。
    reuse_flipped_rules: Vec<(usize, usize)>,
}

impl Default for StyleCache {
    fn default() -> Self {
        Self::new()
    }
}

impl StyleCache {
    pub fn new() -> Self {
        Self {
            revision: u64::MAX,
            state_revision: u64::MAX,
            viewport: (f32::NAN, f32::NAN),
            sheets_ptr: (0, 0),
            styles: Vec::new(),
            signatures: Vec::new(),
            structural: Vec::new(),
            dynamic: Vec::new(),
            last_recomputed: 0,
            last_changed_nodes: Vec::new(),
            animation_specs: Vec::new(),
            viewport_dependent: Vec::new(),
            reuse_viewport_affected: Vec::new(),
            reuse_flipped_rules: Vec::new(),
        }
    }

    /// 各节点的动画参数（与 `styles` 同索引）；供 CSS 动画引擎推进。
    pub fn animation_specs(&self) -> &[Option<crate::services::stylo::AnimationSpec>] {
        &self.animation_specs
    }

    /// 上一次增量重算实际重算的节点数（测试用）。
    pub fn last_recomputed(&self) -> usize {
        self.last_recomputed
    }

    /// 上一次 [`Self::styles`] 计算中计算样式实际发生变化的元素节点。
    pub fn last_changed_nodes(&self) -> &[NodeId] {
        &self.last_changed_nodes
    }

    /// 取当前样式表集合的指纹（用于缓存失效判断）。
    fn sheets_fingerprint(sheets: &[&ParsedStylesheet]) -> (usize, usize) {
        // 用样式表唯一 id 折叠，避免指针地址复用引起的误命中。
        let folded = sheets.iter().fold(0u64, |acc, sheet| {
            acc.wrapping_mul(31).wrapping_add(sheet.id())
        }) as usize;
        (folded, sheets.len())
    }

    /// 返回当前 DOM/视口对应的整表计算样式（必要时重算）。
    ///
    /// 与 `compute_all_styles` 语义一致，但：
    /// - DOM 未变（`Document::revision()` 相同）且视口/样式表未变时直接复用；
    /// - 需要重算时走 `CompiledSheet` 快速级联。
    pub fn styles(
        &mut self,
        document: &Document,
        sheets: &[&ParsedStylesheet],
        viewport: (f32, f32),
    ) -> &[Option<ComputedStyle>] {
        self.styles_with_changed(document, sheets, viewport).0
    }

    /// 同 [`Self::styles`]，并返回本次计算中「计算样式实际发生变化」的元素节点。
    ///
    /// 供增量布局把这些节点（含祖先 `:hover` 规则影响的主体）并入脏集。
    pub fn styles_with_changed(
        &mut self,
        document: &Document,
        sheets: &[&ParsedStylesheet],
        viewport: (f32, f32),
    ) -> (&[Option<ComputedStyle>], &[NodeId]) {
        let sheets_fp = Self::sheets_fingerprint(sheets);
        if self.revision == document.style_state_revision()
            && self.viewport == viewport
            && self.sheets_ptr == sheets_fp
        {
            // 纯文本变更可能新建文本节点：新节点无需 ComputedStyle，补 None。
            if self.styles.len() < document.len() {
                self.styles.resize(document.len(), None);
            }
            self.last_changed_nodes.clear();
            return (&self.styles, &self.last_changed_nodes);
        }
        // 首次 / 样式表变化 / 节点数缩小时整表重算；
        // 视口变化也需整表重算（`vw`/`vh`、百分比与媒体查询依赖视口）。
        let full = self.styles.is_empty()
            || self.sheets_ptr != sheets_fp
            || self.styles.len() > document.len();
        let state_changed = self.state_revision != document.state_revision();
        let position_sensitive = sheets
            .iter()
            .any(|sheet| compiled_sheet(sheet).has_position_sensitive_rules);
        if full {
            let order = document
                .preorder(document.document_node())
                .unwrap_or_default();
            self.styles = crate::services::layout::compute_all_styles(document, sheets, viewport);
            // 标记在 simplify 之前算（simplify 会把 vw/vh 换成 px）。
            self.viewport_dependent = self
                .styles
                .iter()
                .map(|style| {
                    style
                        .as_ref()
                        .is_some_and(crate::domain::style::style_has_viewport_unit)
                })
                .collect();
            for style in self.styles.iter_mut().flatten() {
                crate::services::stylo::simplify_style_dimensions(style, viewport);
            }
            self.signatures = compute_signatures(document, &order, position_sensitive);
            self.structural = compute_structural(document, &order);
            self.dynamic = order
                .iter()
                .map(|node| document.dynamic_state(*node))
                .collect();
            self.animation_specs = collect_animation_specs(document, sheets, viewport);
            // 全量重算不靠增量脏集同步（布局会整树重建），无需上报 changed nodes。
            self.last_changed_nodes.clear();
        } else {
            self.recompute_changed(
                document,
                sheets,
                viewport,
                self.viewport != viewport,
                state_changed,
            );
        }
        self.revision = document.style_state_revision();
        self.state_revision = document.state_revision();
        self.viewport = viewport;
        self.sheets_ptr = sheets_fp;
        (&self.styles, &self.last_changed_nodes)
    }

    /// 只重算匹配签名变化的元素（增量）；`viewport_changed` 为真时整表重算
    /// （`vw`/`vh` 与百分比依赖视口而不依赖签名）。
    fn recompute_changed(
        &mut self,
        document: &Document,
        sheets: &[&ParsedStylesheet],
        viewport: (f32, f32),
        viewport_changed: bool,
        state_changed: bool,
    ) {
        let len = document.len();
        if self.styles.len() < len {
            self.styles.resize(len, None);
        }
        if self.signatures.len() < len {
            self.signatures.resize(len, 0);
        }
        if self.structural.len() < len {
            self.structural.resize(len, 0);
        }
        if self.dynamic.len() < len {
            self.dynamic.resize(len, ElementDynamicState::default());
        }
        if self.animation_specs.len() < len {
            self.animation_specs.resize(len, None);
        }
        if self.viewport_dependent.len() < len {
            self.viewport_dependent.resize(len, false);
        }
        let profile = profile_layout_enabled();
        self.last_recomputed = 0;
        let t_comp = std::time::Instant::now();
        let compiled: Vec<Arc<CompiledSheet>> =
            sheets.iter().map(|sheet| compiled_sheet(sheet)).collect();
        let comp_us = t_comp.elapsed().as_micros();
        let has_descendant_rules = compiled.iter().any(|sheet| sheet.has_descendant_rules);
        let has_position_sensitive_rules = compiled
            .iter()
            .any(|sheet| sheet.has_position_sensitive_rules);
        // 视口变化（`viewport_changed`）时，避免整表级联重算（1000+ 元素，~95ms）：
        //   1. 未跨任何 `@media` 断点：只需重算真正依赖视口的节点（`vw`/`vh`/
        //      `calc(vw)`，`viewport_dependent` 标记；通常 1~几个）——其余节点样式与
        //      视口无关，直接复用；
        //   2. 跨了 `@media` 断点：只重算「翻转的 `@media` 规则的选择器命中的节点」
        //      （如 `@media (min-width:1920px){ .modal {...} }` 且 modal 未挂载时命中 0
        //      个，近乎零成本）；若无法预筛（无标记或某规则匹配不可枚举）则保守全量。
        let viewport_marked = self.viewport_dependent.len() >= len;
        let t_sig = std::time::Instant::now();
        let order = document
            .preorder(document.document_node())
            .unwrap_or_default();
        // 翻转的 `@media` 规则 → 命中节点集合（`affected`，按 styles 索引）。
        let mut viewport_affected: Vec<bool> = Vec::new();
        let mut flipped_rules: Vec<(usize, usize)> =
            std::mem::take(&mut self.reuse_flipped_rules);
        // 计算 media 翻转与受影响节点集合（仅当 viewport_changed）。
        let mut media_affected_marked = false;
        if viewport_changed {
            let old_vp = super::MediaViewport::new(self.viewport.0, self.viewport.1);
            let new_vp = super::MediaViewport::new(viewport.0, viewport.1);
            // 翻转的媒体规则列表：(编译表下标, 规则下标)。
            flipped_rules.clear();
            for (sheet_index, sheet) in compiled.iter().enumerate() {
                for (rule_index, rule) in sheet.rules.iter().enumerate() {
                    if let Some(media) = &rule.media
                        && super::media_matches(media, old_vp) != super::media_matches(media, new_vp)
                    {
                        flipped_rules.push((sheet_index, rule_index));
                    }
                }
            }
            if !flipped_rules.is_empty() {
                // 只对「翻转规则的选择器命中」的元素重算。复用缓冲，避免每次
                // resize 都 vec![false; len] 分配。
                viewport_affected = std::mem::take(&mut self.reuse_viewport_affected);
                viewport_affected.clear();
                viewport_affected.resize(len, false);
                let mut caches = selectors::matching::SelectorCaches::default();
                for node in &order {
                    let node = *node;
                    let Some(element) = StyleElement::new(document, node) else {
                        continue;
                    };
                    for (sheet_index, rule_index) in &flipped_rules {
                        let Some(rule) = compiled
                            .get(*sheet_index)
                            .and_then(|sheet| sheet.rules.get(*rule_index))
                        else {
                            continue;
                        };
                        if !rule.usable {
                            continue;
                        }
                        if selector_matches(&element, &rule.stylo_selector, rule.pseudo, &mut caches) {
                            let index = node.0 as usize;
                            if let Some(slot) = viewport_affected.get_mut(index) {
                                *slot = true;
                            }
                            break;
                        }
                    }
                }
                media_affected_marked = true;
            }
        }
        // 归还复用缓冲（下次 resize 直接复用容量，不再分配）。
        self.reuse_flipped_rules = flipped_rules;
        let media_flipped = media_affected_marked;
        let signatures = compute_signatures(document, &order, has_position_sensitive_rules);
        let structural_now = compute_structural(document, &order);
        let sig_us = t_sig.elapsed().as_micros();
        let t_loop = std::time::Instant::now();
        let mut recomputed = 0usize;
        let mut cascade_us = 0u64;
        let mut style_us = 0u64;
        let mut sig_changed_count = 0usize;
        let mut state_forced_count = 0usize;
        // 动态伪类出现在祖先复合选择器上的规则（如 `.btn:hover svg`）：主体不靠自身签名失效，
        // 状态变化时按 `state_subject_keys` 重算；无法分桶的少数规则进 `state_unkeyable_rules`
        // 做精确匹配。
        let mut state_keys: Vec<SelectorKey> = Vec::new();
        let mut state_unkeyable: Vec<(usize, usize)> = Vec::new(); // (编译表下标, 规则下标)
        if state_changed {
            for (sheet_index, sheet) in compiled.iter().enumerate() {
                for key in &sheet.state_subject_keys {
                    if !state_keys.contains(key) {
                        state_keys.push(key.clone());
                    }
                }
                for rule_index in &sheet.state_unkeyable_rules {
                    state_unkeyable.push((sheet_index, *rule_index));
                }
            }
        }
        if profile {
            eprintln!(
                "[style-cache] state_keys={:?}",
                state_keys
                    .iter()
                    .map(|k| match k {
                        SelectorKey::Any => "Any".to_owned(),
                        SelectorKey::Tag(t) => format!("Tag({t})"),
                        SelectorKey::Id(i) => format!("Id({i})"),
                        SelectorKey::Class(c) => format!("Class({c})"),
                    })
                    .collect::<Vec<_>>()
            );
        }
        // 仅在父样式变化时强制子节点重算（继承属性 color/font 等），避免 hover 导致整棵子树重算。
        let mut changed_style = vec![false; len];
        let mut changed_nodes: Vec<NodeId> = Vec::new();
        for node in &order {
            let node = *node;
            if document.element(node).is_none() {
                continue;
            }
            let index = node.0 as usize;
            let signature = signatures.get(index).copied().unwrap_or(0);
            let parent = nearest_ancestor_element(document, node);
            let parent_changed = parent
                .map(|p| changed_style.get(p.0 as usize).copied().unwrap_or(false))
                .unwrap_or(false);
            let signature_changed = !(self.signatures.get(index).copied() == Some(signature)
                && signature != 0
                && self.styles.get(index).and_then(|s| s.as_ref()).is_some());
            // 自身结构变化（tag/属性/直接子清单）→ 必须重算。
            let structural_changed =
                self.structural.get(index).copied() != structural_now.get(index).copied();
            // 自身动态状态变化（:hover / :focus / :checked…）→ 必须重算。
            let dynamic_changed = self.dynamic.get(index) != Some(&document.dynamic_state(node));
            // 祖先链变化（如 body 下插入新兄弟）：仅当样式表存在位置敏感选择器时才重算。
            let ancestor_changed = signature_changed && !structural_changed && !dynamic_changed;
            let need_for_ancestor =
                ancestor_changed && (has_descendant_rules || has_position_sensitive_rules);
            // 状态键命中或对少数不可分桶状态规则做精确匹配。
            let state_forced = state_changed
                && ((!state_keys.is_empty() && matches_state_key(document, node, &state_keys))
                    || (!state_unkeyable.is_empty()
                        && state_rule_matches(
                            document,
                            node,
                            viewport,
                            &compiled,
                            &state_unkeyable,
                        )));
            let viewport_needs_node = viewport_changed
                && ( !viewport_marked
                    || self.viewport_dependent.get(index).copied().unwrap_or(false)
                    || viewport_affected.get(index).copied().unwrap_or(false));
            if !viewport_needs_node
                && !parent_changed
                && !structural_changed
                && !dynamic_changed
                && !need_for_ancestor
                && !state_forced
            {
                continue;
            }
            recomputed += 1;
            if signature_changed {
                sig_changed_count += 1;
            }
            if state_forced {
                state_forced_count += 1;
            }
            let t_cascade = std::time::Instant::now();
            let parent_style = parent
                .and_then(|parent| self.styles.get(parent.0 as usize))
                .and_then(|style| style.clone());
            let cascaded = if let Some(first) = compiled.first() {
                let mut merged = first.cascade_for(document, node, viewport);
                for sheet in &compiled[1..] {
                    merge_cascaded_into(&mut merged, sheet.cascade_for(document, node, viewport));
                }
                merged
            } else {
                super::cascade_inline_only(document, node)
            };
            cascade_us += t_cascade.elapsed().as_micros() as u64;
            self.animation_specs[index] =
                crate::services::stylo::AnimationSpec::from_cascaded(&cascaded);
            let t_style = std::time::Instant::now();
            let mut style =
                super::compute_style_from_cascade(document, node, &cascaded, parent_style.as_ref());
            // 标记必须在 simplify **之前**算：simplify 会把 vw/vh 换成 px，
            // 之后再判就永远 false（resize 时就漏重算 100vh 这类节点）。
            let viewport_dependent = crate::domain::style::style_has_viewport_unit(&style);
            super::simplify_style_dimensions(&mut style, viewport);
            style_us += t_style.elapsed().as_micros() as u64;
            let differs = self.styles.get(index).and_then(|s| s.as_ref()) != Some(&style);
            // 记录该节点是否依赖视口（`vw`/`vh`/`calc(vw)`），供下次视口变化时
            // 只重算这些节点（未跨 `@media` 断点时的 fast path）。
            if self.viewport_dependent.len() < len {
                self.viewport_dependent.resize(len, false);
            }
            if let Some(slot) = self.viewport_dependent.get_mut(index) {
                *slot = viewport_dependent;
            }
            self.styles[index] = Some(style);
            changed_style[index] = differs;
            if differs {
                changed_nodes.push(node);
            }
        }
        // 归还复用缓冲（下次 resize 直接重用容量）。仅当本次 take 过才还，
        // 否则会把上次的容量丢成空 Vec。
        if media_flipped {
            self.reuse_viewport_affected = viewport_affected;
        }
        self.last_changed_nodes = changed_nodes;
        self.signatures.resize(len, 0);
        self.signatures[..signatures.len()].copy_from_slice(&signatures);
        self.structural.resize(len, 0);
        self.structural[..structural_now.len()].copy_from_slice(&structural_now);
        self.dynamic.resize(len, ElementDynamicState::default());
        for node in &order {
            if document.element(*node).is_some() {
                self.dynamic[node.0 as usize] = document.dynamic_state(*node);
            }
        }
        self.last_recomputed = recomputed;
        if profile {
            eprintln!(
                "[style-cache] sig={}us comp={}us loop={}us cascade={}us style={}us recomputed={} sig_changed={} state_forced={} viewport_changed={} state_changed={} media_flipped={} vp_dep={}",
                sig_us,
                comp_us,
                t_loop.elapsed().as_micros(),
                cascade_us,
                style_us,
                recomputed,
                sig_changed_count,
                state_forced_count,
                viewport_changed,
                state_changed,
                media_flipped,
                self.viewport_dependent.iter().filter(|v| **v).count(),
            );
        }
    }

    /// 取一份拥有权的样式表副本（仅当需要与借用解耦时使用）。
    pub fn styles_owned(
        &mut self,
        document: &Document,
        sheets: &[&ParsedStylesheet],
        viewport: (f32, f32),
    ) -> Vec<Option<ComputedStyle>> {
        self.styles(document, sheets, viewport).to_vec()
    }
}

/// 每元素自身属性签名：hash(tag + 所有属性 name/value)。文本/注释节点为 0。
fn compute_structural_own(document: &Document, preorder: &[NodeId], len: usize) -> Vec<u64> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut own = vec![0u64; len];
    for node in preorder {
        let index = node.0 as usize;
        if let Some(element) = document.element(*node) {
            let mut hasher = DefaultHasher::new();
            element.tag_name().hash(&mut hasher);
            for (name, value) in element.attributes() {
                name.hash(&mut hasher);
                value.hash(&mut hasher);
            }
            own[index] = hasher.finish();
        }
    }
    own
}

/// 每元素「自身结构签名」：自身属性签名 + 直接子元素属性签名摘要（不含 NodeId 与祖先链）。
///
/// 用于判断节点自身是否变化：body 下插入/删除兄弟时 body 自身的 `structural` 变，
/// 其余后代不变。
fn compute_structural_with_own(
    document: &Document,
    preorder: &[NodeId],
    structural_own: &[u64],
    len: usize,
) -> Vec<u64> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut structural = vec![0u64; len];
    for node in preorder {
        if document.element(*node).is_none() {
            continue;
        }
        let index = node.0 as usize;
        let mut hasher = DefaultHasher::new();
        structural_own[index].hash(&mut hasher);
        if let Ok(children) = document.children(*node) {
            for child in children {
                if document.element(*child).is_some() {
                    structural_own[child.0 as usize].hash(&mut hasher);
                }
            }
        }
        structural[index] = hasher.finish();
    }
    structural
}

/// 计算每个元素的「自身结构签名」（见 [`compute_structural_with_own`]）。
fn compute_structural(document: &Document, preorder: &[NodeId]) -> Vec<u64> {
    let len = document.len();
    let structural_own = compute_structural_own(document, preorder, len);
    compute_structural_with_own(document, preorder, &structural_own, len)
}

/// 直接子元素清单签名：只含子元素 NodeId 成员与顺序（不含子元素属性）。
///
/// 供位置敏感选择器（`:nth-*` / 兄弟组合器）使用；兄弟改 class/style 不会引起变化。
fn compute_children_list_sig(document: &Document, preorder: &[NodeId], len: usize) -> Vec<u64> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut sig = vec![0u64; len];
    for node in preorder {
        if document.element(*node).is_none() {
            continue;
        }
        let index = node.0 as usize;
        let mut hasher = DefaultHasher::new();
        if let Ok(children) = document.children(*node) {
            for child in children {
                if document.element(*child).is_some() {
                    child.0.hash(&mut hasher);
                }
            }
        }
        sig[index] = hasher.finish();
    }
    sig
}

/// 计算每个节点的匹配签名（长度 = document.len()）。
///
/// - 结构签名 = hash(自身属性签名, 直接子元素属性签名清单)，不含 NodeId 与祖先链；
/// - 后代签名 = hash(结构签名, 父后代签名)，供后代选择器 / `:nth-child` 等使用；
/// - 最终签名 = hash(后代签名, 动态状态)。
///
/// [`compute_structural`] 区分「自己变了」与「只是祖先/兄弟变了」。文本/注释节点签名为 0。
fn compute_signatures(
    document: &Document,
    preorder: &[NodeId],
    position_sensitive: bool,
) -> Vec<u64> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let len = document.len();
    let mut structural_own = compute_structural_own(document, preorder, len);
    let structural = compute_structural_with_own(document, preorder, &structural_own, len);
    let children_sig = if position_sensitive {
        compute_children_list_sig(document, preorder, len)
    } else {
        Vec::new()
    };
    // 第 3 趟：后代签名 = 自身属性签名 + 父后代签名，原地覆写 `structural_own`
    // （同一节点先读自身签名再写后代签名；父节点已先于子节点处理）。
    for node in preorder {
        if document.element(*node).is_none() {
            continue;
        }
        let index = node.0 as usize;
        let parent = nearest_ancestor_element(document, *node);
        let parent_descendant = parent.map(|p| structural_own[p.0 as usize]).unwrap_or(0);
        let own = structural_own[index];
        let mut hasher = DefaultHasher::new();
        own.hash(&mut hasher);
        parent_descendant.hash(&mut hasher);
        structural_own[index] = hasher.finish();
    }
    // 第 4 趟：叠加自身结构签名、父节点子清单（仅位置敏感时）与动态状态。
    // 原地覆写第 3 趟的后代签名（同下标先读后写），无额外数组分配。
    for node in preorder {
        if document.element(*node).is_none() {
            continue;
        }
        let index = node.0 as usize;
        let descendant = structural_own[index];
        let parent = nearest_ancestor_element(document, *node);
        let parent_children = if position_sensitive {
            parent.map(|p| children_sig[p.0 as usize]).unwrap_or(0)
        } else {
            0
        };
        let mut hasher = DefaultHasher::new();
        structural[index].hash(&mut hasher);
        descendant.hash(&mut hasher);
        parent_children.hash(&mut hasher);
        document.dynamic_state(*node).hash(&mut hasher);
        structural_own[index] = hasher.finish();
    }
    structural_own
}

/// 选择器组件是否对「祖先/兄弟的子节点清单变化」敏感（位置伪类、兄弟组合器）。
fn selector_component_is_position_sensitive(
    component: &selectors::parser::Component<style::selector_parser::SelectorImpl>,
) -> bool {
    use selectors::parser::Component;
    match component {
        // 兄弟组合器（`+` / `~`）：兄弟子清单变化会影响匹配。
        Component::Combinator(combinator) => matches!(
            combinator,
            selectors::parser::Combinator::NextSibling
                | selectors::parser::Combinator::LaterSibling
        ),
        // `:nth-*`（含 :first-child / :last-child / :only-child 与 of-type 系列）。
        Component::Nth(_) | Component::NthOf(_) => true,
        // `:empty`（子节点清单为空会变化）。
        Component::Empty => true,
        _ => false,
    }
}

/// 元素是否命中任一「动态伪类祖先规则主体键」。
fn matches_state_key(document: &Document, node: NodeId, keys: &[SelectorKey]) -> bool {
    let Some(element) = document.element(node) else {
        return false;
    };
    keys.iter().any(|key| match key {
        // `Any` 不匹配任何元素：无法分桶的规则走 `state_unkeyable_rules` 的精确匹配。
        SelectorKey::Any => false,
        SelectorKey::Tag(tag) => element.tag_name() == tag.as_str(),
        SelectorKey::Id(id) => document.get_attribute(node, "id") == Some(id.as_str()),
        SelectorKey::Class(class) => document
            .get_attribute(node, "class")
            .is_some_and(|value| value.split_whitespace().any(|item| item == class.as_str())),
    })
}

/// 对「主体无法静态分桶」的祖先/兄弟动态伪类规则做精确 selector 匹配。
///
/// 这类规则数量极少；状态变化时逐节点做完整匹配判定。
fn state_rule_matches(
    document: &Document,
    node: NodeId,
    viewport: (f32, f32),
    compiled: &[Arc<CompiledSheet>],
    rules: &[(usize, usize)],
) -> bool {
    let Some(element) = StyleElement::new(document, node) else {
        return false;
    };
    let media_viewport = super::MediaViewport::new(viewport.0, viewport.1);
    let mut caches = selectors::matching::SelectorCaches::default();
    for (sheet_index, rule_index) in rules {
        let Some(sheet) = compiled.get(*sheet_index) else {
            continue;
        };
        let Some(rule) = sheet.rules.get(*rule_index) else {
            continue;
        };
        if !rule.usable {
            continue;
        }
        if let Some(media) = &rule.media
            && !super::media_matches(media, media_viewport)
        {
            continue;
        }
        if selector_matches(&element, &rule.stylo_selector, rule.pseudo, &mut caches) {
            return true;
        }
    }
    false
}

/// 全表重算时收集各节点的动画参数（与 `styles` 同索引；仅元素节点有值）。
fn collect_animation_specs(
    document: &Document,
    sheets: &[&ParsedStylesheet],
    viewport: (f32, f32),
) -> Vec<Option<crate::services::stylo::AnimationSpec>> {
    let compiled: Vec<Arc<CompiledSheet>> =
        sheets.iter().map(|sheet| compiled_sheet(sheet)).collect();
    let mut specs: Vec<Option<crate::services::stylo::AnimationSpec>> = vec![None; document.len()];
    let order = document
        .preorder(document.document_node())
        .unwrap_or_default();
    for node in order {
        if document.element(node).is_none() {
            continue;
        }
        let cascaded = if let Some(first) = compiled.first() {
            let mut merged = first.cascade_for(document, node, viewport);
            for sheet in &compiled[1..] {
                merge_cascaded_into(&mut merged, sheet.cascade_for(document, node, viewport));
            }
            merged
        } else {
            super::cascade_inline_only(document, node)
        };
        specs[node.0 as usize] = crate::services::stylo::AnimationSpec::from_cascaded(&cascaded);
    }
    specs
}

fn nearest_ancestor_element(document: &Document, node: NodeId) -> Option<NodeId> {
    let mut current = document.parent(node).ok().flatten();
    while let Some(id) = current {
        if document.element(id).is_some() {
            return Some(id);
        }
        current = document.parent(id).ok().flatten();
    }
    None
}

/// 多样式表级联合并：后一张表的同名声明覆盖前一张。
pub(crate) fn merge_cascaded_into(into: &mut CascadedStyle, other: CascadedStyle) {
    let (mut declarations, mut typed) = std::mem::take(into).into_parts();
    let (other_declarations, other_typed) = other.into_parts();
    for (name, value) in other_declarations {
        // 同名属性被后表覆盖；若后表无类型化值则移除旧 typed，避免用到过期值。
        if !other_typed.contains_key(&name) {
            typed.remove(&name);
        }
        declarations.insert(name, value);
    }
    typed.extend(other_typed);
    *into = CascadedStyle::from_parts(declarations, typed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::dom::Document;
    use crate::services::stylo::CascadedStyle;

    fn sheet() -> ParsedStylesheet {
        super::super::parse_stylesheet(
            "div { color: red; } .card { display: flex; } #app { color: blue; } span { color: green; }",
        )
    }

    fn assert_same_cascade(document: &Document, node: NodeId, sheet: &ParsedStylesheet) {
        let compiled = CompiledSheet::compile(sheet);
        let fast = compiled.cascade_for(document, node, (1280.0, 720.0));
        let slow = super::super::cascade_style(document, node, &[sheet], (1280.0, 720.0));
        let fast_pairs: Vec<(String, String)> = fast
            .iter()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        let slow_pairs: Vec<(String, String)> = slow
            .iter()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        assert_eq!(fast_pairs, slow_pairs, "compiled cascade 与慢路径不一致");
    }

    #[test]
    fn media_rules_apply_by_viewport() {
        let document = Document::parse_html(r#"<html><body><div id="app">x</div></body></html>"#);
        let app = document.get_element_by_id("app").expect("app");
        let sheet = super::super::parse_stylesheet(
            "#app { width: 100px; } @media (max-width: 800px) { #app { width: 50px; } }",
        );
        let compiled = CompiledSheet::compile(&sheet);
        let wide = compiled.cascade_for(&document, app, (1280.0, 720.0));
        let narrow = compiled.cascade_for(&document, app, (600.0, 400.0));
        assert_eq!(
            wide.get("width").map(str::to_owned),
            Some("100px".to_owned())
        );
        assert_eq!(
            narrow.get("width").map(str::to_owned),
            Some("50px".to_owned()),
            "视口 <=800 时 @media 规则应生效"
        );
        // 慢路径同样按视口过滤。
        let slow_narrow = super::super::cascade_style(&document, app, &[&sheet], (600.0, 400.0));
        assert_eq!(
            slow_narrow.get("width").map(str::to_owned),
            Some("50px".to_owned())
        );
    }

    #[test]
    fn media_or_and_nested_not_rules_apply() {
        let document = Document::parse_html(r#"<html><body><div id="app">x</div></body></html>"#);
        let app = document.get_element_by_id("app").expect("app");
        let sheet = super::super::parse_stylesheet(
            "@media (max-width: 100px) or (min-width: 1000px) { #app { width: 120px; } } \
             @media (not (min-width: 2000px)) { #app { height: 40px; } }",
        );
        let compiled = CompiledSheet::compile(&sheet);
        let wide = compiled.cascade_for(&document, app, (1280.0, 720.0));
        assert_eq!(wide.get("width"), Some("120px"), "OR 条件任一成立即命中");
        assert_eq!(wide.get("height"), Some("40px"), "嵌套 not 取反后成立");

        let narrow = compiled.cascade_for(&document, app, (600.0, 400.0));
        assert_eq!(narrow.get("width"), None, "OR 两侧均不成立时不命中");
        assert_eq!(narrow.get("height"), Some("40px"));
    }

    #[test]
    fn compiled_cascade_matches_slow_path_for_id_class_tag() {
        let document = Document::parse_html(
            r#"<html><body><div id="app" class="card"><span class="card">x</span></div></body></html>"#,
        );
        let sheet = sheet();
        for id in ["app"] {
            let node = document.get_element_by_id(id).expect("app");
            assert_same_cascade(&document, node, &sheet);
        }
        let span = document
            .preorder(document.document_node())
            .unwrap()
            .into_iter()
            .find(|node| {
                document
                    .element(*node)
                    .is_some_and(|e| e.tag_name() == "span")
            })
            .expect("span");
        assert_same_cascade(&document, span, &sheet);
    }

    #[test]
    fn compiled_cascade_matches_slow_path_for_inline_style_and_descendant() {
        let document = Document::parse_html(
            r#"<html><body><div id="app" style="color: purple; display: flex"><span>x</span></div></body></html>"#,
        );
        let sheet = sheet();
        let app = document.get_element_by_id("app").expect("app");
        assert_same_cascade(&document, app, &sheet);
        let span = document
            .preorder(document.document_node())
            .unwrap()
            .into_iter()
            .find(|node| {
                document
                    .element(*node)
                    .is_some_and(|e| e.tag_name() == "span")
            })
            .expect("span");
        assert_same_cascade(&document, span, &sheet);
    }

    #[test]
    fn style_cache_reuses_until_style_affected_change() {
        let document = Document::parse_html(
            r#"<html><body><div id="app" class="card"><span id="label">x</span></div></body></html>"#,
        );
        let sheet = sheet();
        let mut cache = StyleCache::new();
        let first = cache.styles(&document, &[&sheet], (800.0, 600.0)).to_vec();
        let app = document.get_element_by_id("app").expect("app");
        let first_display = first[app.0 as usize].as_ref().expect("app style").display;

        // 仅修改文本：布局 revision 变、样式 revision 不变，样式缓存应复用。
        let mut document = document;
        let label = document.get_element_by_id("label").expect("label");
        document.set_text_content(label, "y").expect("text");
        assert_ne!(document.revision(), 1, "文本变更应递增 revision");
        let reused = cache.styles(&document, &[&sheet], (800.0, 600.0)).to_vec();
        assert_eq!(
            reused[app.0 as usize].as_ref().expect("style").display,
            first_display,
            "文本变更不应改变样式结果"
        );

        // 改 class：样式必须失效重算。
        document
            .set_attribute(app, "class", "plain")
            .expect("class");
        let updated = cache.styles(&document, &[&sheet], (800.0, 600.0)).to_vec();
        let display = updated[app.0 as usize].as_ref().expect("style").display;
        assert_eq!(
            display,
            crate::services::stylo::Display::Block,
            "class 变更后应重算为 block"
        );
    }

    #[test]
    fn style_cache_invalidates_on_dynamic_state() {
        let document = Document::parse_html(r#"<html><body><div id="app">x</div></body></html>"#);
        let sheet = super::super::parse_stylesheet(
            "#app { color: rgb(1, 1, 1); } #app:hover { color: rgb(2, 2, 2); }",
        );
        let app = document.get_element_by_id("app").expect("app");
        let mut cache = StyleCache::new();
        let first = cache.styles(&document, &[&sheet], (800.0, 600.0)).to_vec();
        assert_eq!(first[app.0 as usize].as_ref().expect("style").color.r, 1);

        let mut document = document;
        document.set_dynamic_state(app, |state| state.hover = true);
        let updated = cache.styles(&document, &[&sheet], (800.0, 600.0)).to_vec();
        assert_eq!(updated[app.0 as usize].as_ref().expect("style").color.r, 2);
    }

    #[test]
    fn style_cache_invalidates_on_checked_sibling_selector() {
        // `.input:checked + label .icon`：:checked 在前一个兄弟上，主体 icon 必须重算。
        let document = Document::parse_html(
            r#"<html><body><input id="cb" type="checkbox"><label for="cb"><span id="icon">x</span></label></body></html>"#,
        );
        let sheet = super::super::parse_stylesheet(
            "#icon { color: rgb(1, 1, 1); } #cb:checked + label #icon { color: rgb(2, 2, 2); }",
        );
        let cb = document.get_element_by_id("cb").expect("cb");
        let icon = document.get_element_by_id("icon").expect("icon");
        let mut cache = StyleCache::new();
        let first = cache.styles(&document, &[&sheet], (800.0, 600.0)).to_vec();
        assert_eq!(first[icon.0 as usize].as_ref().expect("style").color.r, 1);

        // 勾选：写入 checked 动态状态。
        let mut document = document;
        document.set_dynamic_state(cb, |state| state.checked = true);
        let updated = cache.styles(&document, &[&sheet], (800.0, 600.0)).to_vec();
        assert_eq!(
            updated[icon.0 as usize].as_ref().expect("style").color.r,
            2,
            ":checked 兄弟选择器命中，icon 应重算为 color=2"
        );

        // 取消勾选：icon 应恢复 color=1。
        document.set_dynamic_state(cb, |state| state.checked = false);
        let reverted = cache.styles(&document, &[&sheet], (800.0, 600.0)).to_vec();
        assert_eq!(
            reverted[icon.0 as usize].as_ref().expect("style").color.r,
            1,
            "取消勾选后 icon 应恢复 color=1"
        );
    }

    #[test]
    fn multiple_sheets_merge_in_order() {
        let document = Document::parse_html(r#"<html><body><div id="app">x</div></body></html>"#);
        let first = super::super::parse_stylesheet("#app { color: red; }");
        let second = super::super::parse_stylesheet("#app { color: blue; }");
        let app = document.get_element_by_id("app").expect("app");
        let compiled = CompiledSheet::compile(&first);
        let mut merged = compiled.cascade_for(&document, app, (1280.0, 720.0));
        let other = CompiledSheet::compile(&second).cascade_for(&document, app, (1280.0, 720.0));
        let mut declarations = std::collections::BTreeMap::new();
        for (name, value) in merged.iter() {
            declarations.insert(name.to_owned(), value.to_owned());
        }
        for (name, value) in other.iter() {
            declarations.insert(name.to_owned(), value.to_owned());
        }
        merged = CascadedStyle::from_declarations(declarations);
        assert_eq!(merged.get("color"), Some("blue"));
    }
}

#[cfg(test)]
mod incremental_style_tests {
    use super::*;
    use crate::services::dom::Document;
    use crate::services::stylo::{Display, parse_stylesheet};

    fn compare(cache: &mut StyleCache, document: &Document, sheet: &ParsedStylesheet) -> bool {
        let inc = cache.styles(document, &[sheet], (800.0, 600.0)).to_vec();
        let full = crate::services::layout::compute_all_styles(document, &[sheet], (800.0, 600.0));
        let mut full = full;
        for style in full.iter_mut().flatten() {
            crate::services::stylo::simplify_style_dimensions(style, (800.0, 600.0));
        }
        for (index, (a, b)) in inc.iter().zip(full.iter()).enumerate() {
            if a != b {
                eprintln!("node {index} differs: incremental={a:?} full={b:?}");
                return false;
            }
        }
        true
    }

    #[test]
    fn incremental_style_after_class_change_matches_full() {
        let mut document = Document::parse_html(
            "<html><body><div id='a' class='x'>1</div><div id='b'>2</div><span class='y'>3</span></body></html>",
        );
        let sheet = parse_stylesheet(
            ".x { display: flex; color: red; } .y { display: grid; } div { padding: 2px; }",
        );
        let mut cache = StyleCache::new();
        assert!(compare(&mut cache, &document, &sheet));
        let a = document.get_element_by_id("a").unwrap();
        document.set_attribute(a, "class", "y").unwrap();
        assert!(compare(&mut cache, &document, &sheet), "after class change");
        // 兄弟变化（:first-child 之类依赖兄弟结构）
        let b = document.get_element_by_id("b").unwrap();
        document
            .remove_child(document.document_element().unwrap(), b)
            .ok();
        let body = document.document_element().unwrap();
        let _ = body;
        assert!(compare(&mut cache, &document, &sheet), "after remove");
    }

    #[test]
    fn incremental_style_matches_full_for_digit_class() {
        let document =
            Document::parse_html("<html><body><div id='pop' class='ZG2qq'>x</div></body></html>");
        let sheet = parse_stylesheet(".ZG2qq{position:absolute;opacity:0;pointer-events:none}");
        let mut cache = StyleCache::new();
        assert!(compare(&mut cache, &document, &sheet));
        let pop = document.get_element_by_id("pop").unwrap();
        let styles = cache.styles(&document, &[&sheet], (800.0, 600.0));
        assert_eq!(
            styles[pop.0 as usize].as_ref().unwrap().position,
            crate::domain::style::Position::Absolute
        );
    }

    #[test]
    fn incremental_style_matches_full_for_child_combinator_rule() {
        let document = Document::parse_html(
            "<html><body><div class='HGd4Q'><div id='child' class='view-container'>x</div></div></body></html>",
        );
        let sheet = parse_stylesheet(
            ".HGd4Q>.view-container{position:absolute!important;top:0;left:0;width:100%;height:100%}",
        );
        let mut cache = StyleCache::new();
        assert!(
            compare(&mut cache, &document, &sheet),
            "子组合器规则必须进入子元素候选桶"
        );
        let child = document.get_element_by_id("child").unwrap();
        let styles = cache.styles(&document, &[&sheet], (800.0, 600.0));
        assert_eq!(
            styles[child.0 as usize].as_ref().unwrap().position,
            crate::domain::style::Position::Absolute
        );
    }

    #[test]
    fn incremental_style_after_child_append_matches_full() {
        let mut document =
            Document::parse_html("<html><body><div id='p'><div id='c'>x</div></div></body></html>");
        let sheet = parse_stylesheet("div:first-child { color: blue; } #p > div { padding: 3px; }");
        let mut cache = StyleCache::new();
        assert!(compare(&mut cache, &document, &sheet));
        let p = document.get_element_by_id("p").unwrap();
        let new_el = document.create_element("div");
        document.append_child(p, new_el).unwrap();
        assert!(compare(&mut cache, &document, &sheet), "after append");
    }

    #[test]
    fn sibling_attribute_change_only_recomputes_itself() {
        // 兄弟属性变化不应让整棵子树重算（祖先的子清单不传播到 descendant 签名）。
        let mut document = Document::parse_html(
            "<html><body><div id='main'><div id='a'>1</div><div id='b'>2</div></div><div id='tip' class='t'>tip</div></body></html>",
        );
        let sheet =
            parse_stylesheet("div { color: red; } .t { opacity: 0; } .t.show { opacity: 1; }");
        let mut cache = StyleCache::new();
        assert!(compare(&mut cache, &document, &sheet));
        let tip = document.get_element_by_id("tip").unwrap();
        document.set_attribute(tip, "class", "t show").unwrap();
        assert!(
            compare(&mut cache, &document, &sheet),
            "after sibling attr change"
        );
        assert!(
            cache.last_recomputed() <= 2,
            "兄弟属性变化只应重算它自己，实际 {}",
            cache.last_recomputed()
        );
    }

    #[test]
    fn sibling_insert_invalidates_nth_child_matches_full() {
        // 位置敏感选择器（:first-child / `+`）在兄弟插入后必须失效。
        let mut document = Document::parse_html(
            "<html><body><div id='p'><div id='a'>1</div><div id='b'>2</div></div></body></html>",
        );
        let sheet =
            parse_stylesheet("div:first-child { color: blue; } div + div { padding: 3px; }");
        let mut cache = StyleCache::new();
        assert!(compare(&mut cache, &document, &sheet));
        let p = document.get_element_by_id("p").unwrap();
        let new_el = document.create_element("div");
        let first = document.children(p).unwrap()[0];
        document.insert_before(p, new_el, first).unwrap();
        assert!(compare(&mut cache, &document, &sheet), "after prepend");
    }

    #[test]
    fn body_append_does_not_change_other_subtree_structural_signatures() {
        // body 下插入兄弟节点不应改变其它子树的「自身结构签名」。
        let mut document = Document::parse_html(
            "<html><body><div id='main'><div id='a'>1</div><div id='b'>2</div></div></body></html>",
        );
        let before = compute_structural(
            &document,
            &document
                .preorder(document.document_node())
                .unwrap_or_default(),
        );
        let main_idx = document.get_element_by_id("main").unwrap().0 as usize;
        let a_idx = document.get_element_by_id("a").unwrap().0 as usize;
        let b_idx = document.get_element_by_id("b").unwrap().0 as usize;
        let body = document
            .children(document.document_element().expect("html"))
            .unwrap()
            .iter()
            .copied()
            .find(|id| {
                document.get_attribute(*id, "id").is_none() && document.element(*id).is_some()
            })
            .expect("body");
        let tooltip = document.create_element("div");
        document.append_child(body, tooltip).unwrap();
        let after = compute_structural(
            &document,
            &document
                .preorder(document.document_node())
                .unwrap_or_default(),
        );
        assert_eq!(before[main_idx], after[main_idx], "main 子树自身结构不应变");
        assert_eq!(before[a_idx], after[a_idx], "a 自身结构不应变");
        assert_eq!(before[b_idx], after[b_idx], "b 自身结构不应变");
        // 但 body 自己的子清单变了 → body 的 structural 必须变（否则漏重算）
        let body_idx = body.0 as usize;
        assert_ne!(
            before[body_idx], after[body_idx],
            "body 子清单变了 structural 必须变"
        );
    }

    #[test]
    fn incremental_style_after_inline_style_change_matches_full() {
        let mut document = Document::parse_html(
            "<html><body><div id='a' style='color: red'>x</div></body></html>",
        );
        let sheet = parse_stylesheet("div { display: flex; }");
        let mut cache = StyleCache::new();
        assert!(compare(&mut cache, &document, &sheet));
        let a = document.get_element_by_id("a").unwrap();
        document
            .set_attribute(a, "style", "color: blue; display: grid")
            .unwrap();
        assert!(compare(&mut cache, &document, &sheet), "after inline style");
        let styles = cache.styles(&document, &[&sheet], (800.0, 600.0));
        let a_idx = a.0 as usize;
        assert_eq!(styles[a_idx].as_ref().unwrap().display, Display::Grid);
    }

    #[test]
    fn ancestor_state_rule_still_recomputes_subject_after_refine() {
        // `.btn:hover svg`：hover 变化时 svg 主体必须重算。
        let document = Document::parse_html(
            r#"<html><body><button id="btn" class="btn"><svg id="svg" class="icon">x</svg></button></body></html>"#,
        );
        let sheet = super::super::parse_stylesheet(
            ".icon { color: rgb(1, 1, 1); } .btn:hover .icon { color: rgb(2, 2, 2); }",
        );
        let button = document.get_element_by_id("btn").expect("button");
        let svg = document.get_element_by_id("svg").expect("svg");
        let mut cache = StyleCache::new();
        let first = cache.styles(&document, &[&sheet], (800.0, 600.0)).to_vec();
        assert_eq!(first[svg.0 as usize].as_ref().expect("style").color.r, 1);

        let mut document = document;
        document.set_dynamic_state(button, |state| state.hover = true);
        let updated = cache.styles(&document, &[&sheet], (800.0, 600.0)).to_vec();
        assert_eq!(
            updated[svg.0 as usize].as_ref().expect("style").color.r,
            2,
            "祖先 hover 必须让 svg 主体重算（锁定不能漏）"
        );
    }

    #[test]
    fn is_hover_rule_does_not_force_full_table_recompute() {
        // `:is(...:hover)` 不退化，不相关的 hover 规则不会让全表节点重算。
        let mut html = String::from("<html><body>");
        for i in 0..40 {
            html.push_str(&format!(
                r#"<div class="row" id="row{i}"><span class="label">x</span></div>"#
            ));
        }
        html.push_str("</body></html>");
        let document = Document::parse_html(&html);
        let sheet = super::super::parse_stylesheet(
            ".row { color: rgb(1, 1, 1); } :is(.pcr-cancel:hover, .pcr-clear:hover) { color: red; }",
        );
        let row0 = document.get_element_by_id("row0").expect("row0");
        let mut cache = StyleCache::new();
        let _ = cache.styles(&document, &[&sheet], (800.0, 600.0));
        let base = cache.last_recomputed();

        let mut document = document;
        // hover 一个与 `:is` 规则无关的节点（row 本身）。
        document.set_dynamic_state(row0, |state| state.hover = true);
        let _ = cache.styles(&document, &[&sheet], (800.0, 600.0));
        let after = cache.last_recomputed();
        assert!(
            after <= 6,
            ":is(...:hover) 不应触发整表重算（base={base}, after={after}）"
        );
    }

    #[test]
    fn multi_sheet_merge_preserves_typed_declarations() {
        let document = Document::parse_html("<html><body><div id='x'></div></body></html>");
        let x = document.get_element_by_id("x").expect("x");
        let first = super::super::parse_stylesheet("div { width: 10px; color: #ff0000; }");
        let second = super::super::parse_stylesheet("div { color: #00ff00; padding: 4px; }");
        let first_sheet = compiled_sheet(&first);
        let second_sheet = compiled_sheet(&second);
        let mut merged = first_sheet.cascade_for(&document, x, (1280.0, 720.0));
        assert!(
            merged.typed_get("width").is_some(),
            "单表级联应带有 width 的类型化值"
        );
        merge_cascaded_into(
            &mut merged,
            second_sheet.cascade_for(&document, x, (1280.0, 720.0)),
        );
        assert!(
            merged.typed_get("width").is_some(),
            "合并后 width 的类型化值不应丢失"
        );
        assert_eq!(merged.get("width"), Some("10px"));
        assert!(
            matches!(
                merged.typed_get("color"),
                Some(TypedDeclaration::Color(Some(color))) if color.r == 0 && color.g == 255
            ),
            "后继样式表覆盖的同名属性应按新类型化值生效"
        );
    }
}
