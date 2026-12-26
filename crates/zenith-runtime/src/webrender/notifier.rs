//! WebRender 新建帧回调 → 可轮询的帧计数。

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use webrender_api::{DocumentId, FramePublishId, FrameReadyParams, RenderNotifier};

/// WebRender 后台线程已建好的帧数（单调递增）。
#[derive(Clone, Default)]
pub struct FrameCount(Arc<AtomicU64>);

impl FrameCount {
    /// 新建计数。
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前已就绪的帧数。
    pub fn ready(&self) -> u64 {
        // 与 `new_frame_ready` 的 Release 配对；只需读到递增后的值。
        self.0.load(Ordering::Acquire)
    }
}

impl RenderNotifier for FrameCount {
    fn clone(&self) -> Box<dyn RenderNotifier> {
        Box::new(Clone::clone(self))
    }

    fn wake_up(&self, _composite_needed: bool) {}

    fn new_frame_ready(&self, _: DocumentId, _: FramePublishId, _: &FrameReadyParams) {
        self.0.fetch_add(1, Ordering::Release);
    }
}
