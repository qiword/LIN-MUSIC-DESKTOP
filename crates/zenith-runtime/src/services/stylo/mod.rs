//! Stylo CSS 引擎接入。
//!
//! 负责样式解析：[`ParsedStylesheet`] 解析完整 CSS，[`ParsedInlineStyle`] 解析行内样式；
//! 计算样式由 `services::style::compute_all_styles` 完成。

mod animation;
mod cache;
mod cascade;
mod computed;
mod matching;
mod media;
mod prefs;
mod presentational_hints;
mod typed;
pub use animation::{
    AnimationEngine, AnimationSpec, KeyframeStep, KeyframesCatalog, KeyframesRule,
    interpolate_value,
};
pub(crate) use cache::merge_cascaded_into;
pub use cache::{CompiledSheet, StyleCache, cascade_inline_only, compiled_sheet};
pub use cascade::{CascadedStyle, cascade_style};
pub use computed::{
    AlignItems, AppRegion, BackdropFilter, BackgroundLayer, BackgroundPosition, BackgroundRepeat,
    BackgroundRepeatKeyword, BackgroundSize, BlendMode, BorderCollapse, BorderStyle, BoxShadow,
    BoxSizing, ClipPath, ComputedStyle, CursorKind, Dimension, Display, FlexDirection, FlexWrap,
    FontFeatureSetting, FontKerning, FontStyle, FontVariantNumeric, JustifyContent, LineHeight,
    ListStylePosition, ListStyleType, ObjectFit, ObjectPosition, Overflow, OverflowWrap,
    PointerEvents, Position, Rgba, ShapeRadius, Sides, TableLayout, TextAlign, TextDecoration,
    TextDecorationLines, TextDecorationStyle, TextShadow, TextTransform, Transform,
    TransformOrigin, Translate, UserSelect, Visibility, WhiteSpace, WordBreak, compute_style,
    compute_style_from_cascade, parse_color, simplify_style_dimensions,
};
pub(crate) use computed::{for_each_css_function, split_whitespace_ignoring_parens};
pub use matching::{StyleElement, matches_selector};
pub use media::{ColorScheme, MediaViewport, media_matches};

/// `compute_style` 等不携带视口的便捷入口所用默认视口（CSS 像素）。
pub const DEFAULT_STYLE_VIEWPORT: (f32, f32) = (1280.0, 720.0);

use style::context::QuirksMode;
use style::media_queries::MediaList;
use style::properties::PropertyDeclarationBlock;
use style::properties::declaration_block::parse_style_attribute;
use style::servo_arc::Arc as StyloArc;
use style::shared_lock::SharedRwLock;
use style::stylesheets::{
    AllowImportRules, CssRule, CssRuleType, Origin, Stylesheet, UrlExtraData,
};
use url::Url;

/// 默认样式基准 URL（与内嵌资产的 `app://` 同源）。
const BASE_CSS_URL: &str = "app://localhost/";

/// `-webkit-app-region` 在 Stylo 解析前被改写的自定义属性名。
pub(crate) const APP_REGION_CUSTOM_PROPERTY: &str = "--zenith-app-region";

/// 把 `-webkit-app-region` 声明名改写为自定义属性（值保留），避免 Stylo 丢弃。
///
/// 只改写声明起始位置（开头 / `{` / `;` 后）且后跟 `:` 的属性名，不动字符串或值中的同名字面量。
fn rewrite_app_region_declarations(css: &str) -> std::borrow::Cow<'_, str> {
    const SOURCE: &str = "-webkit-app-region";
    if !css.contains(SOURCE) {
        return std::borrow::Cow::Borrowed(css);
    }
    let mut out = String::with_capacity(css.len() + 16);
    let mut cursor = 0;
    while let Some(found) = css[cursor..].find(SOURCE) {
        let start = cursor + found;
        let end = start + SOURCE.len();
        let preceding = css[..start]
            .char_indices()
            .rev()
            .find(|(_, ch)| !ch.is_whitespace())
            .map(|(_, ch)| ch);
        let declaration_start = matches!(preceding, None | Some('{') | Some(';'));
        let declaration_end = css[end..].trim_start().starts_with(':');
        out.push_str(&css[cursor..start]);
        if declaration_start && declaration_end {
            out.push_str(APP_REGION_CUSTOM_PROPERTY);
        } else {
            out.push_str(SOURCE);
        }
        cursor = end;
    }
    out.push_str(&css[cursor..]);
    std::borrow::Cow::Owned(out)
}

/// 开启 Stylo 特性集合。
fn enable_supported_prefs() {
    prefs::init_stylo_prefs();
}

/// 进程内唯一样式表 id。
fn next_stylesheet_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn base_url_data() -> UrlExtraData {
    use std::sync::LazyLock;
    static BASE_URL: LazyLock<UrlExtraData> = LazyLock::new(|| {
        #[allow(clippy::expect_used)] // 固定的内置常量 URL；若写错应在首次解析时暴露。
        let url = Url::parse(BASE_CSS_URL).expect("BASE_CSS_URL 必须是合法 URL");
        UrlExtraData::from(url)
    });
    BASE_URL.clone()
}

/// 解析后的完整样式表。
pub struct ParsedStylesheet {
    stylesheet: Stylesheet,
    /// 进程内唯一 id（编译缓存键，避免指针地址复用误命中）。
    id: u64,
}

impl ParsedStylesheet {
    /// 用 Stylo 解析一段 CSS 文本。
    ///
    /// Stylo 自身是错误容错的：非法规则会被忽略，不会 panic。
    pub fn parse(css: &str) -> Self {
        enable_supported_prefs();
        let css = rewrite_app_region_declarations(css);
        let shared_lock = SharedRwLock::new();
        let media = StyloArc::new(shared_lock.wrap(MediaList::empty()));
        let stylesheet = Stylesheet::from_str(
            &css,
            base_url_data(),
            Origin::Author,
            media,
            shared_lock,
            None,
            None,
            QuirksMode::NoQuirks,
            AllowImportRules::Yes,
        );
        Self {
            stylesheet,
            id: next_stylesheet_id(),
        }
    }

    /// 进程内唯一 id（编译缓存键）。
    pub fn id(&self) -> u64 {
        self.id
    }

    /// 底层 Stylo `Stylesheet`。
    pub fn stylesheet(&self) -> &Stylesheet {
        &self.stylesheet
    }

    /// 规则总数。
    pub fn rule_count(&self) -> usize {
        let guard = self.stylesheet.shared_lock.read();
        let contents = self.stylesheet.contents.read_with(&guard);
        contents.rules(&guard).len()
    }

    /// 样式规则（`CssRule::Style`）数量。
    pub fn style_rule_count(&self) -> usize {
        let guard = self.stylesheet.shared_lock.read();
        let contents = self.stylesheet.contents.read_with(&guard);
        contents
            .rules(&guard)
            .iter()
            .filter(|rule| matches!(rule, CssRule::Style(_)))
            .count()
    }
}

/// 解析后的行内样式声明块。
pub struct ParsedInlineStyle {
    block: PropertyDeclarationBlock,
}

impl ParsedInlineStyle {
    /// 解析一段行内样式（如 `"color: red; display: flex"`）。
    pub fn parse(input: &str) -> Self {
        enable_supported_prefs();
        let input = rewrite_app_region_declarations(input);
        let block = parse_style_attribute(
            &input,
            &base_url_data(),
            None,
            QuirksMode::NoQuirks,
            CssRuleType::Style,
        );
        Self { block }
    }

    /// 底层 Stylo 声明块。
    pub fn block(&self) -> &PropertyDeclarationBlock {
        &self.block
    }

    /// 解析出的声明数量。
    pub fn len(&self) -> usize {
        self.block.declarations().len()
    }

    /// 是否没有有效声明。
    pub fn is_empty(&self) -> bool {
        self.block.declarations().is_empty()
    }
}

/// 便捷入口：解析样式表。
pub fn parse_stylesheet(css: &str) -> ParsedStylesheet {
    ParsedStylesheet::parse(css)
}

/// 便捷入口：解析行内样式。
pub fn parse_inline_style(input: &str) -> ParsedInlineStyle {
    ParsedInlineStyle::parse(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stylesheet_rules_through_stylo() {
        let sheet = parse_stylesheet(
            "body { color: red; margin: 0; } .card { display: flex; } @media (min-width: 1px) { p { color: blue; } }",
        );
        assert_eq!(sheet.rule_count(), 3);
        assert_eq!(sheet.style_rule_count(), 2);
    }

    #[test]
    fn empty_stylesheet_has_no_rules() {
        let sheet = parse_stylesheet("");
        assert_eq!(sheet.rule_count(), 0);
        assert_eq!(sheet.style_rule_count(), 0);
    }

    #[test]
    fn parses_inline_declarations_through_stylo() {
        let inline = parse_inline_style("color: red; display: flex");
        assert_eq!(inline.len(), 2);
        assert!(!inline.is_empty());
    }

    #[test]
    fn invalid_inline_declarations_are_ignored() {
        let inline = parse_inline_style("not-a-property: 1; color: red;");
        assert_eq!(inline.len(), 1);
    }

    #[test]
    fn empty_inline_style_is_empty() {
        let inline = parse_inline_style("   ");
        assert!(inline.is_empty());
    }
}

/// 样式引擎端口（[`crate::ports::StyleEngine`]）的 Stylo 实现（零尺寸单位类型）。
///
/// 解析 CSS 用 Stylo，计算样式走 `services::style::compute_all_styles`（带
/// `CompiledSheet` 规则预编译与选择器分桶）。
#[derive(Debug, Default, Clone, Copy)]
pub struct StyloEngine;

impl crate::ports::StyleEngine for StyloEngine {
    type Sheet = ParsedStylesheet;

    fn parse_sheet(&self, css: &str) -> Self::Sheet {
        ParsedStylesheet::parse(css)
    }

    fn compute_styles(
        &self,
        document: &crate::domain::document::Document,
        sheets: &[&Self::Sheet],
        viewport: (f32, f32),
    ) -> Vec<Option<crate::domain::style::ComputedStyle>> {
        crate::services::style::compute_all_styles(document, sheets, viewport)
    }
}
