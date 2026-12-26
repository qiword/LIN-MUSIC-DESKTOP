//! OpenType 字体特性收集与优先级。
//!
//! 产出 `(4 字节 tag, value)` 对，交 `text/mod.rs` 转成 `rustybuzz::Feature`。
//! 优先级（低 → 高）：
//! 1. `font-kerning`（`kern`）；
//! 2. `font-variant-numeric` 等变体特性；
//! 3. `font-feature-settings`（同名 tag 覆盖前两者）。
//!
//! 同一 tag 多次出现时最后一次生效；输出按首次出现顺序去重。

#[cfg(test)]
use crate::domain::style::FontFeatureSetting;
use crate::domain::style::{FontKerning, FontVariantNumeric};

/// 一个 OpenType 特性：`(tag, value)`。
pub(crate) type FeaturePair = ([u8; 4], u32);

/// 按开启顺序产出 `font-variant-numeric` 对应的数字特性对（不分配）。
pub(crate) fn numeric_pairs(numeric: FontVariantNumeric) -> impl Iterator<Item = FeaturePair> {
    [
        (numeric.lining_nums, *b"lnum"),
        (numeric.oldstyle_nums, *b"onum"),
        (numeric.proportional_nums, *b"pnum"),
        (numeric.tabular_nums, *b"tnum"),
        (numeric.diagonal_fractions, *b"frac"),
        (numeric.stacked_fractions, *b"afrc"),
        (numeric.slashed_zero, *b"zero"),
        (numeric.ordinal, *b"ordn"),
    ]
    .into_iter()
    .filter_map(|(enabled, tag)| enabled.then_some((tag, 1)))
}

/// `font-variant-numeric` → OpenType 数字特性。
#[cfg(test)]
pub(crate) fn numeric_features(numeric: FontVariantNumeric) -> Vec<FeaturePair> {
    numeric_pairs(numeric).collect()
}

/// `font-kerning` 对应的单个 `kern` 特性（`Auto` 不输出）。
pub(crate) fn kerning_pair(kerning: FontKerning) -> Option<FeaturePair> {
    match kerning {
        FontKerning::Auto => None,
        FontKerning::Normal => Some((*b"kern", 1)),
        FontKerning::None => Some((*b"kern", 0)),
    }
}

/// `font-kerning` → `kern` 特性（`Auto` 不输出，`Normal` 开启，`None` 关闭）。
#[cfg(test)]
pub(crate) fn kerning_features(kerning: FontKerning, out: &mut Vec<FeaturePair>) {
    if let Some(pair) = kerning_pair(kerning) {
        out.push(pair);
    }
}

/// 收集整形所需的全部字体特性，并按 CSS 优先级做 last-wins 去重。
#[cfg(test)]
pub(crate) fn build_feature_pairs(
    numeric: FontVariantNumeric,
    kerning: FontKerning,
    extra_settings: &[FontFeatureSetting],
) -> Vec<FeaturePair> {
    let mut result = Vec::new();
    if let Some(pair) = kerning_pair(kerning) {
        result.push(pair);
    }
    // 数字变体 tags 互不重复且不与 kern 冲突，可直接追加。
    result.extend(numeric_pairs(numeric));
    for setting in extra_settings {
        push_or_override(&mut result, setting.tag, setting.value);
    }
    result
}

/// 保持首次出现顺序的 last-wins 写入：`result` 通常只有 1-5 项，线性扫描优于 HashMap。
#[cfg(test)]
fn push_or_override(result: &mut Vec<FeaturePair>, tag: [u8; 4], value: u32) {
    if let Some((_, existing)) = result
        .iter_mut()
        .find(|(existing_tag, _)| *existing_tag == tag)
    {
        *existing = value;
    } else {
        result.push((tag, value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(tag: &[u8; 4], value: u32) -> FontFeatureSetting {
        FontFeatureSetting { tag: *tag, value }
    }

    fn pairs(tags: &[FeaturePair]) -> Vec<([u8; 4], u32)> {
        tags.to_vec()
    }

    #[test]
    fn numeric_variants_map_to_opentype_tags() {
        let numeric = FontVariantNumeric {
            oldstyle_nums: true,
            tabular_nums: true,
            slashed_zero: true,
            ..FontVariantNumeric::default()
        };
        assert_eq!(
            pairs(&numeric_features(numeric)),
            vec![(*b"onum", 1), (*b"tnum", 1), (*b"zero", 1)]
        );
    }

    #[test]
    fn kerning_auto_emits_nothing_normal_and_none_emit_kern() {
        let mut auto = Vec::new();
        kerning_features(FontKerning::Auto, &mut auto);
        assert!(auto.is_empty());

        let mut normal = Vec::new();
        kerning_features(FontKerning::Normal, &mut normal);
        assert_eq!(normal, vec![(*b"kern", 1)]);

        let mut none = Vec::new();
        kerning_features(FontKerning::None, &mut none);
        assert_eq!(none, vec![(*b"kern", 0)]);
    }

    #[test]
    fn explicit_feature_settings_override_variant_and_kerning() {
        let numeric = FontVariantNumeric {
            tabular_nums: true,
            ..FontVariantNumeric::default()
        };
        // variant: tnum=1；kerning none: kern=0；显式 tnum=0、kern=1 覆盖。
        let features = build_feature_pairs(
            numeric,
            FontKerning::None,
            &[setting(b"tnum", 0), setting(b"kern", 1)],
        );
        assert_eq!(
            features,
            vec![
                (*b"kern", 1), // kerning none=0 被显式 kern=1 覆盖
                (*b"tnum", 0), // numeric tnum=1 被显式 tnum=0 覆盖
            ]
        );
    }

    #[test]
    fn duplicate_explicit_settings_last_value_wins() {
        let features = build_feature_pairs(
            FontVariantNumeric::default(),
            FontKerning::Auto,
            &[
                setting(b"tnum", 1),
                setting(b"smcp", 1),
                setting(b"tnum", 0),
            ],
        );
        // 首次出现顺序：tnum、smcp；tnum 最终值为最后一次的 0。
        assert_eq!(features, vec![(*b"tnum", 0), (*b"smcp", 1)]);
    }

    #[test]
    fn normal_kerning_is_explicit_unless_overridden() {
        let features = build_feature_pairs(FontVariantNumeric::default(), FontKerning::Normal, &[]);
        assert_eq!(features, vec![(*b"kern", 1)]);

        let overridden = build_feature_pairs(
            FontVariantNumeric::default(),
            FontKerning::Normal,
            &[setting(b"kern", 0)],
        );
        assert_eq!(overridden, vec![(*b"kern", 0)]);
    }
}
