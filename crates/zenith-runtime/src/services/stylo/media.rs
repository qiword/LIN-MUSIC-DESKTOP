//! `@media` 媒体查询求值（按当前视口尺寸）。
//!
//! 实现常用媒体条件子集（文本来自 Stylo 解析后的 `MediaQuery`）：
//! - 范围：`(max-width/min-width/max-height/min-height: Npx)`；
//! - 偏好：`prefers-reduced-motion` / `prefers-contrast` / `forced-colors` /
//!   `prefers-reduced-transparency` / `prefers-color-scheme`；
//! - 指针：`(pointer: coarse|fine)`。
//!
//! 支持条件间的顶层 `and` / `or` 与嵌套 `not`；未知特性按不匹配处理，
//! 逗号分隔为「任一匹配」，`not` 取反。

/// 媒体查询可见的色彩方案偏好。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ColorScheme {
    #[default]
    Light,
    Dark,
}

/// 媒体查询求值用的视口尺寸（CSS 像素）与偏好状态。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MediaViewport {
    pub width: f32,
    pub height: f32,
    pub color_scheme: ColorScheme,
}

impl MediaViewport {
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            width,
            height,
            color_scheme: ColorScheme::Light,
        }
    }

    /// 指定 `prefers-color-scheme` 偏好（默认 Light）。
    pub fn with_color_scheme(mut self, color_scheme: ColorScheme) -> Self {
        self.color_scheme = color_scheme;
        self
    }
}

/// 判断一段媒体查询文本（`(max-width: 820px)`、`(max-width: 820px) and (min-width: 600px)`、
/// 逗号分隔列表、可选 `not`/`all`/`screen`）在给定视口下是否匹配。
pub fn media_matches(text: &str, viewport: MediaViewport) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    // 逗号分隔的多条媒体查询：任一匹配即可。
    trimmed
        .split(',')
        .any(|query| single_query_matches(query.trim(), viewport))
}

fn single_query_matches(query: &str, viewport: MediaViewport) -> bool {
    let mut rest = query.trim();
    if rest.is_empty() {
        return true;
    }
    let mut negate = false;
    if let Some(stripped) = strip_prefix_word(rest, "not") {
        negate = true;
        rest = stripped.trim_start();
    } else if let Some(stripped) = strip_prefix_word(rest, "only") {
        rest = stripped.trim_start();
    }
    // 媒体类型：`all` / `screen` 匹配，`print` 等不匹配。
    if let Some(stripped) =
        strip_prefix_word(rest, "all").or_else(|| strip_prefix_word(rest, "screen"))
    {
        rest = stripped.trim_start();
        if let Some(stripped) = strip_prefix_word(rest, "and") {
            rest = stripped.trim_start();
        }
    } else if let Some(stripped) =
        strip_prefix_word(rest, "print").or_else(|| strip_prefix_word(rest, "speech"))
    {
        let _ = stripped;
        return negate;
    }
    let matched = conditions_match(rest, viewport);
    if negate { !matched } else { matched }
}

/// 若 `text` 以独立单词 `word` 开头（后面是空白或结尾），返回去掉该单词后的剩余。
fn strip_prefix_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    if text.len() < word.len() {
        return None;
    }
    let prefix = text.get(..word.len())?;
    if !prefix.eq_ignore_ascii_case(word) {
        return None;
    }
    let rest = text.get(word.len()..)?;
    if rest.is_empty() || rest.starts_with(|c: char| c.is_whitespace() || c == '(') {
        Some(rest)
    } else {
        None
    }
}

fn condition_part_matches(part: &str, viewport: MediaViewport) -> Option<bool> {
    let trimmed = part.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(condition_matches(trimmed, viewport))
    }
}

/// 求值顶层由 `and` / `or` 连接的条件序列（零分配）；空序列视为匹配。
fn conditions_match(text: &str, viewport: MediaViewport) -> bool {
    let mut acc: Option<bool> = None;
    let mut use_or = false;
    let mut depth = 0i32;
    let mut start = 0usize;
    let mut i = 0usize;
    'outer: while let Some(ch) = text.get(i..).and_then(|rest| rest.chars().next()) {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            for (kw, is_or) in [("and", false), ("or", true)] {
                let Some(tail) = text.get(i..) else {
                    continue;
                };
                let Some(prefix) = tail.get(..kw.len()) else {
                    continue;
                };
                if !prefix.eq_ignore_ascii_case(kw) {
                    continue;
                }
                let before_ok = i > 0
                    && text
                        .get(..i)
                        .and_then(|head| head.chars().next_back())
                        .is_some_and(char::is_whitespace);
                let Some(after) = tail.get(kw.len()..) else {
                    continue;
                };
                let after_ok =
                    after.is_empty() || after.starts_with(|c: char| c.is_whitespace() || c == '(');
                if !before_ok || !after_ok {
                    continue;
                }
                if let Some(ok) = text
                    .get(start..i)
                    .and_then(|part| condition_part_matches(part, viewport))
                {
                    acc = Some(match acc {
                        None => ok,
                        Some(prev) => {
                            if use_or {
                                prev || ok
                            } else {
                                prev && ok
                            }
                        }
                    });
                }
                use_or = is_or;
                i += kw.len();
                while text
                    .as_bytes()
                    .get(i)
                    .is_some_and(|b| b.is_ascii_whitespace())
                {
                    i += 1;
                }
                start = i;
                continue 'outer;
            }
        }
        i += ch.len_utf8();
    }
    if let Some(ok) = text
        .get(start..)
        .and_then(|part| condition_part_matches(part, viewport))
    {
        acc = Some(match acc {
            None => ok,
            Some(prev) => {
                if use_or {
                    prev || ok
                } else {
                    prev && ok
                }
            }
        });
    }
    acc.unwrap_or(true)
}

/// 求值单个条件（`(max-width: 820px)` 或括号内的组合）。
fn condition_matches(text: &str, viewport: MediaViewport) -> bool {
    let trimmed = text.trim();
    let inner = trimmed
        .strip_prefix('(')
        .and_then(|t| t.strip_suffix(')'))
        .unwrap_or(trimmed)
        .trim();
    if inner.is_empty() {
        return false;
    }
    // 嵌套条件：`not (...)`、`(not (...))`、`((...) and (...))`。
    if let Some(rest) = strip_prefix_word(inner, "not") {
        return !media_matches(rest.trim_start(), viewport);
    }
    if inner.starts_with('(') {
        return media_matches(inner, viewport);
    }
    let Some((name, value)) = inner.split_once(':') else {
        // 纯特性名：`(color)` 之类；未知按不匹配。
        return false;
    };
    let name = name.trim();
    let value = value.trim();
    if name.eq_ignore_ascii_case("max-width") {
        return length_px(value).is_some_and(|n| viewport.width <= n);
    }
    if name.eq_ignore_ascii_case("min-width") {
        return length_px(value).is_some_and(|n| viewport.width >= n);
    }
    if name.eq_ignore_ascii_case("max-height") {
        return length_px(value).is_some_and(|n| viewport.height <= n);
    }
    if name.eq_ignore_ascii_case("min-height") {
        return length_px(value).is_some_and(|n| viewport.height >= n);
    }
    if name.eq_ignore_ascii_case("prefers-color-scheme") {
        if value.eq_ignore_ascii_case("dark") {
            return viewport.color_scheme == ColorScheme::Dark;
        }
        if value.eq_ignore_ascii_case("light") {
            return viewport.color_scheme == ColorScheme::Light;
        }
        return false;
    }
    if name.eq_ignore_ascii_case("prefers-reduced-motion")
        || name.eq_ignore_ascii_case("prefers-contrast")
        || name.eq_ignore_ascii_case("prefers-reduced-transparency")
    {
        return value.eq_ignore_ascii_case("no-preference");
    }
    if name.eq_ignore_ascii_case("forced-colors") {
        return value.eq_ignore_ascii_case("none");
    }
    if name.eq_ignore_ascii_case("pointer") {
        return value.eq_ignore_ascii_case("fine");
    }
    if name.eq_ignore_ascii_case("hover") {
        return value.eq_ignore_ascii_case("hover");
    }
    false
}

/// 大小写不敏感地剥离 ASCII 后缀，返回剩余前缀。
fn strip_suffix_ascii_case<'a>(value: &'a str, suffix: &str) -> Option<&'a str> {
    let start = value.len().checked_sub(suffix.len())?;
    let tail = value.get(start..)?;
    if tail.eq_ignore_ascii_case(suffix) {
        value.get(..start)
    } else {
        None
    }
}

/// 解析长度值（`820px` → 820.0；也接受 `px` 以外的 `em`/`rem` 按 16px 估算）。
fn length_px(value: &str) -> Option<f32> {
    let v = value.trim();
    if let Some(num) = strip_suffix_ascii_case(v, "rem") {
        return num.trim().parse::<f32>().ok().map(|n| n * 16.0);
    }
    if let Some(num) = strip_suffix_ascii_case(v, "em") {
        return num.trim().parse::<f32>().ok().map(|n| n * 16.0);
    }
    if let Some(num) = strip_suffix_ascii_case(v, "px") {
        return num.trim().parse::<f32>().ok();
    }
    v.parse::<f32>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn max_width_matches_small_viewport() {
        let vp = MediaViewport::new(800.0, 600.0);
        assert!(media_matches("(max-width: 820px)", vp));
        assert!(!media_matches("(max-width: 700px)", vp));
        assert!(media_matches("(min-width: 700px)", vp));
    }

    #[test]
    fn combined_conditions_and_lists() {
        let vp = MediaViewport::new(1280.0, 720.0);
        assert!(media_matches(
            "(max-height: 700px) and (min-width: 821px)",
            MediaViewport::new(1280.0, 600.0)
        ));
        assert!(!media_matches(
            "(max-height: 700px) and (min-width: 821px)",
            vp
        ));
        assert!(media_matches("(pointer: coarse), (max-width: 1400px)", vp));
        assert!(!media_matches("(pointer: coarse)", vp));
    }

    #[test]
    fn prefers_reduced_motion_defaults_false() {
        let vp = MediaViewport::new(1280.0, 720.0);
        assert!(!media_matches("(prefers-reduced-motion: reduce)", vp));
        assert!(media_matches("(prefers-reduced-motion: no-preference)", vp));
    }

    #[test]
    fn prefers_color_scheme_tracks_viewport_preference() {
        let light = MediaViewport::new(1280.0, 720.0);
        assert!(media_matches("(prefers-color-scheme: light)", light));
        assert!(!media_matches("(prefers-color-scheme: dark)", light));
        let dark = light.with_color_scheme(ColorScheme::Dark);
        assert!(media_matches("(prefers-color-scheme: dark)", dark));
        assert!(!media_matches("(prefers-color-scheme: light)", dark));
    }

    #[test]
    fn non_ascii_query_text_is_unmatched_without_panicking() {
        let vp = MediaViewport::new(1280.0, 720.0);
        // 首字符不是 ASCII 关键字时，不能因为按字节切词而 panic。
        assert!(!media_matches("a中", vp));
        assert!(!media_matches("中", vp));
    }

    #[test]
    fn top_level_or_matches_when_either_condition_holds() {
        let vp = MediaViewport::new(1280.0, 720.0);
        assert!(media_matches(
            "(max-width: 100px) or (min-width: 1000px)",
            vp
        ));
        assert!(!media_matches(
            "(max-width: 100px) or (min-width: 2000px)",
            vp
        ));
        // 逗号分隔仍表示任一媒体查询匹配。
        assert!(media_matches("(max-width: 100px), (min-width: 1000px)", vp));
    }

    #[test]
    fn parenthesized_not_condition_negates_inner() {
        let vp = MediaViewport::new(1280.0, 720.0);
        assert!(media_matches("(not (max-width: 500px))", vp));
        assert!(!media_matches("(not (min-width: 500px))", vp));
    }

    #[test]
    fn media_keywords_and_units_are_case_insensitive() {
        let vp = MediaViewport::new(800.0, 600.0);
        assert!(media_matches("SCREEN AND (MAX-WIDTH: 820PX)", vp));
        assert!(media_matches("(MIN-WIDTH: 700PX)", vp));
        assert!(!media_matches("(max-width: 700PX)", vp));
        assert!(media_matches("(min-width: 30EM)", vp), "30em = 480px");
        assert!(!media_matches("(max-width: 30REM)", vp), "30rem = 480px");
        assert!(media_matches("(PREFERS-COLOR-SCHEME: LIGHT)", vp));
    }
}
