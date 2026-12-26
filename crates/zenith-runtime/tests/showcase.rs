//! 自渲染 UI 展示页端到端测试。
//!
//! 管线：
//! `hello.ts`（JS DOM API 构建界面）→ Arena DOM → Stylo 级联 → block/flex 布局
//! → 字形整形/光栅化 → Scene → WebRender 离屏渲染 → PNG 截图。
//!
//! 运行与查看截图：
//! ```text
//! cargo test -p zenith-runtime --test showcase -- --nocapture
//! # 截图默认写到 <workspace>/target/zenith-runtime-showcase.png，
//! # 可用 ZENITH_SHOWCASE_PNG=/path/to.png 覆盖。
//! ```
//!
//! 没有 EGL/GL 驱动时跳过渲染部分，DOM/布局/Scene 断言仍会执行。

#![allow(clippy::panic)]

mod common;

use std::path::{Path, PathBuf};

use common::{HeadlessGl, write_png};
use zenith_runtime::ports::{LayerContent, OutputInfo, RenderBackend};
use zenith_runtime::webrender::WebRenderBackend;
use zenith_runtime::{
    Document, GlyphCache, JsRuntime, LayoutBox, NodeId, ParsedStylesheet, TextEngine,
    layout_with_text, parse_html,
};

const WIDTH: u32 = 960;
const HEIGHT: u32 = 600;

/// 展示页脚本（由 QuickJS / rquickjs 执行，通过最小 DOM API 构建整个界面）。
const HELLO_TS: &str = include_str!("../src-tauri/hello.ts");

/// 展示页样式表（Stylo 解析、匹配、级联）。
const SHOWCASE_CSS: &str = r#"
html { margin: 0; font-family: "JetBrains Mono"; }
body { margin: 0; height: 600px; background-color: rgb(245, 247, 252); }
#app { padding: 28px; }
.header { display: flex; justify-content: space-between; align-items: center; background-color: rgb(255, 255, 255); padding: 18px 22px; margin-bottom: 20px; }
.title-box { display: flex; flex-direction: column; row-gap: 4px; }
.title { font-size: 30px; line-height: 1.1; color: rgb(27, 31, 42); }
.subtitle { font-size: 14px; line-height: 1.4; color: rgb(107, 114, 128); }
.badge { font-size: 14px; line-height: 1.2; color: rgb(37, 99, 235); background-color: rgb(232, 240, 255); padding: 8px 12px; }
.cards { display: flex; column-gap: 16px; margin-bottom: 20px; }
.card { padding: 16px; background-color: rgb(255, 255, 255); }
.card-title { font-size: 20px; line-height: 1.2; margin-bottom: 8px; }
.card-body { font-size: 14px; line-height: 1.5; color: rgb(55, 65, 81); }
.panel { background-color: rgb(255, 255, 255); padding: 20px; }
.panel-title { font-size: 18px; line-height: 1.2; margin-bottom: 12px; color: rgb(27, 31, 42); }
.bar-row { display: flex; margin-bottom: 8px; }
.bar { height: 16px; }
.footer { margin-top: 20px; font-size: 13px; line-height: 1.4; color: rgb(107, 114, 128); }
"#;

fn font_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/JetBrainsMono-Regular.ttf")
}

fn showcase_png_path() -> PathBuf {
    if let Ok(path) = std::env::var("ZENITH_SHOWCASE_PNG") {
        return PathBuf::from(path);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/zenith-runtime-showcase.png")
}

fn find_box<'a>(layout_box: &'a LayoutBox, target: NodeId) -> Option<&'a LayoutBox> {
    if layout_box.node == target {
        return Some(layout_box);
    }
    for child in &layout_box.children {
        if let Some(found) = find_box(child, target) {
            return Some(found);
        }
    }
    None
}

fn find_elements_by_class(document: &Document, class: &str) -> Vec<NodeId> {
    document
        .preorder(document.document_node())
        .unwrap_or_default()
        .into_iter()
        .filter(|id| {
            document.element(*id).is_some_and(|element| {
                element
                    .attributes()
                    .get("class")
                    .is_some_and(|classes| classes.split_whitespace().any(|part| part == class))
            })
        })
        .collect()
}

#[test]
fn showcase_renders_demo_interface() {
    // 1. JS 运行时 + 骨架 HTML，执行 hello.ts 构建展示界面。
    let skeleton = parse_html("<html><body><div id=\"app\"></div></body></html>");
    let mut js = JsRuntime::with_document(skeleton).expect("创建 JsRuntime");
    js.eval(HELLO_TS).expect("执行 hello.ts");

    let document = js.document();
    let app = document.get_element_by_id("app").expect("#app");
    let text = document.text_content(app).expect("text_content");
    assert!(text.contains("Zenith Runtime"), "缺少标题：{text}");
    assert!(text.contains("flex-grow distribution"), "缺少演示面板标题");

    let header_ids = find_elements_by_class(document, "header");
    assert_eq!(header_ids.len(), 1);
    let card_ids = find_elements_by_class(document, "card");
    assert_eq!(card_ids.len(), 3);
    let bar_ids = find_elements_by_class(document, "bar");
    assert_eq!(bar_ids.len(), 4);
    let row_ids = find_elements_by_class(document, "bar-row");
    assert_eq!(row_ids.len(), 1);

    // 2. 字体 + 样式 + 布局。
    let mut text_engine = TextEngine::new();
    let font = text_engine
        .load_font_file(font_path())
        .expect("加载展示字体");
    let sheet = ParsedStylesheet::parse(SHOWCASE_CSS);
    let tree = layout_with_text(
        document,
        &[&sheet],
        WIDTH as f32,
        HEIGHT as f32,
        Some(&text_engine),
        Some(font),
    );
    let root = tree.root.as_ref().expect("布局根");

    // #app padding 28 → header 宽 960 - 2*28 = 904。
    let header_box = find_box(root, header_ids[0]).expect("header 布局盒");
    assert!(
        (header_box.rect.width - 904.0).abs() < 0.01,
        "header 宽度应为 904，实际 {}",
        header_box.rect.width
    );
    assert!(
        header_box.rect.height > 60.0,
        "header 高度：{}",
        header_box.rect.height
    );

    // 卡片按 flex-grow 1:1:2 分配宽度。
    let card_boxes: Vec<&LayoutBox> = card_ids
        .iter()
        .filter_map(|id| find_box(root, *id))
        .collect();
    assert_eq!(card_boxes.len(), 3);
    assert!(
        card_boxes[2].rect.width > card_boxes[0].rect.width * 1.5,
        "第三张卡片应约为第一张两倍宽：{:?}",
        card_boxes.iter().map(|b| b.rect.width).collect::<Vec<_>>()
    );

    // 彩色 bar 宽度应按 flex-grow 1:2:3:5 递增。
    let bar_boxes: Vec<&LayoutBox> = bar_ids
        .iter()
        .filter_map(|id| find_box(root, *id))
        .collect();
    assert_eq!(bar_boxes.len(), 4);
    for pair in bar_boxes.windows(2) {
        assert!(
            pair[1].rect.width > pair[0].rect.width,
            "bar 宽度应递增：{:?}",
            bar_boxes.iter().map(|b| b.rect.width).collect::<Vec<_>>()
        );
    }
    let row_box = find_box(root, row_ids[0]).expect("bar-row 布局盒");
    assert_eq!(row_box.children.len(), 4, "bar-row 应有 4 个 bar 子盒");

    // 3. Scene：背景纯色层 + 字形纹理层。
    let mut glyphs = GlyphCache::new();
    let scene = glyphs.build_scene(&tree, &mut text_engine);
    let pending = glyphs.take_pending_images();
    let solids = scene
        .layers
        .iter()
        .filter(|layer| matches!(layer.content, LayerContent::Solid(_)))
        .count();
    let textures = scene
        .layers
        .iter()
        .filter(|layer| matches!(layer.content, LayerContent::Texture { .. }))
        .count();
    assert!(solids >= 5, "纯色层数量过少：{solids}");
    assert!(textures > 20, "字形纹理层数量过少：{textures}");
    assert!(!pending.is_empty(), "应有字形图像待上传");

    // 4. WebRender 离屏渲染 + PNG 截图。
    let Some(headless) = HeadlessGl::new(WIDTH, HEIGHT) else {
        eprintln!("SKIP：无 EGL/GL，跳过 WebRender 离屏渲染");
        return;
    };
    let gl = headless.gl();
    let output = OutputInfo {
        size: [WIDTH, HEIGHT],
        scale: 1.0,
    };
    let mut backend = WebRenderBackend::new(gl, output).expect("创建 WebRender 后端");
    for (id, image) in pending {
        backend.register_rgba_image(id, image.width, image.height, image.pixels);
    }
    // 图像登记走异步事务，连续合成两帧让资源先落地。
    backend.compose(&scene).expect("首帧合成");
    backend.compose(&scene).expect("次帧合成");
    let frame = backend.read_rgba8().expect("读回帧");
    assert_eq!(frame.len(), (WIDTH * HEIGHT * 4) as usize);

    let out_path = showcase_png_path();
    write_png(&out_path, WIDTH, HEIGHT, &frame).expect("写 PNG");
    println!("showcase PNG: {}", out_path.display());

    let pixel = |x: u32, y: u32| -> [u8; 4] {
        let index = ((y * WIDTH + x) * 4) as usize;
        [
            frame[index],
            frame[index + 1],
            frame[index + 2],
            frame[index + 3],
        ]
    };
    assert_eq!(
        pixel(0, 0),
        [245, 247, 252, 255],
        "页面背景应为浅灰蓝 rgb(245,247,252)"
    );

    let mut white = 0usize;
    let mut dark = 0usize;
    let mut colored = 0usize;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let p = pixel(x, y);
            if p[0] == 255 && p[1] == 255 && p[2] == 255 {
                white += 1;
            }
            if p[0] < 100 && p[1] < 100 && p[2] < 100 {
                dark += 1;
            }
            let max = p[0].max(p[1]).max(p[2]);
            let min = p[0].min(p[1]).min(p[2]);
            if max > 150 && max - min > 80 {
                colored += 1;
            }
        }
    }
    assert!(white > 1000, "应存在白色卡片/面板背景，white={white}");
    assert!(dark > 200, "应存在深色文字像素，dark={dark}");
    assert!(colored > 500, "应存在彩色 bar 像素，colored={colored}");
    println!("showcase 像素统计：white={white}, dark={dark}, colored={colored}");
}
