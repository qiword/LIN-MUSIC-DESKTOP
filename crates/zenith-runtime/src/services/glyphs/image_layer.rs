//! 图片、背景图、背景层与图像存储。

use super::*;

impl GlyphCache {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_image_layer(
        &mut self,
        scene: &mut Scene,
        layout_box: &LayoutBox,
        url: &str,
        mode: FitMode,
        position: (BackgroundPosition, BackgroundPosition),
        opacity: f32,
        filter: Option<&str>,
        color_filter: Option<&str>,
    ) {
        let box_rect = layout_box.rect;
        if box_rect.width <= 0.0 || box_rect.height <= 0.0 || opacity <= 0.0 {
            return;
        }
        let Some((source_width, source_height)) = self.source_size(url) else {
            return;
        };
        let Some(fit) = image::fit_image(
            source_width as f32,
            source_height as f32,
            box_rect.width,
            box_rect.height,
            mode,
            position,
        ) else {
            return;
        };
        let dst_width = fit.width.round().max(1.0) as u32;
        let dst_height = fit.height.round().max(1.0) as u32;
        let blur = filter.and_then(image::parse_filter_blur);
        let rect = Rect::new(
            box_rect.x + fit.x,
            box_rect.y + fit.y,
            fit.width,
            fit.height,
        );
        // `filter: drop-shadow(...)`：先在图像下方发射轮廓阴影层（列表末尾先画）。
        let shadows = filter.map(image::parse_drop_shadows).unwrap_or_default();
        for shadow in shadows.iter().rev() {
            if let Some((origin_x, origin_y, tex_w, tex_h, shadow_entry)) = self.drop_shadow_entry(
                url,
                dst_width,
                dst_height,
                fit.crop,
                opacity,
                color_filter,
                shadow,
            ) {
                let shadow_rect = Rect::new(
                    rect.0[0] + origin_x as f32,
                    rect.0[1] + origin_y as f32,
                    tex_w as f32,
                    tex_h as f32,
                );
                scene.push(Layer {
                    rect: shadow_rect,
                    content: LayerContent::Texture {
                        id: shadow_entry.content,
                        alpha: Alpha::Premultiplied,
                        filtering: Filtering::Linear,
                    },
                    clip: None,
                    blend_mode: BlendMode::Normal,
                    transform: None,
                });
            }
        }
        // `filter: blur(...)`：贴图向四周扩 `pad` 像素，层 rect 同步外扩。
        // 视频层走稳定纹理槽（同一 ContentId 跳帧复用，不重复分配纹理）。
        let (layer_rect, entry) = if self.has_video_frame(url) {
            match self.video_entry(url, dst_width, dst_height, fit.crop, opacity, color_filter) {
                Some(entry) => (rect, entry),
                None => return,
            }
        } else if let Some(blur) = blur {
            let Some((pad, entry)) = self.blurred_image_entry(
                url,
                dst_width,
                dst_height,
                fit.crop,
                opacity,
                color_filter,
                blur,
            ) else {
                return;
            };
            (
                Rect::new(
                    rect.0[0] - pad as f32,
                    rect.0[1] - pad as f32,
                    rect.0[2] + pad as f32 * 2.0,
                    rect.0[3] + pad as f32 * 2.0,
                ),
                entry,
            )
        } else {
            let Some(entry) =
                self.image_entry(url, dst_width, dst_height, fit.crop, opacity, color_filter)
            else {
                return;
            };
            (rect, entry)
        };
        scene.push(Layer {
            rect: layer_rect,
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

    /// 背景图层入口：`cover` 或 `contain + no-repeat` 走单图路径，其余走瓦片合成。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_background_layer(
        &mut self,
        scene: &mut Scene,
        layout_box: &LayoutBox,
        url: &str,
        size: &BackgroundSize,
        repeat: BackgroundRepeat,
        position: (BackgroundPosition, BackgroundPosition),
        opacity: f32,
        filter: Option<&str>,
        color_filter: Option<&str>,
    ) {
        let legacy = matches!(size, BackgroundSize::Cover)
            || (matches!(size, BackgroundSize::Contain) && !repeat.repeats_any());
        if legacy {
            self.push_image_layer(
                scene,
                layout_box,
                url,
                fit_mode(size),
                position,
                opacity,
                filter,
                color_filter,
            );
        } else {
            self.push_background_image_layer(
                scene,
                layout_box,
                url,
                size,
                repeat,
                position,
                opacity,
                filter,
                color_filter,
            );
        }
    }

    /// 背景图瓦片路径：按 size/position/repeat 生成单块或平铺贴图。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_background_image_layer(
        &mut self,
        scene: &mut Scene,
        layout_box: &LayoutBox,
        url: &str,
        size: &BackgroundSize,
        repeat: BackgroundRepeat,
        position: (BackgroundPosition, BackgroundPosition),
        opacity: f32,
        filter: Option<&str>,
        color_filter: Option<&str>,
    ) {
        let box_rect = layout_box.rect;
        if box_rect.width <= 0.0 || box_rect.height <= 0.0 || opacity <= 0.0 {
            return;
        }
        let Some((source_width, source_height)) = self.source_size(url) else {
            return;
        };
        let Some(tile) = image::background_tile_geometry(
            source_width as f32,
            source_height as f32,
            box_rect.width,
            box_rect.height,
            size,
            repeat,
            position,
        ) else {
            return;
        };
        let repeated = repeat.repeats_any();
        let (base_rect, out_width, out_height) = if repeated {
            let width = box_rect.width.round().max(1.0) as u32;
            let height = box_rect.height.round().max(1.0) as u32;
            (
                Rect::new(box_rect.x, box_rect.y, box_rect.width, box_rect.height),
                width,
                height,
            )
        } else {
            let width = tile.width.round().max(1.0) as u32;
            let height = tile.height.round().max(1.0) as u32;
            (
                Rect::new(
                    box_rect.x + tile.x,
                    box_rect.y + tile.y,
                    tile.width,
                    tile.height,
                ),
                width,
                height,
            )
        };
        let tile_width = tile.width.round().max(1.0) as u32;
        let tile_height = tile.height.round().max(1.0) as u32;
        let filter_text = filter.unwrap_or("");
        let color_filter_text = color_filter.unwrap_or("");
        let geometry_key = with_key_buf(|key| {
            key_write!(
                key,
                "bg:{url}:{out_width}x{out_height}:tile={tile_width}x{tile_height}:pos={:08x},{:08x}:repeat={:?},{:?}:op={:08x}:flt={filter_text}:cf={color_filter_text}",
                key_q2(tile.x),
                key_q2(tile.y),
                repeat.horizontal,
                repeat.vertical,
                key_q3(opacity)
            );
            key.clone()
        });
        let blur = filter.and_then(image::parse_filter_blur);
        let final_key = match blur {
            Some(blur) => with_key_buf(|key| {
                key_write!(key, "{geometry_key}:blur={:08x}", key_q2(blur));
                key.clone()
            }),
            None => geometry_key.clone(),
        };
        let shadows = filter.map(image::parse_drop_shadows).unwrap_or_default();
        let shadow_keys: Vec<String> = shadows
            .iter()
            .enumerate()
            .map(|(index, shadow)| {
                with_key_buf(|key| {
                    key_write!(
                        key,
                        "{geometry_key}:drop:{index}:{:08x},{:08x},{:08x}:{:02x}{:02x}{:02x}{:02x}",
                        key_q2(shadow.offset_x),
                        key_q2(shadow.offset_y),
                        key_q2(shadow.blur),
                        shadow.color[0],
                        shadow.color[1],
                        shadow.color[2],
                        shadow.color[3]
                    );
                    key.clone()
                })
            })
            .collect();
        let needs_pixels = !self.image_entries.contains(&final_key)
            || shadow_keys
                .iter()
                .any(|key| !self.image_entries.contains(key));
        if needs_pixels {
            let Some(tile_pixels) = self.build_image_pixels(
                url,
                tile_width,
                tile_height,
                (0.0, 0.0, source_width as f32, source_height as f32),
                opacity,
                color_filter,
            ) else {
                return;
            };
            let base_pixels = if repeated {
                let Some(tiled) = image::tile_texture(
                    &tile_pixels,
                    tile_width,
                    tile_height,
                    out_width,
                    out_height,
                    tile.x,
                    tile.y,
                    repeat,
                ) else {
                    return;
                };
                tiled
            } else {
                tile_pixels
            };
            for (shadow, key) in shadows.iter().zip(shadow_keys.iter()) {
                if self.image_entries.contains(key) {
                    continue;
                }
                let Some(geometry) = image::drop_shadow_geometry(
                    out_width,
                    out_height,
                    shadow.offset_x,
                    shadow.offset_y,
                    shadow.blur,
                ) else {
                    continue;
                };
                let Some(pixels) = image::drop_shadow_texture(
                    &base_pixels,
                    out_width,
                    out_height,
                    shadow.offset_x,
                    shadow.offset_y,
                    shadow.blur,
                    shadow.color,
                    opacity,
                ) else {
                    continue;
                };
                self.store_image(key.clone(), geometry.2, geometry.3, pixels);
            }
            if !self.image_entries.contains(&final_key) {
                if let Some(blur) = blur {
                    let Some((pixels, width, height)) =
                        image::blur_premultiplied(&base_pixels, out_width, out_height, blur)
                    else {
                        return;
                    };
                    self.store_image(final_key.clone(), width, height, pixels);
                } else {
                    self.store_image(final_key.clone(), out_width, out_height, base_pixels);
                }
            }
        }
        for (shadow, key) in shadows.iter().zip(shadow_keys.iter()) {
            let Some(entry) = self.image_cache_get(key).flatten() else {
                continue;
            };
            let Some((origin_x, origin_y, tex_width, tex_height)) = image::drop_shadow_geometry(
                out_width,
                out_height,
                shadow.offset_x,
                shadow.offset_y,
                shadow.blur,
            ) else {
                continue;
            };
            scene.push(Layer {
                rect: Rect::new(
                    base_rect.0[0] + origin_x as f32,
                    base_rect.0[1] + origin_y as f32,
                    tex_width as f32,
                    tex_height as f32,
                ),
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
        let Some(entry) = self.image_cache_get(&final_key).flatten() else {
            return;
        };
        let layer_rect = match blur {
            Some(blur) => {
                let pad = image::blur_padding(blur) as f32;
                Rect::new(
                    base_rect.0[0] - pad,
                    base_rect.0[1] - pad,
                    base_rect.0[2] + pad * 2.0,
                    base_rect.0[3] + pad * 2.0,
                )
            }
            None => base_rect,
        };
        scene.push(Layer {
            rect: layer_rect,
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

    /// 把像素数据登记为缓存图像（已存在则直接复用）。
    pub(super) fn store_image(
        &mut self,
        key: String,
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    ) -> Option<ImageEntry> {
        if let Some(cached) = self.image_cache_get(&key).flatten() {
            return Some(cached);
        }
        let content = ContentId(self.next_id);
        self.next_id += 1;
        self.pending.push((
            content,
            GlyphImage {
                width,
                height,
                pixels,
            },
        ));
        let entry = Some(ImageEntry::new(content, width, height));
        self.image_cache_insert(key, entry);
        entry
    }
}
