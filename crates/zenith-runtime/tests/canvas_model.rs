//! 画布命令模型的内存尺寸与颜色解析边界行为测试。
//!
//! 目的：为「大枚举装箱」决策提供实测依据，并锁住 `parse_css_color` 的边界语义。

use zenith_runtime::domain::{
    Brush, CanvasCommand, CanvasRect, Color, ColorStop, LineStyle, PathCommand, TextCommand,
    Transform, parse_css_color,
};

/// 尺寸断言：与 `src/domain/canvas.rs` 的编译期护栏一致，派生/新增字段会失败。
#[test]
fn command_model_sizes_are_stable() {
    assert_eq!(std::mem::size_of::<Color>(), 16);
    assert_eq!(std::mem::size_of::<Brush>(), 40);
    assert_eq!(std::mem::size_of::<CanvasRect>(), 16);
    assert_eq!(std::mem::size_of::<Transform>(), 24);
    assert_eq!(std::mem::size_of::<LineStyle>(), 12);
    assert!(std::mem::size_of::<ColorStop>() <= 20);
    assert!(std::mem::size_of::<PathCommand>() <= 28);
    assert!(std::mem::size_of::<TextCommand>() <= 128);
    assert!(std::mem::size_of::<CanvasCommand>() <= 136);
}

/// `rgba()` 第 4 个参数解析失败时返回 `None`（与 `rgb()` 多余参数严格语义一致）；
/// 缺第 4 参数时仍默认 alpha = 1.0。
#[test]
fn rgba_invalid_alpha_behaviour() {
    let ok = parse_css_color("rgba(255, 0, 0, 0.5)").expect("valid rgba");
    assert!((ok.a - 0.5).abs() < 1e-6);

    let missing = parse_css_color("rgba(255, 0, 0)").expect("rgba 缺 alpha");
    assert!((missing.a - 1.0).abs() < 1e-6, "缺 alpha 应默认 1.0");

    // 第 4 参数存在但非法：不再静默回退到 1.0，而是整条颜色视为非法。
    assert!(
        parse_css_color("rgba(255, 0, 0, bad_alpha)").is_none(),
        "非法 alpha 应返回 None"
    );

    // rgb() 对多余参数同样是严格的：4 个通道直接返回 None。
    assert!(
        parse_css_color("rgb(1, 2, 3, 4)").is_none(),
        "rgb() 多余参数应为 None"
    );
}
