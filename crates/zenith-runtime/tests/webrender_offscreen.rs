//! WebRender 离屏真机渲染验证（EGL surfaceless + WebRender）。
//!
//! 没有可用 EGL/GL 驱动时安静跳过，保证纯逻辑测试在无显卡环境仍可跑。

#![allow(clippy::panic)]

mod common;

use common::HeadlessGl;
use zenith_runtime::ports::{
    Color, ContentId, Layer, LayerContent, LayerTransform, OutputInfo, Rect, RenderBackend, Scene,
};
use webrender_api::ImageFormat;
use zenith_runtime::webrender::{ExternalTexture, WebRenderBackend};
use zenith_runtime::{GlyphCache, TextEngine, layout_with_text, parse_html};
fn pixel(frame: &[u8], x: u32, y: u32) -> [u8; 4] {
    let index = ((y * 64 + x) * 4) as usize;
    [
        frame[index],
        frame[index + 1],
        frame[index + 2],
        frame[index + 3],
    ]
}

#[test]
fn renders_solid_and_external_texture_through_webrender() {
    let Some(headless) = HeadlessGl::new(64, 64) else {
        eprintln!("SKIP：没有可用的 EGL/GL 离屏上下文");
        return;
    };
    let gl = headless.gl();
    let output = OutputInfo {
        size: [64, 64],
        scale: 1.0,
    };
    let mut backend = match WebRenderBackend::new(gl.clone(), output) {
        Ok(backend) => backend,
        Err(error) => {
            eprintln!("SKIP：WebRender 后端建不起来（{error}）");
            return;
        }
    };

    // 1) 纯色：左半红、其余清成不透明黑。
    let mut scene = Scene::new(64, 64);
    scene.push(Layer::solid(
        Rect::new(0.0, 0.0, 32.0, 64.0),
        Color::rgb(1.0, 0.0, 0.0),
    ));
    backend.compose(&scene).expect("WebRender 合成纯色场景");
    let frame = backend.read_rgba8().expect("读回纯色帧");
    assert_eq!(frame.len(), 64 * 64 * 4);
    assert_eq!(pixel(&frame, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&frame, 63, 63), [0, 0, 0, 255]);

    // 2) 外部纹理：上传一张 64×64 不透明绿纹理，整幅铺上。
    let tex_pixels = vec![0u8, 255, 0, 255].repeat(64 * 64);
    let texture = gl.gen_textures(1)[0];
    gl.bind_texture(gleam::gl::TEXTURE_2D, texture);
    gl.tex_image_2d(
        gleam::gl::TEXTURE_2D,
        0,
        gleam::gl::RGBA8 as i32,
        64,
        64,
        0,
        gleam::gl::RGBA,
        gleam::gl::UNSIGNED_BYTE,
        Some(&tex_pixels),
    );
    gl.tex_parameter_i(
        gleam::gl::TEXTURE_2D,
        gleam::gl::TEXTURE_MIN_FILTER,
        gleam::gl::LINEAR as i32,
    );
    gl.tex_parameter_i(
        gleam::gl::TEXTURE_2D,
        gleam::gl::TEXTURE_MAG_FILTER,
        gleam::gl::LINEAR as i32,
    );
    gl.bind_texture(gleam::gl::TEXTURE_2D, 0);

    backend.register_texture(
        ContentId(7),
        ExternalTexture {
            gl_id: texture,
            size: [64, 64],
            format: ImageFormat::RGBA8,
            opaque: true,
        },
    );

    let mut scene = Scene::new(64, 64);
    scene.push(Layer::solid(
        Rect::new(0.0, 0.0, 64.0, 64.0),
        Color::rgb(1.0, 1.0, 1.0),
    ));
    scene.push(Layer::texture(
        Rect::new(0.0, 0.0, 64.0, 64.0),
        ContentId(7),
    ));
    // 纹理登记走异步事务，连续合成两帧让资源先落地。
    backend.compose(&scene).expect("纹理首帧合成");
    backend.compose(&scene).expect("纹理次帧合成");
    let frame = backend.read_rgba8().expect("读回纹理帧");
    assert_eq!(pixel(&frame, 32, 32), [0, 255, 0, 255]);

    gl.delete_textures(&[texture]);

    // 同一 ContentId 从外部纹理换成 RGBA 图像：旧外部纹理登记应被清理，新图能渲染。
    backend.register_rgba_image(ContentId(7), 2, 2, vec![255, 0, 0, 255].repeat(4));
    let mut scene = Scene::new(64, 64);
    scene.push(Layer::texture(
        Rect::new(0.0, 0.0, 64.0, 64.0),
        ContentId(7),
    ));
    backend.compose(&scene).expect("替换后首帧合成");
    backend.compose(&scene).expect("替换后次帧合成");
    let frame = backend.read_rgba8().expect("读回替换后的纹理帧");
    assert_eq!(
        pixel(&frame, 32, 32),
        [255, 0, 0, 255],
        "应渲染新的 RGBA 图像"
    );
}

#[test]
fn renders_text_glyphs_through_webrender() {
    let Some(headless) = HeadlessGl::new(128, 128) else {
        eprintln!("SKIP：没有可用的 EGL/GL 离屏上下文");
        return;
    };
    let gl = headless.gl();
    let output = OutputInfo {
        size: [128, 128],
        scale: 1.0,
    };
    let mut backend = match WebRenderBackend::new(gl.clone(), output) {
        Ok(backend) => backend,
        Err(error) => {
            eprintln!("SKIP：WebRender 后端建不起来（{error}）");
            return;
        }
    };

    let mut text_engine = TextEngine::new();
    let font = text_engine
        .load_font_file(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/fonts/JetBrainsMono-Regular.ttf"),
        )
        .expect("load test font");

    let document = parse_html(
        "<html><body style=\"margin:0;height:128px;background-color: rgb(255,255,255)\"><div id=\"t\" style=\"font-size: 48px; color: rgb(0,0,0)\">A</div></body></html>",
    );
    let tree = layout_with_text(&document, &[], 128.0, 128.0, Some(&text_engine), Some(font));

    let mut glyphs = GlyphCache::new();
    let scene = glyphs.build_scene(&tree, &mut text_engine);
    let pending = glyphs.take_pending_images();
    assert!(!pending.is_empty(), "应有字形图像待上传");
    for (id, image) in pending {
        backend.register_rgba_image(id, image.width, image.height, image.pixels);
    }

    // 图像登记走异步事务，连续合成两帧让资源先落地。
    backend.compose(&scene).expect("文本首帧合成");
    backend.compose(&scene).expect("文本次帧合成");
    let frame = backend.read_rgba8().expect("读回文本帧");
    let pixel = |x: u32, y: u32| -> [u8; 4] {
        let index = ((y * 128 + x) * 4) as usize;
        [
            frame[index],
            frame[index + 1],
            frame[index + 2],
            frame[index + 3],
        ]
    };
    assert_eq!(pixel(0, 0), [255, 255, 255, 255], "背景应为白色");
    let mut dark = 0usize;
    for y in 0..128u32 {
        for x in 0..128u32 {
            let p = pixel(x, y);
            if p[0] < 100 && p[1] < 100 && p[2] < 100 {
                dark += 1;
            }
        }
    }
    assert!(dark > 10, "应渲染出黑色字形像素，实际 {dark}");
}

#[test]
fn backdrop_filter_blurs_background_through_webrender() {
    let Some(headless) = HeadlessGl::new(64, 64) else {
        eprintln!("SKIP：没有可用的 EGL/GL 离屏上下文");
        return;
    };
    let gl = headless.gl();
    let output = OutputInfo {
        size: [64, 64],
        scale: 1.0,
    };
    let mut backend = match WebRenderBackend::new(gl.clone(), output) {
        Ok(backend) => backend,
        Err(error) => {
            eprintln!("SKIP：WebRender 后端建不起来（{error}）");
            return;
        }
    };

    // 白底 + 中间 8px 宽黑条，再在中间放一块背景模糊区域。
    let mut scene = Scene::new(64, 64);
    scene.push(Layer::solid(
        Rect::new(0.0, 0.0, 64.0, 64.0),
        Color::rgb(1.0, 1.0, 1.0),
    ));
    scene.push(Layer::solid(
        Rect::new(28.0, 0.0, 8.0, 64.0),
        Color::rgb(0.0, 0.0, 0.0),
    ));
    scene.push(Layer {
        rect: Rect::new(16.0, 16.0, 32.0, 32.0),
        content: LayerContent::BackdropFilter {
            blur: 8.0,
            saturate: 1.0,
            brightness: 1.0,
            corner_radii: [0.0; 4],
        },
        clip: None,
        blend_mode: Default::default(),
        transform: None,
    });
    backend.compose(&scene).expect("背景模糊首帧合成");
    backend.compose(&scene).expect("背景模糊次帧合成");
    let frame = backend.read_rgba8().expect("读回背景模糊帧");

    // 模糊区域内、黑条左侧 4px 的像素应被模糊变灰（不再纯白）。
    let halo = pixel(&frame, 24, 32);
    assert!(halo[0] < 235, "黑条边缘应因背景模糊变灰，实际 {halo:?}");
    // 模糊区域外仍为纯白（圆角/矩形裁剪生效）。
    assert_eq!(pixel(&frame, 8, 32), [255, 255, 255, 255]);
    // 黑条中心被模糊后不再是纯黑（白底渗入）。
    let center = pixel(&frame, 32, 32);
    assert!(
        center[0] > 40 && center[0] < 220,
        "黑条中心应被模糊，实际 {center:?}"
    );
}

#[test]
fn transform_scale_enlarges_layer_through_webrender() {
    let Some(headless) = HeadlessGl::new(64, 64) else {
        eprintln!("SKIP：没有可用的 EGL/GL 离屏上下文");
        return;
    };
    let gl = headless.gl();
    let output = OutputInfo {
        size: [64, 64],
        scale: 1.0,
    };
    let mut backend = match WebRenderBackend::new(gl.clone(), output) {
        Ok(backend) => backend,
        Err(error) => {
            eprintln!("SKIP：WebRender 后端建不起来（{error}）");
            return;
        }
    };

    // 白底 + 中央 16px 红方块，绕中心放大 2 倍应覆盖 32px。
    let mut scene = Scene::new(64, 64);
    scene.push(Layer::solid(
        Rect::new(0.0, 0.0, 64.0, 64.0),
        Color::rgb(1.0, 1.0, 1.0),
    ));
    let mut red = Layer::solid(Rect::new(24.0, 24.0, 16.0, 16.0), Color::rgb(1.0, 0.0, 0.0));
    red.transform = Some(LayerTransform {
        matrix: [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
        origin: [32.0, 32.0],
    });
    scene.push(red);
    backend.compose(&scene).expect("transform 首帧合成");
    backend.compose(&scene).expect("transform 次帧合成");
    let frame = backend.read_rgba8().expect("读回 transform 帧");

    // (20,20) 原在方块外（白色），放大 2 倍后应落入红色区域。
    let inside = pixel(&frame, 20, 20);
    assert_eq!(inside, [255, 0, 0, 255], "放大后方块应覆盖 (20,20)");
    // (8,8) 在放大后的边界（16）之外，仍为白色。
    let outside = pixel(&frame, 8, 8);
    assert_eq!(outside, [255, 255, 255, 255], "放大边界外仍为白色");
}
