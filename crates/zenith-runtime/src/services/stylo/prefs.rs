//! Stylo 特性开关。
//!
//! 在解析 CSS 前统一打开需要的特性 pref（vendored Stylo 未定义的项跳过）。

use std::sync::Once;

pub(crate) fn init_stylo_prefs() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        // 在 vendored Stylo 中存在的条目。
        stylo_static_prefs::set_pref!("layout.css.display-grid-lanes.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.flexbox-balance.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.background-clip.text.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.webkit-text-fill-color.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.columns.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.basic-shape-shape.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.tree-counting-functions.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.progress-function.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.font-variations.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.text-indent-keywords.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.word-break.break-word.enabled", true);

        stylo_static_prefs::set_pref!("layout.css.writing-mode.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.writing-mode.sideways.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.writing-mode.text-orientation.enabled", true);

        stylo_static_prefs::set_pref!("layout.css.appearance.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.backdrop-filter.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.contain.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.content.alt-text.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.corner-shape.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.counters.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.font-size-adjust.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.forced-color-adjust.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.masking.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.math-properties.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.motion-path.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.overscroll-behavior.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.scroll-behavior.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.scrollbar-styling.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.text-decoration-inset.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.text-overflow.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.view-transitions.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.zoom.enabled", true);
        stylo_static_prefs::set_pref!("layout.threads", -1);

        // 渲染器当前依赖的额外条目。
        stylo_static_prefs::set_pref!("layout.css.text-underline.enabled", true);
        stylo_static_prefs::set_pref!("layout.css.line-clamp.enabled", true);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_is_idempotent_and_enables_dirties() {
        init_stylo_prefs();
        init_stylo_prefs();
        assert_eq!(stylo_static_prefs::pref!("layout.threads"), -1);
        assert!(stylo_static_prefs::pref!("layout.css.zoom.enabled"));
        assert!(stylo_static_prefs::pref!("layout.css.line-clamp.enabled"));
    }
}
