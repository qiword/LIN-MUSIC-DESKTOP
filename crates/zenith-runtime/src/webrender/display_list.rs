//! `Scene` → WebRender display list 的纯函数转换。
//!
//! 不碰 GL，可用 `webrender_api` 类型做单测，断言绘制内容、颜色与顺序。

use std::collections::HashMap;

use crate::ports::{Alpha, BlendMode, Color, ContentId, Filtering, LayerContent, Scene};
use webrender_api::units::{LayoutPoint, LayoutRect, LayoutSize, LayoutTransform};
use webrender_api::{
    AlphaType, BorderRadius, BuiltDisplayList, ClipChainId, ClipMode, ColorF, CommonItemProperties,
    ComplexClipRegion, DisplayListBuilder, FilterOp, ImageKey, ImageRendering, MixBlendMode,
    PipelineId, PrimitiveFlags, PropertyBinding, RasterSpace, ReferenceFrameKind, SpatialId,
    StackingContextFlags, TransformStyle,
};

/// 内容 pipeline：从 `(1, 1)` 起，避开 WebRender 的 dummy `(0, 0)`。
pub const CONTENT_PIPELINE: (u32, u32) = (1, 1);

/// 把运行时 [`Scene`] 转成 WebRender display list。
///
/// 纹理层的 [`ImageKey`] 由调用方经 `content_keys` 提供；未登记的纹理层被跳过，
/// 而非整帧失败。
pub fn build_display_list(
    scene: &Scene,
    content_keys: &HashMap<ContentId, ImageKey>,
) -> (PipelineId, BuiltDisplayList) {
    let pipeline = PipelineId(CONTENT_PIPELINE.0, CONTENT_PIPELINE.1);
    let mut builder = DisplayListBuilder::new(pipeline);
    builder.begin();

    let root = SpatialId::root_reference_frame(pipeline);
    let viewport = LayoutRect::from_origin_and_size(
        LayoutPoint::zero(),
        LayoutSize::new(scene.size[0] as f32, scene.size[1] as f32),
    );
    let root_clip = builder.define_clip_rect(root, viewport);
    let root_clip_chain = builder.define_clip_chain(None, [root_clip]);
    // 相同裁剪（同一 spatial、clip 链与几何）复用同一 clip chain。
    // 预分配与层数同量级（每层至多一条裁剪），避免多轮 rehash。
    let mut clip_chain_cache: HashMap<(SpatialId, ClipChainId, [u32; 4], [u32; 4]), ClipChainId> =
        HashMap::with_capacity(scene.layers.len().min(64));

    for layer in &scene.layers {
        // 带 transform 的层建立 reference frame，变换作用于整层；其余层用根坐标系。
        let (spatial_id, base_chain, transformed) = match layer.transform {
            Some(transform) => {
                let m = transform.matrix;
                let [ox, oy] = transform.origin;
                // WR reference frame: parent = origin + T * local；
                // CSS 期望 parent = O + T * (local - O)，故 origin = O - T * O。
                let rf_origin = LayoutPoint::new(
                    ox - (m[0] * ox + m[2] * oy + m[4]),
                    oy - (m[1] * ox + m[3] * oy + m[5]),
                );
                // euclid Transform3D 是行向量约定：x' = m11*x + m21*y + m41。
                let xform = LayoutTransform {
                    m11: m[0],
                    m12: m[1],
                    m13: 0.0,
                    m14: 0.0,
                    m21: m[2],
                    m22: m[3],
                    m23: 0.0,
                    m24: 0.0,
                    m31: 0.0,
                    m32: 0.0,
                    m33: 1.0,
                    m34: 0.0,
                    m41: m[4],
                    m42: m[5],
                    m43: 0.0,
                    m44: 1.0,
                    _unit: std::marker::PhantomData,
                };
                let sid = builder.push_reference_frame(
                    rf_origin,
                    root,
                    TransformStyle::Flat,
                    PropertyBinding::Value(xform),
                    ReferenceFrameKind::Transform {
                        is_2d_scale_translation: false,
                        should_snap: false,
                        paired_with_perspective: false,
                    },
                );
                // 裁剪必须定义在本层坐标系内。
                let local_clip = builder.define_clip_rect(sid, viewport);
                let chain = builder.define_clip_chain(None, [local_clip]);
                (sid, chain, true)
            }
            None => (root, root_clip_chain, false),
        };

        let rect = LayoutRect::from_origin_and_size(
            LayoutPoint::new(layer.rect.0[0], layer.rect.0[1]),
            LayoutSize::new(layer.rect.0[2], layer.rect.0[3]),
        );
        // 祖先 `overflow` 裁剪：接到层的 clip chain 上（可选圆角）。
        let layer_chain = match layer.clip {
            Some(clip) => {
                // 先按实际绘制几何归一化（非负尺寸 + 圆角 clamp），用归一化后的值做缓存键，
                // 避免原始值不同但产出相同的裁剪重复定义 WR clip 对象。
                let clip_rect = LayoutRect::from_origin_and_size(
                    LayoutPoint::new(clip.rect.0[0], clip.rect.0[1]),
                    LayoutSize::new(clip.rect.0[2].max(0.0), clip.rect.0[3].max(0.0)),
                );
                let max_radius = (clip_rect.width().min(clip_rect.height()) / 2.0).max(0.0);
                let corner = |value: f32| value.min(max_radius).max(0.0);
                let radii = [
                    corner(clip.corner_radii[0]),
                    corner(clip.corner_radii[1]),
                    corner(clip.corner_radii[2]),
                    corner(clip.corner_radii[3]),
                ];
                let key = (
                    spatial_id,
                    base_chain,
                    [
                        clip_rect.min.x.to_bits(),
                        clip_rect.min.y.to_bits(),
                        clip_rect.width().to_bits(),
                        clip_rect.height().to_bits(),
                    ],
                    radii.map(f32::to_bits),
                );
                if let Some(cached) = clip_chain_cache.get(&key).copied() {
                    cached
                } else {
                    let has_radius = radii.iter().any(|radius| *radius > 0.5);
                    let clip_id = if has_radius {
                        let radii = BorderRadius {
                            top_left: LayoutSize::new(radii[0], radii[0]),
                            top_right: LayoutSize::new(radii[1], radii[1]),
                            bottom_right: LayoutSize::new(radii[2], radii[2]),
                            bottom_left: LayoutSize::new(radii[3], radii[3]),
                        };
                        let region = ComplexClipRegion::new(clip_rect, radii, ClipMode::Clip);
                        builder.define_clip_rounded_rect(spatial_id, region)
                    } else {
                        builder.define_clip_rect(spatial_id, clip_rect)
                    };
                    let chain = builder.define_clip_chain(Some(base_chain), [clip_id]);
                    clip_chain_cache.insert(key, chain);
                    chain
                }
            }
            None => base_chain,
        };
        let common = CommonItemProperties {
            clip_rect: rect,
            clip_chain_id: layer_chain,
            spatial_id,
            flags: PrimitiveFlags::empty(),
        };
        let item_blend = map_blend_mode(layer.blend_mode);
        let blended = item_blend != MixBlendMode::Normal;
        if blended {
            builder.push_stacking_context(
                spatial_id,
                PrimitiveFlags::empty(),
                Some(layer_chain),
                TransformStyle::Flat,
                item_blend,
                &[],
                &[],
                RasterSpace::Screen,
                StackingContextFlags::empty(),
                None,
            );
        }
        match layer.content {
            LayerContent::Solid(color) => {
                builder.push_rect(&common, rect, to_wr_color(color));
            }
            LayerContent::Texture {
                id,
                alpha,
                filtering,
            } => {
                let Some(&key) = content_keys.get(&id) else {
                    if blended {
                        builder.pop_stacking_context();
                    }
                    if transformed {
                        builder.pop_reference_frame();
                    }
                    continue;
                };
                builder.push_image(
                    &common,
                    rect,
                    map_filtering(filtering),
                    map_alpha(alpha),
                    key,
                    ColorF {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 1.0,
                    },
                );
            }
            LayerContent::BackdropFilter {
                blur,
                saturate,
                brightness,
                corner_radii,
            } => {
                let mut filters = Vec::with_capacity(3);
                if blur > 0.0 {
                    filters.push(FilterOp::Blur(blur, blur));
                }
                if (saturate - 1.0).abs() > f32::EPSILON {
                    filters.push(FilterOp::Saturate(saturate));
                }
                if (brightness - 1.0).abs() > f32::EPSILON {
                    filters.push(FilterOp::Brightness(brightness));
                }
                if filters.is_empty() {
                    if blended {
                        builder.pop_stacking_context();
                    }
                    if transformed {
                        builder.pop_reference_frame();
                    }
                    continue;
                }
                let mut common = common;
                if corner_radii.iter().any(|radius| *radius > 0.5) {
                    let radii = BorderRadius {
                        top_left: LayoutSize::new(corner_radii[0], corner_radii[0]),
                        top_right: LayoutSize::new(corner_radii[1], corner_radii[1]),
                        bottom_right: LayoutSize::new(corner_radii[2], corner_radii[2]),
                        bottom_left: LayoutSize::new(corner_radii[3], corner_radii[3]),
                    };
                    let clip = ComplexClipRegion::new(rect, radii, ClipMode::Clip);
                    let rounded = builder.define_clip_rounded_rect(spatial_id, clip);
                    common.clip_chain_id = builder.define_clip_chain(Some(layer_chain), [rounded]);
                }
                builder.push_backdrop_filter(&common, &filters, &[]);
            }
        }
        if blended {
            builder.pop_stacking_context();
        }
        if transformed {
            builder.pop_reference_frame();
        }
    }

    builder.end()
}

/// 把端口预乘 `Color` 转成 WebRender 直通 `ColorF`。
///
/// WebRender 会在 `rectangle.rs` 再做一次 `.premultiplied()`，直接传预乘值
/// 会被双重预乘（半透明变暗），因此这里先反预乘。
fn to_wr_color(color: Color) -> ColorF {
    let [r, g, b, a] = color.0;
    if a <= 0.0 {
        return ColorF::TRANSPARENT;
    }
    let inv = 1.0 / a;
    ColorF {
        r: (r * inv).clamp(0.0, 1.0),
        g: (g * inv).clamp(0.0, 1.0),
        b: (b * inv).clamp(0.0, 1.0),
        a: a.clamp(0.0, 1.0),
    }
}

fn map_blend_mode(mode: BlendMode) -> MixBlendMode {
    match mode {
        BlendMode::Normal => MixBlendMode::Normal,
        BlendMode::Multiply => MixBlendMode::Multiply,
        BlendMode::Screen => MixBlendMode::Screen,
        BlendMode::Overlay => MixBlendMode::Overlay,
        BlendMode::Darken => MixBlendMode::Darken,
        BlendMode::Lighten => MixBlendMode::Lighten,
        BlendMode::ColorDodge => MixBlendMode::ColorDodge,
        BlendMode::ColorBurn => MixBlendMode::ColorBurn,
        BlendMode::HardLight => MixBlendMode::HardLight,
        BlendMode::SoftLight => MixBlendMode::SoftLight,
        BlendMode::Difference => MixBlendMode::Difference,
        BlendMode::Exclusion => MixBlendMode::Exclusion,
        BlendMode::Hue => MixBlendMode::Hue,
        BlendMode::Saturation => MixBlendMode::Saturation,
        BlendMode::Color => MixBlendMode::Color,
        BlendMode::Luminosity => MixBlendMode::Luminosity,
        BlendMode::PlusLighter => MixBlendMode::PlusLighter,
    }
}

fn map_filtering(filtering: Filtering) -> ImageRendering {
    match filtering {
        Filtering::Linear => ImageRendering::Auto,
        Filtering::Nearest => ImageRendering::Pixelated,
    }
}

fn map_alpha(alpha: Alpha) -> AlphaType {
    match alpha {
        // 不透明由 `ExternalTexture.opaque` 的 IS_OPAQUE 标志表达。
        Alpha::Opaque => AlphaType::Alpha,
        Alpha::Premultiplied => AlphaType::PremultipliedAlpha,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::panic)]
    use super::*;
    use crate::ports::{ClipRect, Color, Layer, Rect};
    use webrender_api::{DisplayItem, PropertyBinding};

    fn rects(scene: &Scene) -> Vec<(LayoutRect, ColorF)> {
        let (_pipeline, list) = build_display_list(scene, &HashMap::new());
        let mut out = Vec::new();
        let mut iter = list.iter();
        while let Some(item) = iter.next() {
            if let DisplayItem::Rectangle(rect) = item.item() {
                let color = match rect.color {
                    PropertyBinding::Value(color) => color,
                    // 不可达：本后端只向 display list 写入 `PropertyBinding::Value`。
                    #[allow(clippy::panic)]
                    PropertyBinding::Binding(..) => panic!("矩形不该使用属性绑定"),
                };
                out.push((rect.bounds, color));
            }
        }
        out
    }

    #[test]
    fn solid_layers_arrive_verbatim_and_in_order() {
        let mut scene = Scene::new(1920, 1080);
        scene.push(Layer::solid(
            Rect::new(12.5, 33.25, 640.0, 480.5),
            Color::premultiplied([0.1, 0.2, 0.3, 0.4]),
        ));
        scene.push(Layer::solid(
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Color::rgb(1.0, 0.0, 0.0),
        ));
        let drawn = rects(&scene);
        assert_eq!(drawn.len(), 2);
        let (bounds, color) = drawn[0];
        assert_eq!(bounds.min.x, 12.5);
        assert_eq!(bounds.min.y, 33.25);
        assert_eq!(bounds.width(), 640.0);
        assert_eq!(bounds.height(), 480.5);
        // 端口 `Color` 预乘 → WR `ColorF` 直通（WR 内部会再预乘）：反预乘后应为直通值。
        assert!((color.r - 0.25).abs() < 1e-6, "r={}", color.r);
        assert!((color.g - 0.5).abs() < 1e-6, "g={}", color.g);
        assert!((color.b - 0.75).abs() < 1e-6, "b={}", color.b);
        assert!((color.a - 0.4).abs() < 1e-6, "a={}", color.a);
        assert_eq!(drawn[1].1.r, 1.0, "后 push 的在绘制顺序后面");
    }

    #[test]
    fn viewport_becomes_the_root_clip() {
        let scene = Scene::new(800, 600);
        let (_pipeline, list) = build_display_list(&scene, &HashMap::new());
        let mut iter = list.iter();
        let mut clip = None;
        while let Some(item) = iter.next() {
            if let DisplayItem::RectClip(found) = item.item() {
                clip = Some(found.clip_rect);
                break;
            }
        }
        let clip = clip.expect("必须有一个根裁剪矩形");
        assert_eq!(clip.min.x, 0.0);
        assert_eq!(clip.min.y, 0.0);
        assert_eq!(clip.width(), 800.0);
        assert_eq!(clip.height(), 600.0);
    }

    #[test]
    fn backdrop_filter_layer_emits_backdrop_item_with_rounded_clip() {
        let mut scene = Scene::new(64, 64);
        scene.push(Layer::solid(
            Rect::new(0.0, 0.0, 64.0, 64.0),
            Color::rgb(1.0, 0.0, 0.0),
        ));
        scene.push(Layer {
            rect: Rect::new(8.0, 8.0, 48.0, 24.0),
            content: LayerContent::BackdropFilter {
                blur: 16.0,
                saturate: 1.5,
                brightness: 1.0,
                corner_radii: [12.0, 12.0, 12.0, 12.0],
            },
            clip: None,
            blend_mode: Default::default(),
            transform: None,
        });
        let (_pipeline, list) = build_display_list(&scene, &HashMap::new());
        let mut backdrop = 0;
        let mut rounded_clips = 0;
        let mut iter = list.iter();
        while let Some(item) = iter.next() {
            match item.item() {
                DisplayItem::BackdropFilter(_) => backdrop += 1,
                DisplayItem::RoundedRectClip(_) => rounded_clips += 1,
                _ => {}
            }
        }
        assert_eq!(backdrop, 1, "应发射一个背景滤镜项");
        assert_eq!(rounded_clips, 1, "圆角应转成圆角裁剪");
    }

    #[test]
    fn texture_layers_use_mapped_key_and_skip_missing() {
        let mut scene = Scene::new(64, 64);
        let missing = ContentId(1);
        let present = ContentId(2);
        scene.push(Layer::texture(Rect::new(0.0, 0.0, 32.0, 32.0), missing));
        scene.push(
            Layer::texture(Rect::new(32.0, 32.0, 32.0, 32.0), present)
                .with_filtering(Filtering::Nearest)
                .with_alpha(Alpha::Opaque),
        );
        let key = ImageKey::DUMMY; // 仅用于测试映射，不参与真实渲染
        let mut map = HashMap::new();
        map.insert(present, key);
        let (_pipeline, list) = build_display_list(&scene, &map);
        let mut images = Vec::new();
        let mut iter = list.iter();
        while let Some(item) = iter.next() {
            if let DisplayItem::Image(image) = item.item() {
                images.push((image.image_key, image.image_rendering, image.alpha_type));
            }
        }
        assert_eq!(images.len(), 1, "未登记的内容应跳过该层");
        assert_eq!(images[0].0, key);
        assert_eq!(images[0].1, ImageRendering::Pixelated);
        assert_eq!(images[0].2, AlphaType::Alpha);
    }

    #[test]
    fn layer_clip_emits_rect_and_rounded_clip() {
        use crate::ports::ClipRect;

        let mut scene = Scene::new(64, 64);
        let mut layer = Layer::solid(
            Rect::new(-10.0, -10.0, 80.0, 80.0),
            Color::rgb(1.0, 0.0, 0.0),
        );
        layer.clip = Some(ClipRect {
            rect: Rect::new(4.0, 6.0, 20.0, 10.0),
            corner_radii: [0.0; 4],
        });
        scene.push(layer);
        let (_pipeline, list) = build_display_list(&scene, &HashMap::new());
        let mut saw_clip = false;
        let mut iter = list.iter();
        while let Some(item) = iter.next() {
            if let DisplayItem::RectClip(found) = item.item() {
                let clip = found.clip_rect;
                if (clip.min.x - 4.0).abs() < 0.01
                    && (clip.min.y - 6.0).abs() < 0.01
                    && (clip.width() - 20.0).abs() < 0.01
                    && (clip.height() - 10.0).abs() < 0.01
                {
                    saw_clip = true;
                }
            }
        }
        assert!(saw_clip, "层裁剪应转为 RectClip 并用在 clip chain 中");

        let mut rounded = Scene::new(64, 64);
        let mut layer = Layer::solid(Rect::new(0.0, 0.0, 40.0, 40.0), Color::rgb(0.0, 1.0, 0.0));
        layer.clip = Some(ClipRect {
            rect: Rect::new(4.0, 4.0, 30.0, 30.0),
            corner_radii: [8.0, 8.0, 8.0, 8.0],
        });
        rounded.push(layer);
        let (_pipeline, list) = build_display_list(&rounded, &HashMap::new());
        let mut rounded_clips = 0;
        let mut iter = list.iter();
        while let Some(item) = iter.next() {
            if let DisplayItem::RoundedRectClip(found) = item.item() {
                if (found.clip.rect.width() - 30.0).abs() < 0.01 {
                    rounded_clips += 1;
                }
            }
        }
        assert_eq!(rounded_clips, 1, "圆角裁剪应转为 RoundedRectClip");
    }

    #[test]
    fn blend_mode_layer_emits_stacking_context_and_pop() {
        let mut scene = Scene::new(64, 64);
        scene.push(Layer::solid(
            Rect::new(0.0, 0.0, 64.0, 64.0),
            Color::rgb(0.0, 0.0, 1.0),
        ));
        let mut blended = Layer::solid(Rect::new(8.0, 8.0, 32.0, 32.0), Color::rgb(1.0, 0.0, 0.0));
        blended.blend_mode = BlendMode::Screen;
        scene.push(blended);
        let (_pipeline, list) = build_display_list(&scene, &HashMap::new());
        let mut modes = Vec::new();
        let mut pops = 0;
        let mut iter = list.iter();
        while let Some(item) = iter.next() {
            match item.item() {
                DisplayItem::PushStackingContext(context) => {
                    modes.push(context.stacking_context.mix_blend_mode);
                }
                DisplayItem::PopStackingContext => pops += 1,
                _ => {}
            }
        }
        assert_eq!(modes, vec![webrender_api::MixBlendMode::Screen]);
        assert_eq!(pops, 1, "PushStackingContext 必须配对 pop");
    }

    #[test]
    fn transform_layer_emits_reference_frame_and_pop() {
        use crate::ports::LayerTransform;

        let mut scene = Scene::new(64, 64);
        let mut layer = Layer::solid(Rect::new(10.0, 10.0, 20.0, 20.0), Color::rgb(1.0, 0.0, 0.0));
        // 绕 (20,20) 放大 2 倍。
        layer.transform = Some(LayerTransform {
            matrix: [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
            origin: [20.0, 20.0],
        });
        scene.push(layer);
        let (_pipeline, list) = build_display_list(&scene, &HashMap::new());
        let mut pushes = 0;
        let mut pops = 0;
        let mut rects = 0;
        let mut iter = list.iter();
        while let Some(item) = iter.next() {
            match item.item() {
                DisplayItem::PushReferenceFrame(_) => pushes += 1,
                DisplayItem::PopReferenceFrame => pops += 1,
                DisplayItem::Rectangle(_) => rects += 1,
                _ => {}
            }
        }
        assert_eq!(pushes, 1, "变换层应发射一个 reference frame");
        assert_eq!(pops, 1, "reference frame 必须配对 pop");
        assert_eq!(rects, 1, "矩形仍在 reference frame 局部坐标系中绘制");
    }

    #[test]
    fn identical_layer_clips_share_one_wr_clip_chain() {
        let mut scene = Scene::new(64, 64);
        let clip = ClipRect {
            rect: Rect::new(4.0, 4.0, 30.0, 30.0),
            corner_radii: [0.0; 4],
        };
        for index in 0..4 {
            let mut layer = Layer::solid(
                Rect::new(index as f32, 0.0, 10.0, 10.0),
                Color::rgb(1.0, 0.0, 0.0),
            );
            layer.clip = Some(clip);
            scene.push(layer);
        }
        let (_pipeline, list) = build_display_list(&scene, &HashMap::new());
        let mut matching_clips = 0;
        let mut iter = list.iter();
        while let Some(item) = iter.next() {
            if let DisplayItem::RectClip(found) = item.item() {
                if (found.clip_rect.width() - 30.0).abs() < 0.01 {
                    matching_clips += 1;
                }
            }
        }
        assert_eq!(
            matching_clips, 1,
            "完全相同的层裁剪只应定义一次并共享 clip chain"
        );
    }

    #[test]
    fn clips_equal_after_radius_clamp_share_one_clip() {
        // `clip.rect` 为 40x40 时 max_radius=20：原始 radii 100 与 50 不同，
        // 但 clamp 后都是 20，产出同一个圆角裁剪——应共享而非重复定义。
        let mut scene = Scene::new(64, 64);
        for (index, radius) in [(0usize, 100.0f32), (1, 50.0)] {
            let mut layer = Layer::solid(
                Rect::new(index as f32, 0.0, 10.0, 10.0),
                Color::rgb(1.0, 0.0, 0.0),
            );
            layer.clip = Some(ClipRect {
                rect: Rect::new(4.0, 4.0, 40.0, 40.0),
                corner_radii: [radius; 4],
            });
            scene.push(layer);
        }
        let (_pipeline, list) = build_display_list(&scene, &HashMap::new());
        let mut rounded_clips = 0;
        let mut iter = list.iter();
        while let Some(item) = iter.next() {
            if let DisplayItem::RoundedRectClip(found) = item.item() {
                if (found.clip.rect.width() - 40.0).abs() < 0.01 {
                    rounded_clips += 1;
                }
            }
        }
        assert_eq!(
            rounded_clips, 1,
            "clamp 后相同的圆角裁剪应共享，实际定义 {rounded_clips} 次"
        );
    }

    #[test]
    fn clips_in_different_spatial_contexts_are_not_shared() {
        // 带 transform 的层有自己的 reference frame（spatial_id），clip 必须定义在
        // 该坐标系内，因此与根坐标系下相同 clip 不能共享。
        let mut scene = Scene::new(64, 64);
        let clip = ClipRect {
            rect: Rect::new(4.0, 4.0, 20.0, 20.0),
            corner_radii: [0.0; 4],
        };
        let mut plain = Layer::solid(Rect::new(0.0, 0.0, 10.0, 10.0), Color::rgb(1.0, 0.0, 0.0));
        plain.clip = Some(clip);
        scene.push(plain);
        let mut transformed =
            Layer::solid(Rect::new(0.0, 0.0, 10.0, 10.0), Color::rgb(0.0, 1.0, 0.0));
        transformed.clip = Some(clip);
        transformed.transform = Some(crate::ports::LayerTransform {
            matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            origin: [5.0, 5.0],
        });
        scene.push(transformed);
        let (_pipeline, list) = build_display_list(&scene, &HashMap::new());
        let mut matching_clips = 0;
        let mut iter = list.iter();
        while let Some(item) = iter.next() {
            if let DisplayItem::RectClip(found) = item.item() {
                if (found.clip_rect.width() - 20.0).abs() < 0.01
                    && (found.clip_rect.height() - 20.0).abs() < 0.01
                {
                    matching_clips += 1;
                }
            }
        }
        assert_eq!(
            matching_clips, 2,
            "不同 spatial_id 的同 clip 不能共享，实际定义 {matching_clips} 次"
        );
    }
}
