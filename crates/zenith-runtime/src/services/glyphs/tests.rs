#![allow(clippy::panic)]

use super::*;
use crate::services::dom::Document;
use crate::services::layout::BorderSide;
use crate::services::layout::layout_with_text;
use crate::services::stylo::parse_stylesheet;

#[test]
fn canvas_content_id_stable_across_revisions() {
    // 同一 canvas 节点 revision 变化时复用 ContentId（防泄漏），
    // 内容未变（revision 相同）时不重复入 pending。
    let mut cache = GlyphCache::new();
    let node = NodeId(7);
    let px = vec![0u8; 2 * 2 * 4];
    cache.set_canvas(node, 2, 2, &px, 1);
    let first = cache.canvas_entries.get(&node).unwrap().0;
    assert_eq!(cache.pending.len(), 1);

    // revision 相同 → 不动。
    cache.set_canvas(node, 2, 2, &px, 1);
    assert_eq!(cache.pending.len(), 1);
    assert_eq!(cache.canvas_entries.get(&node).unwrap().0, first);

    // revision 变化 → ContentId 不变，pending 仍只有一条（旧条目被去重）。
    cache.set_canvas(node, 2, 2, &px, 2);
    assert_eq!(cache.pending.len(), 1);
    assert_eq!(cache.canvas_entries.get(&node).unwrap().0, first);

    // 不同 canvas 节点 → 不同 ContentId。
    cache.set_canvas(NodeId(8), 2, 2, &px, 1);
    assert_eq!(cache.pending.len(), 2);
    assert_ne!(cache.canvas_entries.get(&NodeId(8)).unwrap().0, first);
}

fn text_engine() -> (TextEngine, FontId) {
    let mut engine = TextEngine::new();
    let font = engine
        .load_font_file(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/fonts/JetBrainsMono-Regular.ttf"),
        )
        .expect("load test font");
    (engine, font)
}

fn box_with_rect(node: NodeId, x: f32, y: f32, width: f32, height: f32) -> LayoutBox {
    let rect = crate::services::layout::LayoutRect {
        x,
        y,
        width,
        height,
    };
    LayoutBox {
        node,
        position: crate::domain::style::Position::Static,
        rect,
        content_rect: rect,
        background: None,
        opacity: 1.0,
        visible: true,
        pointer_events: Default::default(),
        cursor: Default::default(),
        caret: None,
        scrollbar: None,
        clips_overflow: false,
        background_image: None,
        background_gradient: None,
        background_size: BackgroundSize::Auto,
        background_repeat: Default::default(),
        background_position: Default::default(),
        background_layers: Vec::new(),
        clip_path: None,
        object_fit: ObjectFit::Fill,
        object_position: Default::default(),
        mix_blend_mode: Default::default(),
        transform: Default::default(),
        transform_origin: Default::default(),
        border_radius: [0.0; 4],
        border_radius_y: [0.0; 4],
        border: [BorderSide::NONE; 4],
        image: None,
        svg: None,
        color: Rgba::BLACK,
        filter: None,
        backdrop_filter: None,
        outline: None,
        box_shadows: Vec::new(),
        text: None,
        text_lines: Vec::new(),
        children: Vec::new(),
    }
}

#[test]
fn rounded_background_emits_cached_texture_layer() {
    use crate::services::dom::NodeId;
    use crate::services::layout::{LayoutRect, LayoutTree};

    let node = NodeId(0);
    let rect = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 20.0,
        height: 20.0,
    };
    let tree = LayoutTree {
        viewport: (20.0, 20.0),
        root: Some(LayoutBox {
            node,
            position: crate::domain::style::Position::Static,
            rect,
            content_rect: rect,
            background: Some(Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255,
            }),
            opacity: 1.0,
            visible: true,
            pointer_events: Default::default(),
            cursor: Default::default(),
            caret: None,
            scrollbar: None,
            clips_overflow: false,
            background_image: None,
            background_gradient: None,
            background_size: BackgroundSize::Auto,
            background_repeat: Default::default(),
            background_position: Default::default(),
            background_layers: Vec::new(),
            clip_path: None,
            object_fit: ObjectFit::Fill,
            object_position: Default::default(),
            mix_blend_mode: Default::default(),
            transform: Default::default(),
            transform_origin: Default::default(),
            border_radius: [5.0; 4],
            border_radius_y: [5.0; 4],
            border: [BorderSide::NONE; 4],
            image: None,
            svg: None,
            color: Rgba::BLACK,
            filter: None,
            backdrop_filter: None,
            outline: None,
            box_shadows: Vec::new(),
            text: None,
            text_lines: Vec::new(),
            children: Vec::new(),
        }),
    };
    let mut cache = GlyphCache::new();
    let mut engine = TextEngine::new();
    let scene = cache.build_scene(&tree, &mut engine);
    assert_eq!(scene.layers.len(), 1);
    assert!(
        matches!(scene.layers[0].content, LayerContent::Texture { .. }),
        "圆角背景应以纹理层发射"
    );
    assert_eq!(cache.cached_image_count(), 1);
    let pending = cache.take_pending_images();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].1.width, 20);
    assert_eq!(pending[0].1.height, 20);
    // 第二帧复用缓存，不重复生成贴图。
    let _scene = cache.build_scene(&tree, &mut engine);
    assert_eq!(cache.cached_image_count(), 1);
    assert!(cache.take_pending_images().is_empty());
}

#[test]
fn gradient_background_emits_cached_texture_layer() {
    use crate::services::dom::NodeId;
    use crate::services::layout::{LayoutRect, LayoutTree};

    let node = NodeId(0);
    let rect = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 8.0,
        height: 2.0,
    };
    let tree = LayoutTree {
        viewport: (8.0, 2.0),
        root: Some(LayoutBox {
            node,
            position: crate::domain::style::Position::Static,
            rect,
            content_rect: rect,
            background: None,
            opacity: 1.0,
            visible: true,
            pointer_events: Default::default(),
            cursor: Default::default(),
            caret: None,
            scrollbar: None,
            clips_overflow: false,
            background_image: None,
            background_gradient: Some(
                "linear-gradient(90deg, #ff0000 0%, #0000ff 100%)".to_owned(),
            ),
            background_size: BackgroundSize::Auto,
            background_repeat: Default::default(),
            background_position: Default::default(),
            background_layers: Vec::new(),
            clip_path: None,
            object_fit: ObjectFit::Fill,
            object_position: Default::default(),
            mix_blend_mode: Default::default(),
            transform: Default::default(),
            transform_origin: Default::default(),
            border_radius: [0.0; 4],
            border_radius_y: [0.0; 4],
            border: [BorderSide::NONE; 4],
            image: None,
            svg: None,
            color: Rgba::BLACK,
            filter: None,
            backdrop_filter: None,
            outline: None,
            box_shadows: Vec::new(),
            text: None,
            text_lines: Vec::new(),
            children: Vec::new(),
        }),
    };
    let mut cache = GlyphCache::new();
    let mut engine = TextEngine::new();
    let scene = cache.build_scene(&tree, &mut engine);
    assert_eq!(scene.layers.len(), 1);
    assert!(
        matches!(scene.layers[0].content, LayerContent::Texture { .. }),
        "渐变背景应以纹理层发射"
    );
    let pending = cache.take_pending_images();
    assert_eq!(pending.len(), 1);
    assert_eq!((pending[0].1.width, pending[0].1.height), (8, 2));
    assert_eq!(cache.cached_image_count(), 1);
    let _scene = cache.build_scene(&tree, &mut engine);
    assert!(cache.take_pending_images().is_empty(), "第二帧应命中缓存");
}

#[test]
fn box_shadow_emits_cached_texture_before_background() {
    use crate::services::dom::NodeId;
    use crate::services::layout::{LayoutRect, LayoutTree};
    use crate::services::stylo::BoxShadow;

    let node = NodeId(0);
    let rect = LayoutRect {
        x: 30.0,
        y: 40.0,
        width: 20.0,
        height: 20.0,
    };
    let tree = LayoutTree {
        viewport: (100.0, 100.0),
        root: Some(LayoutBox {
            node,
            position: crate::domain::style::Position::Static,
            rect,
            content_rect: rect,
            background: Some(Rgba {
                r: 255,
                g: 255,
                b: 255,
                a: 255,
            }),
            opacity: 1.0,
            visible: true,
            pointer_events: Default::default(),
            cursor: Default::default(),
            caret: None,
            scrollbar: None,
            clips_overflow: false,
            background_image: None,
            background_gradient: None,
            background_size: BackgroundSize::Auto,
            background_repeat: Default::default(),
            background_layers: Vec::new(),
            background_position: Default::default(),
            clip_path: None,
            object_fit: ObjectFit::Fill,
            object_position: Default::default(),
            mix_blend_mode: Default::default(),
            transform: Default::default(),
            transform_origin: Default::default(),
            border_radius: [0.0; 4],
            border_radius_y: [0.0; 4],
            border: [BorderSide::NONE; 4],
            image: None,
            svg: None,
            color: Rgba::BLACK,
            filter: None,
            backdrop_filter: None,
            outline: None,
            box_shadows: vec![BoxShadow {
                offset_x: 4.0,
                offset_y: 4.0,
                blur: 0.0,
                spread: 2.0,
                color: Rgba {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 128,
                },
                inset: false,
            }],
            text: None,
            text_lines: Vec::new(),
            children: Vec::new(),
        }),
    };
    let mut cache = GlyphCache::new();
    let mut engine = TextEngine::new();
    let scene = cache.build_scene(&tree, &mut engine);
    assert_eq!(scene.layers.len(), 2, "阴影层 + 背景层");
    assert!(
        matches!(scene.layers[0].content, LayerContent::Texture { .. }),
        "阴影响应打底"
    );
    // 纹理几何：20x20 扩展 2 后平移 (4,4) → origin (2,2)，尺寸 24x24。
    assert_eq!(scene.layers[0].rect.0, [32.0, 42.0, 24.0, 24.0]);
    assert!(matches!(scene.layers[1].content, LayerContent::Solid(_)));
    let pending = cache.take_pending_images();
    assert_eq!(pending.len(), 1);
    assert_eq!((pending[0].1.width, pending[0].1.height), (24, 24));
    // 第二帧复用缓存。
    let _scene = cache.build_scene(&tree, &mut engine);
    assert!(cache.take_pending_images().is_empty());
}

#[test]
fn outline_emits_texture_ring_outside_border_box() {
    use crate::services::dom::NodeId;
    use crate::services::layout::{LayoutRect, LayoutTree, Outline};
    use crate::services::stylo::BorderStyle;

    let node = NodeId(0);
    let rect = LayoutRect {
        x: 10.0,
        y: 10.0,
        width: 20.0,
        height: 20.0,
    };
    let tree = LayoutTree {
        viewport: (100.0, 100.0),
        root: Some(LayoutBox {
            node,
            position: crate::domain::style::Position::Static,
            rect,
            content_rect: rect,
            background: None,
            opacity: 1.0,
            visible: true,
            pointer_events: Default::default(),
            cursor: Default::default(),
            caret: None,
            scrollbar: None,
            clips_overflow: false,
            background_image: None,
            background_gradient: None,
            background_size: BackgroundSize::Auto,
            background_repeat: Default::default(),
            background_position: Default::default(),
            background_layers: Vec::new(),
            clip_path: None,
            object_fit: ObjectFit::Fill,
            object_position: Default::default(),
            mix_blend_mode: Default::default(),
            transform: Default::default(),
            transform_origin: Default::default(),
            border_radius: [0.0; 4],
            border_radius_y: [0.0; 4],
            border: [BorderSide::NONE; 4],
            image: None,
            svg: None,
            color: Rgba::BLACK,
            filter: None,
            backdrop_filter: None,
            outline: Some(Outline {
                width: 2.0,
                color: Rgba {
                    r: 0,
                    g: 120,
                    b: 212,
                    a: 255,
                },
                style: BorderStyle::Solid,
                offset: 1.0,
            }),
            box_shadows: Vec::new(),
            text: None,
            text_lines: Vec::new(),
            children: Vec::new(),
        }),
    };
    let mut cache = GlyphCache::new();
    let mut engine = TextEngine::new();
    let scene = cache.build_scene(&tree, &mut engine);
    assert_eq!(scene.layers.len(), 1, "应有 outline 一层");
    // 偏移 1 + 宽 2 = 外扩 3：rect 10..30 → 7..33。
    assert_eq!(scene.layers[0].rect.0, [7.0, 7.0, 26.0, 26.0]);
    let pending = cache.take_pending_images();
    assert_eq!(pending.len(), 1);
    assert_eq!((pending[0].1.width, pending[0].1.height), (26, 26));
}

#[test]
fn image_drop_shadow_emits_shadow_layer_before_image() {
    use crate::services::dom::NodeId;
    use crate::services::layout::{LayoutRect, LayoutTree};

    let dir = std::env::temp_dir().join(format!("zenith-drop-shadow-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let svg_path = dir.join("icon.svg");
    std::fs::write(
            &svg_path,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#ff0000"/></svg>"##,
        )
        .expect("write svg");

    let node = NodeId(0);
    let rect = LayoutRect {
        x: 20.0,
        y: 30.0,
        width: 10.0,
        height: 10.0,
    };
    let tree = LayoutTree {
        viewport: (100.0, 100.0),
        root: Some(LayoutBox {
            node,
            position: crate::domain::style::Position::Static,
            rect,
            content_rect: rect,
            background: None,
            opacity: 1.0,
            visible: true,
            pointer_events: Default::default(),
            cursor: Default::default(),
            caret: None,
            scrollbar: None,
            clips_overflow: false,
            background_image: None,
            background_gradient: None,
            background_size: BackgroundSize::Auto,
            background_repeat: Default::default(),
            background_position: Default::default(),
            background_layers: Vec::new(),
            clip_path: None,
            object_fit: ObjectFit::Fill,
            object_position: Default::default(),
            mix_blend_mode: Default::default(),
            transform: Default::default(),
            transform_origin: Default::default(),
            border_radius: [0.0; 4],
            border_radius_y: [0.0; 4],
            border: [BorderSide::NONE; 4],
            image: Some("icon.svg".to_owned()),
            svg: None,
            color: Rgba::BLACK,
            filter: Some("drop-shadow(2px 3px rgb(0, 0, 0))".to_owned()),
            backdrop_filter: None,
            outline: None,
            box_shadows: Vec::new(),
            text: None,
            text_lines: Vec::new(),
            children: Vec::new(),
        }),
    };
    let mut cache = GlyphCache::new();
    cache.add_asset_root(&dir);
    let mut engine = TextEngine::new();
    let scene = cache.build_scene(&tree, &mut engine);
    assert_eq!(scene.layers.len(), 2, "阴影层 + 图像层");
    assert_eq!(
        scene.layers[0].rect.0,
        [22.0, 33.0, 10.0, 10.0],
        "阴影按 offset 偏移"
    );
    assert_eq!(scene.layers[1].rect.0, [20.0, 30.0, 10.0, 10.0]);
    let pending = cache.take_pending_images();
    assert_eq!(pending.len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn image_filter_blur_expands_layer_and_blurs_pixels() {
    use crate::services::dom::NodeId;
    use crate::services::layout::{LayoutRect, LayoutTree};

    let dir = std::env::temp_dir().join(format!("zenith-blur-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    std::fs::write(
            dir.join("icon.svg"),
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#ff0000"/></svg>"##,
        )
        .expect("write svg");

    let node = NodeId(0);
    let rect = LayoutRect {
        x: 20.0,
        y: 30.0,
        width: 10.0,
        height: 10.0,
    };
    let tree = LayoutTree {
        viewport: (100.0, 100.0),
        root: Some(LayoutBox {
            node,
            position: crate::domain::style::Position::Static,
            rect,
            content_rect: rect,
            background: None,
            opacity: 1.0,
            visible: true,
            pointer_events: Default::default(),
            cursor: Default::default(),
            caret: None,
            scrollbar: None,
            clips_overflow: false,
            background_image: None,
            background_gradient: None,
            background_size: BackgroundSize::Auto,
            background_repeat: Default::default(),
            background_position: Default::default(),
            background_layers: Vec::new(),
            clip_path: None,
            object_fit: ObjectFit::Fill,
            object_position: Default::default(),
            mix_blend_mode: Default::default(),
            transform: Default::default(),
            transform_origin: Default::default(),
            border_radius: [0.0; 4],
            border_radius_y: [0.0; 4],
            border: [BorderSide::NONE; 4],
            image: Some("icon.svg".to_owned()),
            svg: None,
            color: Rgba::BLACK,
            filter: Some("blur(2px)".to_owned()),
            backdrop_filter: None,
            outline: None,
            box_shadows: Vec::new(),
            text: None,
            text_lines: Vec::new(),
            children: Vec::new(),
        }),
    };
    let mut cache = GlyphCache::new();
    cache.add_asset_root(&dir);
    let mut engine = TextEngine::new();
    let scene = cache.build_scene(&tree, &mut engine);
    assert_eq!(scene.layers.len(), 1);
    let pad = image::blur_padding(2.0) as f32;
    assert_eq!(
        scene.layers[0].rect.0,
        [20.0 - pad, 30.0 - pad, 10.0 + pad * 2.0, 10.0 + pad * 2.0]
    );
    let pending = cache.take_pending_images();
    assert_eq!(pending.len(), 1);
    let image = &pending[0].1;
    assert_eq!(image.width, 10 + pad as u32 * 2);
    assert_eq!(image.height, 10 + pad as u32 * 2);
    // 模糊后中心仍不透明，边缘变淡。
    let alpha_at =
        |x: u32, y: u32| -> u8 { image.pixels[((y * image.width + x) * 4 + 3) as usize] };
    let center = alpha_at(image.width / 2, image.height / 2);
    let corner = alpha_at(0, 0);
    assert!(center > corner, "center={center} corner={corner}");
    // 源图左侧紧邻的扩展列应有扩散。
    let outside = alpha_at(pad as u32 - 1, image.height / 2);
    assert!(outside > 0, "模糊应向外扩散");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn text_produces_glyph_layers_and_images() {
    let (mut engine, font) = text_engine();
    let document = Document::parse_html(
        "<html><body><div id=\"a\" style=\"font-size: 32px; color: rgb(255, 255, 255)\">A</div></body></html>",
    );
    let tree = layout_with_text(&document, &[], 128.0, 64.0, Some(&engine), Some(font));

    let mut cache = GlyphCache::new();
    let scene = cache.build_scene(&tree, &mut engine);
    let pending = cache.take_pending_images();

    assert!(!pending.is_empty(), "应至少光栅化一个字形");
    for (_content, image) in &pending {
        assert!(image.width > 0 && image.height > 0);
        assert_eq!(
            image.pixels.len(),
            image.width as usize * image.height as usize * 4
        );
        assert!(
            image.pixels.iter().any(|&value| value != 0),
            "字形图像不应全为 0"
        );
        // 白色文字：预乘后 r == g == b == a。
        for pixel in image.pixels.chunks_exact(4) {
            assert_eq!(pixel[0], pixel[3]);
            assert_eq!(pixel[1], pixel[3]);
            assert_eq!(pixel[2], pixel[3]);
        }
    }

    let texture_layers: Vec<&Layer> = scene
        .layers
        .iter()
        .filter(|layer| matches!(layer.content, LayerContent::Texture { .. }))
        .collect();
    assert!(!texture_layers.is_empty(), "场景应包含字形纹理层");
    for layer in &texture_layers {
        assert!(layer.rect.0[2] > 0.0 && layer.rect.0[3] > 0.0);
        let LayerContent::Texture { id, alpha, .. } = layer.content else {
            unreachable!()
        };
        assert!(pending.iter().any(|(content, _)| *content == id));
        assert_eq!(alpha, Alpha::Premultiplied);
    }
}

#[test]
fn text_layer_template_cache_reuses_translated_layers_without_pending_images() {
    let (mut engine, font) = text_engine();
    let document = Document::parse_html(
        "<html><body><div id=\"a\" style=\"font-size: 32px; color: rgb(255, 255, 255)\">A</div></body></html>",
    );
    let tree = layout_with_text(&document, &[], 128.0, 64.0, Some(&engine), Some(font));
    let mut cache = GlyphCache::new();
    cache.begin_scene_identity(0x1234);
    let scene1 = cache.build_scene(&tree, &mut engine);
    assert!(!cache.take_pending_images().is_empty(), "首帧应光栅化字形");

    fn translate(box_node: &mut LayoutBox, dx: f32, dy: f32) {
        box_node.rect.x += dx;
        box_node.rect.y += dy;
        box_node.content_rect.x += dx;
        box_node.content_rect.y += dy;
        for child in &mut box_node.children {
            translate(child, dx, dy);
        }
    }
    let mut moved = tree.clone();
    if let Some(root) = moved.root.as_mut() {
        translate(root, 0.0, -12.0);
    }

    // 同一布局身份（滚动快路径只平移坐标）→ 复用文本层模板，不再光栅化/上传。
    cache.begin_scene_identity(0x1234);
    let scene2 = cache.build_scene(&moved, &mut engine);
    assert!(
        cache.take_pending_images().is_empty(),
        "模板复用不应产生新的字形图像"
    );
    assert_eq!(scene2.layers.len(), scene1.layers.len());
    for (before, after) in scene1.layers.iter().zip(scene2.layers.iter()) {
        assert_eq!(after.content, before.content);
        assert_eq!(after.rect.0[0], before.rect.0[0]);
        assert!(
            (after.rect.0[1] - (before.rect.0[1] - 12.0)).abs() < 0.01,
            "模板层应平移 dy=-12：{} -> {}",
            before.rect.0[1],
            after.rect.0[1]
        );
    }

    // 布局身份变化 → 模板失效并重新生成（字形缓存仍在，不新增 pending）。
    cache.begin_scene_identity(0x5678);
    let scene3 = cache.build_scene(&tree, &mut engine);
    assert_eq!(scene3.layers.len(), scene1.layers.len());
}

#[test]
fn text_shadow_emits_blurred_glyph_layers_before_text() {
    let (mut engine, font) = text_engine();
    let document = Document::parse_html(
        "<html><body><div id=\"a\" style=\"font-size: 24px; color: rgb(255, 255, 255); text-shadow: 0 2px 4px rgba(0, 0, 0, 0.5)\">A</div></body></html>",
    );
    let tree = layout_with_text(&document, &[], 128.0, 64.0, Some(&engine), Some(font));

    let mut cache = GlyphCache::new();
    let scene = cache.build_scene(&tree, &mut engine);
    let pending = cache.take_pending_images();

    let texture_layers = scene
        .layers
        .iter()
        .filter(|layer| matches!(layer.content, LayerContent::Texture { .. }))
        .count();
    assert!(
        texture_layers >= 2,
        "应有阴影层与文字层，实际 {texture_layers}"
    );
    assert!(pending.len() >= 2, "应光栅化阴影与正文两张图");
    // 阴影先画、且因模糊 pad 而比正文位图大。
    let (_, shadow) = &pending[0];
    let (_, text) = &pending[pending.len() - 1];
    assert!(
        shadow.width > text.width && shadow.height > text.height,
        "阴影位图应扩大：shadow={}x{}, text={}x{}",
        shadow.width,
        shadow.height,
        text.width,
        text.height
    );
    let max_alpha = shadow
        .pixels
        .chunks_exact(4)
        .map(|pixel| pixel[3])
        .max()
        .unwrap_or(0);
    assert!(
        max_alpha > 0 && max_alpha < 255,
        "阴影 alpha 应半透明，实际 {max_alpha}"
    );
}

#[test]
fn glyph_images_are_cached_between_frames() {
    let (mut engine, font) = text_engine();
    let document = Document::parse_html(
        "<html><body><div id=\"a\" style=\"font-size: 24px\">Hi</div></body></html>",
    );
    let sheet = parse_stylesheet("div { color: rgb(0, 0, 0); }");
    let tree = layout_with_text(&document, &[&sheet], 128.0, 64.0, Some(&engine), Some(font));

    let mut cache = GlyphCache::new();
    let first_scene = cache.build_scene(&tree, &mut engine);
    let first_pending = cache.take_pending_images();
    assert!(!first_pending.is_empty());
    let cached_after_first = cache.cached_glyph_count();

    let second_scene = cache.build_scene(&tree, &mut engine);
    let second_pending = cache.take_pending_images();
    assert!(second_pending.is_empty(), "第二帧不应重复光栅化字形");
    assert_eq!(cache.cached_glyph_count(), cached_after_first);

    let first_ids: Vec<ContentId> = first_scene
        .layers
        .iter()
        .filter_map(|layer| match layer.content {
            LayerContent::Texture { id, .. } => Some(id),
            _ => None,
        })
        .collect();
    let second_ids: Vec<ContentId> = second_scene
        .layers
        .iter()
        .filter_map(|layer| match layer.content {
            LayerContent::Texture { id, .. } => Some(id),
            _ => None,
        })
        .collect();
    assert_eq!(first_ids, second_ids, "缓存命中应复用相同 ContentId");
    assert!(!first_ids.is_empty());
}

#[test]
fn colored_text_pixels_premultiplied() {
    let (mut engine, font) = text_engine();
    let document = Document::parse_html(
        "<html><body><div id=\"a\" style=\"font-size: 32px; color: rgb(255, 0, 0)\">A</div></body></html>",
    );
    let tree = layout_with_text(&document, &[], 128.0, 64.0, Some(&engine), Some(font));
    let mut cache = GlyphCache::new();
    let _scene = cache.build_scene(&tree, &mut engine);
    let pending = cache.take_pending_images();
    let (_id, image) = pending.first().expect("glyph image");
    let mut saw_nonzero = false;
    for pixel in image.pixels.chunks_exact(4) {
        assert_eq!(pixel[1], 0, "绿色通道应为 0");
        assert_eq!(pixel[2], 0, "蓝色通道应为 0");
        assert!(pixel[0] <= pixel[3], "红色通道不应超过 alpha");
        if pixel[3] > 0 {
            saw_nonzero = true;
        }
    }
    assert!(saw_nonzero);
}

#[test]
fn text_decoration_emits_texture_layer_below_text() {
    let (mut engine, font) = text_engine();
    let document = Document::parse_html(
        "<html><body><div id=\"a\" style=\"font-size: 16px; color: rgb(255, 0, 0); text-decoration: underline solid rgb(0, 0, 255); text-decoration-thickness: 2px\">hi</div></body></html>",
    );
    let sheet = parse_stylesheet("body { margin: 0; } div { display: block; }");
    let tree = layout_with_text(
        &document,
        &[&sheet],
        200.0,
        100.0,
        Some(&engine),
        Some(font),
    );
    let mut cache = GlyphCache::new();
    let scene = cache.build_scene(&tree, &mut engine);
    let text_box = {
        fn find(box_: &LayoutBox) -> Option<&LayoutBox> {
            if box_.text.is_some() {
                return Some(box_);
            }
            box_.children.iter().find_map(find)
        }
        find(tree.root.as_ref().expect("root")).expect("text box")
    };
    let line = &text_box.text_lines[0];
    assert_eq!(line.decorations.len(), 1, "应携带下划线装饰");
    let width = line.width.ceil();
    let decoration = scene.layers.iter().find(|layer| {
        (layer.rect.0[2] - width).abs() < 0.01 && (layer.rect.0[3] - 2.0).abs() < 0.01
    });
    let decoration = decoration.expect("应发射下划线纹理层");
    assert!(
        decoration.rect.0[1] > text_box.rect.y + line.baseline,
        "下划线应在基线下方"
    );
    assert!(matches!(decoration.content, LayerContent::Texture { .. }));
}

#[test]
fn element_color_filter_applies_to_solid_background() {
    use crate::services::dom::NodeId;
    use crate::services::layout::{LayoutRect, LayoutTree};

    let node = NodeId(0);
    let rect = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 10.0,
        height: 10.0,
    };
    let tree = LayoutTree {
        viewport: (10.0, 10.0),
        root: Some(LayoutBox {
            node,
            position: crate::domain::style::Position::Static,
            rect,
            content_rect: rect,
            background: Some(Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255,
            }),
            opacity: 1.0,
            visible: true,
            pointer_events: Default::default(),
            cursor: Default::default(),
            caret: None,
            scrollbar: None,
            clips_overflow: false,
            background_image: None,
            background_gradient: None,
            background_size: BackgroundSize::Auto,
            background_repeat: Default::default(),
            background_position: Default::default(),
            background_layers: Vec::new(),
            clip_path: None,
            object_fit: ObjectFit::Fill,
            object_position: Default::default(),
            mix_blend_mode: Default::default(),
            transform: Default::default(),
            transform_origin: Default::default(),
            border_radius: [0.0; 4],
            border_radius_y: [0.0; 4],
            border: [BorderSide::NONE; 4],
            image: None,
            svg: None,
            color: Rgba::BLACK,
            filter: Some("invert(1)".to_owned()),
            backdrop_filter: None,
            outline: None,
            box_shadows: Vec::new(),
            text: None,
            text_lines: Vec::new(),
            children: Vec::new(),
        }),
    };
    let mut cache = GlyphCache::new();
    let mut engine = TextEngine::new();
    let scene = cache.build_scene(&tree, &mut engine);
    assert_eq!(scene.layers.len(), 1);
    assert_eq!(
        scene.layers[0].content,
        LayerContent::Solid(Color::rgb(0.0, 1.0, 1.0)),
        "纯色背景应应用 invert(1)"
    );
}

#[test]
fn element_color_filter_transforms_text_and_gradient() {
    let (mut engine, font) = text_engine();
    let document = Document::parse_html(
        "<html><body><div id=\"a\" style=\"font-size: 32px; color: rgb(255, 0, 0); filter: invert(1)\">A</div></body></html>",
    );
    let tree = layout_with_text(&document, &[], 128.0, 64.0, Some(&engine), Some(font));
    let mut cache = GlyphCache::new();
    let _scene = cache.build_scene(&tree, &mut engine);
    let pending = cache.take_pending_images();
    let (_id, image) = pending.first().expect("glyph image");
    let mut saw_nonzero = false;
    for pixel in image.pixels.chunks_exact(4) {
        assert_eq!(pixel[0], 0, "红色通道应被 invert 为 0");
        assert_eq!(pixel[1], pixel[2], "绿色/蓝色通道应相等");
        if pixel[3] > 0 {
            saw_nonzero = true;
        }
    }
    assert!(saw_nonzero, "应有不透明字形像素");

    // 渐变纹理：red → blue 反转后为 cyan → yellow。
    use crate::services::dom::NodeId;
    use crate::services::layout::{LayoutRect, LayoutTree};
    let node = NodeId(0);
    let rect = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 8.0,
        height: 2.0,
    };
    let tree = LayoutTree {
        viewport: (8.0, 2.0),
        root: Some(LayoutBox {
            node,
            position: crate::domain::style::Position::Static,
            rect,
            content_rect: rect,
            background: None,
            opacity: 1.0,
            visible: true,
            pointer_events: Default::default(),
            cursor: Default::default(),
            caret: None,
            scrollbar: None,
            clips_overflow: false,
            background_image: None,
            background_gradient: Some(
                "linear-gradient(90deg, #ff0000 0%, #0000ff 100%)".to_owned(),
            ),
            background_size: BackgroundSize::Auto,
            background_repeat: Default::default(),
            background_position: Default::default(),
            background_layers: Vec::new(),
            clip_path: None,
            object_fit: ObjectFit::Fill,
            object_position: Default::default(),
            mix_blend_mode: Default::default(),
            transform: Default::default(),
            transform_origin: Default::default(),
            border_radius: [0.0; 4],
            border_radius_y: [0.0; 4],
            border: [BorderSide::NONE; 4],
            image: None,
            svg: None,
            color: Rgba::BLACK,
            filter: Some("invert(1)".to_owned()),
            backdrop_filter: None,
            outline: None,
            box_shadows: Vec::new(),
            text: None,
            text_lines: Vec::new(),
            children: Vec::new(),
        }),
    };
    let mut cache = GlyphCache::new();
    let mut engine = TextEngine::new();
    let scene = cache.build_scene(&tree, &mut engine);
    assert_eq!(scene.layers.len(), 1);
    let pending = cache.take_pending_images();
    let (_id, image) = pending.first().expect("gradient image");
    let left = &image.pixels[0..4];
    assert!(
        left[0] < 20 && left[1] > 200 && left[2] > 200,
        "left={left:?}"
    );
    let last = (image.width as usize - 1) * 4;
    let right = &image.pixels[last..last + 4];
    // 蓝 (0,0,255) 反转后为黄 (255,255,0)。
    assert!(
        right[0] > 200 && right[1] > 200 && right[2] < 40,
        "right={right:?}"
    );
}

#[test]
fn object_fit_controls_img_box_fit() {
    use crate::services::dom::NodeId;
    use crate::services::layout::{LayoutRect, LayoutTree};

    let dir = std::env::temp_dir().join(format!("zenith-object-fit-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    std::fs::write(
            dir.join("icon.svg"),
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#ff0000"/></svg>"##,
        )
        .expect("write svg");

    for (fit, expected) in [
        (ObjectFit::Fill, [0.0, 0.0, 20.0, 10.0]),
        (ObjectFit::Contain, [5.0, 0.0, 10.0, 10.0]),
        (ObjectFit::Cover, [0.0, 0.0, 20.0, 10.0]),
        (ObjectFit::None, [5.0, 0.0, 10.0, 10.0]),
        (ObjectFit::ScaleDown, [5.0, 0.0, 10.0, 10.0]),
    ] {
        let node = NodeId(0);
        let rect = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 10.0,
        };
        let tree = LayoutTree {
            viewport: (20.0, 10.0),
            root: Some(LayoutBox {
                node,
                position: crate::domain::style::Position::Static,
                rect,
                content_rect: rect,
                background: None,
                opacity: 1.0,
                visible: true,
                pointer_events: Default::default(),
                cursor: Default::default(),
                caret: None,
                scrollbar: None,
                clips_overflow: false,
                background_image: None,
                background_gradient: None,
                background_size: BackgroundSize::Auto,
                background_repeat: Default::default(),
                background_position: Default::default(),
                background_layers: Vec::new(),
                clip_path: None,
                object_fit: fit,
                object_position: Default::default(),
                mix_blend_mode: Default::default(),
                transform: Default::default(),
                transform_origin: Default::default(),
                border_radius: [0.0; 4],
                border_radius_y: [0.0; 4],
                border: [BorderSide::NONE; 4],
                image: Some("icon.svg".to_owned()),
                svg: None,
                color: Rgba::BLACK,
                filter: None,
                backdrop_filter: None,
                outline: None,
                box_shadows: Vec::new(),
                text: None,
                text_lines: Vec::new(),
                children: Vec::new(),
            }),
        };
        let mut cache = GlyphCache::new();
        cache.add_asset_root(&dir);
        let mut engine = TextEngine::new();
        let scene = cache.build_scene(&tree, &mut engine);
        assert_eq!(scene.layers.len(), 1, "fit={fit:?}");
        assert_eq!(scene.layers[0].rect.0, expected, "fit={fit:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn object_position_offsets_img_inside_box() {
    use crate::services::dom::NodeId;
    use crate::services::layout::{LayoutRect, LayoutTree};
    use crate::services::stylo::{BackgroundPosition, ObjectPosition};

    let dir = std::env::temp_dir().join(format!(
        "zenith-object-position-test-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    std::fs::write(
            dir.join("icon.svg"),
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="5"><rect width="10" height="5" fill="#ff0000"/></svg>"##,
        )
        .expect("write svg");

    let node = NodeId(0);
    let rect = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 30.0,
        height: 20.0,
    };
    let tree = LayoutTree {
        viewport: (30.0, 20.0),
        root: Some(LayoutBox {
            node,
            position: crate::domain::style::Position::Static,
            rect,
            content_rect: rect,
            background: None,
            opacity: 1.0,
            visible: true,
            pointer_events: Default::default(),
            cursor: Default::default(),
            caret: None,
            scrollbar: None,
            clips_overflow: false,
            background_image: None,
            background_gradient: None,
            background_size: BackgroundSize::Auto,
            background_repeat: Default::default(),
            background_position: Default::default(),
            background_layers: Vec::new(),
            clip_path: None,
            object_fit: ObjectFit::None,
            object_position: ObjectPosition {
                x: BackgroundPosition::Percent(100.0),
                y: BackgroundPosition::Percent(100.0),
            },
            mix_blend_mode: Default::default(),
            transform: Default::default(),
            transform_origin: Default::default(),
            border_radius: [0.0; 4],
            border_radius_y: [0.0; 4],
            border: [BorderSide::NONE; 4],
            image: Some("icon.svg".to_owned()),
            svg: None,
            color: Rgba::BLACK,
            filter: None,
            backdrop_filter: None,
            outline: None,
            box_shadows: Vec::new(),
            text: None,
            text_lines: Vec::new(),
            children: Vec::new(),
        }),
    };
    let mut cache = GlyphCache::new();
    cache.add_asset_root(&dir);
    let mut engine = TextEngine::new();
    let scene = cache.build_scene(&tree, &mut engine);
    assert_eq!(scene.layers.len(), 1);
    assert_eq!(scene.layers[0].rect.0, [20.0, 15.0, 10.0, 5.0]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn overflow_hidden_clips_child_layers_to_ancestor_box() {
    let document = Document::parse_html(
        "<html><body><div id=\"a\" style=\"width: 100px; height: 50px; overflow: hidden; border-radius: 10px\"><div id=\"b\" style=\"width: 200px; height: 20px; background-color: rgb(255, 0, 0)\"></div></div></body></html>",
    );
    let tree = crate::services::layout::layout(&document, &[], 300.0, 200.0);
    let mut cache = GlyphCache::new();
    let mut engine = TextEngine::new();
    let scene = cache.build_scene(&tree, &mut engine);
    let child_layer = scene
        .layers
        .iter()
        .find(|layer| matches!(layer.content, LayerContent::Solid(_)))
        .expect("child background layer");
    assert_eq!(
        child_layer.clip,
        Some(ClipRect {
            rect: Rect::new(0.0, 0.0, 100.0, 50.0),
            corner_radii: [10.0; 4],
        }),
        "overflow: hidden 容器应裁剪后代层并带上圆角"
    );

    // 无 overflow: hidden 时不裁剪。
    let plain = Document::parse_html(
        "<html><body><div id=\"a\" style=\"width: 100px; height: 50px\"><div id=\"b\" style=\"width: 200px; height: 20px; background-color: rgb(255, 0, 0)\"></div></div></body></html>",
    );
    let tree = crate::services::layout::layout(&plain, &[], 300.0, 200.0);
    let scene = cache.build_scene(&tree, &mut engine);
    assert!(scene.layers.iter().all(|layer| layer.clip.is_none()));
}

#[test]
fn z_index_orders_scene_layers() {
    let document = Document::parse_html(
        "<html><body><div id=\"parent\"><div id=\"top\" style=\"position: absolute; z-index: 10; width: 10px; height: 10px; background-color: rgb(255, 0, 0)\"></div><div id=\"bottom\" style=\"position: relative; z-index: 1; width: 10px; height: 10px; background-color: rgb(0, 0, 255)\"></div></div></body></html>",
    );
    let tree = crate::services::layout::layout(&document, &[], 100.0, 100.0);
    let mut cache = GlyphCache::new();
    let mut engine = TextEngine::new();
    let scene = cache.build_scene(&tree, &mut engine);
    let solids: Vec<Color> = scene
        .layers
        .iter()
        .filter_map(|layer| match layer.content {
            LayerContent::Solid(color) => Some(color),
            _ => None,
        })
        .collect();
    assert_eq!(
        solids,
        vec![Color::rgb(0.0, 0.0, 1.0), Color::rgb(1.0, 0.0, 0.0)],
        "低 z-index 蓝先画，高 z-index 红后画"
    );
}

#[test]
fn background_image_tiles_with_explicit_size() {
    use crate::services::dom::NodeId;
    use crate::services::layout::{LayoutRect, LayoutTree};
    use crate::services::stylo::{BackgroundRepeat, BackgroundSize, Dimension};

    let dir = std::env::temp_dir().join(format!("zenith-bg-tile-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    std::fs::write(
            dir.join("tile.svg"),
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="#ff0000"/></svg>"##,
        )
        .expect("write svg");

    let node = NodeId(0);
    let rect = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 10.0,
        height: 10.0,
    };
    let tree = LayoutTree {
        viewport: (10.0, 10.0),
        root: Some(LayoutBox {
            node,
            position: crate::domain::style::Position::Static,
            rect,
            content_rect: rect,
            background: None,
            opacity: 1.0,
            visible: true,
            pointer_events: Default::default(),
            cursor: Default::default(),
            caret: None,
            scrollbar: None,
            clips_overflow: false,
            background_image: Some("tile.svg".to_owned()),
            background_gradient: None,
            background_size: BackgroundSize::Explicit {
                width: Dimension::Px(4.0),
                height: Dimension::Px(4.0),
            },
            background_repeat: BackgroundRepeat::default(),
            background_position: Default::default(),
            background_layers: Vec::new(),
            clip_path: None,
            object_fit: ObjectFit::Fill,
            object_position: Default::default(),
            mix_blend_mode: Default::default(),
            transform: Default::default(),
            transform_origin: Default::default(),
            border_radius: [0.0; 4],
            border_radius_y: [0.0; 4],
            border: [BorderSide::NONE; 4],
            image: None,
            svg: None,
            color: Rgba::BLACK,
            filter: None,
            backdrop_filter: None,
            outline: None,
            box_shadows: Vec::new(),
            text: None,
            text_lines: Vec::new(),
            children: Vec::new(),
        }),
    };
    let mut cache = GlyphCache::new();
    cache.add_asset_root(&dir);
    let mut engine = TextEngine::new();
    let scene = cache.build_scene(&tree, &mut engine);
    assert_eq!(scene.layers.len(), 1, "单层平铺背景纹理");
    assert_eq!(scene.layers[0].rect.0, [0.0, 0.0, 10.0, 10.0]);
    let pending = cache.take_pending_images();
    assert_eq!(pending.len(), 1);
    assert_eq!((pending[0].1.width, pending[0].1.height), (10, 10));
    assert_eq!(&pending[0].1.pixels[..4], &[255, 0, 0, 255]);
    assert_eq!(
        &pending[0].1.pixels[pending[0].1.pixels.len() - 4..],
        &[255, 0, 0, 255]
    );
    let _ = cache.build_scene(&tree, &mut engine);
    assert!(cache.take_pending_images().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn multi_layer_backgrounds_paint_bottom_to_top() {
    use crate::services::dom::NodeId;
    use crate::services::layout::{LayoutRect, LayoutTree};
    use crate::services::stylo::{BackgroundLayer, BackgroundRepeat, BackgroundSize};

    let dir = std::env::temp_dir().join(format!("zenith-bg-layers-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    std::fs::write(
            dir.join("icon.svg"),
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="#0000ff"/></svg>"##,
        )
        .expect("write svg");

    let node = NodeId(0);
    let rect = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 10.0,
        height: 10.0,
    };
    let tree = LayoutTree {
        viewport: (10.0, 10.0),
        root: Some(LayoutBox {
            node,
            position: crate::domain::style::Position::Static,
            rect,
            content_rect: rect,
            background: None,
            opacity: 1.0,
            visible: true,
            pointer_events: Default::default(),
            cursor: Default::default(),
            caret: None,
            scrollbar: None,
            clips_overflow: false,
            background_image: None,
            background_gradient: None,
            background_size: BackgroundSize::Auto,
            background_repeat: BackgroundRepeat::default(),
            background_position: Default::default(),
            background_layers: vec![
                // 索引 0：最上层红色渐变。
                BackgroundLayer {
                    image: None,
                    gradient: Some("linear-gradient(#ff0000 0%, #ff0000 100%)".to_owned()),
                    size: BackgroundSize::Auto,
                    repeat: BackgroundRepeat::default(),
                    position: Default::default(),
                },
                // 索引 1：底层蓝色图片。
                BackgroundLayer {
                    image: Some("icon.svg".to_owned()),
                    gradient: None,
                    size: BackgroundSize::Cover,
                    repeat: BackgroundRepeat::no_repeat(),
                    position: Default::default(),
                },
            ],
            clip_path: None,
            object_fit: ObjectFit::Fill,
            object_position: Default::default(),
            mix_blend_mode: Default::default(),
            transform: Default::default(),
            transform_origin: Default::default(),
            border_radius: [0.0; 4],
            border_radius_y: [0.0; 4],
            border: [BorderSide::NONE; 4],
            image: None,
            svg: None,
            color: Rgba::BLACK,
            filter: None,
            backdrop_filter: None,
            outline: None,
            box_shadows: Vec::new(),
            text: None,
            text_lines: Vec::new(),
            children: Vec::new(),
        }),
    };
    let mut cache = GlyphCache::new();
    cache.add_asset_root(&dir);
    let mut engine = TextEngine::new();
    let scene = cache.build_scene(&tree, &mut engine);
    assert_eq!(scene.layers.len(), 2, "底层图片 + 顶层渐变");
    let pending = cache.take_pending_images();
    assert_eq!(pending.len(), 2);
    assert_eq!(&pending[0].1.pixels[..4], &[0, 0, 255, 255], "底层蓝色先画");
    assert_eq!(&pending[1].1.pixels[..4], &[255, 0, 0, 255], "顶层红色后画");
    let content_id = |layer: &Layer| match layer.content {
        LayerContent::Texture { id, .. } => id,
        _ => panic!("expected texture layer"),
    };
    assert_eq!(content_id(&scene.layers[0]), pending[0].0);
    assert_eq!(content_id(&scene.layers[1]), pending[1].0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clip_path_inset_and_circle_clip_scene_layers() {
    let inset_doc = Document::parse_html(
        "<html><body style=\"margin:0\"><div style=\"width:20px;height:20px;background-color:rgb(255,0,0);clip-path:inset(0 50% 0 0 round 4px)\"></div></body></html>",
    );
    let tree = crate::services::layout::layout(&inset_doc, &[], 100.0, 100.0);
    let mut cache = GlyphCache::new();
    let mut engine = TextEngine::new();
    let scene = cache.build_scene(&tree, &mut engine);
    let solid = scene
        .layers
        .iter()
        .find(|layer| matches!(layer.content, LayerContent::Solid(_)))
        .expect("background solid layer");
    let rect = solid.rect.0;
    assert_eq!(
        solid.clip,
        Some(ClipRect {
            rect: Rect::new(rect[0], rect[1], rect[2] * 0.5, rect[3]),
            corner_radii: [4.0; 4],
        })
    );

    let circle_doc = Document::parse_html(
        "<html><body style=\"margin:0\"><div style=\"width:20px;height:20px;background-color:rgb(0,0,255);clip-path:circle(10px at 10px 10px)\"></div></body></html>",
    );
    let tree = crate::services::layout::layout(&circle_doc, &[], 100.0, 100.0);
    let scene = cache.build_scene(&tree, &mut engine);
    let solid = scene
        .layers
        .iter()
        .find(|layer| matches!(layer.content, LayerContent::Solid(_)))
        .expect("background solid layer");
    let rect = solid.rect.0;
    assert_eq!(
        solid.clip,
        Some(ClipRect {
            rect: Rect::new(rect[0], rect[1], 20.0, 20.0),
            corner_radii: [10.0; 4],
        })
    );
}

#[test]
fn mix_blend_mode_reaches_scene_layers() {
    let document = Document::parse_html(
        "<html><body style=\"margin:0\"><div style=\"width:20px;height:20px;background-color:rgb(255,0,0);mix-blend-mode:screen\"></div></body></html>",
    );
    let tree = crate::services::layout::layout(&document, &[], 100.0, 100.0);
    let mut cache = GlyphCache::new();
    let mut engine = TextEngine::new();
    let scene = cache.build_scene(&tree, &mut engine);
    let solid = scene
        .layers
        .iter()
        .find(|layer| matches!(layer.content, LayerContent::Solid(_)))
        .expect("background solid layer");
    assert_eq!(solid.blend_mode, BlendMode::Screen);
}

#[test]
fn hidpi_glyphs_are_rasterized_at_device_scale() {
    let (mut engine, font) = text_engine();
    let document = Document::parse_html(
        "<html><body><div id=\"a\" style=\"font-size: 32px; color: rgb(255, 255, 255)\">A</div></body></html>",
    );
    let tree = layout_with_text(&document, &[], 128.0, 64.0, Some(&engine), Some(font));

    // 1x：原始字形位图。
    let mut cache_1x = GlyphCache::new();
    let scene_1x = cache_1x.build_scene(&tree, &mut engine);
    let images_1x = cache_1x.take_pending_images();
    let glyph_1x = images_1x
        .iter()
        .map(|(_, image)| image)
        .max_by_key(|image| image.width)
        .expect("至少一个字形图像");
    let (w1, h1) = (glyph_1x.width, glyph_1x.height);
    let rect_1x = scene_1x
        .layers
        .iter()
        .find_map(|layer| match layer.content {
            LayerContent::Texture { .. } => Some(layer.rect),
            _ => None,
        })
        .expect("字形纹理层");

    // 2x：字形位图应约为 2 倍，而层 rect（CSS 单位）应保持与 1x 一致（后续 Scene::scaled 放大）。
    let mut cache_2x = GlyphCache::new();
    cache_2x.set_scale(2.0);
    let scene_2x = cache_2x.build_scene(&tree, &mut engine);
    let images_2x = cache_2x.take_pending_images();
    let glyph_2x = images_2x
        .iter()
        .map(|(_, image)| image)
        .max_by_key(|image| image.width)
        .expect("至少一个字形图像");
    let (w2, h2) = (glyph_2x.width, glyph_2x.height);
    let rect_2x = scene_2x
        .layers
        .iter()
        .find_map(|layer| match layer.content {
            LayerContent::Texture { .. } => Some(layer.rect),
            _ => None,
        })
        .expect("字形纹理层");

    assert!(
        (w2 as f32) >= w1 as f32 * 1.6 && (h2 as f32) >= h1 as f32 * 1.6,
        "2x 字形位图应约为 1x 的两倍: 1x={w1}x{h1} 2x={w2}x{h2}"
    );
    assert!(
        (rect_2x.0[2] - rect_1x.0[2]).abs() <= 1.0 && (rect_2x.0[3] - rect_1x.0[3]).abs() <= 1.0,
        "层 rect 应保持 CSS 单位（仅栅格化取整误差）: 1x={:?} 2x={:?}",
        rect_1x.0,
        rect_2x.0
    );
    // 场景按 DPR 缩放后，层 rect 应等于 2x 字形位图尺寸。
    let scaled = scene_2x.scaled(2.0);
    assert_eq!(scaled.size, [256, 128]);
    let scaled_rect = scaled
        .layers
        .iter()
        .find_map(|layer| match layer.content {
            LayerContent::Texture { .. } => Some(layer.rect),
            _ => None,
        })
        .expect("缩放后的字形层");
    assert!(
        (scaled_rect.0[2] - w2 as f32).abs() < 0.01 && (scaled_rect.0[3] - h2 as f32).abs() < 0.01,
        "Scene::scaled(2) 后 rect 应等于 2x 字形位图: rect={:?} bitmap={w2}x{h2}",
        scaled_rect.0
    );
}

/// 同一个 GlyphCache 切换 scale（HiDPI 切换）时，旧 DPR 下的字形位图与贴图必须全部失效并重建，
/// 否则第一帧会用旧 1x 纹理按 `Scene::scaled(2)` 放大，画面发糊。
#[test]
fn scale_change_clears_glyph_and_image_caches() {
    let (mut engine, font) = text_engine();
    let document = Document::parse_html(
        "<html><body style=\"margin:0\"><div id=\"a\" style=\"font-size: 32px; color: rgb(255, 255, 255); background: rgb(0, 0, 255); border-radius: 8px\">A</div></body></html>",
    );
    let tree = layout_with_text(&document, &[], 128.0, 64.0, Some(&engine), Some(font));

    let mut cache = GlyphCache::new();
    let _ = cache.build_scene(&tree, &mut engine);
    let first = cache.take_pending_images();
    let first_ids: Vec<_> = first.iter().map(|(id, _)| *id).collect();
    assert!(!first_ids.is_empty(), "首帧应产生字形/图片");
    let glyph_count_1x = cache.cached_glyph_count();
    let image_count_1x = cache.cached_image_count();
    assert!(glyph_count_1x > 0 || image_count_1x > 0);

    // 同一 cache 切到 2x：缓存必须被清空，下一帧重新光栅并产生新的 pending 图像。
    cache.set_scale(2.0);
    assert_eq!(cache.cached_glyph_count(), 0, "scale 变化后字形缓存应清空");
    assert_eq!(cache.cached_image_count(), 0, "scale 变化后图片缓存应清空");

    let scene_2x = cache.build_scene(&tree, &mut engine);
    let second = cache.take_pending_images();
    assert!(
        !second.is_empty(),
        "scale 变化后应重新光栅化并产生 pending 图像"
    );
    let second_ids: Vec<_> = second.iter().map(|(id, _)| *id).collect();
    assert!(
        second_ids.iter().all(|id| !first_ids.contains(id)),
        "重新光栅应使用新的 ContentId，不能复用旧图像 id"
    );
    // 新 scene 仍含纹理层，且按 DPR 缩放后尺寸是 2 倍。
    let has_texture = scene_2x
        .layers
        .iter()
        .any(|layer| matches!(layer.content, LayerContent::Texture { .. }));
    assert!(has_texture, "2x scene 应含纹理层");
    let scaled = scene_2x.scaled(2.0);
    assert_eq!(scaled.size, [256, 128]);
}

/// 缓存键量化：与 `{:.2}` / `{:.3}` 精度等价，且区分 `-0.0` 与 `0.0`。
#[test]
fn cache_key_quantization_preserves_precision() {
    assert_eq!(key_q2(1.0), key_q2(1.004));
    assert_ne!(key_q2(1.0), key_q2(1.01));
    assert_eq!(key_q3(1.0), key_q3(1.0004));
    assert_ne!(key_q3(1.0), key_q3(1.001));
    assert_ne!(key_q2(-0.0), key_q2(0.0));
    // 量化结果是「round 到 2/3 位小数后乘以 100/1000 的 f32」位模式，不是乘 100 的整数。
    assert_eq!(key_q2(1.0), 100.0_f32.to_bits());
    assert_eq!(key_q3(1.0), 1000.0_f32.to_bits());
    // 负数偏移（如 shadow.offset_x）与非有限值都有唯一键。
    assert_ne!(key_q2(-1.5), key_q2(1.5));
    assert_ne!(key_q2(f32::NAN), key_q2(0.0));
    assert_ne!(key_q2(f32::INFINITY), key_q2(f32::NEG_INFINITY));
}

/// 键缓冲嵌套调用不应因 RefCell 二次借用而 panic，且外层缓冲保持完整。
#[test]
fn key_buf_supports_nested_calls() {
    let combined = with_key_buf(|outer| {
        key_write!(outer, "outer:");
        let inner = with_key_buf(|buf| {
            key_write!(buf, "inner");
            buf.clone()
        });
        key_write!(outer, "{inner}");
        outer.clone()
    });
    assert_eq!(combined, "outer:inner");
}

/// 预算内插入不会淘汰，覆盖已有键不淘汰其它条目。
#[test]
fn image_cache_insert_within_budget_keeps_entries() {
    let mut cache = GlyphCache::new();
    // 10 条 × 小字节权重，远低于预算：不应发生淘汰。
    for i in 0..10 {
        cache.image_cache_insert(
            format!("temp:{i}"),
            Some(ImageEntry {
                content: ContentId(i as u64 + 1),
                bytes: 1024,
            }),
        );
    }
    assert_eq!(cache.cached_image_count(), 10);
    // 覆盖已有键：不淘汰其它条目。
    cache.image_cache_insert(
        "temp:0".to_owned(),
        Some(ImageEntry {
            content: ContentId(9999),
            bytes: 1024,
        }),
    );
    assert_eq!(cache.cached_image_count(), 10);
    assert_eq!(
        cache.image_cache_get("temp:0").flatten().unwrap().content,
        ContentId(9999)
    );
}

/// 图片缓存按字节权重 LRU 淘汰（`clru` 自动腾容）：最旧的被淘汰，新插入的保留。
#[test]
fn image_cache_evicts_lru_entries_beyond_budget() {
    let mut cache = GlyphCache::new();
    // 容量 20KB；每条 1KB（含 MIN_ITEM_WEIGHT 后仍远小于容量）。
    cache.set_cache_limits_for_test(20 * 1024, 20 * 1024, 20 * 1024);
    for i in 0..10 {
        let key = format!("temp:{i}");
        let entry = Some(ImageEntry {
            content: ContentId(i as u64 + 1),
            bytes: 1024,
        });
        cache.image_cache_insert(key, entry);
    }
    assert_eq!(cache.cached_image_count(), 10);

    // 再插入 25 条 1KB：总权重超 20KB，LRU 淘汰最旧的。
    for i in 10..35 {
        cache.image_cache_insert(
            format!("temp:{i}"),
            Some(ImageEntry {
                content: ContentId(i as u64 + 1),
                bytes: 1024,
            }),
        );
    }
    let (weight, _, _) = cache.cache_weights_for_test();
    assert!(weight <= 20 * 1024, "权重应受容量限制，实际 {weight}");
    assert!(
        cache.image_cache_get("temp:0").is_none(),
        "最旧的 temp:0 应被 LRU 淘汰"
    );
    assert!(
        cache.image_cache_get("temp:34").flatten().is_some(),
        "最新插入的 temp:34 应保留"
    );
}

/// 单张图片超过总预算时：不缓存，但不 panic、不淘汰其它条目；本帧仍返回该贴图。
#[test]
fn image_cache_does_not_cache_oversized_entry() {
    let mut cache = GlyphCache::new();
    cache.set_cache_limits_for_test(4 * 1024, 4 * 1024, 4 * 1024);
    // 先放一条在预算内。
    cache.image_cache_insert(
        "small".to_owned(),
        Some(ImageEntry {
            content: ContentId(1),
            bytes: 1024,
        }),
    );
    // 单张 8KB > 总预算 4KB：不应进入缓存，且小条目不受影响。
    let oversized = Some(ImageEntry {
        content: ContentId(2),
        bytes: 8 * 1024,
    });
    cache.image_cache_insert("big".to_owned(), oversized);
    assert!(cache.image_cache_get("big").is_none(), "超预算条目不缓存");
    assert!(
        cache.image_cache_get("small").flatten().is_some(),
        "预算内小条目不应被淘汰"
    );
}

#[test]
fn anonymous_node_ids_do_not_allocate_sparse_index() {
    // 匿名块盒的 NodeId 是 `0x8000_0000 | n`。按 arena 下标 resize 会申请 ~16GB；
    // 子树缓存索引必须稀疏安全，且仍能命中复用。
    let mut cache = GlyphCache::new();
    cache.set_subtree_cache_enabled(true);
    let mut engine = TextEngine::new();
    let anon_id = NodeId(0x8000_0000 | 7);
    let mut root = box_with_rect(NodeId(0), 0.0, 0.0, 100.0, 100.0);
    let mut anon = box_with_rect(anon_id, 0.0, 0.0, 100.0, 100.0);
    anon.children = vec![box_with_rect(NodeId(1), 0.0, 0.0, 10.0, 10.0)];
    root.children = vec![anon];
    let tree = crate::services::layout::LayoutTree {
        viewport: (100.0, 100.0),
        root: Some(root),
    };
    let first = cache.build_scene_cached(&tree, &mut engine, None);
    assert!(cache.subtree_cache.contains_key(&anon_id));
    // 同一棵树作为上一帧：应复用匿名字树，不重新构建。
    let second = cache.build_scene_cached(&tree, &mut engine, Some(&tree));
    assert_eq!(second.layers.len(), first.layers.len());
    assert!(cache.last_subtree_reuse().0 > 0, "匿名字树应被复用");
}

/// 图片尺寸缓存（`image_sizes`）：动态 URL（如封面/头像）无限变化时不应无界增长。
/// 尺寸表条目小，与其独立上限 `IMAGE_SIZE_CACHE_LIMIT` 同量级。
#[test]
fn image_sizes_cache_is_bounded() {
    const DYNAMIC_URLS: usize = IMAGE_SIZE_CACHE_LIMIT * 4;
    let mut cache = GlyphCache::new();
    for i in 0..DYNAMIC_URLS {
        // HTTP URL 不在本地资产中：登记待下载并缓存 None 负结果——旧实现条目只增不减。
        let _ = cache.intrinsic_image_size(&format!("https://cdn.test/cover-{i}.png"));
    }
    assert!(
        cache.image_sizes_count() <= IMAGE_SIZE_CACHE_LIMIT,
        "图片尺寸缓存应受上限限制，实际 {}",
        cache.image_sizes_count()
    );
}

/// 子树缓存上下文的祖先 filter 必须参与比较，避免不同滤镜的子树被错误复用。
#[test]
fn subtree_cache_context_tracks_ancestor_filter() {
    let mut cache = GlyphCache::new();
    cache.set_subtree_cache_enabled(true);
    let mut engine = TextEngine::new();
    let mut tree = crate::services::layout::LayoutTree {
        viewport: (100.0, 100.0),
        root: Some(box_with_rect(NodeId(0), 0.0, 0.0, 100.0, 100.0)),
    };
    let mut mid = box_with_rect(NodeId(1), 0.0, 0.0, 100.0, 100.0);
    mid.filter = Some("brightness(0.5)".to_owned());
    mid.children = vec![box_with_rect(NodeId(2), 0.0, 0.0, 10.0, 10.0)];
    tree.root.as_mut().unwrap().children = vec![mid];
    let _ = cache.build_scene_cached(&tree, &mut engine, None);
    let leaf_ctx = cache.subtree_cache.get(&NodeId(2)).expect("leaf entry");
    assert_eq!(
        leaf_ctx.context.filter.as_deref(),
        Some("brightness(0.5)"),
        "叶子上下文应记录祖先 filter"
    );
    assert_eq!(cache.last_subtree_reuse(), (0, 0));
}

/// 子像素量化：设备像素坐标 → (整数档位原点, 1/4 档位)。
#[test]
fn quantize_subpixel_x_bins_device_pixels_to_quarters() {
    // 整数坐标 → 0 档。
    assert_eq!(quantize_subpixel_x(10.0), (10.0, 0));
    // 10.1 像素 = 40.4 个 1/4 单位 → 最近 40 → 原点 10、0 档。
    assert_eq!(quantize_subpixel_x(10.1), (10.0, 0));
    // 10.15 像素 = 40.6 个单位 → 最近 41 → 原点 10、档位 1 (10.25)。
    assert_eq!(quantize_subpixel_x(10.15), (10.0, 1));
    for (value, expected_variant) in [(10.24, 1), (10.40, 2), (10.65, 3), (10.9, 0)] {
        let (base, variant) = quantize_subpixel_x(value);
        // 量化后位置 ≈ 原坐标（误差不超过半个 1/4 像素）。
        let quantized = base + f32::from(variant) / SUBPIXEL_VARIANTS_X as f32;
        assert!(
            (quantized - value).abs() <= 0.125 + 1e-4,
            "{value}: quantized={quantized}"
        );
        // 原点必须是整数设备像素。
        assert_eq!(base, base.floor());
        let _ = expected_variant;
    }
    // 负坐标：div_euclid 保证档位 0..3。
    let (base, variant) = quantize_subpixel_x(-0.3);
    assert_eq!((base, variant), (-1.0, 3));
    assert!((base + f32::from(variant) / 4.0 - (-0.25)).abs() < 1e-6);
    // 非有限坐标：f32→i64 饱和转换会产生 ~2.3e18 的假档位原点，必须安全降级为 (0, 0)。
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(quantize_subpixel_x(bad), (0.0, 0));
    }
}

/// 字形缓存按字节权重有界：超出预算后淘汰最旧字形，而不是无限增长。
#[test]
fn glyph_cache_is_bounded() {
    let mut cache = GlyphCache::new();
    // 容量 16KB；每次插入字形权重 1024 字节：插 100 个后必然被 LRU 淘汰。
    cache.set_cache_limits_for_test(64 * 1024, 16 * 1024, 64 * 1024);
    for i in 0..100 {
        let key = GlyphKey {
            font: FontId(0),
            glyph_id: i as u16,
            font_size_bits: 16.0_f32.to_bits(),
            color: [255, 255, 255, 255],
            blur_bits: 0,
            subpixel_x: 0,
        };
        cache.glyph_cache_insert(
            key,
            Some(GlyphEntry {
                content: ContentId(i as u64 + 1),
                left: 0,
                top: 0,
                width: 16,
                height: 16,
                bytes: 1024,
            }),
        );
    }
    let (_, weight, _) = cache.cache_weights_for_test();
    assert!(weight <= 16 * 1024, "字形缓存权重应受预算限制，实际 {weight}");
    assert!(
        cache.cached_glyph_count() < 100,
        "字形缓存应有淘汰，实际保留 {}",
        cache.cached_glyph_count()
    );
}

/// 远程图片字节（`remote_assets`）按字节权重 LRU 限容：超预算时淘汰最旧 URL。
#[test]
fn remote_assets_cache_is_bounded() {
    let mut cache = GlyphCache::new();
    // 容量 8KB；每个封面 2KB：插 10 个后必然淘汰最旧的。
    cache.set_cache_limits_for_test(64 * 1024, 64 * 1024, 8 * 1024);
    for i in 0..10 {
        let url = format!("https://cdn.test/cover-{i}.jpg");
        cache.register_remote_image(&url, vec![i as u8; 2048]);
    }
    let (_, _, weight) = cache.cache_weights_for_test();
    assert!(weight <= 8 * 1024, "远程图片缓存权重应受预算限制，实际 {weight}");
    // 最早登记的最旧 URL 已被淘汰。
    assert!(!cache.remote_assets.contains("https://cdn.test/cover-0.jpg"));
    // 最近登记的 URL 仍保留。
    assert!(cache.remote_assets.contains("https://cdn.test/cover-9.jpg"));
}

/// `remote_attempted` 有容量上限：动态/失败的远程图片 URL 不应使其无限增长。
#[test]
fn remote_attempted_set_is_bounded() {
    let mut cache = GlyphCache::new();
    for i in 0..(REMOTE_ATTEMPTED_LIMIT * 3) {
        // HTTP URL 不在本地资产中：登记待下载（写入 remote_attempted）。
        let _ = cache.intrinsic_image_size(&format!("https://cdn.test/img-{i}.png"));
    }
    assert!(
        cache.remote_attempted.len() <= REMOTE_ATTEMPTED_LIMIT,
        "remote_attempted 应受上限限制，实际 {}",
        cache.remote_attempted.len()
    );
}

/// `register_remote_image` 成功后移除该 URL 的 `remote_attempted` 标记，
/// 使其在缓存被淘汰后仍可重新派发下载。
#[test]
fn register_remote_image_clears_remote_attempted() {
    let mut cache = GlyphCache::new();
    let url = "https://cdn.test/cover-a.png";
    // 首次发现 URL：登记待下载并写 remote_attempted。
    let _ = cache.intrinsic_image_size(url);
    assert!(cache.remote_attempted.contains(url));
    let pending = cache.take_pending_remote_urls();
    assert!(pending.iter().any(|u| u == url), "应派发该 URL 下载");

    // 宿主下载完成并注入字节：remote_attempted 应移除；
    assert!(cache.register_remote_image(url, vec![1, 2, 3]));
    assert!(
        !cache.remote_attempted.contains(url),
        "成功注入后应移除 remote_attempted 标记"
    );

    // 注入后再次查询：走 remote_assets 命中，不重新派发下载。
    let _ = cache.intrinsic_image_size(url);
    assert!(
        cache.take_pending_remote_urls().is_empty(),
        "已注入的远程图不应重复派发下载"
    );
}
