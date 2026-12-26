//! 针对 `domain/canvas.rs` 修改建议的验证测试。
//!
//! 每条测试对应分析文档的一个编号，断言「建议期望行为」；
//! 运行 `cargo test -p zenith-runtime --test canvas_defects -- --nocapture`
//! 可据此判断哪些建议成立、哪些与现有契约冲突。

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use zenith_runtime::domain::{
    Brush, CanvasCommand, CanvasImage, Color, LineCap, LineJoin, LineStyle, TextAlign,
    TextBaseline, TextCommand, Transform, parse_css_color,
};

fn approx_eq(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-6
}

/// [1] 空格分隔的现代 CSS 语法：`rgb(0 0 0)` / `rgb(0 0 0 / 0.5)`。
#[test]
fn p0_parse_css_color_space_syntax() {
    let black = parse_css_color("rgb(0 0 0)");
    println!("rgb(0 0 0) = {black:?}");
    assert_eq!(black, Some(Color::BLACK), "建议：应支持空格分隔");

    let semi = parse_css_color("rgb(0 0 0 / 0.5)");
    println!("rgb(0 0 0 / 0.5) = {semi:?}");
    assert!(
        semi.is_some_and(|c| approx_eq(c.a, 0.5)),
        "建议：应支持斜杠两侧空格"
    );
}

/// [2] `rgba()` alpha 应支持百分比，与 RGB 通道一致。
#[test]
fn p0_parse_css_color_alpha_percent() {
    let c = parse_css_color("rgba(0, 0, 0, 50%)");
    println!("rgba(0, 0, 0, 50%) = {c:?}");
    assert!(c.is_some_and(|c| approx_eq(c.a, 0.5)), "建议：alpha 支持 %");
}

/// [3] 通道与 alpha 应 clamp 到 `[0.0, 1.0]`（Color 文档承诺）。
#[test]
fn p0_parse_css_color_clamp() {
    let rgb = parse_css_color("rgb(300, -10, 0)");
    println!("rgb(300, -10, 0) = {rgb:?}");
    assert!(
        rgb.is_some_and(|c| approx_eq(c.r, 1.0) && approx_eq(c.g, 0.0)),
        "建议：越界通道应 clamp 到 [0,1]"
    );

    let a_hi = parse_css_color("rgba(0, 0, 0, 2)");
    let a_lo = parse_css_color("rgba(0, 0, 0, -0.5)");
    println!("alpha 2 = {a_hi:?}, alpha -0.5 = {a_lo:?}");
    assert!(a_hi.is_some_and(|c| approx_eq(c.a, 1.0)));
    assert!(a_lo.is_some_and(|c| approx_eq(c.a, 0.0)));
}

/// [4] `with_alpha` 命名与语义：文档写「乘上全局 alpha」，即叠乘而非设置。
#[test]
fn p0_with_alpha_semantics() {
    let twice = Color::WHITE.with_alpha(0.5).with_alpha(0.5);
    println!("WHITE.with_alpha(0.5).with_alpha(0.5).a = {}", twice.a);
    assert!(
        approx_eq(twice.a, 0.25),
        "现有契约：with_alpha 是叠乘（文档明确）；若改为设置则此断言失败"
    );
    assert!(
        !approx_eq(twice.a, 0.5),
        "若按「设置」理解，重复调用应保持 0.5"
    );
    let over = Color::WHITE.with_alpha(2.0);
    println!("WHITE.with_alpha(2.0).a = {}", over.a);
    assert!(
        approx_eq(over.a, 1.0),
        "修复后：with_alpha 应 clamp 到 [0,1]"
    );
}

/// [5] CSS 函数名大小写不敏感。
#[test]
fn p0_parse_css_color_case_insensitive() {
    let upper = parse_css_color("RGB(0, 0, 0)");
    let mixed = parse_css_color("Rgb(0, 0, 0)");
    println!("RGB(0,0,0) = {upper:?}, Rgb(0,0,0) = {mixed:?}");
    assert_eq!(upper, Some(Color::BLACK), "建议：函数名大小写不敏感");
    assert_eq!(mixed, Some(Color::BLACK));
}

/// [6] `rgba()` 多余参数应拒绝，与 `rgb()` 严格一致。
#[test]
fn p0_rgba_extra_args() {
    let c = parse_css_color("rgba(0, 0, 0, 0.5, 999)");
    println!("rgba(0,0,0,0.5,999) = {c:?}");
    assert!(c.is_none(), "建议：多余参数应返回 None，不能静默忽略");
}

/// [7] `CanvasImage::new` 不校验 `rgba.len() == width*height*4`。
#[test]
fn p0_canvas_image_length_unchecked() {
    let img = CanvasImage::new(2, 2, vec![0; 4]);
    println!(
        "CanvasImage(2,2,4 bytes): is_empty={}, len={}, expected={}",
        img.is_empty(),
        img.rgba.len(),
        img.width * img.height * 4
    );
    // 当前构造器返回 Self 而非 Result，无法在类型层拒绝非法长度。
    assert!(
        img.rgba.len() != (img.width * img.height * 4) as usize,
        "若失败：构造器已加入长度校验（需要破坏性 API 改动）"
    );
}

/// [11][12] 内存尺寸护栏余量：上限是否等于当前实际值。
#[test]
fn p1_size_guard_headroom() {
    let brush = std::mem::size_of::<Brush>();
    let text = std::mem::size_of::<TextCommand>();
    let command = std::mem::size_of::<CanvasCommand>();
    println!("size_of: Brush={brush}, TextCommand={text}, CanvasCommand={command}");
    assert_eq!(brush, 40);
    assert_eq!(text, 128);
    assert_eq!(command, 136);
    assert_eq!(
        command - text,
        8,
        "CanvasCommand 上限 = TextCommand + 判别式，零余量"
    );
}

/// [14][15] 矩阵复合方向与近似浮点比较，覆盖两个顺序。
#[test]
fn p1_transform_composition_both_orders() {
    let a = Transform::translation(10.0, 20.0).then(Transform::scaling(2.0, 3.0));
    let b = Transform::scaling(2.0, 3.0).then(Transform::translation(10.0, 20.0));
    println!("translate.then(scale) = {:?}", a.0);
    println!("scale.then(translate) = {:?}", b.0);
    for (got, want) in a.0.iter().zip([2.0, 0.0, 0.0, 3.0, 10.0, 20.0]) {
        assert!(approx_eq(*got, want));
    }
    for (got, want) in b.0.iter().zip([2.0, 0.0, 0.0, 3.0, 20.0, 60.0]) {
        assert!(approx_eq(*got, want));
    }
    assert_ne!(a, b, "复合不满足交换律，两顺序结果必须不同");
}

/// [16] `LineStyle::default()` 与派生 `PartialEq` 基本行为。
#[test]
fn p1_defaults_and_partial_eq() {
    let line = LineStyle::default();
    assert!(approx_eq(line.width, 1.0));
    assert_eq!(line.cap, LineCap::Butt);
    assert_eq!(line.join, LineJoin::Miter);
    assert!(approx_eq(line.miter_limit, 10.0));
    assert_eq!(Brush::from(Color::RED), Brush::Solid(Color::RED));

    let tc = TextCommand {
        text: "hi".into(),
        x: 1.0,
        y: 2.0,
        font: "10px sans-serif".into(),
        align: TextAlign::Start,
        baseline: TextBaseline::Alphabetic,
        brush: Brush::Solid(Color::BLACK),
        alpha: 1.0,
        transform: Transform::IDENTITY,
    };
    assert_eq!(tc, tc.clone());
}

/// [22] `from_u8` 的 `INV` 常量与直接除法的精度差。
#[test]
fn p3_from_u8_inv_precision() {
    let inv = 1.0_f32 / 255.0;
    let mut diff_count = 0usize;
    let mut max_diff = 0.0_f32;
    for v in 0..=255u8 {
        let mul = v as f32 * inv;
        let div = v as f32 / 255.0;
        if mul != div {
            diff_count += 1;
            max_diff = max_diff.max((mul - div).abs());
        }
    }
    println!("INV vs /255.0: diff_count={diff_count}, max_diff={max_diff}");
    assert_eq!(
        Color::from_u8(255, 255, 255, 255),
        Color::WHITE,
        "255 * (1.0/255.0) 是否恰好为 1.0"
    );
}

/// [23] `rgba()` 缺第 4 参数：现有测试已锁定默认 alpha = 1.0。
#[test]
fn p3_rgba_missing_alpha_behaviour() {
    let c = parse_css_color("rgba(1, 2, 3)");
    println!("rgba(1, 2, 3) = {c:?}");
    assert!(
        c.is_some_and(|c| approx_eq(c.a, 1.0)),
        "现有契约（tests/canvas_model.rs）：缺 alpha 默认 1.0；改为拒绝则会失败"
    );
}

/// [13] 覆盖 `parse_css_color` 现有已支持的分支（hex 四种长度、百分比、斜杠、非法输入）。
#[test]
fn parse_css_color_existing_contract() {
    assert_eq!(parse_css_color("#f00"), Some(Color::RED));
    assert_eq!(parse_css_color("#F00"), Some(Color::RED));
    assert_eq!(parse_css_color("#ff0000"), Some(Color::RED));
    assert_eq!(parse_css_color("#ff0000ff"), Some(Color::RED));
    assert_eq!(
        parse_css_color("#f008"),
        Some(Color::RED.with_alpha(8.0 / 15.0))
    );
    assert_eq!(parse_css_color(" #abc "), parse_css_color("#aabbcc"));
    assert_eq!(parse_css_color("rgb(100%, 0%, 0%)"), Some(Color::RED));
    // 修复后：rgb(...) / alpha 与 rgba(...) / alpha 均可用，但 rgb 逗号 4 参数仍拒绝。
    let rgb_slash = parse_css_color("rgb(255, 0, 0 / 0.5)");
    let rgba_slash = parse_css_color("rgba(255, 0, 0 / 0.5)");
    println!("rgb slash = {rgb_slash:?}, rgba slash = {rgba_slash:?}");
    assert_eq!(rgb_slash, parse_css_color("rgba(255, 0, 0, 0.5)"));
    assert_eq!(rgba_slash, parse_css_color("rgba(255, 0, 0, 0.5)"));
    assert!(parse_css_color("#12").is_none());
    assert!(parse_css_color("rgb(1,2)").is_none());
    assert!(parse_css_color("rgb(1,2,3,4)").is_none());
    assert!(parse_css_color("rgba(1,2,3,bad)").is_none());
    assert!(parse_css_color("hsl(0, 0%, 0%)").is_none());
    assert!(parse_css_color("rgb(NaN, 0, 0)").is_none());
    assert!(parse_css_color("rgba(0, 0, 0, inf)").is_none());
    assert_eq!(
        parse_css_color("rgb(0 0 0 / 50%)"),
        parse_css_color("rgba(0, 0, 0, 0.5)")
    );
    assert_eq!(
        Color::new(2.0, -1.0, 0.5, 3.0),
        Color::new(1.0, 0.0, 0.5, 1.0)
    );
}
