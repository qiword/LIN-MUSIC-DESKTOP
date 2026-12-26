//! 壳前端 `shell.js` 的端到端渲染验收（默认忽略，需手动运行）。
//!
//! 流程：
//! `index.html` + QuickJS 执行 `shell.js` → 预置 OOBE 完成进入锁屏
//! → `shell.css` + Stylo 级联（含 `var()` / `calc()` / 视口单位）→ taffy 布局
//! → 字形整形/光栅化 → Scene → WebRender 离屏渲染 → PNG 截图。
//!
//! 运行与查看截图：
//! ```text
//! cargo test -p zenith-runtime --test shell_render -- --ignored --nocapture
//! # 截图默认写到 <workspace>/target/zenith-shell-lock.png，
//! # 可用 ZENITH_SHELL_PNG=/path/to.png 覆盖。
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
    GlyphCache, JsRuntime, LayoutBox, NodeId, ParsedStylesheet, TextEngine, layout_document,
    parse_html,
};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;

fn frontend_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("ZENITH_SHELL_FRONTEND") {
        return PathBuf::from(dir);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../compositor/zenith-shell-app/build/frontend")
}

fn font_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/JetBrainsMono-Regular.ttf")
}

fn shell_png_path() -> PathBuf {
    if let Ok(path) = std::env::var("ZENITH_SHELL_PNG") {
        return PathBuf::from(path);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/zenith-shell-lock.png")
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

#[test]
#[ignore = "启动 5MB shell.js 的完整前端，耗时数秒；手动运行"]
fn shell_lock_screen_renders_to_png() {
    let dir = frontend_dir();
    let html = std::fs::read_to_string(dir.join("index.html")).expect("read index.html");
    let shell_js = std::fs::read_to_string(dir.join("shell.js")).expect("read shell.js");
    let css = std::fs::read_to_string(dir.join("shell.css")).expect("read shell.css");

    // 1. 启动 shell.js，预置 OOBE 已完成 → 老用户路径 → 锁屏。
    let document = parse_html(&html);
    let mut js = JsRuntime::with_document(document).expect("JsRuntime::with_document");
    js.eval("localStorage.setItem('fluentos.oobe_completed', '1')")
        .expect("seed oobe");
    js.eval(&shell_js).expect("eval shell.js");
    js.drain_jobs().expect("drain shell.js jobs");
    js.eval("document.dispatchEvent(new Event('DOMContentLoaded'))")
        .expect("DOMContentLoaded");
    js.drain_jobs().expect("drain DOMContentLoaded jobs");
    js.eval("window.dispatchEvent(new Event('load'))")
        .expect("load");
    for _ in 0..120 {
        js.advance_time(16.0).expect("advance_time");
    }
    let fatal = js
        .eval("String(window.__zenithFatal || '')")
        .unwrap_or_default();
    assert_eq!(fatal, "", "shell.js 出现致命错误：{fatal}");

    let document = js.document();
    let lock_screen = document
        .get_element_by_id("lock-screen")
        .expect("#lock-screen");
    let class_name = document
        .get_element_by_id("lock-screen")
        .and_then(|id| document.get_attribute(id, "class"))
        .unwrap_or_default()
        .to_owned();
    assert!(
        class_name.contains("show"),
        "锁屏应处于显示状态：{class_name}"
    );

    // 2. Stylo 样式 + taffy 布局。
    let mut text_engine = TextEngine::new();
    text_engine.load_system_fonts();
    let font = text_engine.load_font_file(font_path()).ok();
    let sheet = ParsedStylesheet::parse(&css);
    let tree = layout_document(
        document,
        &[&sheet],
        WIDTH as f32,
        HEIGHT as f32,
        Some(&text_engine),
        font,
    );
    let root = tree.root.as_ref().expect("布局根");
    assert!(
        (root.rect.width - WIDTH as f32).abs() <= 1.0,
        "根宽应为视口宽：{}",
        root.rect.width
    );
    assert!(
        (root.rect.height - HEIGHT as f32).abs() <= 1.0,
        "根高应为视口高（100vh）：{}",
        root.rect.height
    );
    let lock_box = find_box(root, lock_screen).expect("锁屏布局盒");
    assert!(
        lock_box.rect.width >= WIDTH as f32 - 1.0,
        "锁屏应铺满视口：{:?}",
        lock_box.rect
    );
    assert!(
        lock_box.rect.height >= HEIGHT as f32 - 1.0,
        "锁屏应铺满视口：{:?}",
        lock_box.rect
    );

    // 3. Scene：背景纯色层 + 图片/圆角贴图 + 字形纹理层。
    let mut glyphs = GlyphCache::new();
    glyphs.add_asset_root(&dir);
    glyphs.add_asset_root(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../compositor/zenith-shell-app/src"),
    );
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
    println!(
        "shell scene: {solids} solids, {textures} textures, {} images cached",
        glyphs.cached_image_count()
    );
    assert!(solids > 0, "至少应有背景纯色层");
    assert!(textures > 0, "至少应有字形纹理层");
    assert!(
        glyphs.cached_image_count() > 0,
        "壁纸/圆角贴图应已生成并缓存"
    );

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
    backend.compose(&scene).expect("首帧合成");
    backend.compose(&scene).expect("次帧合成");
    let frame = backend.read_rgba8().expect("读回帧");
    assert_eq!(frame.len(), (WIDTH * HEIGHT * 4) as usize);

    let out_path = shell_png_path();
    write_png(&out_path, WIDTH, HEIGHT, &frame).expect("写 PNG");
    println!("shell PNG: {}", out_path.display());

    let non_uniform = frame
        .chunks_exact(4)
        .filter(|pixel| pixel[0] != frame[0] || pixel[1] != frame[1] || pixel[2] != frame[2])
        .count();
    assert!(
        non_uniform > 1000,
        "画面应有可见内容，非纯色像素：{non_uniform}"
    );
}
