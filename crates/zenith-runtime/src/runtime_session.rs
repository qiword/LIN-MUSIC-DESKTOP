//! 会话层（六边形 `session` 层）：把 `core` / `domain` / `ports` / `services` 组装成可运行的 [`RuntimeSession`]。
//!
//! 宿主（winit 窗口、组件壳、测试）只依赖这个门面：
//!
//! ```text
//! RuntimeSession::new(options)        // 启动（JS + 样式 + 字体 + 字形）
//! session.tick(dt_ms) -> TickResult   // 推进一步：时间 → 布局 → Scene → pending
//! session.apply(Action)               // 指针/键盘/视口/DPR/求值 统一动作
//! session.deliver(HostEvent)          // 投递宿主事件（__zenithDeliverEvent）
//! session.set_host_invoke(handler)    // 注册宿主调用（__zenithHostInvoke）
//! ```
//!
//! 启动一次后逐帧调用 [`RuntimeSession::tick`]，通过 [`RuntimeSession::apply`] 或各
//! `dispatch_*` 方法注入输入与宿主动作。

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use crate::ports::Scene;

use crate::core::{
    Action, ActionOutcome, FrameMetrics, FrameTimings, HostEvent, KeyKind, PointerKind,
};
use crate::domain::document::{Document, ElementStateBit, NodeId, TextSelection};
use crate::js_runtime::JsRuntime;
use crate::ports::HostInvoke;
use crate::ports::{LayoutEngine, StyleEngine, TextShaper};
use crate::services::glyphs::{GlyphCache, GlyphImage};
use crate::services::image_sizes::ImageIntrinsicSizes;
use crate::services::layout::{LayoutBox, LayoutRect, LayoutTree};
use crate::services::stylo::{
    ComputedStyle, CursorKind, cascade_style, compute_style_from_cascade,
};
use crate::services::stylo::{ParsedStylesheet, StyloEngine};
use crate::services::taffy::LayoutSession;
use crate::services::text::{FontId, MissingGlyph, TextEngine};

/// 会话启动或执行错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionError {
    /// JS 运行时错误。
    Js(String),
    /// 页面通过 `window.__zenithFatal` 报告的致命错误。
    Fatal(String),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Js(what) => write!(f, "JS 运行时错误：{what}"),
            Self::Fatal(what) => write!(f, "页面致命错误：{what}"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<crate::js_runtime::JsError> for SessionError {
    fn from(error: crate::js_runtime::JsError) -> Self {
        Self::Js(error.to_string())
    }
}

/// 丢弃一个没有错误通道的 JS 调用结果，但在出错时把它记到 stderr。
///
/// 事件派发 / 视口同步等路径返回 `()` / `ActionOutcome`，无法向上传播
/// `JsError`；出错意味着页面脚本抛了未捕获异常，不能完全静默。
fn report_js_error(error: crate::js_runtime::JsError) {
    eprintln!("[zenith-runtime] {error}");
}

/// 丢弃 `SessionError` 并记到 stderr（无错误通道的路径用）。
fn report_session_error(error: SessionError) {
    eprintln!("[zenith-runtime] {error}");
}

/// 启动会话的输入。
pub struct SessionOptions {
    /// 初始 HTML。
    pub html: String,
    /// 拼接后的 CSS。
    pub css: String,
    /// ES 模块源码表（相对路径 → 源码）。
    pub modules: std::collections::BTreeMap<String, String>,
    /// ES 模块字节码表（相对路径 → QuickJS 字节码），优先于 `modules`。
    pub module_bytecode: std::collections::BTreeMap<String, &'static [u8]>,
    /// 初始视口宽（CSS 像素）。
    pub width: f32,
    /// 初始视口高（CSS 像素）。
    pub height: f32,
    /// 设备像素比。
    pub scale: f32,
    /// 内嵌字体数据。
    pub font_data: Option<Vec<u8>>,
    /// 启动脚本序列。
    pub boot: Vec<BootStep>,
    /// 启动脚本执行前注册的宿主调用处理器。
    pub host_invoke: Option<HostInvoke>,
    /// 内嵌内存资产（字形/图片缓存用）。
    pub assets: Option<crate::assets::MemoryAssets>,
    /// 资产端口实现，优先于 `assets`。
    pub asset_store: Option<Box<dyn crate::ports::AssetStore>>,
}

/// 启动序列中的一步。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootStep {
    /// 以 sloppy 全局模式执行脚本源码。
    Sloppy(String),
    /// 以 strict 全局模式执行脚本源码。
    Strict(String),
    /// 以 sloppy 全局模式执行预编译的 QuickJS 字节码。
    ///
    /// 字节码由构建期 `JS_Eval(COMPILE_ONLY)` + `JS_WriteObject(WRITE_OBJ_BYTECODE)` 生成。
    SloppyBytecode(&'static [u8]),
    /// 以 strict 全局模式执行预编译的 QuickJS 字节码。
    StrictBytecode(&'static [u8]),
    /// 清空 QuickJS 的 Promise 与任务队列。
    DrainJobs(usize),
    /// 按每帧 16ms 推进虚拟时钟，驱动定时器与 rAF。
    PrewarmFrames(usize),
}

impl SessionOptions {
    /// 用 HTML/CSS 创建最小选项。
    pub fn new(html: impl Into<String>, css: impl Into<String>, width: f32, height: f32) -> Self {
        Self {
            html: html.into(),
            css: css.into(),
            modules: std::collections::BTreeMap::new(),
            module_bytecode: std::collections::BTreeMap::new(),
            width,
            height,
            scale: 1.0,
            font_data: None,
            boot: vec![BootStep::DrainJobs(16), BootStep::PrewarmFrames(1)],
            host_invoke: None,
            assets: None,
            asset_store: None,
        }
    }

    /// 设置模块源码表。
    pub fn with_modules(mut self, modules: std::collections::BTreeMap<String, String>) -> Self {
        self.modules = modules;
        self
    }

    /// 设置模块字节码表（由 `Module::write` 生成），优先于源码表。
    pub fn with_module_bytecode(
        mut self,
        bytecode: std::collections::BTreeMap<String, &'static [u8]>,
    ) -> Self {
        self.module_bytecode = bytecode;
        self
    }

    /// 设置设备像素比。
    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = if scale > 0.0 { scale } else { 1.0 };
        self
    }

    /// 设置内嵌字体。
    pub fn with_font_data(mut self, data: Vec<u8>) -> Self {
        self.font_data = Some(data);
        self
    }

    /// 设置启动序列。
    pub fn with_boot(mut self, steps: Vec<BootStep>) -> Self {
        self.boot = steps;
        self
    }

    /// 追加一步启动动作。
    pub fn push_boot(&mut self, step: BootStep) {
        self.boot.push(step);
    }

    /// 追加在 JS 求值前以 sloppy 模式执行的脚本。
    pub fn with_prelude(mut self, script: impl Into<String>) -> Self {
        self.push_boot(BootStep::Sloppy(script.into()));
        self
    }

    /// 追加在 JS 求值前以 strict 模式执行的脚本。
    pub fn with_strict_prelude(mut self, script: impl Into<String>) -> Self {
        self.push_boot(BootStep::Strict(script.into()));
        self
    }

    /// 设置启动后预热帧数。
    pub fn with_prewarm_frames(mut self, frames: usize) -> Self {
        self.push_boot(BootStep::PrewarmFrames(frames));
        self
    }

    /// 注册启动脚本执行前的宿主调用处理器。
    pub fn with_host_invoke(mut self, handler: HostInvoke) -> Self {
        self.host_invoke = Some(handler);
        self
    }

    /// 设置内存资产表。
    pub fn with_assets(mut self, assets: crate::assets::MemoryAssets) -> Self {
        self.assets = Some(assets);
        self
    }

    /// 设置资产端口（优先于 `with_assets`）。
    pub fn with_asset_store(mut self, store: Box<dyn crate::ports::AssetStore>) -> Self {
        self.asset_store = Some(store);
        self
    }
}

/// 本帧待上传的字形/图片列表。
type FramePendingImages = Vec<(crate::ports::ContentId, GlyphImage)>;
/// 本帧被 LRU 淘汰/覆盖的纹理 ContentId（宿主据此释放后端纹理）。
type FrameRetiredImages = Vec<crate::ports::ContentId>;
/// 帧内各阶段耗时（layout/rects/scene 微秒）。
type FrameStageTimings = (u64, u64, u64);
/// 一次场景构建的完整产物。
type FrameBuildOutput = (
    Rc<Scene>,
    FramePendingImages,
    FrameRetiredImages,
    FrameMetrics,
    FrameStageTimings,
);

/// 一帧的渲染结果。
pub struct TickResult {
    /// 已按 DPR 缩放的本帧 Scene。
    pub scene: Rc<Scene>,
    /// 本帧新生成的字形/图片，供渲染后端上传。
    pub pending: FramePendingImages,
    /// 本帧被淘汰/覆盖的纹理 ContentId，供渲染后端释放（`unregister_texture`）。
    pub retired: FrameRetiredImages,
    /// 各阶段耗时。
    pub timings: FrameTimings,
    /// 诊断指标（层数、相对上一帧的脏区估算）。
    pub metrics: FrameMetrics,
}

/// 页面会话：持有页面运行的全部状态。
pub struct RuntimeSession {
    js: JsRuntime,
    glyphs: GlyphCache,
    /// 图片固有尺寸共享表（布局与本会话共用）。
    image_sizes: Rc<RefCell<ImageIntrinsicSizes>>,
    /// 布局共享状态（普通布局与按需强制布局共用）。
    layout_shared: Rc<RefCell<LayoutShared>>,
    /// CSS 动画引擎（`@keyframes` / `animation-*`）。
    animations: crate::services::stylo::AnimationEngine,
    width: f32,
    height: f32,
    scale: f32,
    /// 渲染失效状态机。
    render: RenderState,
    /// 本帧构建的 Scene，待 `mark_frame_consumed` 写入 `Clean.last_scene`。
    next_scene: Option<(FrameKey, Rc<Scene>)>,
    /// 插入光标闪烁状态机。
    caret: CaretState,
    /// 最近一帧聚焦输入控件的 caret 矩形（CSS 像素），用于 IME 候选框定位。
    ime_rect: Option<(f32, f32, f32, f32)>,
    /// 各输入控件 UTF-16 光标位置 → CSS x 表，注入 JS 供拖选定位。
    caret_x_tables: Vec<(NodeId, Vec<(usize, f32)>)>,
    /// 指针状态机（最近位置与 hover 目标）。
    pointer: PointerState,
    /// 当前帧可见的滚动条几何（后绘制者靠上）。
    scrollbars: Vec<ScrollbarInfo>,
    /// 正在拖拽的滚动条（节点与抓取偏移）。
    scrollbar_drag: Option<ScrollbarDrag>,
    /// 复用的 JS 脚本构造缓冲（避免每帧重复分配大字符串）。
    script_buffer: String,
}

/// 布局共享状态：普通布局与按需强制布局共用。
struct LayoutShared {
    sheet: Rc<ParsedStylesheet>,
    text_engine: Rc<RefCell<TextEngine>>,
    /// 布局引擎端口实现。
    layout: Rc<RefCell<Box<dyn LayoutEngine<Sheet = ParsedStylesheet>>>>,
    font: Option<FontId>,
    /// 当前视口尺寸（CSS 像素）。
    viewport: (f32, f32),
    /// 命中测试用布局矩形快照（与注入 JS 的 `layoutRects` 同源；`Rc` 供帧内共享）。
    hit_rects: Rc<Vec<HitRect>>,
    /// 上次同步 rect 时的 `layout_revision`。
    last_synced_layout_revision: Option<u64>,
    /// 上次同步 rect 时的 `style_state_revision`。
    last_synced_style_revision: Option<u64>,
    /// JS 侧 `scrollHeight/scrollWidth` 缓存代际。
    measure_epoch: u64,
}

impl LayoutShared {
    /// 按需强制布局：布局或样式自上次同步后有变化时同步重排并返回 rects JSON，
    /// 否则返回 `None`。
    fn force_layout_if_stale(&mut self, document: &mut Document) -> Option<String> {
        let layout_revision = document.layout_revision();
        let style_state_revision = document.style_state_revision();
        if self.last_synced_layout_revision == Some(layout_revision)
            && self.last_synced_style_revision == Some(style_state_revision)
        {
            return None;
        }
        let (viewport, font) = (self.viewport, self.font);
        let sheet = Rc::clone(&self.sheet);
        let text_engine = Rc::clone(&self.text_engine);
        let layout = Rc::clone(&self.layout);
        let mut layout_guard = layout.borrow_mut();
        let tree = layout_guard.layout(
            document,
            &[&sheet],
            viewport,
            Some(&*text_engine.borrow() as &dyn TextShaper),
            font,
        );
        let hit_rects = Rc::new(collect_hit_rects(tree));
        let positioned = collect_positioned_nodes(tree);
        self.measure_epoch = self.measure_epoch.wrapping_add(1);
        let epoch = self.measure_epoch;
        self.hit_rects = Rc::clone(&hit_rects);
        self.last_synced_layout_revision = Some(layout_revision);
        self.last_synced_style_revision = Some(style_state_revision);
        Some(rects_payload(
            &hit_rects,
            &positioned,
            layout_revision,
            epoch,
        ))
    }
}

/// 构造给 JS 的布局快照 JSON（rects / positioned / 修订号）。
fn rects_payload(
    rects: &[HitRect],
    positioned: &[u32],
    layout_revision: u64,
    epoch: u64,
) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(rects.len() * 36 + 96);
    out.push_str("{\"rects\":[");
    for (index, rect) in rects.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        let hit = if rect.hit_testable { 1 } else { 0 };
        match rect.clip {
            Some(clip) => {
                write!(
                    out,
                    "[{},{},{},{},{},{},{},{},{},{}]",
                    rect.node.0,
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                    hit,
                    clip.x,
                    clip.y,
                    clip.width,
                    clip.height
                )
                .ok();
            }
            None => {
                write!(
                    out,
                    "[{},{},{},{},{},{}]",
                    rect.node.0, rect.x, rect.y, rect.width, rect.height, hit
                )
                .ok();
            }
        }
    }
    write!(
        out,
        "],\"layoutRevision\":{layout_revision},\"epoch\":{epoch},\"positioned\":["
    )
    .ok();
    for (index, node) in positioned.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write!(out, "{node}").ok();
    }
    out.push_str("]}");
    out
}

/// 插入光标闪烁周期（600ms）。
const CARET_BLINK_INTERVAL_MS: f64 = 600.0;

/// 命中测试用的布局矩形快照。
#[derive(Clone, Copy, Debug, PartialEq)]
struct HitRect {
    /// 对应 DOM 节点（可能是文本节点）。
    node: NodeId,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    /// 命中该盒时的鼠标光标。
    cursor: CursorKind,
    /// 是否参与命中测试（隐藏盒仍保留几何供查询）。
    hit_testable: bool,
    /// 祖先 `overflow` 裁剪区交集（CSS 像素）；`None` 表示未被裁剪。
    clip: Option<LayoutRect>,
}

impl HitRect {
    /// 点是否命中本盒（矩形 ∩ 祖先裁剪区，且参与命中测试）。
    fn contains_point(&self, x: f32, y: f32) -> bool {
        if !self.hit_testable || self.width <= 0.0 || self.height <= 0.0 {
            return false;
        }
        if x < self.x || x > self.x + self.width || y < self.y || y > self.y + self.height {
            return false;
        }
        if let Some(clip) = self.clip {
            if clip.width <= 0.0 || clip.height <= 0.0 {
                return false;
            }
            if x < clip.x || x > clip.x + clip.width || y < clip.y || y > clip.y + clip.height {
                return false;
            }
        }
        true
    }
}

/// 当前帧一个滚动容器的滚动条几何（与 Scene 绘制同源）。
#[derive(Clone, Copy, Debug)]
struct ScrollbarInfo {
    node: NodeId,
    track: LayoutRect,
    thumb: LayoutRect,
    max_scroll: f32,
    /// 盒的下/右内边距（可滚动区域含 padding-bottom/right）。
    pad_bottom: f32,
    pad_right: f32,
}

/// 滚动条拖拽会话：节点与按下滑块内的抓取偏移。
#[derive(Clone, Copy, Debug)]
struct ScrollbarDrag {
    node: NodeId,
    grab_offset: f32,
}

/// 插入光标闪烁状态机。
#[derive(Clone, Copy, Debug, PartialEq)]
enum CaretState {
    /// 没有聚焦的文本选区。
    Idle,
    /// 有选区，光标处于可见相位。
    Visible(CaretBlink),
    /// 有选区，光标处于隐藏相位。
    Hidden(CaretBlink),
}

/// 闪烁计时：`elapsed_ms` 为当前相位累计毫秒，范围 `[0, CARET_BLINK_INTERVAL_MS)`。
#[derive(Clone, Copy, Debug, PartialEq)]
struct CaretBlink {
    selection: TextSelection,
    elapsed_ms: f64,
}

impl CaretState {
    /// 当前聚焦选区。
    fn selection(&self) -> Option<TextSelection> {
        match *self {
            Self::Idle => None,
            Self::Visible(blink) | Self::Hidden(blink) => Some(blink.selection),
        }
    }

    /// 光标是否处于可见相位。
    fn is_visible(&self) -> bool {
        matches!(self, Self::Visible(_))
    }

    /// 同步 DOM 选区；变化时从可见相位重新计时并返回 `true`。
    fn sync(&mut self, selection: Option<TextSelection>) -> bool {
        if self.selection() == selection {
            return false;
        }
        *self = match selection {
            Some(selection) => Self::Visible(CaretBlink {
                selection,
                elapsed_ms: 0.0,
            }),
            None => Self::Idle,
        };
        true
    }

    /// 推进 `dt_ms`，每跨过一个周期翻转可见相位；返回是否翻转。
    fn advance(&mut self, dt_ms: f64) -> bool {
        let dt = if dt_ms.is_finite() && dt_ms > 0.0 {
            dt_ms
        } else {
            return false;
        };
        let (mut blink, visible) = match *self {
            Self::Idle => return false,
            Self::Visible(blink) => (blink, true),
            Self::Hidden(blink) => (blink, false),
        };
        blink.elapsed_ms += dt;
        let intervals = (blink.elapsed_ms / CARET_BLINK_INTERVAL_MS).floor();
        if intervals >= 1.0 {
            blink.elapsed_ms -= intervals * CARET_BLINK_INTERVAL_MS;
        }
        // 偶数次翻转回到原相位，无需重绘。
        let toggled = intervals >= 1.0 && (intervals as u64) % 2 == 1;
        let next_visible = if toggled { !visible } else { visible };
        *self = if next_visible {
            Self::Visible(blink)
        } else {
            Self::Hidden(blink)
        };
        toggled
    }

    /// 距下一次相位翻转的毫秒；`Idle` 返回 `None`。
    fn next_blink_in_ms(&self) -> Option<f64> {
        match *self {
            Self::Idle => None,
            Self::Visible(blink) | Self::Hidden(blink) => {
                Some((CARET_BLINK_INTERVAL_MS - blink.elapsed_ms).max(0.0))
            }
        }
    }
}

/// 指针状态机：最近位置与当前 hover 目标。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum PointerState {
    /// 尚未收到指针事件。
    #[default]
    Absent,
    /// 最近一次指针位置（CSS 像素）与该位置下的 hover 元素。
    At {
        x: f32,
        y: f32,
        hover: Option<NodeId>,
    },
}

impl PointerState {
    fn position(&self) -> Option<(f32, f32)> {
        match *self {
            Self::Absent => None,
            Self::At { x, y, .. } => Some((x, y)),
        }
    }

    fn hover(&self) -> Option<NodeId> {
        match *self {
            Self::Absent => None,
            Self::At { hover, .. } => hover,
        }
    }

    /// 记录新指针位置；保留当前 hover 直至重新判定。
    fn move_to(&mut self, x: f32, y: f32) {
        let hover = self.hover();
        *self = Self::At { x, y, hover };
    }

    /// 更新 hover 目标。
    fn set_hover(&mut self, next: Option<NodeId>) {
        if let Self::At { hover, .. } = self {
            *hover = next;
        }
    }
}

/// 一帧的输入指纹：DOM/canvas revision、视口尺寸、DPR。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameKey {
    /// DOM 与 canvas 的合成 revision。
    pub revision: u64,
    /// 视口宽（CSS 像素）。
    pub width: f32,
    /// 视口高（CSS 像素）。
    pub height: f32,
    /// 设备像素比。
    pub scale: f32,
}

/// 渲染失效状态机。
pub enum RenderState {
    /// 需要重新布局并出帧；即使指纹与上帧相同也会重建。
    Dirty,
    /// 已提交且无待处理失效。
    Clean {
        /// 上次提交的帧指纹（决定 `has_immediate_work`）。
        last_committed: FrameKey,
        /// 上次构建 Scene 的指纹与 Scene（复用与脏区 diff 基准）。
        last_scene: Option<(FrameKey, Rc<Scene>)>,
    },
}

impl RuntimeSession {
    /// 启动会话：创建 JS runtime、执行启动脚本、初始化样式与字形缓存。
    pub fn new(options: SessionOptions) -> Result<Self, SessionError> {
        let SessionOptions {
            html,
            css,
            modules,
            module_bytecode,
            width,
            height,
            scale,
            font_data,
            boot,
            host_invoke,
            assets,
            asset_store,
        } = options;
        let scale = if scale > 0.0 { scale } else { 1.0 };

        // 嗅探 HTML/XHTML 后解析。
        let document = Document::from_markup(&html);
        let mut js =
            JsRuntime::with_document_modules_and_bytecode(document, modules, module_bytecode)?;
        if let Some(handler) = host_invoke {
            js.set_host_invoke(handler);
        }

        // 把视口尺寸/DPR 同步进 JS。
        js.eval(&viewport_script(width, height, scale))?;
        for step in &boot {
            match step {
                BootStep::Sloppy(script) => {
                    js.eval_sloppy(script)?;
                }
                BootStep::Strict(script) => {
                    js.eval(script)?;
                }
                BootStep::SloppyBytecode(bytecode) | BootStep::StrictBytecode(bytecode) => {
                    js.eval_bytecode(bytecode)?;
                }
                BootStep::DrainJobs(count) => {
                    for _ in 0..*count {
                        js.drain_jobs()?;
                    }
                }
                BootStep::PrewarmFrames(frames) => {
                    for _ in 0..*frames {
                        js.advance_time(16.0)?;
                    }
                }
            }
        }

        let fatal = js
            .eval("String(window.__zenithFatal || '')")
            .unwrap_or_default();
        if !fatal.trim().is_empty() {
            return Err(SessionError::Fatal(fatal));
        }

        let sheet = StyloEngine.parse_sheet(&css);
        let mut text_engine = TextEngine::new();
        text_engine.load_system_fonts();
        let font = font_data.and_then(|data| text_engine.load_font_data(data));

        let mut glyphs = GlyphCache::new();
        if let Some(store) = asset_store {
            glyphs.set_asset_store(store);
        } else if let Some(assets) = assets {
            glyphs.set_asset_store(Box::new(crate::adapter_driven::MemoryAssetStore::new(
                assets,
            )));
        }
        glyphs.set_scale(scale);
        text_engine.set_scale(scale);
        let mut layout = Box::new(LayoutSession::new());
        layout.set_scale(scale);
        let image_sizes = layout.image_intrinsic_sizes();

        let layout_shared = Rc::new(RefCell::new(LayoutShared {
            sheet: Rc::new(sheet),
            text_engine: Rc::new(RefCell::new(text_engine)),
            layout: Rc::new(RefCell::new(layout)),
            font,
            viewport: (width, height),
            hit_rects: Rc::new(Vec::new()),
            last_synced_layout_revision: None,
            last_synced_style_revision: None,
            measure_epoch: 0,
        }));
        // 安装按需强制布局钩子：JS 读取几何时，若 DOM 有变更则同步重排并返回最新 rects。
        {
            let shared_for_hook = Rc::clone(&layout_shared);
            js.set_layout_query_hook(Box::new(move |document: &mut Document| {
                let mut shared = shared_for_hook.borrow_mut();
                shared.force_layout_if_stale(document)
            }));
        }
        Ok(Self {
            js,
            glyphs,
            image_sizes,
            layout_shared,
            animations: crate::services::stylo::AnimationEngine::new(),
            width,
            height,
            scale,
            render: RenderState::Dirty,
            next_scene: None,
            caret: CaretState::Idle,
            ime_rect: None,
            caret_x_tables: Vec::new(),
            scrollbars: Vec::new(),
            scrollbar_drag: None,
            pointer: PointerState::Absent,
            script_buffer: String::new(),
        })
    }

    /// 注册宿主调用处理器。
    pub fn set_host_invoke(&mut self, handler: HostInvoke) {
        self.js.set_host_invoke(handler);
    }

    /// 当前视口尺寸（CSS 像素）。
    pub fn viewport(&self) -> (f32, f32) {
        (self.width, self.height)
    }

    /// 访问 Canvas 2D 共享存储。
    pub fn canvas_store(&self) -> &crate::services::canvas::SharedCanvasStore {
        self.js.canvas_store()
    }

    /// 当前设备像素比。
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// 启用子树级 Scene 缓存（默认关闭）：重建帧中与上一帧布局盒全等且祖先上下文
    /// 一致的子树复用上一帧 Scene 的层切片。
    pub fn set_subtree_cache_enabled(&mut self, enabled: bool) {
        self.glyphs.set_subtree_cache_enabled(enabled);
    }

    /// 子树级 Scene 缓存开关状态。
    pub fn subtree_cache_enabled(&self) -> bool {
        self.glyphs.subtree_cache_enabled()
    }

    /// 诊断：最近一次重建帧复用的子树规模（节点数、层数）。
    pub fn last_subtree_reuse(&self) -> (usize, usize) {
        self.glyphs.last_subtree_reuse()
    }

    /// 当前渲染失效状态（只读）。
    pub fn render_state(&self) -> &RenderState {
        &self.render
    }

    /// 是否有需要立即出帧的工作（DOM/视口/DPR 变化或显式重绘请求）；
    /// 不含「仅剩定时器/rAF 待到期」的情况，那种由 [`Self::next_wake_ms`] 定时唤醒。
    pub fn has_immediate_work(&mut self) -> bool {
        match &self.render {
            // 有显式失效，立即出帧。
            RenderState::Dirty => true,
            // 指纹与上次提交不一致时才出帧。
            RenderState::Clean { last_committed, .. } => {
                self.current_frame_key() != *last_committed
            }
        }
    }

    /// 当前帧输入指纹（DOM/canvas revision + 视口 + DPR）。
    fn current_frame_key(&self) -> FrameKey {
        let dom_revision = self.js.document().revision();
        let canvas_revision = self.js.canvas_store().borrow().total_revision();
        let revision = dom_revision ^ canvas_revision.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        FrameKey {
            revision,
            width: self.width,
            height: self.height,
            scale: self.scale,
        }
    }

    /// 是否需要出帧：有立即工作或存在待触发的 JS 定时器 / rAF。
    pub fn needs_redraw(&mut self) -> bool {
        self.has_immediate_work() || self.js.pending_tasks() > 0
    }

    /// 会话是否已「收敛」：可静止等待外部输入（无待做工作、无到期定时器/rAF/caret 闪烁、
    /// 无待上传图像、无待释放纹理）。
    ///
    /// 与宿主主循环的判活口径一致（`has_immediate_work`/`pending_tasks`/`next_wake_ms`）。
    /// 会在需要时同步 caret 选区（可能把状态置脏）。
    pub fn is_settled(&mut self) -> bool {
        if self.glyphs.pending_image_count() > 0 || self.glyphs.retired_image_count() > 0 {
            return false;
        }
        if self.needs_redraw() {
            return false;
        }
        self.next_wake_ms().is_none()
    }

    /// 距离最近的定时器 / rAF / caret 闪烁到期还需多少毫秒；没有则 `None`。
    pub fn next_wake_ms(&mut self) -> Option<f64> {
        self.sync_caret_selection();
        let js_due = self.js.next_task_due_ms();
        if let Some(remaining) = self.caret.next_blink_in_ms() {
            Some(js_due.map_or(remaining, |due| due.min(remaining)))
        } else {
            js_due
        }
    }

    /// 访问底层 DOM 文档。
    pub fn document(&self) -> &Document {
        self.js.document()
    }

    /// 诊断：按简单选择器导出指定元素的计算样式与几何盒（JSON）。
    ///
    /// 选择器支持 `#id` / `.class` / `tag`（首个匹配）。几何来自本帧 `hit_rects`；
    /// 样式按当前视口重新级联并带祖先继承。
    pub fn dump_diagnostics_json(&self, selectors: &[&str]) -> String {
        crate::runtime_session::dump_diagnostics(self, selectors).to_string()
    }

    /// 最近一帧聚焦文本控件的 caret 绝对矩形（CSS 像素），用于 IME 候选框定位。
    pub fn ime_cursor_rect_css(&self) -> Option<(f32, f32, f32, f32)> {
        self.ime_rect
    }

    /// 取走自上次调用以来整形发现、未覆盖的字符簇；每条带
    /// [`MissingGlyph::font_class`]，供宿主提示补充回退字体。
    pub fn take_missing_glyphs(&self) -> Vec<MissingGlyph> {
        let text_engine = Rc::clone(&self.layout_shared.borrow().text_engine);
        text_engine.borrow_mut().take_missing_glyphs()
    }

    /// 取走自上次调用以来发现、未下载的远程图片 URL。
    /// 下载完成后交由 [`Self::register_remote_image`] 注入。
    pub fn take_pending_remote_image_urls(&mut self) -> Vec<String> {
        self.glyphs.take_pending_remote_urls()
    }

    /// 注入已下载完成的远程图片；有新图时标脏并返回 `true`。
    pub fn register_remote_image(&mut self, url: &str, bytes: Vec<u8>) -> bool {
        if self.glyphs.register_remote_image(url, bytes) {
            // 回写已知尺寸给布局；尺寸变化会在下一帧触发重排。
            let size = self
                .glyphs
                .intrinsic_image_size(url)
                .map(|(width, height)| (width as f32, height as f32));
            self.image_sizes.borrow_mut().update_known(url, size);
            self.render = RenderState::Dirty;
            true
        } else {
            false
        }
    }

    /// 执行一段 JS 并返回字符串结果。
    pub fn eval(&mut self, script: &str) -> String {
        self.js.eval(script).unwrap_or_default()
    }

    /// 宿主推送一帧视频帧（预乘 RGBA8），`url` 对应 DOM 里的 `video://...` src。
    ///
    /// 首帧（尚无稳定纹理槽）会置脏并在下一 tick 建 Scene；后续帧只把新帧重采样进
    /// 同一 `ContentId` 的待上传纹理，宿主覆盖纹理后重合成同一 Scene，不重建
    /// Scene、不重排布局。返回是否有更新。
    pub fn register_video_frame(
        &mut self,
        url: &str,
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    ) -> bool {
        match self.glyphs.register_video_frame(url, width, height, pixels) {
            crate::services::glyphs::VideoFrameUpdate::Ignored => false,
            crate::services::glyphs::VideoFrameUpdate::NeedsScene => {
                self.image_sizes
                    .borrow_mut()
                    .update_known(url, Some((width as f32, height as f32)));
                self.render = RenderState::Dirty;
                true
            }
            crate::services::glyphs::VideoFrameUpdate::TextureUpdated => true,
        }
    }

    /// 诊断：一行式内存归因摘要（`ZEN_MEM_DIAG` 周期输出用）。
    ///
    /// 包含 DOM 节点数、上一帧 Scene 层数、各缓存（条数/字节权重）。
    pub fn mem_diag_line(&self) -> String {
        let nodes = self.js.document().len();
        let layers = match &self.render {
            RenderState::Clean {
                last_scene: Some((_, scene)),
                ..
            } => scene.layers.len(),
            _ => 0,
        };
        let stats = self.glyphs.cache_stats();
        format!(
            "nodes={nodes} layers={layers} glyph={}/{}KB image={}/{}KB remote={}/{}KB sizes={} canvas={} text_layer={} subtree={}",
            stats.glyph_len,
            stats.glyph_weight / 1024,
            stats.image_len,
            stats.image_weight / 1024,
            stats.remote_len,
            stats.remote_weight / 1024,
            stats.image_sizes_len,
            stats.canvas_len,
            stats.text_layer_len,
            stats.subtree_len,
        )
    }

    /// 把布局树坐标写入 JS 侧 `__zenithSetRects` 与滚动内边距。
    pub fn sync_rects(&mut self, tree: &LayoutTree) {
        let hit_rects = Rc::new(collect_hit_rects(tree));
        let positioned = collect_positioned_nodes(tree);
        self.scrollbars = collect_scrollbars(tree);
        let layout_revision = self.js.document().layout_revision();
        let style_state_revision = self.js.document().style_state_revision();
        let (epoch, hit_rects) = {
            let mut shared = self.layout_shared.borrow_mut();
            shared.measure_epoch = shared.measure_epoch.wrapping_add(1);
            shared.hit_rects = Rc::clone(&hit_rects);
            shared.last_synced_layout_revision = Some(layout_revision);
            shared.last_synced_style_revision = Some(style_state_revision);
            (shared.measure_epoch, Rc::clone(&shared.hit_rects))
        };
        sync_rects_into(
            &mut self.js,
            &mut self.script_buffer,
            &hit_rects,
            &positioned,
            layout_revision,
            epoch,
        );
        sync_scroll_pads_into(&mut self.js, &mut self.script_buffer, &self.scrollbars);
        self.ime_rect = find_caret_rect(tree);
    }

    /// 执行一个动作并返回结果。
    pub fn apply(&mut self, action: Action) -> ActionOutcome {
        match action {
            Action::AdvanceTime { dt_ms } => {
                self.render = RenderState::Dirty;
                if let Err(error) = self.advance(dt_ms) {
                    report_session_error(error);
                }
                ActionOutcome::value(String::new())
            }
            // 各 dispatch/set_* 按需标脏；wheel 仅在状态实际变化时标脏。
            Action::Pointer { x, y, kind } => self.dispatch_pointer(x, y, kind),
            Action::Wheel { x, y, dx, dy } => self.dispatch_wheel(x, y, dx, dy),
            Action::Key { key, code, kind } => self.dispatch_key(&key, &code, kind),
            Action::ResizeViewport { width, height } => {
                self.set_viewport(width, height);
                ActionOutcome::layout(String::new())
            }
            Action::SetDevicePixelRatio { scale } => {
                self.set_device_pixel_ratio(scale);
                ActionOutcome::layout(String::new())
            }
            Action::Eval { script } => {
                self.render = RenderState::Dirty;
                ActionOutcome::value(self.eval(&script))
            }
        }
    }

    /// 在 `(x, y)`（CSS 像素）派发指针事件。
    pub fn dispatch_pointer(&mut self, x: f32, y: f32, kind: PointerKind) -> ActionOutcome {
        use std::fmt::Write as _;
        self.render = RenderState::Dirty;
        self.pointer.move_to(x, y);
        let hit = self.hit_test_node(x, y);
        if let Some(focus_change) = self.update_pointer_dynamic_state(hit, kind) {
            self.script_buffer.clear();
            match focus_change {
                Some(node) => {
                    write!(self.script_buffer, "__zenithSetActiveElement({})", node.0).ok();
                }
                None => self.script_buffer.push_str("__zenithSetActiveElement(-1)"),
            }
            if let Err(error) = self.js.eval(&self.script_buffer) {
                report_js_error(error);
            }
        }
        let target = hit.map(|node| node.0 as i64).unwrap_or(-1);
        let ctor = if kind.uses_pointer_event() {
            "PointerEvent"
        } else {
            "MouseEvent"
        };
        self.script_buffer.clear();
        write!(
            self.script_buffer,
            "__zenithDispatchPointerAt({target}, '{ctor}', '{}', {x}, {y})",
            kind.as_str()
        )
        .ok();
        ActionOutcome::value(self.js.eval(&self.script_buffer).unwrap_or_default())
    }

    /// 更新指针 hover 状态（CSS `:hover`），不派发 DOM 事件。
    ///
    /// 仅当 hover 目标变化时返回 `true` 并标脏。
    pub fn update_hover(&mut self, x: f32, y: f32) -> bool {
        self.pointer.move_to(x, y);
        let hit = self.hit_test_node(x, y);
        let hit_element = hit.and_then(|node| nearest_element(self.js.document(), node));
        if hit_element == self.pointer.hover() {
            return false;
        }
        let changed = apply_hover_element(self.js.document_mut(), hit_element);
        self.pointer.set_hover(hit_element);
        if changed {
            self.render = RenderState::Dirty;
        }
        changed
    }

    /// 更新 hover 并向命中元素派发 `mousemove`；
    /// 仅在 hover 目标变化或 JS 监听修改 DOM 时标脏，返回是否需要重绘。
    pub fn dispatch_mousemove_light(&mut self, x: f32, y: f32) -> bool {
        use std::fmt::Write as _;
        self.pointer.move_to(x, y);
        let hover_changed = self.update_hover(x, y);
        let revision_before = self.js.document().revision();
        let hit = self.hit_test_node(x, y);
        let target = hit.map(|node| node.0 as i64).unwrap_or(-1);
        self.script_buffer.clear();
        write!(
            self.script_buffer,
            "__zenithDispatchPointerAt({target}, 'MouseEvent', 'mousemove', {x}, {y})"
        )
        .ok();
        if let Err(error) = self.js.eval(&self.script_buffer) {
            report_js_error(error);
        }
        let dom_changed = self.js.document().revision() != revision_before;
        if dom_changed {
            self.render = RenderState::Dirty;
        }
        hover_changed || dom_changed
    }

    /// 平滑滚动步进：修改最近滚动容器的 scrollTop/scrollLeft 并派发 scroll，
    /// 不派发 WheelEvent。
    pub fn scroll_by(&mut self, x: f32, y: f32, dx: f32, dy: f32) -> bool {
        let outcome = self.dispatch_scroll(x, y, dx, dy, false);
        outcome.value != "none"
    }

    /// 在 `(x, y)`（CSS 像素）派发滚轮：更新最近滚动容器并派发 `wheel`。
    pub fn dispatch_wheel(&mut self, x: f32, y: f32, dx: f32, dy: f32) -> ActionOutcome {
        self.dispatch_scroll(x, y, dx, dy, true)
    }

    fn dispatch_scroll(
        &mut self,
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
        emit_wheel_event: bool,
    ) -> ActionOutcome {
        self.pointer.move_to(x, y);
        let dx = if dx.is_finite() { dx } else { 0.0 };
        let dy = if dy.is_finite() { dy } else { 0.0 };
        let revision_before = self.js.document().revision();
        let canvas_before = self.js.canvas_store().borrow().total_revision();
        // Rust 已完成命中测试，把起点元素 id 传给 JS。
        let start_id = self
            .hit_test_node(x, y)
            .and_then(|node| nearest_element(self.js.document(), node))
            .map_or(-1, |node| node.0 as i64);
        // 只用布局树识别出的滚动容器（overflow:auto/scroll 且内容超高），
        // 避免虚拟列表高度经 scrollHeight 传播到 body 而整页滚动。
        use std::fmt::Write as _;
        self.script_buffer.clear();
        let script = &mut self.script_buffer;
        script.reserve(256 + self.scrollbars.len() * 4);
        script.push_str("(function(){var ids=[");
        for (index, bar) in self.scrollbars.iter().enumerate() {
            if index > 0 {
                script.push(',');
            }
            write!(script, "{}", bar.node.0 as i64).ok();
        }
        write!(
            script,
            "];var el=(typeof __zenithWrapNode==='function')?__zenithWrapNode({start_id}):null;",
        )
        .ok();
        script.push_str("while(el&&el!==document.documentElement){if(ids.indexOf(el.__id)>=0){");
        write!(
            script,
            "if({dy}!==0)el.scrollTop=el.scrollTop+{dy};if({dx}!==0)el.scrollLeft=el.scrollLeft+{dx};",
        )
        .ok();
        if emit_wheel_event {
            write!(
                script,
                "var ev=new WheelEvent('wheel',{{bubbles:true,cancelable:true,deltaX:{dx},deltaY:{dy},deltaMode:0,clientX:{x},clientY:{y}}});el.dispatchEvent(ev);",
            )
            .ok();
        }
        script.push_str(
            "return el.tagName+(el.id?'#'+el.id:'');}el=el.parentElement;}return 'none';})()",
        );
        let outcome = ActionOutcome::value(self.js.eval(&self.script_buffer).unwrap_or_default());
        // 滚动事件可能触发同步/微任务改 DOM：先排空再判定。
        if let Err(error) = self.js.drain_jobs() {
            report_js_error(error);
        }
        let changed = self.js.document().revision() != revision_before
            || self.js.canvas_store().borrow().total_revision() != canvas_before;
        if changed {
            self.render = RenderState::Dirty;
        }
        outcome
    }

    /// 指针位置是否位于窗口拖动区（`-webkit-app-region: drag`）。
    ///
    /// 返回 `true` 时宿主应执行窗口拖动，而不是把按下派发给页面。
    pub fn pointer_is_draggable(&self, x: f32, y: f32) -> bool {
        use crate::domain::style::AppRegion;
        let Some(hit) = self.hit_test_node(x, y) else {
            return false;
        };
        let document = self.js.document();
        let Some(element) = nearest_element(document, hit) else {
            return false;
        };
        let sheet = Rc::clone(&self.layout_shared.borrow().sheet);
        let style = style_of(document, element, &[&sheet], (self.width, self.height));
        style.app_region == AppRegion::Drag
    }

    /// 更新 hover/active/focus 动态状态；返回 PointerDown 的焦点变化。
    fn update_pointer_dynamic_state(
        &mut self,
        hit: Option<NodeId>,
        kind: PointerKind,
    ) -> Option<Option<NodeId>> {
        let mut focus_change = None;
        let document = self.js.document_mut();
        let hit_element = hit.and_then(|node| nearest_element(document, node));
        if kind == PointerKind::PointerMove {
            document.clear_dynamic_state_bit(ElementStateBit::Hover);
            if let Some(node) = hit_element {
                for element in ancestor_elements_inclusive(document, node) {
                    let _ = document.set_dynamic_state(element, |state| state.hover = true);
                }
            }
        }
        if kind == PointerKind::PointerDown {
            document.clear_dynamic_state_bit(ElementStateBit::Focus);
            let mut focused = None;
            if let Some(node) = hit_element {
                let _ = document.set_dynamic_state(node, |state| state.active = true);
                if is_focusable(document, node) {
                    let _ = document.set_dynamic_state(node, |state| state.focus = true);
                    focused = Some(node);
                }
            }
            focus_change = Some(focused);
        }
        if matches!(
            kind,
            PointerKind::PointerUp | PointerKind::Click | PointerKind::DoubleClick
        ) {
            document.clear_dynamic_state_bit(ElementStateBit::Active);
        }
        if kind == PointerKind::PointerMove {
            self.pointer.set_hover(hit_element);
        }
        focus_change
    }

    /// 取包含 `(x, y)` 的最上层命中盒。
    fn hit_rect_at(&self, x: f32, y: f32) -> Option<HitRect> {
        self.layout_shared
            .borrow()
            .hit_rects
            .iter()
            .rev()
            .copied()
            .find(|rect| rect.contains_point(x, y))
    }

    /// 按布局矩形做命中测试：取绘制顺序上最后一个包含该点的布局盒
    /// （同 `elementFromPoint`），已过滤不参与命中测试的盒。返回原始命中节点。
    fn hit_test_node(&self, x: f32, y: f32) -> Option<NodeId> {
        self.hit_rect_at(x, y).map(|rect| rect.node)
    }

    /// 当前指针位置应使用的鼠标光标（取最上层命中盒的 `cursor`）。
    pub fn cursor_at(&self, x: f32, y: f32) -> CursorKind {
        self.hit_rect_at(x, y)
            .map(|rect| rect.cursor)
            .unwrap_or(CursorKind::Default)
    }

    /// 指针是否落在可见滚动条（轨道）上。
    pub fn pointer_is_scrollbar(&self, x: f32, y: f32) -> bool {
        self.scrollbars.iter().rev().any(|bar| {
            bar.max_scroll > 0.0
                && x >= bar.track.x
                && x <= bar.track.x + bar.track.width
                && y >= bar.track.y
                && y <= bar.track.y + bar.track.height
        })
    }

    /// 在 `(x, y)` 按下：命中滚动条时开始拖拽，返回 `true`（宿主应吞掉页面点击）。
    pub fn scrollbar_drag_start(&mut self, x: f32, y: f32) -> bool {
        let Some(bar) = self.scrollbars.iter().rev().copied().find(|bar| {
            bar.max_scroll > 0.0
                && x >= bar.track.x
                && x <= bar.track.x + bar.track.width
                && y >= bar.track.y
                && y <= bar.track.y + bar.track.height
        }) else {
            return false;
        };
        let in_thumb = y >= bar.thumb.y && y <= bar.thumb.y + bar.thumb.height;
        let grab_offset = if in_thumb {
            (y - bar.thumb.y).clamp(0.0, bar.thumb.height)
        } else {
            bar.thumb.height * 0.5
        };
        self.scrollbar_drag = Some(ScrollbarDrag {
            node: bar.node,
            grab_offset,
        });
        if !in_thumb {
            let _ = self.apply_scrollbar_drag_y(y);
        }
        true
    }

    /// 拖拽中指针移动：更新元素滚动位置并派发 `scroll`。
    pub fn scrollbar_drag_move(&mut self, _x: f32, y: f32) -> bool {
        self.apply_scrollbar_drag_y(y)
    }

    /// 结束滚动条拖拽。
    pub fn scrollbar_drag_end(&mut self) {
        self.scrollbar_drag = None;
    }

    fn apply_scrollbar_drag_y(&mut self, y: f32) -> bool {
        use std::fmt::Write as _;
        let Some(drag) = self.scrollbar_drag else {
            return false;
        };
        let Some(bar) = self
            .scrollbars
            .iter()
            .rev()
            .copied()
            .find(|bar| bar.node == drag.node && bar.max_scroll > 0.0)
        else {
            // 滚动条消失（内容缩短/节点移除）：结束拖拽。
            self.scrollbar_drag = None;
            return false;
        };
        let track_y = bar.track.y;
        let travel = bar.track.height - bar.thumb.height;
        if travel <= 0.5 {
            return false;
        }
        let thumb_top = (y - drag.grab_offset).clamp(track_y, track_y + travel);
        let scroll_top = ((thumb_top - track_y) / travel) * bar.max_scroll;
        let revision_before = self.js.document().revision();
        let canvas_before = self.js.canvas_store().borrow().total_revision();
        self.script_buffer.clear();
        write!(
            self.script_buffer,
            "(function(){{var el=(typeof __zenithWrapNode==='function')?__zenithWrapNode({id}):null;if(!el)return 'none';el.scrollTop={scroll_top};return 'ok';}})()",
            id = drag.node.0 as i64,
            scroll_top = scroll_top,
        )
        .ok();
        let result = self.js.eval(&self.script_buffer).unwrap_or_default();
        if let Err(error) = self.js.drain_jobs() {
            report_js_error(error);
        }
        if self.js.document().revision() != revision_before
            || self.js.canvas_store().borrow().total_revision() != canvas_before
        {
            self.render = RenderState::Dirty;
        }
        result != "none"
    }

    /// 派发键盘事件到当前焦点元素。
    pub fn dispatch_key(&mut self, key: &str, code: &str, kind: KeyKind) -> ActionOutcome {
        self.dispatch_key_with_text(key, code, kind, None)
    }

    /// 派发键盘事件，并在 KeyDown 未阻止默认行为时执行输入框默认编辑
    /// （文本插入、Backspace/Delete、textarea 换行、方向键与 Home/End 选区）。
    pub fn dispatch_key_with_text(
        &mut self,
        key: &str,
        code: &str,
        kind: KeyKind,
        text: Option<&str>,
    ) -> ActionOutcome {
        self.dispatch_key_with_text_modifiers(key, code, kind, text, false, false, false, false)
    }

    /// 带修饰键状态的键盘事件派发。
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_key_with_text_modifiers(
        &mut self,
        key: &str,
        code: &str,
        kind: KeyKind,
        text: Option<&str>,
        ctrl: bool,
        shift: bool,
        alt: bool,
        meta: bool,
    ) -> ActionOutcome {
        self.render = RenderState::Dirty;
        let ctrl = if ctrl { "true" } else { "false" };
        let shift = if shift { "true" } else { "false" };
        let alt = if alt { "true" } else { "false" };
        let meta = if meta { "true" } else { "false" };
        let kind = kind.as_str();
        use std::fmt::Write as _;
        self.script_buffer.clear();
        let script = &mut self.script_buffer;
        script.push_str("(function(){var el=(document.activeElement&&document.activeElement!==document.body)?document.activeElement:(document.body||document);var ev=new KeyboardEvent('");
        script.push_str(kind);
        script.push_str("',{bubbles:true,cancelable:true,key:");
        json_quote_into(script, key);
        script.push_str(",code:");
        json_quote_into(script, code);
        write!(
            script,
            ",ctrlKey:{ctrl},shiftKey:{shift},altKey:{alt},metaKey:{meta}}});el.dispatchEvent(ev);if('{kind}'==='keydown'&&!ev.defaultPrevented&&typeof globalThis.__zenithApplyKeyEdit==='function'){{globalThis.__zenithApplyKeyEdit(",
        )
        .ok();
        json_quote_into(script, key);
        script.push(',');
        json_quote_into(script, code);
        script.push(',');
        match text {
            Some(value) => json_quote_into(script, value),
            None => script.push_str("null"),
        }
        write!(
            script,
            ",el,{ctrl},{shift},{alt},{meta});}}return el.tagName||'document';}})()"
        )
        .ok();
        ActionOutcome::value(self.js.eval(&self.script_buffer).unwrap_or_default())
    }

    /// 输入法提交文本：插入焦点文本控件并派发 `input`。
    pub fn dispatch_text_input(&mut self, text: &str) -> ActionOutcome {
        self.render = RenderState::Dirty;
        self.script_buffer.clear();
        let script = &mut self.script_buffer;
        script.push_str("(function(){if(typeof globalThis.__zenithApplyKeyEdit==='function'){globalThis.__zenithApplyKeyEdit('','',");
        json_quote_into(script, text);
        script.push_str(",null);}return 'ok';})()");
        ActionOutcome::value(self.js.eval(&self.script_buffer).unwrap_or_default())
    }

    /// 更新 CSS 视口尺寸并派发 `resize`。
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.width = width;
        self.height = height;
        self.render = RenderState::Dirty;
        if let Err(error) = self.js.eval(&viewport_script(width, height, self.scale)) {
            report_js_error(error);
        }
        if let Err(error) = self.js.eval("window.dispatchEvent(new Event('resize'));") {
            report_js_error(error);
        }
    }

    /// 设置设备像素比，并按需派发 `resize`。
    pub fn set_device_pixel_ratio(&mut self, scale: f32) {
        let scale = if scale > 0.0 { scale } else { 1.0 };
        let changed = (self.scale - scale).abs() > f32::EPSILON;
        self.scale = scale;
        self.glyphs.set_scale(scale);
        {
            let shared = self.layout_shared.borrow();
            shared.text_engine.borrow_mut().set_scale(scale);
            shared.layout.borrow_mut().set_scale(scale);
        }
        self.render = RenderState::Dirty;
        if let Err(error) = self.js.eval(&format!("window.devicePixelRatio = {scale};")) {
            report_js_error(error);
        }
        if changed {
            if let Err(error) = self
                .js
                .eval(&viewport_script(self.width, self.height, scale))
            {
                report_js_error(error);
            }
            if let Err(error) = self.js.eval("window.dispatchEvent(new Event('resize'));") {
                report_js_error(error);
            }
        }
    }

    /// 投递一条宿主事件给页面（`__zenithDeliverEvent`）。
    pub fn deliver(&mut self, event: HostEvent) {
        self.render = RenderState::Dirty;
        self.script_buffer.clear();
        let script = &mut self.script_buffer;
        script.push_str("__zenithDeliverEvent(");
        json_quote_into(script, &event.name);
        script.push(',');
        json_quote_into(script, &event.payload_json);
        script.push(')');
        if let Err(error) = self.js.eval(&self.script_buffer) {
            report_js_error(error);
        }
        if let Err(error) = self.js.drain_jobs() {
            report_js_error(error);
        }
    }

    /// 推进 `dt_ms` 并产出新一帧。
    pub fn tick(&mut self, dt_ms: f64) -> Result<TickResult, SessionError> {
        self.tick_profiled(dt_ms).map(|(result, _)| result)
    }

    /// 只推进虚拟时钟（含清空 Promise 队列），不布局、不出帧。
    ///
    /// 与浏览器帧一致：先 flush 微任务，再推进时钟跑定时器/rAF。
    pub fn advance(&mut self, dt_ms: f64) -> Result<(), SessionError> {
        // ① 先跑微任务。
        self.js.drain_jobs()?;
        // ② 再跑定时器 + rAF。
        self.js.advance_time(dt_ms)?;
        let animation_changed = self.advance_css_animations(dt_ms);
        if animation_changed {
            self.render = RenderState::Dirty;
        }
        self.advance_caret_blink(dt_ms);
        Ok(())
    }

    /// 推进 CSS 动画（`@keyframes` + `animation-*`），返回是否有变化。
    fn advance_css_animations(&mut self, dt_ms: f64) -> bool {
        // 关键帧目录按当前样式表缓存。
        let (sheet, layout) = {
            let shared = self.layout_shared.borrow();
            (Rc::clone(&shared.sheet), Rc::clone(&shared.layout))
        };
        self.animations.ensure_catalog(&sheet);
        let specs: Vec<(
            crate::domain::document::NodeId,
            Option<crate::domain::style::AnimationSpec>,
        )> = {
            let raw = layout.borrow().animation_specs();
            raw.into_iter()
                .filter_map(|(id, spec)| {
                    spec.map(|spec| (crate::domain::document::NodeId(id), Some(spec)))
                })
                .collect()
        };
        let document_revision = self.js.document().revision();
        let document = self.js.document_mut();
        self.animations
            .tick(dt_ms, document, &specs, document_revision)
    }

    /// 同步 Document 选区；变化时重置闪烁相位并标脏。
    fn sync_caret_selection(&mut self) -> bool {
        let selection = self.js.document().text_selection();
        if !self.caret.sync(selection) {
            return false;
        }
        self.render = RenderState::Dirty;
        true
    }

    /// 推进 caret 闪烁相位：每 `CARET_BLINK_INTERVAL_MS` 翻转一次可见性。
    fn advance_caret_blink(&mut self, dt_ms: f64) {
        if self.sync_caret_selection() {
            // 新选区从可见相位重新计时。
            return;
        }
        if self.caret.advance(dt_ms) {
            self.render = RenderState::Dirty;
        }
    }

    /// 根据当前 DOM 重新布局并构建一帧 Scene（不推进时钟）。
    pub fn frame(&mut self) -> TickResult {
        let (scene, pending, retired, metrics, _stages) = self.build_frame_scene();
        self.mark_frame_consumed();
        TickResult {
            scene,
            pending,
            retired,
            timings: FrameTimings::default(),
            metrics,
        }
    }

    /// 本帧输入指纹。
    fn scene_input_key(&self) -> FrameKey {
        self.current_frame_key()
    }

    /// 把 JS 侧录制的 canvas 命令 flush 成图像，并注入字形缓存供构图使用。
    fn flush_and_inject_canvases(&mut self) {
        self.js.flush_canvases();
        let store = self.js.canvas_store().borrow();
        for (node_id, image, revision) in store.entries() {
            self.glyphs.set_canvas(
                NodeId(node_id),
                image.width,
                image.height,
                &image.rgba,
                revision,
            );
        }
    }

    /// 构建本帧 Scene：布局 → 同步 rect 进 JS → 字形/材质合成。
    ///
    /// Clean 态且输入指纹与上帧一致时直接复用 `last_scene`。
    fn build_frame_scene(&mut self) -> FrameBuildOutput {
        // 先同步 caret 相位再判断 Scene 缓存。
        self.sync_caret_selection();
        self.glyphs.set_caret_visible(self.caret.is_visible());
        // 光栅化 canvas 绘制命令并注入缓存。
        self.flush_and_inject_canvases();
        let key = self.scene_input_key();
        // 仅 Clean 态且指纹命中时复用上一帧 Scene；Dirty 态强制重建。
        if let RenderState::Clean {
            last_scene: Some((scene_key, scene)),
            ..
        } = &self.render
            && *scene_key == key
        {
            let scene = Rc::clone(scene);
            let viewport_area = scene.size[0] as u64 * scene.size[1] as u64;
            let metrics = FrameMetrics {
                layers: scene.layers.len(),
                dirty_area: 0,
                viewport_area,
                dirty_rects: Vec::new(),
            };
            // 只换纹理不换 Scene 的更新（视频帧）：把待上传图像一并带出，
            // 宿主覆盖同一 ContentId 的纹理后重合成同一个 Scene。
            let pending = self.glyphs.take_pending_images();
            let retired = self.glyphs.take_retired_images();
            // 命中时也续期 last_scene，否则会被 mark_frame_consumed 清空。
            self.next_scene = Some((key, Rc::clone(&scene)));
            return (scene, pending, retired, metrics, (0, 0, 0));
        }

        let t_layout = std::time::Instant::now();
        let (sheet_for_frame, text_engine_for_frame, layout_for_frame) = {
            let shared = self.layout_shared.borrow();
            (
                Rc::clone(&shared.sheet),
                Rc::clone(&shared.text_engine),
                Rc::clone(&shared.layout),
            )
        };
        text_engine_for_frame.borrow_mut().begin_frame();
        // ResizeObserver 收敛循环：sync_rects 触发的 RO 回调可能改 DOM，
        // 需重新布局再同步；用有限轮数防无限循环。
        const MAX_RO_ROUNDS: usize = 5;
        let mut revision_before = self.js.document().revision();
        let mut ro_rounds = 0usize;
        let (scene, pending, t_rects, t_scene) = loop {
            let round_layout_revision = self.js.document().layout_revision();
            let font = self.layout_shared.borrow().font;
            let mut layout_guard = layout_for_frame.borrow_mut();
            let mut text_engine_guard = text_engine_for_frame.borrow_mut();
            let (tree_ref, previous_tree, tree_alloc_generation) =
                layout_guard.layout_with_previous(
                    self.js.document(),
                    &[&sheet_for_frame],
                    (self.width, self.height),
                    Some(&*text_engine_guard as &dyn TextShaper),
                    font,
                );
            // 文本层模板缓存按（布局身份 ^ 布局树分配代际）失效：布局被重建（新分配
            // LayoutBox 地址可能被分配器复用）时必刷新，纯滚动原地平移时身份不变可复用。
            self.glyphs.begin_scene_identity(
                scene_layout_identity(
                    round_layout_revision,
                    self.width,
                    self.height,
                    self.scale,
                ) ^ tree_alloc_generation,
            );
            // 解析布局阶段的未知图片尺寸（必要时登记远程下载）；尺寸变化时重排。
            let image_generation = self.image_sizes.borrow().generation();
            resolve_pending_image_sizes(&mut self.glyphs, &self.image_sizes);
            if self.image_sizes.borrow().generation() != image_generation
                && ro_rounds + 1 < MAX_RO_ROUNDS
            {
                ro_rounds += 1;
                drop(text_engine_guard);
                drop(layout_guard);
                continue;
            }
            let hit_rects = Rc::new(collect_hit_rects(tree_ref));
            let positioned = collect_positioned_nodes(tree_ref);
            let layout_revision = round_layout_revision;
            // 布局 revision 未变且仅发生平移：增量更新 JS rect 表。
            let shift = {
                let shared = self.layout_shared.borrow();
                if shared.last_synced_layout_revision == Some(layout_revision) {
                    translation_shifts(&shared.hit_rects, &hit_rects)
                } else {
                    None
                }
            };
            let t_rects = std::time::Instant::now();
            let shifted = shift.is_some();
            let horizontal_shift = shift
                .as_ref()
                .is_some_and(|shifts| shifts.iter().any(|(_, dx, _, _, _)| dx.abs() > 0.001));
            // 纯垂直平移不改变 caret x 表。
            if !shifted || horizontal_shift {
                let caret_x_tables = collect_caret_x_tables(tree_ref, self.js.document());
                if caret_x_tables != self.caret_x_tables {
                    sync_caret_x_tables_into(
                        &mut self.js,
                        &mut self.script_buffer,
                        &caret_x_tables,
                    );
                    self.caret_x_tables = caret_x_tables;
                }
            }
            let (hit_rects_for_hover, epoch) = {
                let mut shared = self.layout_shared.borrow_mut();
                shared.hit_rects = Rc::clone(&hit_rects);
                shared.last_synced_layout_revision = Some(layout_revision);
                shared.last_synced_style_revision = Some(self.js.document().style_state_revision());
                shared.measure_epoch = shared.measure_epoch.wrapping_add(1);
                (Rc::clone(&shared.hit_rects), shared.measure_epoch)
            };
            if let Some(shifts) = shift {
                shift_rects_into(
                    &mut self.js,
                    &mut self.script_buffer,
                    &shifts,
                    layout_revision,
                    epoch,
                );
            } else {
                sync_rects_into(
                    &mut self.js,
                    &mut self.script_buffer,
                    &hit_rects,
                    &positioned,
                    layout_revision,
                    epoch,
                );
            }
            self.scrollbars = collect_scrollbars(tree_ref);
            // 内边距只在真实重排时变化。
            if !shifted {
                sync_scroll_pads_into(&mut self.js, &mut self.script_buffer, &self.scrollbars);
            }
            // 无聚焦选区时无需查找 caret。
            self.ime_rect = if self.caret.selection().is_some() {
                find_caret_rect(tree_ref)
            } else {
                None
            };
            // 指针静止时内容可能因滚动/动画/样式变化而移动，按最新命中矩形重算 hover；
            // 目标变化会递增 revision，让收敛循环再布局。
            if let Some((px, py)) = self.pointer.position() {
                let next_hover = hover_element_at(&hit_rects_for_hover, self.js.document(), px, py);
                if next_hover != self.pointer.hover() {
                    let _ = apply_hover_element(self.js.document_mut(), next_hover);
                    self.pointer.set_hover(next_hover);
                    notify_hover_target_js(&mut self.js, next_hover, px, py);
                }
            }
            let t_scene = std::time::Instant::now();
            let revision_after = self.js.document().revision();
            let converged = revision_after == revision_before || ro_rounds + 1 >= MAX_RO_ROUNDS;
            revision_before = revision_after;
            ro_rounds += 1;
            if !converged {
                // RO 回调改了 DOM：丢弃本轮布局，进入下一轮。
                drop(text_engine_guard);
                drop(layout_guard);
                continue;
            }
            let t_scene_build = std::time::Instant::now();
            let built = if self.glyphs.subtree_cache_enabled() {
                let unscaled =
                    self.glyphs
                        .build_scene_cached(tree_ref, &mut text_engine_guard, previous_tree);
                scale_scene_rc(unscaled, self.scale)
            } else {
                Rc::new(
                    self.glyphs
                        .build_scene(tree_ref, &mut text_engine_guard)
                        .scaled(self.scale),
                )
            };
            if scene_probe_enabled() {
                eprintln!(
                    "[lx-scene-probe] build+scale={}us layers={}",
                    t_scene_build.elapsed().as_micros(),
                    built.layers.len(),
                );
            }
            drop(text_engine_guard);
            drop(layout_guard);
            let pending = self.glyphs.take_pending_images();
            break (built, pending, t_rects, t_scene);
        };
        let t_done = std::time::Instant::now();
        let metrics = self.take_frame_metrics(&scene);
        // 暂存本帧指纹与 Scene，供 mark_frame_consumed 写入 Clean.last_scene。
        self.next_scene = Some((key, Rc::clone(&scene)));
        let retired = self.glyphs.take_retired_images();
        (
            scene,
            pending,
            retired,
            metrics,
            (
                (t_rects - t_layout).as_micros() as u64,
                (t_scene - t_rects).as_micros() as u64,
                (t_done - t_scene).as_micros() as u64,
            ),
        )
    }

    /// 计算本帧相对上一帧的脏区指标。
    fn take_frame_metrics(&self, scene: &Rc<Scene>) -> FrameMetrics {
        let previous = match &self.render {
            RenderState::Clean {
                last_scene: Some((_, s)),
                ..
            } => Some(&**s),
            _ => None,
        };
        crate::services::frame_metrics::diff_scene(previous, scene)
    }

    /// 记录本帧已提交并转入 Clean 态。
    fn mark_frame_consumed(&mut self) {
        let last_committed = self.current_frame_key();
        let next_scene = self.next_scene.take();
        self.render = RenderState::Clean {
            last_committed,
            last_scene: next_scene,
        };
    }

    /// 与 [`Self::tick`] 相同，另返回各阶段耗时。
    pub fn tick_profiled(
        &mut self,
        dt_ms: f64,
    ) -> Result<(TickResult, FrameTimings), SessionError> {
        let t0 = std::time::Instant::now();
        self.advance(dt_ms)?;
        let t1 = std::time::Instant::now();

        let (scene, pending, retired, metrics, (layout_us, rects_us, scene_us)) =
            self.build_frame_scene();
        self.mark_frame_consumed();

        let timings = FrameTimings {
            advance_us: (t1 - t0).as_micros() as u64,
            layout_us,
            rects_us,
            scene_us,
        };
        Ok((
            TickResult {
                scene,
                pending,
                retired,
                timings,
                metrics,
            },
            timings,
        ))
    }
}

/// 解析布局阶段登记的未知图片尺寸并回写共享表（未知远程图会登记宿主下载）。
fn resolve_pending_image_sizes(
    glyphs: &mut GlyphCache,
    image_sizes: &Rc<RefCell<ImageIntrinsicSizes>>,
) {
    let pending = image_sizes.borrow_mut().take_pending();
    if pending.is_empty() {
        return;
    }
    for url in pending {
        let size = glyphs
            .intrinsic_image_size(&url)
            .map(|(width, height)| (width as f32, height as f32));
        image_sizes.borrow_mut().resolve(&url, size);
    }
}

/// 把未缩放 Scene 的共享快照按 DPR 缩放（`scale == 1` 时直接复用）。
fn scale_scene_rc(unscaled: Rc<Scene>, scale: f32) -> Rc<Scene> {
    if scale <= 0.0 || scale.is_nan() || (scale - 1.0).abs() < f32::EPSILON {
        unscaled
    } else {
        Rc::new((*unscaled).clone().scaled(scale))
    }
}

/// 把文本编码为 JSON 字符串字面量并追加到 `out`。
fn json_quote_into(out: &mut String, text: &str) {
    use std::fmt::Write as _;
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => {
                write!(out, "\\u{:04x}", ch as u32).ok();
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}

/// 把视口尺寸/DPR 同步进 JS。
fn viewport_script(width: f32, height: f32, dpr: f32) -> String {
    format!(
        r#"(function(){{
            var w = {width}, h = {height}, dpr = {dpr};
            window.innerWidth = w;
            window.innerHeight = h;
            window.outerWidth = w;
            window.outerHeight = h;
            window.devicePixelRatio = dpr;
            window.screenWidth = w;
            window.screenHeight = h;
            if (window.screen) {{
                window.screen.width = w;
                window.screen.height = h;
                window.screen.availWidth = w;
                window.screen.availHeight = h;
            }}
        }})()"#
    )
}

/// 把布局树坐标写入 JS 侧 `__zenithSetRects`。
fn sync_rects_into(
    js: &mut JsRuntime,
    script: &mut String,
    rects: &[HitRect],
    positioned: &[u32],
    layout_revision: u64,
    epoch: u64,
) {
    if rects.is_empty() {
        return;
    }
    use std::fmt::Write as _;
    script.clear();
    script.reserve(rects.len() * 36 + 64);
    script.push_str("__zenithSetRects([");
    for (index, rect) in rects.iter().enumerate() {
        if index > 0 {
            script.push(',');
        }
        let hit = if rect.hit_testable { 1 } else { 0 };
        match rect.clip {
            Some(clip) => {
                write!(
                    script,
                    "[{},{},{},{},{},{},{},{},{},{}]",
                    rect.node.0,
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                    hit,
                    clip.x,
                    clip.y,
                    clip.width,
                    clip.height
                )
                .ok();
            }
            None => {
                write!(
                    script,
                    "[{},{},{},{},{},{}]",
                    rect.node.0, rect.x, rect.y, rect.width, rect.height, hit
                )
                .ok();
            }
        }
    }
    write!(
        script,
        "],{layout_revision},{epoch});__zenithSetPositionedNodes(["
    )
    .ok();
    for (index, node) in positioned.iter().enumerate() {
        if index > 0 {
            script.push(',');
        }
        write!(script, "{node}").ok();
    }
    script.push_str("])");
    if let Err(error) = js.eval(script) {
        report_js_error(error);
    }
}

/// 把滚动容器的下/右内边距同步进 JS 侧 `__zenithSetScrollPads`。
fn sync_scroll_pads_into(js: &mut JsRuntime, script: &mut String, scrollbars: &[ScrollbarInfo]) {
    use std::fmt::Write as _;
    script.clear();
    script.reserve(scrollbars.len() * 24 + 40);
    script.push_str("__zenithSetScrollPads([");
    for (index, bar) in scrollbars.iter().enumerate() {
        if index > 0 {
            script.push(',');
        }
        write!(
            script,
            "[{}, {}, {}]",
            bar.node.0, bar.pad_bottom, bar.pad_right
        )
        .ok();
    }
    script.push_str("])");
    if let Err(error) = js.eval(script) {
        report_js_error(error);
    }
}

/// 当前场景布局身份（layout_revision + 视口 + DPR）。
fn scene_layout_identity(layout_revision: u64, width: f32, height: f32, scale: f32) -> u64 {
    layout_revision.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (width.to_bits() as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ (height.to_bits() as u64).wrapping_mul(0x94D0_49BB_1331_11EB)
        ^ (scale.to_bits() as u64).rotate_left(29)
}

/// 单节点的平移量：(节点, dx, dy, clip_dx, clip_dy)。
type TranslationShift = (NodeId, f32, f32, f32, f32);

/// 比较两帧命中矩形：若结构与尺寸一致、仅坐标平移，返回每节点的
/// `(dx, dy, clip_dx, clip_dy)`（只含非零项）。
fn translation_shifts(old: &[HitRect], new: &[HitRect]) -> Option<Vec<TranslationShift>> {
    if old.len() != new.len() {
        return None;
    }
    let mut shifts = Vec::with_capacity(new.len());
    for (a, b) in old.iter().zip(new.iter()) {
        if a.node != b.node
            || a.cursor != b.cursor
            || a.hit_testable != b.hit_testable
            || (a.width - b.width).abs() > 0.01
            || (a.height - b.height).abs() > 0.01
            || a.clip.is_some() != b.clip.is_some()
        {
            return None;
        }
        let (clip_dx, clip_dy) = match (a.clip, b.clip) {
            (Some(ca), Some(cb)) => {
                if (ca.width - cb.width).abs() > 0.01 || (ca.height - cb.height).abs() > 0.01 {
                    return None;
                }
                (cb.x - ca.x, cb.y - ca.y)
            }
            _ => (0.0, 0.0),
        };
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        if dx.abs() > 0.001 || dy.abs() > 0.001 || clip_dx.abs() > 0.001 || clip_dy.abs() > 0.001 {
            shifts.push((b.node, dx, dy, clip_dx, clip_dy));
        }
    }
    Some(shifts)
}

/// 把滚动平移增量写入 JS 的 layoutRects。
fn shift_rects_into(
    js: &mut JsRuntime,
    script: &mut String,
    shifts: &[TranslationShift],
    layout_revision: u64,
    epoch: u64,
) {
    if shifts.is_empty() {
        return;
    }
    use std::fmt::Write as _;
    script.clear();
    script.reserve(shifts.len() * 30 + 64);
    script.push_str("__zenithShiftRects([");
    for (index, (node, dx, dy, clip_dx, clip_dy)) in shifts.iter().enumerate() {
        if index > 0 {
            script.push(',');
        }
        write!(script, "[{},{},{},{},{}]", node.0, dx, dy, clip_dx, clip_dy).ok();
    }
    write!(script, "],{layout_revision},{epoch})").ok();
    if let Err(error) = js.eval(script) {
        report_js_error(error);
    }
}

/// 把各输入控件的「UTF-16 光标位置 → CSS x」表写入 JS 侧 `__zenithSetCaretXTables`。
fn sync_caret_x_tables_into(
    js: &mut JsRuntime,
    script: &mut String,
    tables: &[(NodeId, Vec<(usize, f32)>)],
) {
    use std::fmt::Write as _;
    script.clear();
    script.push_str("__zenithSetCaretXTables([");
    for (i, (node, table)) in tables.iter().enumerate() {
        if i > 0 {
            script.push(',');
        }
        write!(script, "[{},[", node.0).ok();
        for (j, (offset, x)) in table.iter().enumerate() {
            if j > 0 {
                script.push(',');
            }
            write!(script, "[{},{}]", offset, x).ok();
        }
        script.push_str("]]");
    }
    script.push_str("])");
    if let Err(error) = js.eval(script) {
        report_js_error(error);
    }
}

/// 收集布局树里每个 `<input>` 的 UTF-16 光标位置 → CSS x 表。
///
/// 行首 = 盒左边 + `indent_offset` + `align_offset`；每个字形簇起点是一个光标位置，
/// 末尾补上 `value` 长度处的位置。
fn collect_caret_x_tables(
    tree: &LayoutTree,
    document: &Document,
) -> Vec<(NodeId, Vec<(usize, f32)>)> {
    fn visit(
        box_node: &LayoutBox,
        document: &Document,
        out: &mut Vec<(NodeId, Vec<(usize, f32)>)>,
    ) {
        if let Some(element) = document.element(box_node.node)
            && element.tag_name() == "input"
            && !box_node.text_lines.is_empty()
        {
            let line = &box_node.text_lines[0];
            let value = document.get_attribute(box_node.node, "value").unwrap_or("");
            let base_x = box_node.rect.x + line.indent_offset + line.align_offset;
            let end_utf16 = value.encode_utf16().count();
            let mut table: Vec<(usize, f32)> = Vec::new();
            if !line.glyphs.is_empty() {
                let mut cumulative = 0.0f32;
                let mut prev_byte = 0usize;
                let mut prev_utf16 = 0usize;
                for glyph in &line.glyphs {
                    let byte = (glyph.cluster as usize).min(value.len());
                    let byte = value.floor_char_boundary(byte);
                    // 整形输出通常按 cluster 升序；按增量累计使总复杂度 O(文本长度 + 字形数)。
                    let utf16 = if byte >= prev_byte {
                        prev_utf16 + value[prev_byte..byte].encode_utf16().count()
                    } else {
                        value[..byte].encode_utf16().count()
                    };
                    table.push((utf16, base_x + cumulative));
                    cumulative += glyph.x_advance;
                    prev_byte = byte;
                    prev_utf16 = utf16;
                }
                table.push((end_utf16, base_x + cumulative));
            } else {
                // 无字体整形时按行宽线性分摊到每个 UTF-16 位置。
                let span = if line.width > 0.0 {
                    line.width
                } else {
                    box_node
                        .caret
                        .map(|c| (c.x - base_x).max(0.0))
                        .unwrap_or(0.0)
                };
                if end_utf16 > 0 && span > 0.0 {
                    let per = span / end_utf16 as f32;
                    for i in 0..=end_utf16 {
                        table.push((i, base_x + per * i as f32));
                    }
                } else {
                    table.push((0, base_x));
                    table.push((end_utf16, base_x + span));
                }
            }
            table.dedup_by_key(|(offset, _)| *offset);
            if !table.is_empty() {
                out.push((box_node.node, table));
            }
        }
        for child in &box_node.children {
            visit(child, document, out);
        }
    }
    let mut out = Vec::new();
    if let Some(root) = &tree.root {
        visit(root, document, &mut out);
    }
    out
}

/// 找布局树里第一个带 caret 的盒，返回绝对 CSS 矩形（x, y, w, h）。
fn find_caret_rect(tree: &LayoutTree) -> Option<(f32, f32, f32, f32)> {
    fn visit(box_node: &LayoutBox, out: &mut Option<(f32, f32, f32, f32)>) {
        if out.is_some() {
            return;
        }
        if let Some(caret) = &box_node.caret {
            *out = Some((
                box_node.rect.x + caret.x,
                box_node.rect.y + caret.y,
                caret.width.max(1.0),
                caret.height.max(1.0),
            ));
            return;
        }
        for child in &box_node.children {
            visit(child, out);
            if out.is_some() {
                return;
            }
        }
    }
    let mut out = None;
    if let Some(root) = &tree.root {
        visit(root, &mut out);
    }
    out
}

/// 按绘制顺序收集布局盒的命中矩形快照。
fn collect_hit_rects(tree: &LayoutTree) -> Vec<HitRect> {
    let mut out = Vec::new();
    if let Some(root) = &tree.root {
        collect_hit_rects_into(root, None, &mut out);
    }
    out
}

/// 收集布局树中 `position != static` 的节点（供 JS `offsetParent` 使用）。
fn collect_positioned_nodes(tree: &LayoutTree) -> Vec<u32> {
    fn visit(box_node: &LayoutBox, out: &mut Vec<u32>) {
        if !matches!(box_node.position, crate::domain::style::Position::Static) {
            out.push(box_node.node.0);
        }
        for child in &box_node.children {
            visit(child, out);
        }
    }
    let mut out = Vec::new();
    if let Some(root) = &tree.root {
        visit(root, &mut out);
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// 收集当前布局树里的滚动条几何。
fn collect_scrollbars(tree: &LayoutTree) -> Vec<ScrollbarInfo> {
    let mut out = Vec::new();
    if let Some(root) = &tree.root {
        collect_scrollbars_into(root, &mut out);
    }
    out
}

fn collect_scrollbars_into(box_node: &LayoutBox, out: &mut Vec<ScrollbarInfo>) {
    // 后序遍历：子盒先、容器滚动条最后（层级更高）。
    for child in &box_node.children {
        collect_scrollbars_into(child, out);
    }
    if let Some(bar) = &box_node.scrollbar {
        // 下/右内边距 = 边框盒 − 内容盒。
        let pad_bottom = (box_node.rect.y + box_node.rect.height
            - (box_node.content_rect.y + box_node.content_rect.height))
            .max(0.0);
        let pad_right = (box_node.rect.x + box_node.rect.width
            - (box_node.content_rect.x + box_node.content_rect.width))
            .max(0.0);
        out.push(ScrollbarInfo {
            node: box_node.node,
            track: bar.track,
            thumb: bar.thumb,
            max_scroll: bar.max_scroll,
            pad_bottom,
            pad_right,
        });
    }
}

/// 两个裁剪矩形求交（空交集保留 0 宽高）。
fn intersect_clip_rect(a: LayoutRect, b: LayoutRect) -> LayoutRect {
    let left = a.x.max(b.x);
    let top = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    LayoutRect::new(left, top, (right - left).max(0.0), (bottom - top).max(0.0))
}

/// `clip` 为祖先 `overflow` 裁剪区交集；本盒自身不被自身 `overflow` 裁剪，
/// 只把裁剪向下传递。
fn collect_hit_rects_into(box_node: &LayoutBox, clip: Option<LayoutRect>, out: &mut Vec<HitRect>) {
    // 隐藏或 pointer-events:none 的盒不参与命中测试，但几何仍要进 layoutRects
    // （供 scrollHeight 等撑起可滚动区域）。
    let hit_testable =
        box_node.visible && box_node.pointer_events != crate::domain::style::PointerEvents::None;
    let r = &box_node.rect;
    out.push(HitRect {
        node: box_node.node,
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
        cursor: box_node.cursor,
        hit_testable,
        clip,
    });
    let child_clip = if box_node.clips_overflow {
        Some(match clip {
            Some(ancestor) => intersect_clip_rect(ancestor, *r),
            None => *r,
        })
    } else {
        clip
    };
    for child in &box_node.children {
        collect_hit_rects_into(child, child_clip, out);
    }
}

/// 从根到目标依次计算样式（逐级继承父样式）。
fn style_of(
    document: &Document,
    node: NodeId,
    sheets: &[&ParsedStylesheet],
    viewport: (f32, f32),
) -> ComputedStyle {
    let mut chain = Vec::new();
    let mut cur = Some(node);
    while let Some(n) = cur {
        if document.element(n).is_some() {
            chain.push(n);
        }
        cur = document.parent(n).ok().flatten();
    }
    chain.reverse();
    let mut result: Option<ComputedStyle> = None;
    for n in chain {
        let cascaded = cascade_style(document, n, sheets, viewport);
        result = Some(compute_style_from_cascade(
            document,
            n,
            &cascaded,
            result.as_ref(),
        ));
    }
    result.unwrap_or_default()
}

/// 把诊断信息导出为 `serde_json::Value`。
fn dump_diagnostics(session: &RuntimeSession, selectors: &[&str]) -> serde_json::Value {
    use crate::domain::style::{Dimension, Rgba};
    use serde_json::json;

    let document = session.js.document();
    let sheet = Rc::clone(&session.layout_shared.borrow().sheet);
    let sheets: [&ParsedStylesheet; 1] = [&sheet];
    let viewport = (session.width, session.height);
    let hit_rects = Rc::clone(&session.layout_shared.borrow().hit_rects);

    fn round2(v: f32) -> f32 {
        (v * 100.0).round() / 100.0
    }
    fn dim(d: &Dimension, basis: f32) -> serde_json::Value {
        d.resolve_px(basis)
            .map(|px| json!(round2(px)))
            .unwrap_or(serde_json::Value::Null)
    }
    fn rgba(c: &Rgba) -> serde_json::Value {
        json!(format!(
            "rgba({},{},{},{})",
            c.r,
            c.g,
            c.b,
            round2(f32::from(c.a) / 255.0)
        ))
    }
    fn lower(v: impl std::fmt::Debug) -> String {
        format!("{v:?}").to_ascii_lowercase()
    }
    /// Display 的 CSS 关键字序列化。
    fn display_css(d: crate::domain::style::Display) -> String {
        use crate::domain::style::Display;
        match d {
            Display::Block => "block".to_owned(),
            Display::ListItem => "list-item".to_owned(),
            Display::Inline => "inline".to_owned(),
            Display::InlineBlock => "inline-block".to_owned(),
            Display::Flex => "flex".to_owned(),
            Display::InlineFlex => "inline-flex".to_owned(),
            Display::Grid => "grid".to_owned(),
            Display::InlineGrid => "inline-grid".to_owned(),
            Display::Table => "table".to_owned(),
            Display::InlineTable => "inline-table".to_owned(),
            Display::TableRowGroup => "table-row-group".to_owned(),
            Display::TableHeaderGroup => "table-header-group".to_owned(),
            Display::TableFooterGroup => "table-footer-group".to_owned(),
            Display::TableRow => "table-row".to_owned(),
            Display::TableCell => "table-cell".to_owned(),
            Display::TableColumn => "table-column".to_owned(),
            Display::TableColumnGroup => "table-column-group".to_owned(),
            Display::TableCaption => "table-caption".to_owned(),
            Display::None => "none".to_owned(),
            Display::Contents => "contents".to_owned(),
            Display::Other => "other".to_owned(),
        }
    }
    fn sides(v: &crate::domain::style::Sides<Dimension>, basis: f32) -> serde_json::Value {
        json!([
            dim(&v.top, basis),
            dim(&v.right, basis),
            dim(&v.bottom, basis),
            dim(&v.left, basis),
        ])
    }
    // 支持后代选择器：按空白分级，每级为 tag / #id / .class / [attr="value"] 组合。
    fn resolve_one(document: &Document, sel: &str, scope: Option<NodeId>) -> Option<NodeId> {
        let mut rest = sel.trim();
        let mut tag: Option<&str> = None;
        let mut id: Option<&str> = None;
        let mut classes: Vec<&str> = Vec::new();
        let mut attrs: Vec<(&str, String)> = Vec::new();
        while !rest.is_empty() {
            if let Some(r) = rest.strip_prefix('#') {
                let end = r.find(['.', '[', '#']).unwrap_or(r.len());
                id = Some(&r[..end]);
                rest = &r[end..];
            } else if let Some(r) = rest.strip_prefix('.') {
                let end = r.find(['.', '[', '#']).unwrap_or(r.len());
                classes.push(&r[..end]);
                rest = &r[end..];
            } else if let Some(r) = rest.strip_prefix('[') {
                let end = r.find(']')?;
                let inner = &r[..end];
                if let Some(eq) = inner.find('=') {
                    let attr = inner[..eq].trim();
                    let raw = inner[eq + 1..].trim();
                    attrs.push((attr, raw.trim_matches('"').trim_matches('\'').to_owned()));
                } else {
                    attrs.push((inner.trim(), String::new()));
                }
                rest = &r[end + 1..];
            } else {
                let end = rest.find(['.', '[', '#']).unwrap_or(rest.len());
                tag = Some(&rest[..end]);
                rest = &rest[end..];
            }
        }
        let root = scope
            .or_else(|| document.document_element())
            .unwrap_or_else(|| document.document_node());
        let all = document.preorder(root).ok()?;
        all.into_iter().find(|&n| {
            let e = match document.element(n) {
                Some(e) => e,
                None => return false,
            };
            if tag.is_some_and(|t| e.tag_name() != t) {
                return false;
            }
            if id.is_some_and(|w| document.get_attribute(n, "id") != Some(w)) {
                return false;
            }
            if classes.iter().any(|c| !document.has_class(n, c)) {
                return false;
            }
            for (attr, want) in &attrs {
                match document.get_attribute(n, attr) {
                    None => return false,
                    Some(got) if !want.is_empty() && got != want.as_str() => return false,
                    _ => {}
                }
            }
            true
        })
    }
    fn resolve_selector(document: &Document, sel: &str) -> Option<NodeId> {
        let mut scope: Option<NodeId> = None;
        for part in sel.split_whitespace() {
            scope = Some(resolve_one(document, part, scope)?);
        }
        scope
    }

    let basis = viewport.0;
    let mut entries = Vec::new();
    for &sel in selectors {
        let node = resolve_selector(document, sel);
        let mut entry = json!({ "selector": sel, "found": node.is_some() });
        let Some(node) = node else {
            entries.push(entry);
            continue;
        };
        let element = document.element(node);
        let tag = element.map(|e| e.tag_name().to_owned()).unwrap_or_default();
        let id = document.get_attribute(node, "id").unwrap_or("").to_owned();
        let class = document
            .get_attribute(node, "class")
            .unwrap_or("")
            .to_owned();

        let style = style_of(document, node, &sheets, viewport);
        let l2 = json!({
            "display": display_css(style.display),
            "position": lower(style.position),
            "color": rgba(&style.color),
            "background_color": style.background_color.as_ref().map(rgba).unwrap_or(serde_json::Value::Null),
            "font_size": round2(style.font_size),
            "font_weight": round2(style.font_weight),
            "line_height": match style.line_height {
                crate::domain::style::LineHeight::Normal => json!("normal"),
                crate::domain::style::LineHeight::Number(n) => json!(round2(n)),
                crate::domain::style::LineHeight::Px(px) => json!(round2(px)),
            },
            "padding": sides(&style.padding, basis),
            "margin": sides(&style.margin, basis),
            "width": dim(&style.width, basis),
            "height": dim(&style.height, viewport.1),
            "opacity": round2(style.opacity),
            "visibility": lower(style.visibility),
            "border_radius": json!(style.border_radius.iter().map(|d| dim(d, basis)).collect::<Vec<_>>()),
            "overflow_x": lower(style.overflow_x),
            "overflow_y": lower(style.overflow_y),
            "text_align": lower(style.text_align),
            "justify_content": lower(style.justify_content),
            "align_items": lower(style.align_items),
            "flex_direction": lower(style.flex_direction),
            "gap": json!([dim(&style.row_gap, basis), dim(&style.column_gap, basis)]),
            "before": json!(style.before.is_some()),
            "after": json!(style.after.is_some()),
        });

        let l3_rect = hit_rects
            .iter()
            .find(|h| h.node == node)
            .map(|h| json!([round2(h.x), round2(h.y), round2(h.width), round2(h.height)]))
            .unwrap_or(serde_json::Value::Null);

        let attrs: serde_json::Map<String, serde_json::Value> = element
            .map(|e| {
                e.attributes()
                    .iter()
                    .map(|(k, v)| (k.clone(), json!(v)))
                    .collect()
            })
            .unwrap_or_default();
        // 直属子元素（tag + 布局矩形）。
        let child_rects: Vec<serde_json::Value> = document
            .children(node)
            .map(|children| {
                children
                    .iter()
                    .map(|&c| {
                        let ctag = document
                            .element(c)
                            .map(|e| e.tag_name().to_owned())
                            .unwrap_or_default();
                        let cid = document.get_attribute(c, "id").unwrap_or("").to_owned();
                        let cclass = document.get_attribute(c, "class").unwrap_or("").to_owned();
                        let cstyle = document.get_attribute(c, "style").unwrap_or("").to_owned();
                        let cdisplay = style_of(document, c, &sheets, viewport).display;
                        let cdisplay = lower(cdisplay);
                        let crect = hit_rects
                            .iter()
                            .find(|h| h.node == c)
                            .map(|h| {
                                json!([round2(h.x), round2(h.y), round2(h.width), round2(h.height)])
                            })
                            .unwrap_or(serde_json::Value::Null);
                        let grandchildren: Vec<serde_json::Value> = document.children(c)
                            .map(|cs| cs.iter().take(8).map(|&g| {
                                let gtag = document.element(g).map(|e| e.tag_name().to_owned()).unwrap_or_default();
                                let gclass = document.get_attribute(g, "class").unwrap_or("").to_owned();
                                let gid = document.get_attribute(g, "id").unwrap_or("").to_owned();
                                let gstyle = document.get_attribute(g, "style").unwrap_or("").to_owned();
                                let gdisplay = lower(style_of(document, g, &sheets, viewport).display);
                                let gwh = json!([
                                    document.get_attribute(g, "width"),
                                    document.get_attribute(g, "height"),
                                    document.get_attribute(g, "viewBox").or_else(|| document.get_attribute(g, "viewbox"))
                                ]);
                                let grect = hit_rects.iter().find(|h| h.node == g)
                                    .map(|h| json!([round2(h.x), round2(h.y), round2(h.width), round2(h.height)]))
                                    .unwrap_or(serde_json::Value::Null);
                                json!({ "tag": gtag, "id": gid, "class": gclass, "style": gstyle, "display": gdisplay, "widthHeightViewBox": gwh, "rect": grect })
                            }).collect())
                            .unwrap_or_default();
                        json!({ "tag": ctag, "id": cid, "class": cclass, "style": cstyle, "display": cdisplay, "rect": crect, "children": grandchildren })
                    })
                    .collect()
            })
            .unwrap_or_default();
        entry["tag"] = json!(tag);
        entry["id"] = json!(id);
        entry["class"] = json!(class);
        entry["attrs"] = json!(attrs);
        entry["children"] = json!(child_rects);
        entry["l2"] = l2;
        entry["l3"] = json!({ "rect": l3_rect });
        entries.push(entry);
    }
    json!({ "viewport": [viewport.0, viewport.1], "entries": entries })
}

/// 节点的祖先元素 id 链（诊断辅助）。
#[allow(dead_code)]
fn ancestor_elements(document: &Document, node: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut current = document.parent(node).ok().flatten();
    while let Some(id) = current {
        if document.element(id).is_some() {
            out.push(id);
        }
        current = document.parent(id).ok().flatten();
    }
    out
}

fn nearest_element(document: &Document, node: NodeId) -> Option<NodeId> {
    if document.element(node).is_some() {
        return Some(node);
    }
    let mut current = document.parent(node).ok().flatten();
    while let Some(id) = current {
        if document.element(id).is_some() {
            return Some(id);
        }
        current = document.parent(id).ok().flatten();
    }
    None
}

fn ancestor_elements_inclusive(document: &Document, node: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut current = Some(node);
    while let Some(id) = current {
        if document.element(id).is_some() {
            out.push(id);
        }
        current = document.parent(id).ok().flatten();
    }
    out
}

/// 把 `:hover` 动态状态切到 `hit_element`，返回状态是否发生变化。
fn apply_hover_element(document: &mut Document, hit_element: Option<NodeId>) -> bool {
    let mut changed = document.clear_dynamic_state_bit(ElementStateBit::Hover);
    if let Some(node) = hit_element {
        for element in ancestor_elements_inclusive(document, node) {
            changed |= document.set_dynamic_state(element, |state| state.hover = true);
        }
    }
    changed
}

/// 按布局矩形快照取点下的元素。
fn hover_element_at(rects: &[HitRect], document: &Document, x: f32, y: f32) -> Option<NodeId> {
    for rect in rects.iter().rev() {
        if rect.contains_point(x, y) {
            return nearest_element(document, rect.node);
        }
    }
    None
}

/// 场景 probe 开关：首次读环境变量后缓存，避免每帧 `std::env::var_os` 查找。
fn scene_probe_enabled() -> bool {
    static PROBE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PROBE.get_or_init(|| std::env::var_os("ZEN_SCENE_PROBE").is_some())
}

/// 通知 JS shim 命中元素变化，合成 `mouseout/mouseleave/mouseover/mouseenter`。
fn notify_hover_target_js(js: &mut JsRuntime, target: Option<NodeId>, x: f32, y: f32) {
    let id = target.map_or(-1, |node| node.0 as i64);
    let script = format!(
        "if (typeof __zenithUpdateHoverTarget === 'function') __zenithUpdateHoverTarget({id}, {x}, {y});"
    );
    if let Err(error) = js.eval(&script) {
        report_js_error(error);
    }
}

fn is_focusable(document: &Document, node: NodeId) -> bool {
    let Some(element) = document.element(node) else {
        return false;
    };
    matches!(
        element.tag_name(),
        "a" | "button" | "input" | "select" | "textarea"
    ) || document.get_attribute(node, "tabindex").is_some()
}

#[cfg(test)]
mod state_tests {
    use super::*;

    fn selection(start: usize, end: usize) -> TextSelection {
        TextSelection {
            node: NodeId(1),
            start,
            end,
            focus: end,
        }
    }

    #[test]
    fn caret_state_is_idle_without_selection() {
        let mut caret = CaretState::Idle;
        assert_eq!(caret.selection(), None);
        assert!(!caret.is_visible(), "无选区不绘制插入光标");
        assert_eq!(caret.next_blink_in_ms(), None, "无选区无需为闪烁唤醒");
        assert!(!caret.advance(600.0), "无选区不响应时间推进");
        assert!(!caret.sync(None), "同步相同空选区不算变化");
        assert_eq!(caret, CaretState::Idle);
    }

    #[test]
    fn caret_state_toggles_every_period_and_resets_on_selection_change() {
        let mut caret = CaretState::Idle;
        assert!(caret.sync(Some(selection(1, 1))), "聚焦/选区出现应变化");
        assert!(caret.is_visible(), "新选区从可见相位开始");
        assert_eq!(caret.next_blink_in_ms(), Some(CARET_BLINK_INTERVAL_MS));
        assert!(!caret.sync(Some(selection(1, 1))), "相同选区不重置相位");

        assert!(!caret.advance(599.0), "未满周期不翻转");
        assert!(caret.is_visible());
        assert!(caret.advance(1.0), "满 600ms 翻转到隐藏相位");
        assert!(!caret.is_visible());
        assert!(caret.advance(600.0), "再满 600ms 翻转到可见相位");
        assert!(caret.is_visible());
        assert!(!caret.advance(1200.0), "偶数次翻转回到原相位，无需重绘");
        assert!(caret.is_visible());
        assert_eq!(caret.next_blink_in_ms(), Some(CARET_BLINK_INTERVAL_MS));
        assert!(caret.advance(1800.0), "奇数次翻转才改变可见性");
        assert!(!caret.is_visible());

        // 选区变化时重置相位与计时。
        assert!(caret.sync(Some(selection(0, 2))));
        assert!(caret.is_visible(), "移动选区应立刻显示光标");
        assert_eq!(caret.next_blink_in_ms(), Some(CARET_BLINK_INTERVAL_MS));

        // 失焦/清除选区回到 Idle。
        assert!(caret.sync(None));
        assert_eq!(caret, CaretState::Idle);
    }

    #[test]
    fn pointer_state_has_no_hover_before_position() {
        let mut pointer = PointerState::Absent;
        assert_eq!(pointer.position(), None);
        assert_eq!(pointer.hover(), None);
        pointer.set_hover(Some(NodeId(7)));
        assert_eq!(pointer.hover(), None, "无指针位置时 hover 不生效");

        pointer.move_to(10.0, 20.0);
        assert_eq!(pointer.position(), Some((10.0, 20.0)));
        pointer.set_hover(Some(NodeId(7)));
        assert_eq!(pointer.hover(), Some(NodeId(7)));
        pointer.move_to(11.0, 21.0);
        assert_eq!(pointer.position(), Some((11.0, 21.0)));
        assert_eq!(
            pointer.hover(),
            Some(NodeId(7)),
            "移动保留 hover 直至重新判定"
        );
    }

    fn rect(node: u32, x: f32, y: f32, clip: Option<LayoutRect>) -> HitRect {
        HitRect {
            node: NodeId(node),
            x,
            y,
            width: 100.0,
            height: 20.0,
            cursor: CursorKind::Default,
            hit_testable: true,
            clip,
        }
    }

    #[test]
    fn translation_shifts_detects_pure_translation_and_clip_shift() {
        let old = vec![
            rect(1, 0.0, 0.0, Some(LayoutRect::new(0.0, 0.0, 300.0, 200.0))),
            rect(2, 0.0, 20.0, None),
        ];
        let new = vec![
            rect(
                1,
                0.0,
                -10.0,
                Some(LayoutRect::new(0.0, -10.0, 300.0, 200.0)),
            ),
            rect(2, 0.0, 10.0, None),
        ];
        let shifts = translation_shifts(&old, &new).expect("纯平移");
        assert_eq!(
            shifts,
            vec![
                (NodeId(1), 0.0, -10.0, 0.0, -10.0),
                (NodeId(2), 0.0, -10.0, 0.0, 0.0),
            ]
        );
    }

    #[test]
    fn translation_shifts_rejects_size_or_structure_change() {
        let old = vec![rect(1, 0.0, 0.0, None)];
        let mut resized = old.clone();
        resized[0].width = 120.0;
        assert_eq!(translation_shifts(&old, &resized), None);
        assert_eq!(translation_shifts(&old, &[]), None);
        let mut moved = old.clone();
        moved[0].x = 5.0;
        assert_eq!(
            translation_shifts(&old, &moved),
            Some(vec![(NodeId(1), 5.0, 0.0, 0.0, 0.0)])
        );
    }

    #[test]
    fn json_quote_escapes_control_and_quotes() {
        let mut out = String::new();
        json_quote_into(&mut out, "a\"b\\c\n\r\t\u{1}");
        assert_eq!(out, "\"a\\\"b\\\\c\\n\\r\\t\\u0001\"");
        out.clear();
        json_quote_into(&mut out, "中文");
        assert_eq!(out, "\"中文\"");
    }

    #[test]
    fn dispatch_scroll_ignores_non_finite_delta() {
        let html = r#"<html><body style="margin:0;padding:0"><div id="s" style="overflow:auto;width:100px;height:50px"><div style="height:300px">x</div></div></body></html>"#;
        let options = SessionOptions::new(html, "", 200.0, 200.0).with_boot(vec![]);
        let mut session = RuntimeSession::new(options).expect("session");
        let _ = session.frame();
        let before = session.eval("document.getElementById('s').scrollTop");
        let outcome = session.dispatch_scroll(50.0, 25.0, f32::NAN, f32::INFINITY, true);
        assert_ne!(outcome.value, "none", "仍应命中滚动容器");
        assert_eq!(
            session.eval("document.getElementById('s').scrollTop"),
            before
        );
    }

    #[test]
    fn deliver_escapes_control_chars_in_event_name() {
        let options =
            SessionOptions::new("<html><body></body></html>", "", 200.0, 200.0).with_boot(vec![]);
        let mut session = RuntimeSession::new(options).expect("session");
        let _ = session.frame();
        session.eval(
            "globalThis.__zenithDelivered = []; globalThis.__zenithDeliverEvent = function(name, payload) { globalThis.__zenithDelivered.push([name, payload]); };",
        );
        session.deliver(HostEvent {
            name: "line\nbreak\t\\".to_owned(),
            payload_json: "\"ok\"".to_owned(),
        });
        assert_eq!(
            session.eval("JSON.stringify(globalThis.__zenithDelivered)"),
            "[[\"line\\nbreak\\t\\\\\",\"\\\"ok\\\"\"]]"
        );
    }

    #[test]
    fn scroll_pads_sync_when_padding_changes_without_hit_rect_change() {
        let html = r#"<html><body style="margin:0;padding:0"><div id="s" style="box-sizing:border-box;overflow:auto;width:100px;height:60px;padding-bottom:10px"><div style="height:300px">x</div></div></body></html>"#;
        let options = SessionOptions::new(html, "", 200.0, 200.0).with_boot(vec![]);
        let mut session = RuntimeSession::new(options).expect("session");
        let _ = session.frame();
        session.eval(
            "globalThis.__lastPadB = -1; globalThis.__zenithSetScrollPads = function(list) { if (list.length) globalThis.__lastPadB = list[0][1]; };",
        );
        session.eval("document.getElementById('s').style.paddingBottom = '20px'");
        let _ = session.frame();
        assert_eq!(session.eval("String(globalThis.__lastPadB)"), "20");
    }

    #[test]
    fn dispatch_mousemove_light_dispatches_dom_event() {
        let html = r#"<html><body style="margin:0;padding:0"><div id="a" style="width:100px;height:100px">x</div></body></html>"#;
        let options = SessionOptions::new(html, "", 200.0, 200.0).with_boot(vec![]);
        let mut session = RuntimeSession::new(options).expect("session");
        let _ = session.frame();
        session.eval("globalThis.__moves = 0; document.getElementById('a').addEventListener('mousemove', function(){globalThis.__moves++;});");
        let _ = session.dispatch_mousemove_light(50.0, 50.0);
        assert_eq!(session.eval("String(globalThis.__moves)"), "1");
    }

    #[test]
    fn dispatch_key_with_text_modifiers_escapes_quotes() {
        let options =
            SessionOptions::new("<html><body></body></html>", "", 200.0, 200.0).with_boot(vec![]);
        let mut session = RuntimeSession::new(options).expect("session");
        let _ = session.frame();
        let outcome = session.dispatch_key_with_text_modifiers(
            "\"a\\",
            "KeyA",
            KeyKind::KeyDown,
            Some("\"x\\\n"),
            false,
            false,
            false,
            false,
        );
        assert_eq!(outcome.value, "BODY");
    }

    #[test]
    fn settle_state_settles_after_frame_and_wakes_on_timer() {
        let options =
            SessionOptions::new("<html><body></body></html>", "", 200.0, 200.0).with_boot(vec![]);
        let mut session = RuntimeSession::new(options).expect("session");
        assert!(!session.is_settled(), "首次帧构建前仍为 Dirty，不应收敛");
        let _ = session.frame();
        assert!(session.is_settled(), "帧提交后应无待做工作、已收敛");
        // 挂一个未到期定时器 → 不收敛。
        session.eval("setTimeout(function(){}, 1000)");
        assert!(!session.is_settled(), "存在未到期定时器不应收敛");
        // 推进时间使定时器到期触发后，再次出帧 → 回归收敛。
        let _ = session.advance(1000.0);
        let _ = session.frame();
        assert!(session.is_settled(), "定时器到期处理后应回归收敛");
    }
}
