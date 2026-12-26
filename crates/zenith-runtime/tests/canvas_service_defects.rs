//! 针对 `services::canvas` 修复项的验证测试。

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use zenith_runtime::domain::canvas::{
    Brush, CanvasCommand, CanvasRect, Color, TextAlign, TextBaseline, TextCommand, Transform,
};
use zenith_runtime::services::canvas::raster::to_svg;
use zenith_runtime::services::canvas::{Canvas2D, parse_commands, rasterize};

#[test]
fn p1_clear_rect_erases_previous_pixels() {
    let fill = CanvasCommand::FillRect {
        rect: CanvasRect::new(0.0, 0.0, 10.0, 10.0),
        brush: Brush::Solid(Color::RED),
        transform: Transform::IDENTITY,
        alpha: 1.0,
    };
    let clear = CanvasCommand::ClearRect {
        rect: CanvasRect::new(0.0, 0.0, 10.0, 10.0),
    };
    let svg = to_svg(&[fill.clone(), clear.clone()], 10, 10);
    println!("clear svg = {svg}");
    assert!(svg.contains("<mask id=\"c0\""), "应生成 mask 擦除此前内容");
    assert!(
        svg.contains("mask-type=\"luminance\""),
        "mask 须显式声明 luminance"
    );
    assert!(svg.contains("fill=\"#000\""), "mask 内清除区为黑（亮度 0）");

    let img = rasterize(&[fill, clear], 10, 10).expect("光栅化");
    assert_eq!(&img.rgba[0..4], &[0, 0, 0, 0], "清除后应为完全透明");
}

#[test]
fn p1_text_font_uses_style_attribute() {
    let cmd = CanvasCommand::FillText(TextCommand {
        text: "hi".into(),
        x: 1.0,
        y: 2.0,
        font: "10px sans-serif".into(),
        align: TextAlign::Start,
        baseline: TextBaseline::Alphabetic,
        brush: Brush::Solid(Color::BLACK),
        alpha: 1.0,
        transform: Transform::IDENTITY,
    });
    let svg = to_svg(&[cmd], 100, 100);
    println!("text svg = {svg}");
    assert!(
        svg.contains("style=\"font: 10px sans-serif;\""),
        "SVG 无 font 属性，应使用 style"
    );
}

#[test]
fn p1_json_num_rejects_infinite_alpha_and_clamps() {
    // 1e300 可被 serde_json 解析为 f64，但转 f32 会变 inf。
    let cmds = parse_commands(r##"[["fr",1e300,0,10,10,"#ff0000",2.0]]"##).expect("解析");
    assert!(cmds.is_empty(), "非有限坐标应跳过整条命令");
    let cmds = parse_commands(r##"[["fr",1,0,10,10,"#ff0000",2.0]]"##).expect("解析");
    match &cmds[0] {
        CanvasCommand::FillRect { alpha, .. } => assert_eq!(*alpha, 1.0, "alpha 应 clamp 到 1"),
        _ => panic!("期望 FillRect"),
    }
}

/// [新建议] 多个 ClearRect 顺序擦除是否正确。
#[test]
fn p2_multiple_clear_rects_sequential() {
    let fill_red = CanvasCommand::FillRect {
        rect: CanvasRect::new(0.0, 0.0, 10.0, 10.0),
        brush: Brush::Solid(Color::RED),
        transform: Transform::IDENTITY,
        alpha: 1.0,
    };
    let clear_left = CanvasCommand::ClearRect {
        rect: CanvasRect::new(0.0, 0.0, 5.0, 10.0),
    };
    let fill_blue = CanvasCommand::FillRect {
        rect: CanvasRect::new(0.0, 0.0, 10.0, 10.0),
        brush: Brush::Solid(Color::BLUE),
        transform: Transform::IDENTITY,
        alpha: 1.0,
    };
    let clear_right = CanvasCommand::ClearRect {
        rect: CanvasRect::new(5.0, 0.0, 5.0, 10.0),
    };
    let svg = to_svg(
        &[
            fill_red.clone(),
            clear_left.clone(),
            fill_blue.clone(),
            clear_right.clone(),
        ],
        10,
        10,
    );
    println!("sequential svg = {svg}");
    let img = rasterize(&[fill_red, clear_left, fill_blue, clear_right], 10, 10).expect("光栅化");
    let left = &img.rgba[0..4];
    let right = &img.rgba[7 * 4..7 * 4 + 4];
    println!("sequential clear: left={left:?}, right={right:?}");
    // 左半：先 red 被 clear_left 擦除，再由 fill_blue 覆盖 → 蓝色。
    assert_eq!(left, &[0, 0, 255, 255]);
    // 右半：fill_blue 后被 clear_right 擦除 → 全透明。
    assert_eq!(right, &[0, 0, 0, 0]);
}

/// [新建议] 负宽高 ClearRect：当前 mask 的 SVG `<rect>` 负宽高不渲染。
#[test]
fn p3_clear_rect_negative_size_behaviour() {
    let fill = CanvasCommand::FillRect {
        rect: CanvasRect::new(0.0, 0.0, 10.0, 10.0),
        brush: Brush::Solid(Color::RED),
        transform: Transform::IDENTITY,
        alpha: 1.0,
    };
    let clear = CanvasCommand::ClearRect {
        rect: CanvasRect::new(5.0, 5.0, -5.0, -5.0),
    };
    let svg = to_svg(&[fill.clone(), clear.clone()], 10, 10);
    let img = rasterize(&[fill, clear], 10, 10).expect("光栅化");
    assert!(!svg.contains("width=\"-5.000\""), "负宽高应规范化为正值");
    assert_eq!(
        &img.rgba[(2 * 10 + 2) * 4..(2 * 10 + 2) * 4 + 4],
        &[0, 0, 0, 0],
        "规范化后 (0,0)-(5,5) 应被擦除"
    );
    assert_eq!(
        &img.rgba[(7 * 10 + 7) * 4..(7 * 10 + 7) * 4 + 4],
        &[255, 0, 0, 255],
        "区域外应保留原像素"
    );
}

#[test]
fn p2_global_alpha_nan_normalized() {
    let mut ctx = Canvas2D::new();
    ctx.set_global_alpha(f32::NAN);
    assert_eq!(ctx.global_alpha(), 1.0);
    ctx.set_global_alpha(2.0);
    assert_eq!(ctx.global_alpha(), 1.0);
}
