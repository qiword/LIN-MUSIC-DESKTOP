//! 自渲染会话：`zenith_runtime::RuntimeSession` 的薄包装。
//!
//! 提供宿主需要的接口，并将字符串线名转成 `PointerKind` / `KeyKind`。
#![allow(dead_code)]

use std::rc::Rc;

use zenith_runtime::ports::{ContentId, Scene};
use zenith_runtime::GlyphImage;
use zenith_runtime::{
    CursorKind, HostEvent, HostInvoke, KeyKind, PointerKind, RuntimeSession, SessionError,
    SessionOptions, TickResult as RuntimeTickResult,
};

/// 自渲染会话（包装 `RuntimeSession`）。
pub struct LxSession {
    inner: RuntimeSession,
}

impl LxSession {
    /// 用 `SessionOptions` 启动会话。
    pub fn new(options: SessionOptions) -> Result<Self, SessionError> {
        let inner = RuntimeSession::new(options)?;
        Ok(Self { inner })
    }

    /// 注册宿主调用处理器（`__zenithHostInvoke`）。
    pub fn set_host_invoke(&mut self, handler: HostInvoke) {
        self.inner.set_host_invoke(handler);
    }

    /// 当前 CSS 视口。
    pub fn viewport(&self) -> (f32, f32) {
        self.inner.viewport()
    }

    /// 诊断：按简单选择器导出指定元素的 L2 计算样式与 L3 几何盒（JSON）。
    pub fn dump_diagnostics_json(&self, selectors: &[&str]) -> String {
        self.inner.dump_diagnostics_json(selectors)
    }

    /// 诊断：一行式内存归因摘要（`ZEN_MEM_DIAG` 周期输出用）。
    pub fn mem_diag_line(&self) -> String {
        self.inner.mem_diag_line()
    }

    /// 访问 Canvas 2D 共享存储（诊断用）。
    pub fn canvas_store(&self) -> &zenith_runtime::services::canvas::SharedCanvasStore {
        self.inner.canvas_store()
    }

    /// 当前设备像素比。
    pub fn scale(&self) -> f32 {
        self.inner.scale()
    }

    /// 当前指针位置应显示的鼠标光标（由最上层命中 fragment 的 CSS `cursor` 决定）。
    pub fn cursor_at(&self, x: f32, y: f32) -> CursorKind {
        self.inner.cursor_at(x, y)
    }

    /// 指针是否落在可见滚动条上。
    pub fn pointer_is_scrollbar(&self, x: f32, y: f32) -> bool {
        self.inner.pointer_is_scrollbar(x, y)
    }

    /// 按下滚动条开始拖拽。
    pub fn scrollbar_drag_start(&mut self, x: f32, y: f32) -> bool {
        self.inner.scrollbar_drag_start(x, y)
    }

    /// 拖拽中移动指针。
    pub fn scrollbar_drag_move(&mut self, x: f32, y: f32) -> bool {
        self.inner.scrollbar_drag_move(x, y)
    }

    /// 结束滚动条拖拽。
    pub fn scrollbar_drag_end(&mut self) {
        self.inner.scrollbar_drag_end();
    }

    /// 聚焦输入控件 caret 的 CSS 矩形。
    pub fn ime_cursor_rect_css(&self) -> Option<(f32, f32, f32, f32)> {
        self.inner.ime_cursor_rect_css()
    }

    /// 是否需要出帧（重绘）。
    pub fn needs_redraw(&mut self) -> bool {
        self.inner.needs_redraw()
    }

    /// 是否有立即要出帧的工作。
    pub fn has_immediate_work(&mut self) -> bool {
        self.inner.has_immediate_work()
    }

    /// 会话是否已收敛（无待做工作、无到期定时器、无待上传/待释放图像）。
    pub fn is_settled(&mut self) -> bool {
        self.inner.is_settled()
    }

    /// 距离最近的定时器 / rAF 到期还需多少毫秒；没有则 `None`。
    pub fn next_wake_ms(&mut self) -> Option<f64> {
        self.inner.next_wake_ms()
    }

    /// 实验性开关：启用子树级 Scene 缓存。
    pub fn set_subtree_cache_enabled(&mut self, enabled: bool) {
        self.inner.set_subtree_cache_enabled(enabled);
    }

    /// 子树级 Scene 缓存是否开启。
    pub fn subtree_cache_enabled(&self) -> bool {
        self.inner.subtree_cache_enabled()
    }

    /// 诊断：最近一次重建帧复用的 (节点数, 层数)。
    pub fn last_subtree_reuse(&self) -> (usize, usize) {
        self.inner.last_subtree_reuse()
    }

    /// 更新 CSS 视口并派发 `resize`。
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.inner.set_viewport(width, height);
    }

    /// 设置设备像素比。
    pub fn set_device_pixel_ratio(&mut self, scale: f32) {
        self.inner.set_device_pixel_ratio(scale);
    }

    /// 投递宿主事件给页面（`__zenithDeliverEvent`）。
    pub fn deliver(&mut self, event: HostEvent) {
        self.inner.deliver(event);
    }

    /// 只推进虚拟时钟（+ 清空 Promise 队列）。
    pub fn advance(&mut self, dt_ms: f64) -> Result<(), SessionError> {
        self.inner.advance(dt_ms)
    }

    /// 按当前 DOM 重新布局并构建一帧 Scene。
    pub fn frame(&mut self) -> RuntimeTickResult {
        self.inner.frame()
    }

    /// 推进 `dt_ms` 并产出一帧。
    pub fn tick(&mut self, dt_ms: f64) -> Result<RuntimeTickResult, SessionError> {
        self.inner.tick(dt_ms)
    }

    /// 平滑滚动步进。
    pub fn scroll_by(&mut self, x: f32, y: f32, dx: f32, dy: f32) -> bool {
        self.inner.scroll_by(x, y, dx, dy)
    }

    /// 在坐标 (x, y)（CSS 像素）派发指针事件（字符串线名）。
    pub fn dispatch_pointer(&mut self, x: f32, y: f32, kind: &str) -> String {
        match PointerKind::from_str(kind) {
            Some(kind) => self.inner.dispatch_pointer(x, y, kind).value,
            None => String::new(),
        }
    }

    /// 更新指针 hover 状态。
    pub fn update_hover(&mut self, x: f32, y: f32) -> bool {
        self.inner.update_hover(x, y)
    }

    /// 轻量 mousemove：更新 hover + 派发 DOM mousemove 事件。
    pub fn dispatch_mousemove_light(&mut self, x: f32, y: f32) -> bool {
        self.inner.dispatch_mousemove_light(x, y)
    }

    /// 指针位置是否位于自绘标题栏拖拽区（`-webkit-app-region: drag`）。
    pub fn pointer_is_draggable(&self, x: f32, y: f32) -> bool {
        self.inner.pointer_is_draggable(x, y)
    }

    /// 派发键盘事件（字符串线名）。
    pub fn dispatch_key(&mut self, key: &str, code: &str, kind: &str) -> String {
        let kind = match kind {
            "keyup" => KeyKind::KeyUp,
            _ => KeyKind::KeyDown,
        };
        self.inner.dispatch_key(key, code, kind).value
    }

    /// 派发键盘事件并附带可打印文本。
    pub fn dispatch_key_with_text(
        &mut self,
        key: &str,
        code: &str,
        kind: &str,
        text: Option<&str>,
    ) -> String {
        self.dispatch_key_with_text_modifiers(key, code, kind, text, false, false, false, false)
    }

    /// 带修饰键状态的键盘事件派发。
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_key_with_text_modifiers(
        &mut self,
        key: &str,
        code: &str,
        kind: &str,
        text: Option<&str>,
        ctrl: bool,
        shift: bool,
        alt: bool,
        meta: bool,
    ) -> String {
        let kind = match kind {
            "keyup" => KeyKind::KeyUp,
            _ => KeyKind::KeyDown,
        };
        self.inner
            .dispatch_key_with_text_modifiers(key, code, kind, text, ctrl, shift, alt, meta)
            .value
    }

    /// 输入法提交文本。
    pub fn dispatch_text_input(&mut self, text: &str) -> String {
        self.inner.dispatch_text_input(text).value
    }

    /// 执行一段 JS 并返回字符串结果。
    pub fn eval(&mut self, script: &str) -> String {
        self.inner.eval(script)
    }

    /// 将布局树坐标写入 JS 侧。
    pub fn sync_rects(&mut self, tree: &zenith_runtime::LayoutTree) {
        self.inner.sync_rects(tree);
    }

    /// 访问底层 DOM 文档。
    pub fn document(&self) -> &zenith_runtime::Document {
        self.inner.document()
    }

    /// 取走自上次调用以来整形发现的缺失字形。
    pub fn take_missing_glyphs(&self) -> Vec<zenith_runtime::MissingGlyph> {
        self.inner.take_missing_glyphs()
    }

    /// 取走待下载的远程图片 URL（`<img src="http..">` / 背景图）。
    pub fn take_pending_remote_image_urls(&mut self) -> Vec<String> {
        self.inner.take_pending_remote_image_urls()
    }

    /// 注入已下载完成的远程图片（完整 URL → 字节）；有新图时标脏重绘。
    pub fn register_remote_image(&mut self, url: &str, bytes: Vec<u8>) -> bool {
        self.inner.register_remote_image(url, bytes)
    }

    /// 注入一帧宿主解码的视频帧（预乘 RGBA8）；`url` 对应 DOM 里的 `video://…` src。
    pub fn register_video_frame(
        &mut self,
        url: &str,
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    ) -> bool {
        self.inner.register_video_frame(url, width, height, pixels)
    }
}

/// 供渲染宿主使用：把一帧 `TickResult` 拆成 `(Rc<Scene>, pending)`。
pub fn split_frame(frame: RuntimeTickResult) -> (Rc<Scene>, Vec<(ContentId, GlyphImage)>) {
    (frame.scene, frame.pending)
}
