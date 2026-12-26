//! Scene 构建入口与 push_box 节点合成。

use super::*;

// 临时诊断探针（ZEN_SCENE_PROBE）：统计 push_box 各子步骤耗时。
mod scene_prof {
    use std::sync::atomic::{AtomicU64, Ordering};
    pub static TEXT_NS: AtomicU64 = AtomicU64::new(0);
    pub static IMAGE_NS: AtomicU64 = AtomicU64::new(0);
    pub static ROUND_NS: AtomicU64 = AtomicU64::new(0);
    pub static SVG_NS: AtomicU64 = AtomicU64::new(0);
    pub static BORDER_NS: AtomicU64 = AtomicU64::new(0);
    pub static SHADOW_NS: AtomicU64 = AtomicU64::new(0);
    pub static GRAD_NS: AtomicU64 = AtomicU64::new(0);
    pub static TEXT_CALLS: AtomicU64 = AtomicU64::new(0);
    pub static BOX_CALLS: AtomicU64 = AtomicU64::new(0);

    pub fn enabled() -> bool {
        *super::debug_flags::SCENE_PROBE
    }
    pub fn now() -> Option<std::time::Instant> {
        enabled().then(std::time::Instant::now)
    }
    pub fn add(slot: &AtomicU64, start: Option<std::time::Instant>) {
        if let Some(start) = start {
            slot.fetch_add(start.elapsed().as_nanos() as u64, Ordering::Relaxed);
        }
    }
    pub fn dump() {
        let f = |a: &AtomicU64| a.swap(0, Ordering::Relaxed) / 1000;
        eprintln!(
            "[scene-prof] text={}us image={}us round={}us svg={}us border={}us shadow={}us grad={}us text_calls={} boxes={} cache_hit={} cache_miss={} cache_sweep={}",
            f(&TEXT_NS),
            f(&IMAGE_NS),
            f(&ROUND_NS),
            f(&SVG_NS),
            f(&BORDER_NS),
            f(&SHADOW_NS),
            f(&GRAD_NS),
            TEXT_CALLS.swap(0, Ordering::Relaxed),
            BOX_CALLS.swap(0, Ordering::Relaxed),
            super::cache::IMAGE_CACHE_HIT.swap(0, Ordering::Relaxed),
            super::cache::IMAGE_CACHE_MISS.swap(0, Ordering::Relaxed),
            super::cache::IMAGE_CACHE_SWEEP.swap(0, Ordering::Relaxed),
        );
    }
}

impl GlyphCache {
    /// 把布局树合成为 [`Scene`]（背景纯色 + 文字字形纹理层，前序绘制）。
    ///
    /// 新生成的字形图像通过 [`Self::take_pending_images`] 取出。
    /// 不带子树复用；带缓存入口见 [`Self::build_scene_cached`]。
    pub fn build_scene(&mut self, tree: &LayoutTree, text: &mut TextEngine) -> Scene {
        // 帧代际（由 `clru` LRU 接管淘汰，不再逐条记帧号）。
        self.last_subtree_reused_nodes = 0;
        self.last_subtree_reused_layers = 0;
        self.invalidate_subtree_cache();
        let mut scene = Self::new_scene_for(tree);
        if let Some(root) = &tree.root {
            self.push_box(
                &mut scene,
                root,
                text,
                1.0,
                None,
                None,
                BlendMode::Normal,
                None,
                None,
            );
        }
        if scene_prof::enabled() {
            scene_prof::dump();
        }
        scene
    }

    pub(super) fn new_scene_for(tree: &LayoutTree) -> Scene {
        let width = tree.viewport.0.max(0.0).round() as u32;
        let height = tree.viewport.1.max(0.0).round() as u32;
        Scene::new(width, height)
    }

    /// 实验性：带子树级复用的 Scene 构建入口（需先 [`Self::set_subtree_cache_enabled`]）。
    ///
    /// `previous_tree` 必须是上一帧构建 Scene 时所用的布局树。节点
    /// [`LayoutBox`] 全等且祖先上下文一致时，直接拷贝上一帧未缩放 Scene 的层切片。
    ///
    /// 返回未缩放 Scene 的 `Rc` 快照（同时保留供下帧复用）。
    pub fn build_scene_cached(
        &mut self,
        tree: &LayoutTree,
        text: &mut TextEngine,
        previous_tree: Option<&LayoutTree>,
    ) -> Rc<Scene> {
        self.last_subtree_reused_nodes = 0;
        self.last_subtree_reused_layers = 0;
        if !self.subtree_cache_enabled {
            self.invalidate_subtree_cache();
            let mut scene = Self::new_scene_for(tree);
            if let Some(root) = &tree.root {
                self.push_box(
                    &mut scene,
                    root,
                    text,
                    1.0,
                    None,
                    None,
                    BlendMode::Normal,
                    None,
                    None,
                );
            }
            return Rc::new(scene);
        }
        let scale_unchanged = self
            .subtree_cache_scale
            .is_some_and(|scale| scale.to_bits() == self.scale.to_bits());
        if !scale_unchanged {
            self.invalidate_subtree_cache();
            self.subtree_cache_scale = Some(self.scale);
        }
        let previous_scene = self.previous_unscaled_scene.take();
        let previous_entries = std::mem::take(&mut self.subtree_cache);
        let mut previous_boxes = HashMap::new();
        if let Some(previous_tree) = previous_tree
            && let Some(root) = &previous_tree.root
        {
            collect_box_index(root, &mut previous_boxes);
        }
        let mut scene = Self::new_scene_for(tree);
        let (next_entries, reused_nodes, reused_layers) = {
            let mut state = SubtreeBuild {
                previous_boxes,
                previous_scene: previous_scene.as_deref(),
                previous_entries: &previous_entries,
                next_entries: HashMap::with_capacity(previous_entries.len()),
                reused_nodes: 0,
                reused_layers: 0,
            };
            if let Some(root) = &tree.root {
                self.push_box(
                    &mut scene,
                    root,
                    text,
                    1.0,
                    None,
                    None,
                    BlendMode::Normal,
                    None,
                    Some(&mut state),
                );
            }
            (state.next_entries, state.reused_nodes, state.reused_layers)
        };
        self.subtree_cache = next_entries;
        self.last_subtree_reused_nodes = reused_nodes;
        self.last_subtree_reused_layers = reused_layers;
        let unscaled = Rc::new(scene);
        self.previous_unscaled_scene = Some(Rc::clone(&unscaled));
        unscaled
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_box(
        &mut self,
        scene: &mut Scene,
        layout_box: &LayoutBox,
        text: &mut TextEngine,
        parent_opacity: f32,
        ancestor_filter: Option<&Rc<str>>,
        clip: Option<ClipRect>,
        ancestor_blend: BlendMode,
        ancestor_transform: Option<LayerTransform>,
        mut cache: Option<&mut SubtreeBuild<'_>>,
    ) {
        // 子树缓存上下文：这些祖先值会被烘焙进本子树输出，必须一致才能复用。
        let context = cache.as_ref().map(|_| SubtreeContext {
            opacity_bits: parent_opacity.to_bits(),
            filter: ancestor_filter.cloned(),
            clip,
            blend: ancestor_blend,
            transform: ancestor_transform,
        });
        if let (Some(state), Some(ctx)) = (cache.as_deref_mut(), context.as_ref())
            && let Some(previous_box) = state.previous_boxes.get(&layout_box.node).copied()
            && previous_box == layout_box
            && let Some(entry) = state.previous_entries.get(&layout_box.node)
            && entry.context == *ctx
        {
            let start = scene.layers.len();
            let begin = entry.start as usize;
            let len = entry.len;
            let end = begin + len as usize;
            if let Some(previous_scene) = state.previous_scene
                && end <= previous_scene.layers.len()
            {
                scene
                    .layers
                    .extend_from_slice(&previous_scene.layers[begin..end]);
                state.next_entries.insert(
                    layout_box.node,
                    CachedSubtree {
                        start: start as u32,
                        len,
                        context: ctx.clone(),
                    },
                );
                state.reused_nodes += 1;
                state.reused_layers += len as usize;
                return;
            }
        }
        if !layout_box.visible {
            record_subtree_entry(
                &mut cache,
                context.as_ref(),
                layout_box.node,
                scene.layers.len(),
                0,
            );
            return;
        }
        let opacity = (parent_opacity * layout_box.opacity).clamp(0.0, 1.0);
        if opacity <= 0.0 {
            record_subtree_entry(
                &mut cache,
                context.as_ref(),
                layout_box.node,
                scene.layers.len(),
                0,
            );
            return;
        }
        let box_blend: BlendMode = layout_box.mix_blend_mode.into();
        let blend_mode = if box_blend != BlendMode::Normal {
            box_blend
        } else {
            ancestor_blend
        };
        let layer_start = scene.layers.len();
        // CSS transform 作用于本盒及整个子树；矩阵与 origin 记下后统一写到
        // [layer_start..] 的层上（子盒自身的 transform 会被父级覆盖）。
        let layer_transform = layout_box.transform.map(|matrix| {
            let width = layout_box.rect.width.max(0.0);
            let height = layout_box.rect.height.max(0.0);
            let ox = layout_box.rect.x
                + layout_box
                    .transform_origin
                    .x
                    .resolve_px(width)
                    .unwrap_or(width * 0.5);
            let oy = layout_box.rect.y
                + layout_box
                    .transform_origin
                    .y
                    .resolve_px(height)
                    .unwrap_or(height * 0.5);
            crate::ports::LayerTransform {
                matrix: matrix.matrix,
                origin: [ox, oy],
            }
        });
        let own_clip = layout_box
            .clip_path
            .as_ref()
            .and_then(|shape| resolve_clip_path(layout_box, shape));
        // 仅用于子树缓存的祖先上下文；Layer.clip 只在引入裁剪的盒上应用一次。
        let subtree_clip = match (clip, own_clip) {
            (Some(ancestor), Some(own)) => Some(intersect_clip(ancestor, own)),
            (Some(ancestor), None) => Some(ancestor),
            (None, Some(own)) => Some(own),
            (None, None) => None,
        };
        // `filter` 作用于元素整个子树：子元素/后代像素先经自身滤镜，再经祖先滤镜。
        // 仅继承祖先时共享 `Rc<str>`，避免每层分配一个 String。
        let effective_filter: Option<Rc<str>> =
            match (layout_box.filter.as_deref(), ancestor_filter) {
                (Some(own), Some(ancestor)) => Some(Rc::from(format!("{own} {ancestor}"))),
                (Some(own), None) => Some(Rc::from(own)),
                (None, Some(ancestor)) => Some(Rc::clone(ancestor)),
                (None, None) => None,
            };
        let effective_filter_str = effective_filter.as_deref();
        if scene_prof::enabled() {
            scene_prof::BOX_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        if let Some(backdrop) = layout_box.backdrop_filter {
            let rect = Rect::new(
                layout_box.rect.x,
                layout_box.rect.y,
                layout_box.rect.width,
                layout_box.rect.height,
            );
            if !rect.is_empty() {
                scene.push(Layer {
                    rect,
                    content: LayerContent::BackdropFilter {
                        blur: backdrop.blur,
                        saturate: backdrop.saturate,
                        brightness: backdrop.brightness,
                        corner_radii: layout_box.border_radius,
                    },
                    clip: None,
                    blend_mode: BlendMode::Normal,
                    transform: None,
                });
            }
        }
        if !layout_box.box_shadows.is_empty() {
            let __t = scene_prof::now();
            self.push_shadow_layers(scene, layout_box, opacity, effective_filter_str);
            scene_prof::add(&scene_prof::SHADOW_NS, __t);
        }
        if let Some(background) = layout_box.background {
            let background = filtered_color(background, effective_filter_str);
            let rect = Rect::new(
                layout_box.rect.x,
                layout_box.rect.y,
                layout_box.rect.width,
                layout_box.rect.height,
            );
            if !rect.is_empty() {
                let has_radius = layout_box.border_radius.iter().any(|radius| *radius > 0.5)
                    || layout_box
                        .border_radius_y
                        .iter()
                        .any(|radius| *radius > 0.5);
                if has_radius {
                    let __t = scene_prof::now();
                    if let Some(entry) = self.rounded_rect_entry(
                        rect.0[2],
                        rect.0[3],
                        layout_box.border_radius,
                        layout_box.border_radius_y,
                        background,
                        opacity,
                    ) {
                        scene_prof::add(&scene_prof::ROUND_NS, __t);
                        scene.push(Layer {
                            rect,
                            content: LayerContent::Texture {
                                id: entry.content,
                                alpha: Alpha::Premultiplied,
                                filtering: Filtering::Linear,
                            },
                            clip: None,
                            blend_mode: BlendMode::Normal,
                            transform: None,
                        });
                    } else {
                        scene_prof::add(&scene_prof::ROUND_NS, __t);
                    }
                } else {
                    let premultiplied = background.to_premultiplied();
                    let color = if opacity < 1.0 {
                        let channels = premultiplied.0;
                        Color::premultiplied([
                            channels[0] * opacity,
                            channels[1] * opacity,
                            channels[2] * opacity,
                            channels[3] * opacity,
                        ])
                    } else {
                        premultiplied
                    };
                    scene.push(Layer::solid(rect, color));
                }
            }
        }
        if layout_box.background_layers.is_empty() {
            // 回退：测试/手工构造的 LayoutBox 只有首层字段。
            if let Some(gradient) = &layout_box.background_gradient {
                self.push_gradient_layer(
                    scene,
                    layout_box,
                    gradient,
                    &layout_box.background_size,
                    layout_box.background_repeat,
                    layout_box.background_position,
                    opacity,
                    effective_filter_str,
                );
            }
            if let Some(url) = &layout_box.background_image {
                self.push_background_layer(
                    scene,
                    layout_box,
                    url,
                    &layout_box.background_size,
                    layout_box.background_repeat,
                    layout_box.background_position,
                    opacity,
                    layout_box.filter.as_deref(),
                    effective_filter_str,
                );
            }
        } else {
            // CSS 背景层顺序：索引 0 在最上层，逆序绘制（底层先画）。
            for layer in layout_box.background_layers.iter().rev() {
                if let Some(gradient) = &layer.gradient {
                    self.push_gradient_layer(
                        scene,
                        layout_box,
                        gradient,
                        &layer.size,
                        layer.repeat,
                        layer.position,
                        opacity,
                        effective_filter_str,
                    );
                }
                if let Some(url) = &layer.image {
                    self.push_background_layer(
                        scene,
                        layout_box,
                        url,
                        &layer.size,
                        layer.repeat,
                        layer.position,
                        opacity,
                        layout_box.filter.as_deref(),
                        effective_filter_str,
                    );
                }
            }
        }
        if let Some(url) = &layout_box.image {
            let (image_mode, image_position) =
                object_fit_mode(layout_box.object_fit, layout_box.object_position.pair());
            let __t = scene_prof::now();
            self.push_image_layer(
                scene,
                layout_box,
                url,
                image_mode,
                image_position,
                opacity,
                layout_box.filter.as_deref(),
                effective_filter_str,
            );
            scene_prof::add(&scene_prof::IMAGE_NS, __t);
        }
        // `<canvas>` 动态内容：作为纹理层画在元素的内容盒内。
        if let Some((content, _, _, _)) = self.canvas_entries.get(&layout_box.node).copied() {
            let r = layout_box.content_rect;
            let rect = Rect::new(r.x, r.y, r.width, r.height);
            if !rect.is_empty() {
                scene.push(Layer {
                    rect,
                    content: LayerContent::Texture {
                        id: content,
                        alpha: Alpha::Premultiplied,
                        filtering: Filtering::Linear,
                    },
                    clip: None,
                    blend_mode: BlendMode::Normal,
                    transform: None,
                });
            }
        }
        if let Some(markup) = &layout_box.svg {
            let __t = scene_prof::now();
            self.push_svg_layer(scene, layout_box, markup, opacity);
            scene_prof::add(&scene_prof::SVG_NS, __t);
        }
        if layout_box.border.iter().any(|side| side.width > 0.5) {
            let __t = scene_prof::now();
            self.push_border_layer(scene, layout_box, opacity, effective_filter_str);
            scene_prof::add(&scene_prof::BORDER_NS, __t);
        }
        // 选区高亮（若存在）画在文本之前，避免遮住字形；caret 相位只影响下方竖线。
        if let Some(caret) = layout_box.caret
            && let Some(selection) = caret.selection
        {
            let rect = Rect::new(
                layout_box.rect.x + selection.x,
                layout_box.rect.y + selection.y,
                selection.width.max(0.0),
                selection.height.max(0.0),
            );
            if !rect.is_empty() {
                let base = filtered_color(selection.color, effective_filter_str);
                let premultiplied = base.to_premultiplied();
                let color = if opacity < 1.0 {
                    let channels = premultiplied.0;
                    Color::premultiplied([
                        channels[0] * opacity,
                        channels[1] * opacity,
                        channels[2] * opacity,
                        channels[3] * opacity,
                    ])
                } else {
                    premultiplied
                };
                scene.push(Layer::solid(rect, color));
            }
        }
        if !layout_box.text_lines.is_empty() {
            let __t = scene_prof::now();
            self.push_box_text_lines(scene, layout_box, text, opacity, effective_filter_str);
            scene_prof::add(&scene_prof::TEXT_NS, __t);
            if scene_prof::enabled() {
                scene_prof::TEXT_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        // 聚焦文本控件的插入光标：文本之后绘制 1px 竖条，颜色取 currentColor。
        if self.caret_visible
            && let Some(caret) = layout_box.caret
        {
            let rect = Rect::new(
                layout_box.rect.x + caret.x,
                layout_box.rect.y + caret.y,
                caret.width.max(0.0),
                caret.height.max(0.0),
            );
            if !rect.is_empty() {
                let base = filtered_color(caret.color, effective_filter_str);
                let premultiplied = base.to_premultiplied();
                let color = if opacity < 1.0 {
                    let channels = premultiplied.0;
                    Color::premultiplied([
                        channels[0] * opacity,
                        channels[1] * opacity,
                        channels[2] * opacity,
                        channels[3] * opacity,
                    ])
                } else {
                    premultiplied
                };
                scene.push(Layer::solid(rect, color));
            }
        }
        let own_overflow_clip = if layout_box.clips_overflow {
            Some(ClipRect {
                rect: Rect::new(
                    layout_box.rect.x,
                    layout_box.rect.y,
                    layout_box.rect.width,
                    layout_box.rect.height,
                ),
                corner_radii: layout_box.border_radius,
            })
        } else {
            None
        };
        // 子盒的子树缓存上下文裁剪（祖先 + clip-path + 本盒 overflow）。
        let child_clip = match (subtree_clip, own_overflow_clip) {
            (Some(ancestor), Some(own)) => Some(intersect_clip(ancestor, own)),
            (Some(ancestor), None) => Some(ancestor),
            (None, Some(own)) => Some(own),
            (None, None) => None,
        };
        let children_start = scene.layers.len();
        let child_ancestor_transform = ancestor_transform.or(layer_transform);
        for child in &layout_box.children {
            self.push_box(
                scene,
                child,
                text,
                opacity,
                effective_filter.as_ref(),
                child_clip,
                blend_mode,
                child_ancestor_transform,
                cache.as_deref_mut(),
            );
        }
        let children_end = scene.layers.len();
        // 本盒 `overflow` 裁剪只作用于子内容层（不含自身背景/文本/滚动条/outline）。
        if let Some(own) = own_overflow_clip {
            for layer in &mut scene.layers[children_start..children_end] {
                layer.clip = Some(match layer.clip {
                    Some(existing) => intersect_clip(existing, own),
                    None => own,
                });
            }
        }
        // 滚动条画在子内容之上：轨道 + 滑块（圆角，随容器 opacity）。
        if let Some(scrollbar) = layout_box.scrollbar {
            for (bar, color) in [
                (scrollbar.track, scrollbar.track_color),
                (scrollbar.thumb, scrollbar.thumb_color),
            ] {
                let rect = Rect::new(bar.x, bar.y, bar.width, bar.height);
                if rect.is_empty() {
                    continue;
                }
                let color = filtered_color(color, effective_filter_str);
                let radii = [scrollbar.radius; 4];
                if let Some(entry) =
                    self.rounded_rect_entry(bar.width, bar.height, radii, radii, color, opacity)
                {
                    scene.push(Layer {
                        rect,
                        content: LayerContent::Texture {
                            id: entry.content,
                            alpha: Alpha::Premultiplied,
                            filtering: Filtering::Linear,
                        },
                        clip: None,
                        blend_mode: BlendMode::Normal,
                        transform: None,
                    });
                }
            }
        }
        if let Some(outline) = &layout_box.outline {
            self.push_outline_layer(scene, layout_box, outline, opacity, effective_filter_str);
        }
        // clip-path 作用于本盒及其后代层；祖先裁剪由各自祖先盒应用。
        if let Some(own) = own_clip {
            for layer in &mut scene.layers[layer_start..] {
                layer.clip = Some(match layer.clip {
                    Some(existing) => intersect_clip(existing, own),
                    None => own,
                });
            }
        }
        if blend_mode != BlendMode::Normal {
            for layer in &mut scene.layers[layer_start..] {
                if layer.blend_mode == BlendMode::Normal {
                    layer.blend_mode = blend_mode;
                }
            }
        }
        if let Some(transform) = layer_transform {
            for layer in &mut scene.layers[layer_start..] {
                layer.transform = Some(transform);
            }
        }
        record_subtree_entry(
            &mut cache,
            context.as_ref(),
            layout_box.node,
            layer_start,
            scene.layers.len().saturating_sub(layer_start),
        );
    }
}
