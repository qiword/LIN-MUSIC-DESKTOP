//! 外部纹理注册表：WebRender 按 id 回调查询已存在的 GL 纹理。
//!
//! display list 只放 `ImageKey`；GL 纹理名在此登记，渲染线程回调时返回。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use webrender_api::units::TexelRect;
use webrender_api::{
    ExternalImage, ExternalImageHandler, ExternalImageId, ExternalImageSource, ImageFormat,
};

/// 一块已在 GPU 上的纹理及 WebRender 所需元数据。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExternalTexture {
    /// GL 纹理名（`GL_TEXTURE_2D`）。
    pub gl_id: u32,
    /// 纹理尺寸，像素。
    pub size: [u32; 2],
    /// 通道序，必须与 GL 纹理里的实际字节序一致。
    pub format: ImageFormat,
    /// 是否不透明：为真时 WebRender 可跳过混合。
    pub opaque: bool,
}

/// 外部纹理注册表，可克隆共享。
#[derive(Clone, Debug, Default)]
pub struct ExternalImages {
    inner: Arc<Mutex<HashMap<u64, ExternalTexture>>>,
}

impl ExternalImages {
    /// 新建空注册表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 登记/替换一张纹理。
    pub fn insert(&self, id: u64, texture: ExternalTexture) {
        if let Ok(mut map) = self.inner.lock() {
            map.insert(id, texture);
        }
    }

    /// 注销一张纹理；须在删除 GL 纹理之前调用。
    pub fn remove(&self, id: u64) {
        if let Ok(mut map) = self.inner.lock() {
            map.remove(&id);
        }
    }

    /// 查询一张纹理。
    pub fn get(&self, id: u64) -> Option<ExternalTexture> {
        self.inner.lock().ok().and_then(|map| map.get(&id).copied())
    }

    /// 已登记数量。锁中毒时返回 0（保守值）。
    pub fn len(&self) -> usize {
        self.inner.lock().map(|map| map.len()).unwrap_or(0)
    }

    /// 是否为空。锁中毒时视为空。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// WebRender 渲染线程回调时的查询器。
pub(crate) struct Handler {
    images: ExternalImages,
}

impl Handler {
    pub(crate) fn new(images: ExternalImages) -> Self {
        Self { images }
    }
}

impl ExternalImageHandler for Handler {
    fn lock(
        &mut self,
        key: ExternalImageId,
        _channel_index: u8,
        _is_composited: bool,
    ) -> ExternalImage<'static> {
        match self.images.get(key.0) {
            Some(texture) => ExternalImage {
                uv: TexelRect::new(0.0, 0.0, texture.size[0] as f32, texture.size[1] as f32),
                source: ExternalImageSource::NativeTexture(texture.gl_id),
            },
            None => ExternalImage {
                uv: TexelRect::new(0.0, 0.0, 0.0, 0.0),
                source: ExternalImageSource::Invalid,
            },
        }
    }

    fn unlock(&mut self, _key: ExternalImageId, _channel_index: u8) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use webrender_api::ImageFormat;

    fn texture() -> ExternalTexture {
        ExternalTexture {
            gl_id: 7,
            size: [16, 8],
            format: ImageFormat::RGBA8,
            opaque: false,
        }
    }

    #[test]
    fn insert_get_replaces_and_removes() {
        let images = ExternalImages::new();
        assert!(images.is_empty());
        images.insert(1, texture());
        assert_eq!(images.len(), 1);
        assert_eq!(images.get(1), Some(texture()));
        // 同 id 替换不掉旧值。
        let mut replaced = texture();
        replaced.gl_id = 9;
        images.insert(1, replaced);
        assert_eq!(images.len(), 1);
        assert_eq!(images.get(1).map(|t| t.gl_id), Some(9));
        // 移除后查不到。
        images.remove(1);
        assert_eq!(images.get(1), None);
        assert!(images.is_empty());
        // 移除不存在的 id 不 panic。
        images.remove(1);
    }

    #[test]
    fn handler_locks_external_texture_and_reports_invalid_when_missing() {
        let images = ExternalImages::new();
        images.insert(42, texture());
        let mut handler = Handler::new(images);
        let locked = handler.lock(ExternalImageId(42), 0, false);
        assert_eq!(locked.uv, TexelRect::new(0.0, 0.0, 16.0, 8.0));
        assert!(matches!(
            locked.source,
            ExternalImageSource::NativeTexture(7)
        ));
        let missing = handler.lock(ExternalImageId(43), 0, false);
        assert!(matches!(missing.source, ExternalImageSource::Invalid));
        assert_eq!(missing.uv, TexelRect::new(0.0, 0.0, 0.0, 0.0));
        handler.unlock(ExternalImageId(42), 0);
    }

    #[test]
    fn clones_share_one_registry() {
        let images = ExternalImages::new();
        let clone = images.clone();
        clone.insert(5, texture());
        assert_eq!(images.len(), 1, "clone 共享同一底层表");
    }
}
