//! 文本行、文字装饰与字形纹理缓存。

use super::*;

impl GlyphCache {
    /// 推送一个盒的文字/装饰层：布局身份未变时复用模板层（滚动快路径只平移 rect）；
    /// 布局变化时重新查字形/装饰缓存。
    pub(super) fn push_box_text_lines(
        &mut self,
        scene: &mut Scene,
        layout_box: &LayoutBox,
        text: &mut TextEngine,
        opacity: f32,
        filter: Option<&str>,
    ) {
        if self.text_layer_identity.is_none() {
            self.push_text_lines(scene, layout_box, text, opacity, filter);
            return;
        }
        let origin = (layout_box.rect.x, layout_box.rect.y);
        let key = layout_box as *const LayoutBox as usize;
        if let Some(template) = self.text_layer_cache.get(&key) {
            for layer in template {
                let mut layer = *layer;
                layer.rect.0[0] += origin.0;
                layer.rect.0[1] += origin.1;
                scene.push(layer);
            }
            return;
        }
        let start = scene.layers.len();
        self.push_text_lines(scene, layout_box, text, opacity, filter);
        let template: Vec<Layer> = scene.layers[start..]
            .iter()
            .map(|layer| {
                let mut relative = *layer;
                relative.rect.0[0] -= origin.0;
                relative.rect.0[1] -= origin.1;
                relative
            })
            .collect();
        self.text_layer_cache.insert(key, template);
    }

    pub(super) fn push_text_lines(
        &mut self,
        scene: &mut Scene,
        layout_box: &LayoutBox,
        text: &mut TextEngine,
        opacity: f32,
        filter: Option<&str>,
    ) {
        for line in &layout_box.text_lines {
            if line.font.is_none() || line.glyphs.is_empty() {
                continue;
            }
            let line_box_top = layout_box.rect.y + line.top_offset;
            let base_color = filtered_color(line.color, filter);
            let color = if opacity < 1.0 {
                Rgba {
                    a: (f32::from(base_color.a) * opacity)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                    ..base_color
                }
            } else {
                base_color
            };
            let baseline_y = line_box_top + line.baseline;
            // HiDPI：字形按 `font_size * scale` 栅格化，坐标仍为 CSS 像素。
            let scale = self.scale.max(1.0);
            let device_font_size = line.font_size * scale;
            // 先画阴影（CSS 列表末尾先画），再画文字本身。
            for shadow in line.text_shadows.iter().rev() {
                let base_shadow = filtered_color(shadow.color, filter);
                let shadow_color = if opacity < 1.0 {
                    Rgba {
                        a: (f32::from(base_shadow.a) * opacity)
                            .round()
                            .clamp(0.0, 255.0) as u8,
                        ..base_shadow
                    }
                } else {
                    base_shadow
                };
                let mut pen_x = layout_box.rect.x + line.align_offset + line.indent_offset;
                for glyph in &line.glyphs {
                    let pen_origin_x = pen_x + glyph.x_offset + shadow.offset_x;
                    let (base_x_phys, variant_x) = quantize_subpixel_x(pen_origin_x * scale);
                    if let Some(entry) = self.glyph_entry(
                        text,
                        glyph.font,
                        glyph.glyph_id,
                        device_font_size,
                        shadow_color,
                        shadow.blur * scale,
                        variant_x,
                    ) && entry.width > 0
                        && entry.height > 0
                    {
                        let left = (base_x_phys + entry.left as f32) / scale;
                        let base_y_phys =
                            ((baseline_y - glyph.y_offset + shadow.offset_y) * scale).round();
                        let top = (base_y_phys - entry.top as f32) / scale;
                        let rect = Rect::new(
                            left,
                            top,
                            entry.width as f32 / scale,
                            entry.height as f32 / scale,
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
                    pen_x += glyph.x_advance;
                }
            }
            let mut pen_x = layout_box.rect.x + line.align_offset + line.indent_offset;
            for glyph in &line.glyphs {
                let pen_origin_x = pen_x + glyph.x_offset;
                let (base_x_phys, variant_x) = quantize_subpixel_x(pen_origin_x * scale);
                if let Some(entry) = self.glyph_entry(
                    text,
                    glyph.font,
                    glyph.glyph_id,
                    device_font_size,
                    color,
                    0.0,
                    variant_x,
                ) && entry.width > 0
                    && entry.height > 0
                {
                    let left = (base_x_phys + entry.left as f32) / scale;
                    let base_y_phys = ((baseline_y - glyph.y_offset) * scale).round();
                    let top = (base_y_phys - entry.top as f32) / scale;
                    let rect = Rect::new(
                        left,
                        top,
                        entry.width as f32 / scale,
                        entry.height as f32 / scale,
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
                pen_x += glyph.x_advance;
            }
            self.push_text_decorations(scene, layout_box, line, baseline_y, opacity, filter);
        }
    }

    /// 在文本行上绘制 `text-decoration`（下划线 / 删除线 / 上划线），
    /// 每条线按样式（solid / double / dotted / dashed / wavy）生成贴图层。
    pub(super) fn push_text_decorations(
        &mut self,
        scene: &mut Scene,
        layout_box: &LayoutBox,
        line: &TextLine,
        baseline_y: f32,
        opacity: f32,
        filter: Option<&str>,
    ) {
        if line.decorations.is_empty() || line.width <= 0.0 || opacity <= 0.0 {
            return;
        }
        let scale = self.scale.max(1.0);
        // 贴图按 DPR 放大，层 rect 仍为 CSS 像素。
        let tex_width = (line.width * scale).ceil().max(1.0) as u32;
        let width = line.width.ceil().max(1.0) as u32;
        let font_size = line.font_size.max(1.0);
        for decoration in &line.decorations {
            let base_color = filtered_color(decoration.color, filter);
            let color = if opacity < 1.0 {
                Rgba {
                    a: (f32::from(base_color.a) * opacity)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                    ..base_color
                }
            } else {
                base_color
            };
            if color.a == 0 {
                continue;
            }
            let thickness = decoration
                .thickness
                .unwrap_or_else(|| (font_size * 0.06).max(1.0))
                .max(0.5);
            let height_px = image::text_decoration_height(thickness, decoration.style)
                .ceil()
                .max(1.0) as u32;
            let tex_thickness = thickness * scale;
            let tex_height = (height_px as f32 * scale).ceil().max(1.0) as u32;
            let underline_offset = decoration
                .underline_offset
                .unwrap_or_else(|| (font_size * 0.12).max(1.0));
            let placements = [
                (
                    decoration.lines.underline,
                    baseline_y + underline_offset + thickness * 0.5,
                ),
                (decoration.lines.line_through, baseline_y - font_size * 0.3),
                (decoration.lines.overline, baseline_y - font_size * 0.8),
            ];
            for (enabled, center_y) in placements {
                if !enabled {
                    continue;
                }
                let entry = with_key_buf(|key| {
                    key_write!(
                        key,
                        "text-decoration:{tex_width}x{tex_height}:{:08x}:{:?}:{:02x}{:02x}{:02x}{:02x}",
                        key_q2(tex_thickness),
                        decoration.style,
                        color.r,
                        color.g,
                        color.b,
                        color.a
                    );
                    if let Some(cached) = self.image_cache_get(key).flatten() {
                        return Some(cached);
                    }
                    let pixels = image::text_decoration_texture(
                        tex_width,
                        tex_height,
                        tex_thickness,
                        decoration.style,
                        [color.r, color.g, color.b, color.a],
                        1.0,
                    );
                    let content = ContentId(self.next_id);
                    self.next_id += 1;
                    self.pending.push((
                        content,
                        GlyphImage {
                            width: tex_width,
                            height: tex_height,
                            pixels,
                        },
                    ));
                    let entry = Some(ImageEntry::new(content, tex_width, tex_height));
                    self.image_cache_insert(key.clone(), entry);
                    entry
                });
                if let Some(entry) = entry {
                    let rect = Rect::new(
                        layout_box.rect.x + line.align_offset + line.indent_offset,
                        center_y - height_px as f32 * 0.5,
                        width as f32,
                        height_px as f32,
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
    }

    /// 取（或光栅化并缓存）一个字形。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn glyph_entry(
        &mut self,
        text: &mut TextEngine,
        font: FontId,
        glyph_id: u16,
        font_size: f32,
        color: Rgba,
        blur: f32,
        subpixel_x: u8,
    ) -> Option<GlyphEntry> {
        let key = GlyphKey {
            font,
            glyph_id,
            font_size_bits: font_size.to_bits(),
            color: [color.r, color.g, color.b, color.a],
            blur_bits: if blur > 0.5 { blur.to_bits() } else { 0 },
            subpixel_x,
        };
        if let Some(entry) = self.glyph_cache_get(&key) {
            return entry;
        }
        let subpixel_offset_x = f32::from(subpixel_x) / SUBPIXEL_VARIANTS_X as f32;
        let entry = match text.rasterize_glyph_at(font, glyph_id, font_size, subpixel_offset_x, 0.0)
        {
            Some(bitmap) if bitmap.width > 0 && bitmap.height > 0 => {
                let content = ContentId(self.next_id);
                self.next_id += 1;
                let (image, left, top) = if blur > 0.5 {
                    blur_glyph_bitmap(&bitmap, color, blur)
                } else {
                    (colorize_bitmap(&bitmap, color), bitmap.left, bitmap.top)
                };
                let width = image.width;
                let height = image.height;
                self.pending.push((content, image));
                Some(GlyphEntry {
                    content,
                    left,
                    top,
                    width,
                    height,
                    bytes: ImageEntry::pixel_bytes(width, height),
                })
            }
            _ => None,
        };
        self.glyph_cache_insert(key, entry);
        entry
    }
}
