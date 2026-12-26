//! 视频帧（`video://` URL）：宿主推送原始 PREMULTIPLIED RGBA8 帧，经稳定纹理槽进 Scene。
//!
//! - 首帧：只入表，返回 [`VideoFrameUpdate::NeedsScene`]，等下一次建 Scene 时由
//!   [`GlyphCache::video_entry`] 建立稳定 `ContentId` 与纹理槽；
//! - 后续帧：直接把新帧重采样成槽尺寸并推入 `pending`（复用同一 `ContentId`），
//!   宿主覆盖纹理后重合成同一 Scene（不重排布局、不重建 Scene）。
//!
//! 条目超过上限时按 `last_used` 淘汰最旧的 `video://` 源，并回收其待上传纹理与
//! 纹理槽，避免切换视频/分P 后整帧像素缓冲无限滞留。

use super::*;
use std::time::Instant;

/// 同时保留的视频帧源数量上限（每源一帧 RGBA8 原始像素 + 至多一张重采样贴图）。
const VIDEO_FRAME_LIMIT: usize = 4;

/// 把视频帧按槽参数重采样为预乘 RGBA8 贴图像素（可选颜色滤镜）。
pub(super) fn resample_video_frame(
    state: &VideoFrameState,
    dst_width: u32,
    dst_height: u32,
    crop: (f32, f32, f32, f32),
    opacity: f32,
    filter: Option<&str>,
) -> Vec<u8> {
    // 直接借用 state 里的像素切片采样，避免每帧克隆整张源图。
    let mut pixels = image::resample_premultiplied_pixels(
        state.src_width,
        state.src_height,
        &state.pixels,
        crop,
        dst_width,
        dst_height,
        opacity,
    );
    if let Some(filter) = filter {
        image::apply_css_color_filters(&mut pixels, filter);
    }
    pixels
}

impl GlyphCache {
    /// 推入一张待上传的纹理；同一 `ContentId` 已有未取走条目时直接覆盖，避免排队积压。
    fn push_video_pending(&mut self, content: ContentId, image: GlyphImage) {
        if let Some(existing) = self.pending.iter_mut().find(|(cid, _)| *cid == content) {
            existing.1 = image;
            return;
        }
        self.pending.push((content, image));
    }

    /// 条目达到上限时淘汰最久未更新的视频帧源，释放其像素缓冲与待上传纹理。
    fn evict_old_video_frames(&mut self) {
        while self.video_frames.len() >= VIDEO_FRAME_LIMIT {
            let Some(oldest) = self
                .video_frames
                .iter()
                .min_by_key(|(_, state)| state.last_used)
                .map(|(url, _)| url.clone())
            else {
                break;
            };
            let Some(old) = self.video_frames.remove(&oldest) else {
                break;
            };
            if let Some(slot) = old.slot {
                self.pending.retain(|(cid, _)| *cid != slot.content);
                self.retired.push(slot.content);
            }
        }
    }

    /// 登记一帧宿主解码的视频帧（预乘 RGBA8）。
    ///
    /// 像素长度不足、宽高为 0 时忽略；像素多于 `width * height * 4` 时截断。
    pub fn register_video_frame(
        &mut self,
        url: &str,
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    ) -> VideoFrameUpdate {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4));
        let Some(expected) = expected else {
            return VideoFrameUpdate::Ignored;
        };
        if width == 0 || height == 0 || pixels.len() < expected {
            return VideoFrameUpdate::Ignored;
        }
        let mut pixels = pixels;
        pixels.truncate(expected);
        if !self.video_frames.contains_key(url) {
            self.evict_old_video_frames();
            self.video_frames.insert(
                url.to_owned(),
                VideoFrameState {
                    src_width: width,
                    src_height: height,
                    pixels,
                    slot: None,
                    last_used: Instant::now(),
                },
            );
            self.invalidate_subtree_cache();
            return VideoFrameUpdate::NeedsScene;
        }
        // 更新源帧并（若已有稳定纹理槽）按槽参数重采样进 pending。
        let update = {
            let Some(state) = self.video_frames.get_mut(url) else {
                return VideoFrameUpdate::Ignored;
            };
            state.src_width = width;
            state.src_height = height;
            state.pixels = pixels;
            state.last_used = Instant::now();
            match state.slot.as_ref() {
                Some(slot) => {
                    // 只借用槽与像素做重采样，避免 clone `VideoSlot`（含 filter String）。
                    let resampled = resample_video_frame(
                        state,
                        slot.tex_width,
                        slot.tex_height,
                        slot.crop,
                        slot.opacity,
                        slot.filter.as_deref(),
                    );
                    Some((slot.content, slot.tex_width, slot.tex_height, resampled))
                }
                None => None,
            }
        };
        if let Some((content, tex_width, tex_height, resampled)) = update {
            self.push_video_pending(
                content,
                GlyphImage {
                    width: tex_width,
                    height: tex_height,
                    pixels: resampled,
                },
            );
            VideoFrameUpdate::TextureUpdated
        } else {
            self.invalidate_subtree_cache();
            VideoFrameUpdate::NeedsScene
        }
    }

    /// 是否有该 URL 的视频帧登记。
    pub(super) fn has_video_frame(&self, url: &str) -> bool {
        self.video_frames.contains_key(url)
    }

    /// 视频帧源尺寸（未登记返回 `None`）。
    pub(super) fn video_frame_size(&self, url: &str) -> Option<(u32, u32)> {
        self.video_frames
            .get(url)
            .map(|state| (state.src_width, state.src_height))
    }

    /// 为视频层取/建稳定纹理槽；返回 [`ImageEntry`]（`ContentId` 跨帧稳定）。
    ///
    /// 槽的尺寸/裁剪/透明度/滤镜与上次一致时不重采样（帧已由 `register_video_frame`
    /// 推进 `pending`）；变化时按当前参数重采样并推入 `pending`。
    pub(super) fn video_entry(
        &mut self,
        url: &str,
        dst_width: u32,
        dst_height: u32,
        crop: (f32, f32, f32, f32),
        opacity: f32,
        filter: Option<&str>,
    ) -> Option<ImageEntry> {
        // 先判断是否可直接复用已有纹理槽，并顺带刷新使用时间。
        {
            let state = self.video_frames.get_mut(url)?;
            if dst_width == 0 || dst_height == 0 || state.src_width == 0 || state.src_height == 0 {
                return None;
            }
            state.last_used = Instant::now();
            if let Some(slot) = state.slot.as_ref()
                && slot.tex_width == dst_width
                && slot.tex_height == dst_height
                && slot.crop == crop
                && slot.opacity.to_bits() == opacity.to_bits()
                && slot.filter.as_deref() == filter
            {
                return Some(ImageEntry::new(slot.content, slot.tex_width, slot.tex_height));
            }
        }
        let (reused_content, pixels) = {
            let state = self.video_frames.get(url)?;
            let pixels = resample_video_frame(state, dst_width, dst_height, crop, opacity, filter);
            (state.slot.as_ref().map(|slot| slot.content), pixels)
        };
        let content = match reused_content {
            Some(content) => content,
            None => {
                let id = ContentId(self.next_id);
                self.next_id += 1;
                id
            }
        };
        let filter_owned = filter.map(str::to_owned);
        {
            let state = self.video_frames.get_mut(url)?;
            state.last_used = Instant::now();
            state.slot = Some(VideoSlot {
                content,
                tex_width: dst_width,
                tex_height: dst_height,
                crop,
                opacity,
                filter: filter_owned,
            });
        }
        self.push_video_pending(
            content,
            GlyphImage {
                width: dst_width,
                height: dst_height,
                pixels,
            },
        );
        Some(ImageEntry::new(content, dst_width, dst_height))
    }
}
