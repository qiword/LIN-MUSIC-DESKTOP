//! 针对 `domain/style.rs` 分析建议的验证测试。
//!
//! 量化 `ComputedStyle` 尺寸，核实 `Calc` 折叠与 `Default` 等结论。

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use zenith_runtime::domain::style::{
    AnimationSpec, BackgroundLayer, BackgroundPosition, BackgroundRepeat, BackgroundSize,
    ComputedStyle, Dimension, FontVariantNumeric, Rgba, Transform, UserSelect, simplify_dimension,
};

/// [问题 2] `ComputedStyle` 尺寸实测与护栏评估。
#[test]
fn p1_computed_style_size_guard_assessment() {
    println!(
        "size_of::<ComputedStyle>() = {}",
        std::mem::size_of::<ComputedStyle>()
    );
    println!(
        "size_of::<Dimension>() = {}",
        std::mem::size_of::<Dimension>()
    );
    println!(
        "size_of::<BackgroundLayer>() = {}",
        std::mem::size_of::<BackgroundLayer>()
    );
    println!(
        "size_of::<AnimationSpec>() = {}",
        std::mem::size_of::<AnimationSpec>()
    );
    println!("size_of::<Rgba>() = {}", std::mem::size_of::<Rgba>());
    println!(
        "size_of::<Transform>() = {}",
        std::mem::size_of::<Transform>()
    );
    assert_eq!(std::mem::size_of::<Rgba>(), 4);
    assert!(
        std::mem::size_of::<ComputedStyle>() <= 2560,
        "若失败：ComputedStyle 超出护栏上限（含 184 字节余量）"
    );
}

/// [问题 18/分析误判] `ComputedStyle` 实际有 `Default` 与 `initial()`（在 services::stylo::computed::style）。
#[test]
fn p2_computed_style_default_exists() {
    let a = ComputedStyle::default();
    let b = ComputedStyle::initial();
    assert_eq!(a, b);
    assert_eq!(a.font_size, 16.0);
    assert_eq!(a.opacity, 1.0);
    assert_eq!(a.color, Rgba::BLACK);
    assert_eq!(a.background_layers.len(), 0);
}

/// [分析误判] `simplify_dimension` 对 `Calc { percent: 0.0 }` 已折叠为 `Px`。
#[test]
fn p2_calc_zero_percent_folds_to_px() {
    let mut dim = Dimension::Calc {
        px: 10.0,
        percent: 0.0,
        vw: 50.0,
        vh: 0.0,
    };
    simplify_dimension(&mut dim, (400.0, 300.0));
    println!("Calc percent=0 after simplify = {dim:?}");
    assert_eq!(dim, Dimension::Px(210.0), "10px + 50vw(400) = 210px");

    let mut with_pct = Dimension::Calc {
        px: 10.0,
        percent: 50.0,
        vw: 50.0,
        vh: 0.0,
    };
    simplify_dimension(&mut with_pct, (400.0, 300.0));
    assert_eq!(
        with_pct,
        Dimension::Calc {
            px: 210.0,
            percent: 50.0,
            vw: 0.0,
            vh: 0.0,
        },
        "含百分比时保留 Calc 但已折叠视口单位"
    );
}

/// [问题 15] `FontVariantNumeric::is_none` 与 `== Default::default()` 等价。
#[test]
fn p2_font_variant_numeric_is_none() {
    let none = FontVariantNumeric::default();
    assert!(none.is_none());
    assert_eq!(none.is_none(), none == FontVariantNumeric::default());
    let tabular = FontVariantNumeric {
        tabular_nums: true,
        ..Default::default()
    };
    assert!(!tabular.is_none());
    assert_eq!(tabular.is_none(), tabular == FontVariantNumeric::default());
}

/// [优点核对] `Dimension` 的百分比检测与视口解析、`UserSelect`/`BackgroundPosition` 语义。
#[test]
fn p2_dimension_and_used_value_semantics() {
    let nested = Dimension::Clamp {
        min: Box::new(Dimension::Px(10.0)),
        preferred: Box::new(Dimension::Calc {
            px: 0.0,
            percent: 50.0,
            vw: 0.0,
            vh: 0.0,
        }),
        max: Box::new(Dimension::Px(100.0)),
    };
    assert!(nested.has_percent());
    assert_eq!(nested.resolve_px(200.0), Some(100.0));
    assert_eq!(
        nested.resolve_px_with_viewport(200.0, 400.0, 300.0),
        Some(100.0)
    );
    assert_eq!(Dimension::Vw(50.0).resolve_px(200.0), None);
    assert_eq!(Dimension::Auto.resolve_px(200.0), None);
    assert_eq!(
        UserSelect::auto_used(Some(UserSelect::All)),
        UserSelect::All
    );
    assert_eq!(
        UserSelect::auto_used(Some(UserSelect::None)),
        UserSelect::None
    );
    assert_eq!(UserSelect::auto_used(None), UserSelect::Text);
    assert!(!UserSelect::None.allows_text_cursor());
    assert!(UserSelect::Text.allows_text_cursor());

    let free = 100.0;
    assert_eq!(BackgroundPosition::Percent(50.0).resolve(free), 50.0);
    assert_eq!(BackgroundPosition::Px(10.0).resolve(free), 10.0);
    assert_eq!(
        BackgroundPosition::Calc {
            px: 10.0,
            percent: 50.0
        }
        .resolve(free),
        60.0
    );
    let _ = (
        BackgroundSize::Auto,
        BackgroundRepeat::default(),
        BackgroundLayer::default(),
    );
}
