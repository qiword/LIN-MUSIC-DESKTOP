//! 模糊图片、阴影、圆角与图像纹理缓存。

use super::*;

impl GlyphCache {
    /// 模糊图片贴图：按 `(url, 尺寸, 裁剪, opacity, filter, blur)` 缓存，
    /// 返回 `(pad, entry)`（贴图四周各扩 `pad` 像素）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn blurred_image_entry(
        &mut self,
        url: &str,
        dst_width: u32,
        dst_height: u32,
        crop: (f32, f32, f32, f32),
        opacity: f32,
        filter: Option<&str>,
        blur: f32,
    ) -> Option<(u32, ImageEntry)> {
        let pad = image::blur_padding(blur);
        with_key_buf(|key| {
            key_write!(
                key,
                "image-blur:{url}:{dst_width}x{dst_height}:{:08x},{:08x},{:08x},{:08x}:{:08x}:{:08x}:{}",
                key_q2(crop.0),
                key_q2(crop.1),
                key_q2(crop.2),
                key_q2(crop.3),
                key_q3(opacity),
                key_q2(blur),
                filter.unwrap_or("")
            );
            if let Some(cached) = self.image_cache_get(key).flatten() {
                return Some((pad, cached));
            }
            let pixels =
                self.build_image_pixels(url, dst_width, dst_height, crop, opacity, filter)?;
            let (blurred, width, height) =
                image::blur_premultiplied(&pixels, dst_width, dst_height, blur)?;
            let content = ContentId(self.next_id);
            self.next_id += 1;
            self.pending.push((
                content,
                GlyphImage {
                    width,
                    height,
                    pixels: blurred,
                },
            ));
            let entry = Some(ImageEntry::new(content, width, height));
            self.image_cache_insert(key.clone(), entry);
            entry.map(|entry| (pad, entry))
        })
    }

    pub(super) fn image_entry(
        &mut self,
        url: &str,
        dst_width: u32,
        dst_height: u32,
        crop: (f32, f32, f32, f32),
        opacity: f32,
        filter: Option<&str>,
    ) -> Option<ImageEntry> {
        with_key_buf(|key| {
            key_write!(
                key,
                "image:{url}:{dst_width}x{dst_height}:{:08x},{:08x},{:08x},{:08x}:{:08x}:{}",
                key_q2(crop.0),
                key_q2(crop.1),
                key_q2(crop.2),
                key_q2(crop.3),
                key_q3(opacity),
                filter.unwrap_or("")
            );
            if let Some(entry) = self.image_cache_get(key).flatten() {
                return Some(entry);
            }
            let entry = self.build_image_entry(url, dst_width, dst_height, crop, opacity, filter);
            self.image_cache_insert(key.clone(), entry);
            entry
        })
    }

    pub(super) fn build_image_entry(
        &mut self,
        url: &str,
        dst_width: u32,
        dst_height: u32,
        crop: (f32, f32, f32, f32),
        opacity: f32,
        filter: Option<&str>,
    ) -> Option<ImageEntry> {
        let pixels = self.build_image_pixels(url, dst_width, dst_height, crop, opacity, filter)?;
        let content = ContentId(self.next_id);
        self.next_id += 1;
        self.pending.push((
            content,
            GlyphImage {
                width: dst_width,
                height: dst_height,
                pixels,
            },
        ));
        Some(ImageEntry::new(content, dst_width, dst_height))
    }

    /// 解码、缩放并应用颜色类滤镜后的图像像素（预乘 RGBA8）。
    pub(super) fn build_image_pixels(
        &self,
        url: &str,
        dst_width: u32,
        dst_height: u32,
        crop: (f32, f32, f32, f32),
        opacity: f32,
        filter: Option<&str>,
    ) -> Option<Vec<u8>> {
        if dst_width == 0 || dst_height == 0 {
            return None;
        }
        // 视频帧：直接重采样已登记的原始像素（不走资产/解码）。
        if let Some(state) = self.video_frames.get(url) {
            if state.src_width == 0 || state.src_height == 0 {
                return None;
            }
            return Some(super::video::resample_video_frame(state, dst_width, dst_height, crop, opacity, filter));
        }
        let (bytes, path) = self.asset(url)?;
        let mut pixels = if image::path_is_svg(&path) {
            image::render_svg_data(bytes, dst_width, dst_height, opacity)?
        } else {
            let decoded = image::decode_bytes(&path, bytes)?;
            image::resample_premultiplied(&decoded, crop, dst_width, dst_height, opacity)
        };
        if let Some(filter) = filter {
            image::apply_css_color_filters(&mut pixels, filter);
        }
        Some(pixels)
    }

    /// 图片 `drop-shadow` 贴图：按 `(url, 尺寸, 裁剪, opacity, filter, 阴影参数)` 缓存。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn drop_shadow_entry(
        &mut self,
        url: &str,
        dst_width: u32,
        dst_height: u32,
        crop: (f32, f32, f32, f32),
        opacity: f32,
        filter: Option<&str>,
        shadow: &image::DropShadow,
    ) -> Option<(i32, i32, u32, u32, ImageEntry)> {
        let (origin_x, origin_y, tex_w, tex_h) = image::drop_shadow_geometry(
            dst_width,
            dst_height,
            shadow.offset_x,
            shadow.offset_y,
            shadow.blur,
        )?;
        let filter_text = filter.unwrap_or("");
        with_key_buf(|key| {
            key_write!(
                key,
                "dropshadow:{url}:{dst_width}x{dst_height}:{:08x},{:08x},{:08x},{:08x}:{:08x}:{filter_text}:{:08x},{:08x},{:08x}:{:02x}{:02x}{:02x}{:02x}",
                key_q2(crop.0),
                key_q2(crop.1),
                key_q2(crop.2),
                key_q2(crop.3),
                key_q3(opacity),
                key_q2(shadow.offset_x),
                key_q2(shadow.offset_y),
                key_q2(shadow.blur),
                shadow.color[0],
                shadow.color[1],
                shadow.color[2],
                shadow.color[3]
            );
            if let Some(cached) = self.image_cache_get(key).flatten() {
                return Some((origin_x, origin_y, tex_w, tex_h, cached));
            }
            let pixels =
                self.build_image_pixels(url, dst_width, dst_height, crop, opacity, filter)?;
            let shadow_pixels = image::drop_shadow_texture(
                &pixels,
                dst_width,
                dst_height,
                shadow.offset_x,
                shadow.offset_y,
                shadow.blur,
                shadow.color,
                opacity,
            )?;
            let content = ContentId(self.next_id);
            self.next_id += 1;
            self.pending.push((
                content,
                GlyphImage {
                    width: tex_w,
                    height: tex_h,
                    pixels: shadow_pixels,
                },
            ));
            let entry = Some(ImageEntry::new(content, tex_w, tex_h));
            self.image_cache_insert(key.clone(), entry);
            entry.map(|entry| (origin_x, origin_y, tex_w, tex_h, entry))
        })
    }

    pub(super) fn rounded_rect_entry(
        &mut self,
        width: f32,
        height: f32,
        radii: [f32; 4],
        radii_y: [f32; 4],
        color: Rgba,
        opacity: f32,
    ) -> Option<ImageEntry> {
        let w = width.round().max(0.0) as u32;
        let h = height.round().max(0.0) as u32;
        if w == 0 || h == 0 {
            return None;
        }
        let alpha = (f32::from(color.a) * opacity).round().clamp(0.0, 255.0) as u8;
        if alpha == 0 {
            return None;
        }
        with_key_buf(|key| {
            key_write!(
                key,
                "rounded:{w}x{h}:{:08x},{:08x},{:08x},{:08x}:{:08x},{:08x},{:08x},{:08x}:{:02x}{:02x}{:02x}{:02x}",
                key_q2(radii[0]),
                key_q2(radii[1]),
                key_q2(radii[2]),
                key_q2(radii[3]),
                key_q2(radii_y[0]),
                key_q2(radii_y[1]),
                key_q2(radii_y[2]),
                key_q2(radii_y[3]),
                color.r,
                color.g,
                color.b,
                alpha
            );
            if let Some(entry) = self.image_cache_get(key).flatten() {
                return Some(entry);
            }
            let pixels = image::rounded_rect_texture(
                w,
                h,
                radii,
                radii_y,
                [color.r, color.g, color.b, alpha],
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
        })
    }
}
