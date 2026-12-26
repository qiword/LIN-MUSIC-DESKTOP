//! 边框、outline、阴影与渐变图层。

use super::*;

impl GlyphCache {
    /// 边框环贴图；`outline` 在边框盒外按 `outline-offset + width` 绘制。
    pub(super) fn push_outline_layer(
        &mut self,
        scene: &mut Scene,
        layout_box: &LayoutBox,
        outline: &Outline,
        opacity: f32,
        filter: Option<&str>,
    ) {
        let width = outline.width;
        if width <= 0.5 || opacity <= 0.0 {
            return;
        }
        let grow = outline.offset + width;
        let rect = Rect::new(
            layout_box.rect.x - grow,
            layout_box.rect.y - grow,
            layout_box.rect.width + grow * 2.0,
            layout_box.rect.height + grow * 2.0,
        );
        if rect.is_empty() {
            return;
        }
        let w = rect.0[2].round().max(1.0) as u32;
        let h = rect.0[3].round().max(1.0) as u32;
        let radii = layout_box.border_radius.map(|radius| radius + grow);
        let radii_y = layout_box.border_radius_y.map(|radius| radius + grow);
        let widths = [width; 4];
        let color = filtered_color(outline.color, filter);
        let colors = [[color.r, color.g, color.b, color.a]; 4];
        let styles = [outline.style; 4];
        let entry = with_key_buf(|key| {
            key_write!(
                key,
                "outline:{w}x{h}:{:08x},{:08x},{:08x},{:08x}:{:08x},{:08x},{:08x},{:08x}:{:08x}:{:02x}{:02x}{:02x}{:02x}:{:08x}:{styles:?}",
                key_q2(radii[0]),
                key_q2(radii[1]),
                key_q2(radii[2]),
                key_q2(radii[3]),
                key_q2(radii_y[0]),
                key_q2(radii_y[1]),
                key_q2(radii_y[2]),
                key_q2(radii_y[3]),
                key_q2(width),
                color.r,
                color.g,
                color.b,
                color.a,
                key_q3(opacity)
            );
            if let Some(cached) = self.image_cache_get(key).flatten() {
                return Some(cached);
            }
            let pixels =
                image::border_texture(w, h, radii, radii_y, widths, colors, styles, opacity);
            let content = ContentId(self.next_id);
            self.next_id += 1;
            self.pending.push((
                content,
                GlyphImage {
                    width: w,
                    height: h,
                    pixels,
                },
            ));
            let entry = Some(ImageEntry::new(content, w, h));
            self.image_cache_insert(key.clone(), entry);
            entry
        });
        if let Some(entry) = entry {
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

    pub(super) fn push_border_layer(
        &mut self,
        scene: &mut Scene,
        layout_box: &LayoutBox,
        opacity: f32,
        filter: Option<&str>,
    ) {
        let rect = Rect::new(
            layout_box.rect.x,
            layout_box.rect.y,
            layout_box.rect.width,
            layout_box.rect.height,
        );
        if rect.is_empty() || opacity <= 0.0 {
            return;
        }
        let w = rect.0[2].round().max(1.0) as u32;
        let h = rect.0[3].round().max(1.0) as u32;
        let sides = &layout_box.border;
        let widths = [
            sides[0].width,
            sides[1].width,
            sides[2].width,
            sides[3].width,
        ];
        let colors = sides.map(|side| {
            let color = filtered_color(side.color, filter);
            [color.r, color.g, color.b, color.a]
        });
        let styles = sides.map(|side| side.style);
        let entry = with_key_buf(|key| {
            key_write!(
                key,
                "border:{w}x{h}:{:08x},{:08x},{:08x},{:08x}:{:08x},{:08x},{:08x},{:08x}:{:08x},{:08x},{:08x},{:08x}:{:02x}{:02x}{:02x}{:02x},{:02x}{:02x}{:02x}{:02x},{:02x}{:02x}{:02x}{:02x},{:02x}{:02x}{:02x}{:02x}:{:08x}:{styles:?}",
                key_q2(layout_box.border_radius[0]),
                key_q2(layout_box.border_radius[1]),
                key_q2(layout_box.border_radius[2]),
                key_q2(layout_box.border_radius[3]),
                key_q2(layout_box.border_radius_y[0]),
                key_q2(layout_box.border_radius_y[1]),
                key_q2(layout_box.border_radius_y[2]),
                key_q2(layout_box.border_radius_y[3]),
                key_q2(widths[0]),
                key_q2(widths[1]),
                key_q2(widths[2]),
                key_q2(widths[3]),
                colors[0][0],
                colors[0][1],
                colors[0][2],
                colors[0][3],
                colors[1][0],
                colors[1][1],
                colors[1][2],
                colors[1][3],
                colors[2][0],
                colors[2][1],
                colors[2][2],
                colors[2][3],
                colors[3][0],
                colors[3][1],
                colors[3][2],
                colors[3][3],
                key_q3(opacity)
            );
            if let Some(cached) = self.image_cache_get(key).flatten() {
                return Some(cached);
            }
            let pixels = image::border_texture(
                w,
                h,
                layout_box.border_radius,
                layout_box.border_radius_y,
                widths,
                colors,
                styles,
                opacity,
            );
            let content = ContentId(self.next_id);
            self.next_id += 1;
            self.pending.push((
                content,
                GlyphImage {
                    width: w,
                    height: h,
                    pixels,
                },
            ));
            let entry = Some(ImageEntry::new(content, w, h));
            self.image_cache_insert(key.clone(), entry);
            entry
        });
        if let Some(entry) = entry {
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

    /// 外阴影：按 CSS 顺序（列表末尾先画）生成并缓存阴影贴图；`inset` 暂不绘制。
    pub(super) fn push_shadow_layers(
        &mut self,
        scene: &mut Scene,
        layout_box: &LayoutBox,
        opacity: f32,
        filter: Option<&str>,
    ) {
        let width = layout_box.rect.width;
        let height = layout_box.rect.height;
        let radii = layout_box.border_radius;
        let radii_y = layout_box.border_radius_y;
        for shadow in layout_box.box_shadows.iter().rev() {
            let color = {
                let shaded = filtered_color(shadow.color, filter);
                [shaded.r, shaded.g, shaded.b, shaded.a]
            };
            if shadow.inset {
                let w = width.round().max(1.0) as u32;
                let h = height.round().max(1.0) as u32;
                let entry = with_key_buf(|key| {
                    key_write!(
                        key,
                        "inset-shadow:{:08x}x{:08x}:{:08x},{:08x},{:08x},{:08x}:{:08x},{:08x},{:08x},{:08x}:{:08x},{:08x},{:08x},{:08x}:{:02x}{:02x}{:02x}{:02x}:{:08x}",
                        key_q2(width),
                        key_q2(height),
                        key_q2(radii[0]),
                        key_q2(radii[1]),
                        key_q2(radii[2]),
                        key_q2(radii[3]),
                        key_q2(radii_y[0]),
                        key_q2(radii_y[1]),
                        key_q2(radii_y[2]),
                        key_q2(radii_y[3]),
                        key_q2(shadow.offset_x),
                        key_q2(shadow.offset_y),
                        key_q2(shadow.blur),
                        key_q2(shadow.spread),
                        color[0],
                        color[1],
                        color[2],
                        color[3],
                        key_q3(opacity)
                    );
                    if let Some(cached) = self.image_cache_get(key).flatten() {
                        return Some(cached);
                    }
                    let entry = image::inset_shadow_texture(
                        width,
                        height,
                        radii,
                        radii_y,
                        shadow.offset_x,
                        shadow.offset_y,
                        shadow.blur,
                        shadow.spread,
                        color,
                        opacity,
                    )
                    .map(|pixels| {
                        let content = ContentId(self.next_id);
                        self.next_id += 1;
                        self.pending.push((
                            content,
                            GlyphImage {
                                width: w,
                                height: h,
                                pixels,
                            },
                        ));
                        ImageEntry::new(content, w, h)
                    });
                    self.image_cache_insert(key.clone(), entry);
                    entry
                });
                if let Some(entry) = entry {
                    let rect = Rect::new(layout_box.rect.x, layout_box.rect.y, w as f32, h as f32);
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
                continue;
            }
            let Some((origin_x, origin_y, tex_w, tex_h)) = image::shadow_geometry(
                width,
                height,
                shadow.offset_x,
                shadow.offset_y,
                shadow.blur,
                shadow.spread,
            ) else {
                continue;
            };
            let entry = with_key_buf(|key| {
                key_write!(
                    key,
                    "shadow:{:08x}x{:08x}:{:08x},{:08x},{:08x},{:08x}:{:08x},{:08x},{:08x},{:08x}:{:08x},{:08x},{:08x},{:08x}:{:02x}{:02x}{:02x}{:02x}:{:08x}",
                    key_q2(width),
                    key_q2(height),
                    key_q2(radii[0]),
                    key_q2(radii[1]),
                    key_q2(radii[2]),
                    key_q2(radii[3]),
                    key_q2(radii_y[0]),
                    key_q2(radii_y[1]),
                    key_q2(radii_y[2]),
                    key_q2(radii_y[3]),
                    key_q2(shadow.offset_x),
                    key_q2(shadow.offset_y),
                    key_q2(shadow.blur),
                    key_q2(shadow.spread),
                    color[0],
                    color[1],
                    color[2],
                    color[3],
                    key_q3(opacity)
                );
                if let Some(cached) = self.image_cache_get(key).flatten() {
                    return Some(cached);
                }
                let entry = image::shadow_texture(
                    width,
                    height,
                    radii,
                    radii_y,
                    shadow.offset_x,
                    shadow.offset_y,
                    shadow.blur,
                    shadow.spread,
                    color,
                    opacity,
                )
                .map(|(_, _, tex_w, tex_h, pixels)| {
                    let content = ContentId(self.next_id);
                    self.next_id += 1;
                    self.pending.push((
                        content,
                        GlyphImage {
                            width: tex_w,
                            height: tex_h,
                            pixels,
                        },
                    ));
                    ImageEntry::new(content, tex_w, tex_h)
                });
                self.image_cache_insert(key.clone(), entry);
                entry
            });
            if let Some(entry) = entry {
                let rect = Rect::new(
                    layout_box.rect.x + origin_x as f32,
                    layout_box.rect.y + origin_y as f32,
                    tex_w as f32,
                    tex_h as f32,
                );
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

    /// 渐变背景：生成（并缓存）带圆角裁剪的渐变贴图，作为纹理层发射。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_gradient_layer(
        &mut self,
        scene: &mut Scene,
        layout_box: &LayoutBox,
        gradient_text: &str,
        size: &BackgroundSize,
        repeat: BackgroundRepeat,
        position: (BackgroundPosition, BackgroundPosition),
        opacity: f32,
        filter: Option<&str>,
    ) {
        let rect = Rect::new(
            layout_box.rect.x,
            layout_box.rect.y,
            layout_box.rect.width,
            layout_box.rect.height,
        );
        if rect.is_empty() || opacity <= 0.0 {
            return;
        }
        let w = rect.0[2].round().max(1.0) as u32;
        let h = rect.0[3].round().max(1.0) as u32;
        let Some(tile) =
            image::gradient_tile_geometry(rect.0[2], rect.0[3], size, repeat, position)
        else {
            return;
        };
        let entry = with_key_buf(|key| {
            key_write!(
                key,
                "gradient:{w}x{h}:tile={:08x}x{:08x}@{:08x},{:08x}:repeat={:?},{:?}:{:08x},{:08x},{:08x},{:08x}:{:08x},{:08x},{:08x},{:08x}:{:08x}:{gradient_text}:{}",
                key_q2(tile.width),
                key_q2(tile.height),
                key_q2(tile.x),
                key_q2(tile.y),
                repeat.horizontal,
                repeat.vertical,
                key_q2(layout_box.border_radius[0]),
                key_q2(layout_box.border_radius[1]),
                key_q2(layout_box.border_radius[2]),
                key_q2(layout_box.border_radius[3]),
                key_q2(layout_box.border_radius_y[0]),
                key_q2(layout_box.border_radius_y[1]),
                key_q2(layout_box.border_radius_y[2]),
                key_q2(layout_box.border_radius_y[3]),
                key_q3(opacity),
                filter.unwrap_or("")
            );
            if let Some(cached) = self.image_cache_get(key).flatten() {
                return Some(cached);
            }
            let entry = image::parse_gradient(gradient_text).map(|gradient| {
                let mut pixels = image::tiled_gradient_texture(
                    w,
                    h,
                    layout_box.border_radius,
                    layout_box.border_radius_y,
                    tile,
                    repeat,
                    &gradient,
                    opacity,
                );
                if let Some(filter) = filter {
                    image::apply_css_color_filters(&mut pixels, filter);
                }
                let content = ContentId(self.next_id);
                self.next_id += 1;
                self.pending.push((
                    content,
                    GlyphImage {
                        width: w,
                        height: h,
                        pixels,
                    },
                ));
                ImageEntry::new(content, w, h)
            });
            self.image_cache_insert(key.clone(), entry);
            entry
        });
        if let Some(entry) = entry {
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
