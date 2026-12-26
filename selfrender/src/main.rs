//! LX Music 自渲染宿主（`lx-selfrender`）。
//!
//! 状态流：QuickJS + DOM shim → `RuntimeSession::tick` → `Scene` → WebRender →
//! `WindowGl`/`TenBitGl` 上屏。前端 `dist/` 与编译后的 `renderer.jsc` 在构建期嵌入。
//!
//! 模块：`app`（窗口交互）、`hosts`（宿主调用服务）、`infra`（线程池/编解码）、
//! `shims`（内嵌前端与注入脚本）、`zenith_surface`（GPU 表面）。
//!
//! 环境变量：`ZEN_NO_10BIT=1` 回退 8bit GL；`ZEN_WINDOW_SIZE=WxH`；
//! `ZEN_JS_SOURCE=1` 改用内嵌 `renderer.js` 源码。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use shims::frontend_html::{extract_inline_scripts, extract_stylesheet_href};

use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, ResizeDirection, Window};
use zenith_runtime::ports::{OutputInfo, RenderBackend, Scene};
use zenith_runtime::webrender::WebRenderBackend;
use zenith_runtime::{BootStep, CursorKind, DrawOutcome, SessionOptions};
use zenith_surface::{LxSession, TenBitGl, WindowGl};

mod app;
mod hosts;
mod infra;
mod shims;
mod zenith_surface;

use app::window_actions::*;
use infra::text::json_string_literal;

/// Vue 演示页（`--vue` 模式）：Vue 3 global build + 响应式示例。
const HTML: &str = r#"<!doctype html><html><head><meta charset="utf-8"><title>LX Music</title></head><body><div id="app"></div></body></html>"#;

const CSS: &str = r#"
html, body { margin: 0; padding: 0; background: #10141c; color: #e8eaf0; font-family: sans-serif; }
#app { padding: 20px 24px; }
.title { font-size: 26px; color: #7ec8ff; margin-bottom: 8px; }
.row { font-size: 17px; color: #ffd479; margin: 4px 0; }
.btn { font-size: 16px; color: #10141c; background: #7ec8ff; padding: 6px 14px; border-radius: 6px; margin-top: 12px; }
.item { font-size: 15px; color: #b9c4d4; margin: 3px 0; }
"#;

/// Vue 全局构建（IIFE），作为 boot 脚本注入。
const VUE_GLOBAL: &str = include_str!("shims/vue.global.prod.js");
/// 内置音源脚本（默认 user_api 预导入）。
const BUILTIN_SOURCE_SCRIPT: &str = include_str!("../assets/builtin_source.js");
/// 内置主题列表（构建期生成，经 `get_themes` IPC 注入）。
const BUILTIN_THEMES_JSON: &str = include_str!("../assets/builtin_themes.json");

/// 真正的 Vue 示例应用（响应式 + v-for + 定时器）。
const VUE_APP: &str = r#"
(function(){
  var app = Vue.createApp({
    setup: function(){
      var count = Vue.ref(0);
      var items = Vue.ref(['加载中…']);
      var playing = Vue.ref(false);
      setInterval(function(){
        count.value++;
        items.value.push('曲目 #' + count.value);
        if (items.value.length > 5) items.value.shift();
        playing.value = !playing.value;
      }, 600);
      return { count: count, items: items, playing: playing };
    },
    template:
      '<div>' +
        '<div class="title">LX Music · Vue 3 on zenith-runtime</div>' +
        '<div class="row">计数器: {{ count }}</div>' +
        '<div class="row">状态: {{ playing ? "▶ 播放中" : "⏸ 暂停" }}</div>' +
        '<div class="btn">点击无效·定时器驱动</div>' +
        '<div class="item" v-for="(it, i) in items" :key="i">{{ it }}</div>' +
      '</div>'
  });
  app.mount('#app');
  window.__vueApp = app;
})();
"#;

/// 阶段 2：真实前端 shim（最小 Node/Electron 兼容）。
const REAL_SHIM: &str = include_str!("shims/real_shim.js");

/// 生成注入用的 REAL_SHIM 脚本：替换窗口透明标记、内置音源脚本 JSON 与开关。
fn real_shim(dt: bool, enable_builtin_source: bool) -> String {
    let source = serde_json::to_string(BUILTIN_SOURCE_SCRIPT)
        .expect("内置音源脚本必须可序列化为 JSON 字符串");
    let themes =
        serde_json::to_string(BUILTIN_THEMES_JSON).expect("内置主题列表必须可序列化为 JSON 字符串");
    let view_prev = serde_json::to_string(&std::env::var("ZEN_VIEW_PREV").unwrap_or_default())
        .expect("ZEN_VIEW_PREV 必须可序列化为 JSON 字符串");
    REAL_SHIM
        .replace("__ZEN_VIEW_PREV_JSON__", &view_prev)
        .replace("__ZEN_DT__", if dt { "true" } else { "false" })
        .replace("__ZEN_BUILTIN_THEMES_JSON__", &themes)
        .replace("__ZEN_BUILTIN_SOURCE_JSON__", &source)
        .replace(
            "__ZEN_ENABLE_BUILTIN_SOURCE__",
            if enable_builtin_source {
                "true"
            } else {
                "false"
            },
        )
}

/// 自渲染宿主给渲染层补的 Node 兼容层（Buffer/events/stream/url/util/querystring/http/https）。
const NODE_SHIM: &str = include_str!("shims/node_shim.js");
/// 自定义源渲染侧 IPC/事件桥（ipcRenderer.on/off、user_api_status、请求转发）。
const USER_API_SHIM: &str = include_str!("shims/user_api_shim.js");
/// `window.lx.worker.main` 替换层：把每个方法转成 `__zenithHostInvoke("worker_main", ...)`。
const WORKER_SHIM: &str = include_str!("shims/worker_shim.js");

/// 诊断探针：统计 DOM 操作次数。
const TRACE_PROBE: &str = include_str!("shims/trace_probe.js");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UserEvent {
    Tick,
    /// 自绘窗口按钮（关闭/退出）请求退出事件循环。
    Close,
}

/// winit 逻辑键 → DOM `KeyboardEvent.key`（输入框编辑/Enter 提交/Vue 键盘修饰符依赖）。
fn dom_key_name(logical: &Key) -> String {
    match logical {
        Key::Character(chars) => chars.to_string(),
        Key::Named(NamedKey::Backspace) => "Backspace".to_owned(),
        Key::Named(NamedKey::Delete) => "Delete".to_owned(),
        Key::Named(NamedKey::Enter) => "Enter".to_owned(),
        Key::Named(NamedKey::Escape) => "Escape".to_owned(),
        Key::Named(NamedKey::Tab) => "Tab".to_owned(),
        Key::Named(NamedKey::Space) => " ".to_owned(),
        Key::Named(NamedKey::ArrowLeft) => "ArrowLeft".to_owned(),
        Key::Named(NamedKey::ArrowRight) => "ArrowRight".to_owned(),
        Key::Named(NamedKey::ArrowUp) => "ArrowUp".to_owned(),
        Key::Named(NamedKey::ArrowDown) => "ArrowDown".to_owned(),
        Key::Named(NamedKey::Home) => "Home".to_owned(),
        Key::Named(NamedKey::End) => "End".to_owned(),
        _ => String::new(),
    }
}

/// 运行时 CSS `cursor` 关键字 → winit 平台光标图标。
fn cursor_icon_for(kind: CursorKind) -> CursorIcon {
    match kind {
        CursorKind::Auto | CursorKind::Default => CursorIcon::Default,
        CursorKind::ContextMenu => CursorIcon::ContextMenu,
        CursorKind::Help => CursorIcon::Help,
        CursorKind::Pointer => CursorIcon::Pointer,
        CursorKind::Progress => CursorIcon::Progress,
        CursorKind::Wait => CursorIcon::Wait,
        CursorKind::Cell => CursorIcon::Cell,
        CursorKind::Crosshair => CursorIcon::Crosshair,
        CursorKind::Text => CursorIcon::Text,
        CursorKind::VerticalText => CursorIcon::VerticalText,
        CursorKind::Alias => CursorIcon::Alias,
        CursorKind::Copy => CursorIcon::Copy,
        CursorKind::Move => CursorIcon::Move,
        CursorKind::NoDrop => CursorIcon::NoDrop,
        CursorKind::NotAllowed => CursorIcon::NotAllowed,
        CursorKind::Grab => CursorIcon::Grab,
        CursorKind::Grabbing => CursorIcon::Grabbing,
        CursorKind::EResize => CursorIcon::EResize,
        CursorKind::NResize => CursorIcon::NResize,
        CursorKind::NeResize => CursorIcon::NeResize,
        CursorKind::NwResize => CursorIcon::NwResize,
        CursorKind::SResize => CursorIcon::SResize,
        CursorKind::SeResize => CursorIcon::SeResize,
        CursorKind::SwResize => CursorIcon::SwResize,
        CursorKind::WResize => CursorIcon::WResize,
        CursorKind::EwResize => CursorIcon::EwResize,
        CursorKind::NsResize => CursorIcon::NsResize,
        CursorKind::NeswResize => CursorIcon::NeswResize,
        CursorKind::NwseResize => CursorIcon::NwseResize,
        CursorKind::ColResize => CursorIcon::ColResize,
        CursorKind::RowResize => CursorIcon::RowResize,
        CursorKind::AllScroll => CursorIcon::AllScroll,
        CursorKind::ZoomIn => CursorIcon::ZoomIn,
        CursorKind::ZoomOut => CursorIcon::ZoomOut,
        CursorKind::DndAsk => CursorIcon::DndAsk,
        CursorKind::AllResize => CursorIcon::AllResize,
    }
}

struct App {
    session: Option<LxSession>,
    window_gl: Option<WindowGl>,
    tenbit: Option<TenBitGl>,
    backend: Option<WebRenderBackend>,
    window: Option<Arc<Window>>,
    proxy: EventLoopProxy<UserEvent>,
    ticks: u64,
    /// 最近一次光标位置（CSS 像素），供 MouseInput 命中测试用。
    mouse_pos: (f32, f32),
    /// 最近一次光标的物理像素位置（scale 变化时据此重算 CSS 坐标）。
    cursor_phys: Option<(f64, f64)>,
    /// 正在拖动自绘标题栏（避免把结束时的抬起/点击派发到页面）。
    dragging: bool,
    /// 上一次标题栏 drag 区左键按下的时刻与位置（CSS 像素），用于识别双击最大化。
    last_titlebar_press: Option<(Instant, (f32, f32))>,
    /// 正在执行窗口边缘缩放拖拽（避免把按下/抬起/点击派发到页面）。
    resizing: bool,
    /// 正在拖拽自绘滚动条（按下时不向页面派发 pointerdown/click）。
    scrollbar_dragging: bool,
    /// 左键按住中：CursorMoved 时向页面派发 pointermove，驱动输入框原生拖选。
    left_down: bool,
    /// 自绘无边框模式（`ZEN_NATIVE_DECORATIONS` 未设置）：由客户端提供边缘缩放热区。
    frameless: bool,
    /// 透明窗口模式（方案 B）：`.transparent` 8px 留白让可见边缘内缩。
    transparent: bool,
    /// 当前已应用的鼠标光标（用于去重，避免每次 CursorMoved 重复 set_cursor）。
    hover_cursor: CursorIcon,
    /// 最近一次设置的 IME 候选框区域（物理像素，去重避免每帧重复调用）。
    ime_area: Option<(i32, i32, u32, u32)>,
    /// 已应用到 Session/EGL/WebRender 的物理尺寸、CSS 视口与 scale。
    phys_size: (u32, u32),
    viewport: (f32, f32),
    scale: f32,
    /// `Resized` / `ScaleFactorChanged` 到达后置位，在下一帧开头同步。
    resize_pending: bool,
    /// 最近一次 tick 的真实时间（按真实 dt 推进虚拟时钟，而非固定 16ms）。
    last_tick: Option<Instant>,
    /// 进程启动时刻，供 `ZEN_FRAME_DUMP_AT_MS` 按真实时间延后抓帧。
    started_at: Instant,
    /// 上次成功提交/上屏的 Scene（按 Rc 指针判断是否可跳过重复的整帧提交与合成）。
    last_presented: Option<Rc<Scene>>,
    /// 缩放期节流：最近一次 resize 事件 / 真正提交 / 重放时刻。
    last_resize_at: Option<Instant>,
    last_present_at: Option<Instant>,
    replayed_at: Option<Instant>,
    /// 被节流跳过后安排的下一次重绘截止时刻。
    resize_repaint_deadline: Option<Instant>,
    /// 滚轮平滑滚动：尚未下发到页面的剩余冲量（CSS 像素 x/y）。
    wheel_pending: (f32, f32),
    /// 触发平滑滚动时的指针位置（决定滚动目标容器）。
    wheel_pos: (f32, f32),
    /// 当前键盘修饰键状态（Ctrl/Alt/Super 激活时不插入可打印文本）。
    modifiers: ModifiersState,
    /// `ZEN_FRAME_DUMP` 一次性帧截图的标记（首帧提交后写 PNG）。
    frame_dumped: bool,
    /// 后台线程池异步 fetch 宿主；主循环每帧 `poll()` 并把结果以事件回派给 JS。
    fetch_host: Option<Rc<RefCell<hosts::http::FetchHost>>>,
    /// 异步 `lx_http`（渲染层回退分支）：提交到 `infra::task::shared()`，
    /// 主循环每帧 `poll()` 并以 `lx_http` 事件回派。
    lx_http_host: Option<Arc<hosts::http::LxHttpHost>>,
    /// 异步 worker.main 宿主：走 Node 子进程的方法在后台线程执行，
    /// 主循环每帧 `poll()` 并以 `worker_main` 事件回派。
    worker_host: Option<Rc<RefCell<hosts::worker::WorkerHost>>>,
    /// 远程图片下载宿主（`<img src="http..">` / 背景图）：每帧 `poll()` 取回
    /// 结果注入 `session.register_remote_image`。
    image_host: Rc<RefCell<hosts::image::ImageHost>>,
    /// 自渲染视频解码宿主（`lx_video`）：`<video src="video://…">` 的帧来源。
    video_host: Rc<RefCell<hosts::video::VideoHost>>,
}

impl App {
    fn new(proxy: EventLoopProxy<UserEvent>) -> Self {
        Self {
            session: None,
            window_gl: None,
            tenbit: None,
            backend: None,
            window: None,
            proxy,
            ticks: 0,
            mouse_pos: (0.0, 0.0),
            cursor_phys: None,
            dragging: false,
            last_titlebar_press: None,
            resizing: false,
            scrollbar_dragging: false,
            left_down: false,
            frameless: false,
            transparent: false,
            hover_cursor: CursorIcon::Default,
            ime_area: None,
            phys_size: (0, 0),
            viewport: (0.0, 0.0),
            scale: 1.0,
            resize_pending: false,
            last_tick: None,
            started_at: Instant::now(),
            last_presented: None,
            last_resize_at: None,
            last_present_at: None,
            replayed_at: None,
            resize_repaint_deadline: None,
            wheel_pending: (0.0, 0.0),
            wheel_pos: (0.0, 0.0),
            modifiers: ModifiersState::empty(),
            frame_dumped: false,
            fetch_host: None,
            lx_http_host: None,
            worker_host: None,
            image_host: Rc::new(RefCell::new(hosts::image::ImageHost::new())),
            video_host: Rc::new(RefCell::new(hosts::video::VideoHost::new())),
        }
    }

    fn schedule(&self) {
        let _ = self.proxy.send_event(UserEvent::Tick);
    }

    /// 关闭前持久化前端状态快照（写到用户数据目录，下次启动由 REAL_SHIM 恢复）。
    fn persist_state_snapshot(&mut self) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        // 先推进虚拟时钟：前端节流保存（savePlayInfo 2s、saveViewPrevState /
        // 列表滚动位置 1s 等）在快照生成前落进 IPC 状态，避免刚操作完立刻关闭丢状态。
        if let Err(error) = session.advance(2500.0) {
            eprintln!("[lx] 关闭前推进定时器失败：{error}");
        }
        let json = session.eval(
            "typeof __zenithBuildStateSnapshot === 'function' ? JSON.stringify(__zenithBuildStateSnapshot()) : ''",
        );
        if json.trim().is_empty() || json.trim() == "undefined" {
            eprintln!("[lx] 状态快照为空，跳过保存");
            return;
        }
        match hosts::state::save(&json) {
            Ok(path) => eprintln!(
                "[lx] 状态快照已保存：{}（{} 字节）",
                path.display(),
                json.len()
            ),
            Err(error) => eprintln!("[lx] 保存状态快照失败：{error}"),
        }
    }

    /// 按会话当前状态决定事件循环的等待策略（替代原先不节流的连续重绘）：
    /// 有立即工作或已到期任务 → 请求一次重绘（不空转）；否则等到最近的
    /// 定时器/rAF 到期再唤醒；没有任务就真正休眠等待输入。
    fn schedule_next(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        if self.resize_pending {
            if let Some(window) = &self.window {
                window.request_redraw();
            }
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        let elapsed_ms = self
            .last_tick
            .map(|last| last.elapsed().as_secs_f64() * 1000.0)
            .unwrap_or(0.0);
        let wheel_smoothing =
            self.wheel_pending.0.abs() > 0.01 || self.wheel_pending.1.abs() > 0.01;
        let now_instant = Instant::now();
        let resize_deadline_ms = self.resize_repaint_deadline.map(|deadline| {
            if deadline <= now_instant {
                0.0
            } else {
                (deadline - now_instant).as_secs_f64() * 1000.0
            }
        });
        let Some(session) = self.session.as_mut() else {
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        };
        let wake = session.next_wake_ms();
        let mut redraw_now = session.has_immediate_work();
        let mut wait_ms: Option<f64> = None;
        if let Some(ms) = wake {
            let remaining = ms - elapsed_ms;
            if remaining <= 0.5 {
                redraw_now = true;
            } else {
                wait_ms = Some(wait_ms.map_or(remaining, |w: f64| w.min(remaining)));
            }
        }
        if wheel_smoothing {
            // 平滑滚动剩余冲量：按 ~60fps 帧间隔继续推进，直到冲量耗尽。
            let remaining = 16.0 - elapsed_ms;
            if remaining <= 0.5 {
                redraw_now = true;
            } else {
                wait_ms = Some(wait_ms.map_or(remaining, |w: f64| w.min(remaining)));
            }
        }
        if let Some(ms) = resize_deadline_ms {
            if ms <= 0.5 {
                self.resize_repaint_deadline = None;
                redraw_now = true;
            } else {
                wait_ms = Some(wait_ms.map_or(ms, |w: f64| w.min(ms)));
            }
        }
        // 后台 fetch 有完成结果或还在跑：下一拍就出帧，把结果干回来。
        // （redraw 里 poll 完成队列；无结果时耗时极短，仅 16ms 一次的短心跳。）
        if let Some(fetch_host) = self.fetch_host.as_ref() {
            let pending = fetch_host.borrow().pending();
            if pending > 0 {
                let ms = 16.0;
                let remaining = ms - elapsed_ms;
                if remaining <= 0.5 {
                    redraw_now = true;
                } else {
                    wait_ms = Some(wait_ms.map_or(remaining, |w: f64| w.min(remaining)));
                }
            }
        }
        // 异步 lx_http 在途：同样 16ms 短心跳，完成后以 `lx_http` 事件回派。
        if let Some(lx_http_host) = self.lx_http_host.as_ref() {
            if lx_http_host.pending() > 0 {
                let ms = 16.0;
                let remaining = ms - elapsed_ms;
                if remaining <= 0.5 {
                    redraw_now = true;
                } else {
                    wait_ms = Some(wait_ms.map_or(remaining, |w: f64| w.min(remaining)));
                }
            }
        }
        // 远程图片下载还在跑：同样 16ms 短心跳，下载完成就注入并重绘。
        if self.image_host.borrow().pending() > 0 {
            let ms = 16.0;
            let remaining = ms - elapsed_ms;
            if remaining <= 0.5 {
                redraw_now = true;
            } else {
                wait_ms = Some(wait_ms.map_or(remaining, |w: f64| w.min(remaining)));
            }
        }
        // 自渲染视频在播：保持 16ms 心跳轮询新帧（与远程图片同策略）。
        if self.video_host.borrow().is_active() {
            let ms = 16.0;
            let remaining = ms - elapsed_ms;
            if remaining <= 0.5 {
                redraw_now = true;
            } else {
                wait_ms = Some(wait_ms.map_or(remaining, |w: f64| w.min(remaining)));
            }
        }
        if redraw_now {
            if let Some(window) = &self.window {
                window.request_redraw();
            }
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        match wait_ms {
            Some(ms) => event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_secs_f64((ms / 1000.0).max(0.001)),
            )),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }

    /// 当前指针 CSS 坐标对应的边缘缩放方向（自绘无边框窗口才启用）。
    fn resize_direction_at(&self, x: f32, y: f32) -> Option<ResizeDirection> {
        if !self.frameless {
            return None;
        }
        let window = self.window.as_ref()?;
        if !window.is_resizable() {
            return None;
        }
        let raw_scale = window.scale_factor() as f32;
        let scale = if raw_scale > 0.0 { raw_scale } else { 1.0 };
        let size = window.inner_size();
        let edge_margin = RESIZE_BORDER
            + if self.transparent {
                TRANSPARENT_SHADOW_PADDING
            } else {
                0.0
            };
        edge_resize_direction(
            x,
            y,
            size.width as f32 / scale,
            size.height as f32 / scale,
            edge_margin,
        )
    }

    /// 根据当前指针位置更新鼠标光标：标题栏 drag 区优先，其次自绘边缘 resize，
    /// 最后按命中元素 CSS cursor。drag 区不与边缘缩放抢标识，避免标题栏拖动不灵敏。
    fn update_pointer_cursor(&mut self) {
        let (x, y) = self.mouse_pos;
        let scrollbar = self
            .session
            .as_ref()
            .is_some_and(|session| session.pointer_is_scrollbar(x, y));
        let resize = self.resize_direction_at(x, y);
        // 只在边缘热区内才判 drag 区，避免每次移动都做一次样式级联。
        let draggable = resize.is_some()
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.pointer_is_draggable(x, y));
        let target = pointer_target_with_scrollbar(scrollbar, draggable, resize);
        let icon = match target {
            PointerTarget::Resize(direction) => CursorIcon::from(direction),
            PointerTarget::DragWindow | PointerTarget::Page => {
                if scrollbar {
                    CursorIcon::Default
                } else {
                    match self.session.as_ref() {
                        Some(session) => cursor_icon_for(session.cursor_at(x, y)),
                        None => CursorIcon::Default,
                    }
                }
            }
        };
        if icon == self.hover_cursor {
            return;
        }
        self.hover_cursor = icon;
        if let Some(window) = self.window.as_ref() {
            window.set_cursor(icon);
        }
    }

    /// 把聚焦输入控件的 caret 矩形换算为物理像素，设置给输入法候选框。
    fn sync_ime_cursor_area(&mut self, rect: Option<(f32, f32, f32, f32)>) {
        let Some((x, y, w, h)) = rect else {
            return;
        };
        let scale = if self.scale > 0.0 { self.scale } else { 1.0 };
        let area = (
            (x * scale).round() as i32,
            (y * scale).round() as i32,
            (w * scale).round().max(1.0) as u32,
            (h * scale).round().max(1.0) as u32,
        );
        if self.ime_area == Some(area) {
            return;
        }
        self.ime_area = Some(area);
        if let Some(window) = &self.window {
            window.set_ime_cursor_area(
                PhysicalPosition::new(area.0, area.1),
                PhysicalSize::new(area.2, area.3),
            );
        }
    }

    /// 收到 `Resized` / `ScaleFactorChanged`：标记待同步，下一帧开头处理。
    fn on_resize(&mut self) {
        self.resize_pending = true;
        self.last_resize_at = Some(Instant::now());
        if let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
    }

    /// 缩放期节流判定：**拖动**（同一轮 resize 的后续帧）才用拉伸占位。
    ///
    /// 判据：「距最近一次 resize 事件 < 150ms」**且**该事件发生在「上次 tick 之前」
    /// （`last_resize < last_tick`）——表明上一帧已经为同一轮 resize 跑过一次 tick，
    /// 这次是拖动还在继续。
    ///
    /// - 一次性 resize（最大化/还原/全屏：只有一个 Resized 事件）：首帧
    ///   `last_resize > last_tick` → 返回 false → 直接跑完整 tick 出清晰新内容
    ///   （不先糊后清）；
    /// - 拖动边沿（Resized 持续来）：第 1 帧 tick 后，后续帧的 `last_resize` 已是
    ///   上个 tick 之前的时间 → 转占位（replay_present 拉伸旧帧，不跑全量 tick）。
    ///
    /// 这样不依赖「帧间隔」：重排很贵（帧耗时远超 150ms）时判据也不会失效。
    fn should_throttle_present(&self) -> bool {
        if self.last_present_at.is_none() {
            return false;
        }
        let Some(last_resize) = self.last_resize_at else {
            return false;
        };
        if last_resize.elapsed() >= Duration::from_millis(RESIZE_ACTIVE_WINDOW_MS) {
            return false;
        }
        match self.last_tick {
            Some(last_tick) => last_resize < last_tick,
            None => false,
        }
    }

    /// 把窗口当前物理尺寸/scale 对齐到 EGL surface、10bit 目标、WebRender 输出与 Session 视口。
    ///
    /// 必须在 `session.tick()` **之前**调用：`tick` 按当前视口布局出的 Scene 尺寸必须与
    /// WebRender 输出尺寸一致，否则 compose 会 `SizeMismatch` 丢帧或内容尺寸慢一拍。
    /// 尺寸/scale 尚未落定（零尺寸、或者 scale 与物理尺寸暂时不一致）时返回 `false`，
    /// 跳过本帧，等下一个事件/持续 tick 再对齐。
    fn sync_window_size(&mut self) -> bool {
        let Some(window) = self.window.clone() else {
            return false;
        };
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return false;
        }
        let raw_scale = window.scale_factor() as f32;
        let scale = if raw_scale > 0.0 { raw_scale } else { 1.0 };
        let logical = size.to_logical::<f32>(scale as f64);
        let snap_ok = (logical.width * scale - size.width as f32).abs() <= 1.0
            && (logical.height * scale - size.height as f32).abs() <= 1.0;
        if !snap_ok {
            self.resize_pending = true;
            return false;
        }
        let phys_w = size.width;
        let phys_h = size.height;
        let css_w = logical.width.max(1.0);
        let css_h = logical.height.max(1.0);
        if self.phys_size == (phys_w, phys_h)
            && self.viewport == (css_w, css_h)
            && (self.scale - scale).abs() <= f32::EPSILON
        {
            self.resize_pending = false;
            return true;
        }
        self.resize_pending = false;
        // 窗口/缩放改变：下一帧必须重新提交给 WebRender 与后段合成。
        self.last_presented = None;
        let scale_changed = (self.scale - scale).abs() > f32::EPSILON;
        self.phys_size = (phys_w, phys_h);
        self.viewport = (css_w, css_h);
        self.scale = scale;
        if std::env::var_os("ZEN_RESIZE_LOG").is_some() {
            let resize_active = self
                .last_resize_at
                .is_some_and(|at| at.elapsed() < Duration::from_millis(RESIZE_ACTIVE_WINDOW_MS));
            eprintln!(
                "[lx] 窗口尺寸更新：物理={phys_w}x{phys_h} scale={scale} CSS视口={css_w}x{css_h} resize_active={resize_active}"
            );
        }
        if let Some(window_gl) = self.window_gl.as_mut() {
            window_gl.resize((phys_w, phys_h));
        }
        if let Some(tenbit) = self.tenbit.as_mut() {
            match tenbit.resize(phys_w, phys_h) {
                Ok(true) => {
                    // 新的 GlDmaBufTarget 有不同 FBO id：在 backend.resize 前重申
                    // 当前 draw framebuffer，让 WebRender 重建 default_draw_fbo 时记录它。
                    tenbit.make_current();
                    if let Some(backend) = self.backend.as_mut() {
                        backend.set_external_target(Some(Box::new(tenbit.external_target())));
                    }
                }
                // 只是容量桶内改内容尺寸：FBO/target 未变，**不**重建外部目标。
                Ok(false) => {}
                Err(error) => eprintln!("[lx] 10bit resize 失败：{error}"),
            }
        }
        if let Some(backend) = self.backend.as_mut() {
            if let Err(error) = backend.resize([phys_w, phys_h], f64::from(scale)) {
                eprintln!("[lx] 调整 WebRender 输出尺寸失败：{error}");
            }
        }
        // 窗口尺寸变化后：拉伸旧帧占位（replay_present）仅在「拖动边沿的活跃期」
        // （距最近 resize 事件 < 150ms）由 `redraw` 的节流分支按 33ms 节流执行。
        //
        // 一次性 resize（最大化/还原/全屏，非活跃）**不**做拉伸占位：
        // 直接在本帧由 `redraw` 跑完整 tick 出清晰新内容（避免两阶段渲染造成的
        // “先糊后清”观感）。
        if let Some(session) = self.session.as_mut() {
            if scale_changed {
                session.set_device_pixel_ratio(scale);
            }
            session.set_viewport(css_w, css_h);
        }
        if let Some((px, py)) = self.cursor_phys {
            // 保持鼠标 CSS 坐标与物理光标位置一致（CSS = 物理 / scale）。
            self.mouse_pos = (px as f32 / scale, py as f32 / scale);
        }
        if !self.dragging && !self.resizing {
            self.update_pointer_cursor();
        }
        true
    }

    /// 一帧：推进 Session → 注册图片 → WebRender 合成 → wgpu present。
    ///
    /// 按真实经过时间推进虚拟时钟；Scene 与上次上屏为同一 Rc 时跳过重复的
    /// display list 重建、全屏渲染与 present（空闲帧不烧 GPU）。
    fn redraw(&mut self) {
        // 先对齐窗口尺寸/scale 再 tick：保证 Scene 尺寸 == WebRender 输出尺寸。
        if !self.sync_window_size() {
            return;
        }
        // 缩放期节流（仅拖动边沿的连续 resize）：在 tick 之前就判定，
        // 避免白跑一帧全量样式重算 + 布局 + scene 构建（那帧结果本来就会被丢弃）。
        // 一次性尺寸变化（最大化/还原/全屏等）：不做拉伸占位、也不跳过重排——
        // 直接由本帧完整 `tick` 出清晰新内容（避免两阶段渲染的“先糊后清”）。
        // 拖动边沿的连续缩放走下面的节流分支（只 replay_present 拉伸旧帧）。
        let dragging_resize = self.should_throttle_present();
        if dragging_resize {
            let now = Instant::now();
            // 拖动活跃期：用旧内容拉伸上屏（replay_present 便宜得多）
            // 按 33ms 节流重放，保持画面跟手；**不**跑全量 tick。
            let replay_gap = Duration::from_millis(RESIZE_PRESENT_MIN_INTERVAL_MS);
            let can_replay = self.tenbit.is_some()
                && self.replayed_at.is_none_or(|at| at.elapsed() >= replay_gap);
            if can_replay {
                if let Some(tenbit) = self.tenbit.as_mut() {
                    if tenbit.replay_present().is_ok() {
                        self.replayed_at = Some(Instant::now());
                    }
                }
            }
            // 下一次补全量帧的时刻：停手（距最近一次 resize 超 150ms）时；
            // 若还在拖，再推 33ms 重新判断。
            let active_end = self
                .last_resize_at
                .map(|at| at + Duration::from_millis(RESIZE_ACTIVE_WINDOW_MS));
            let deadline = active_end
                .map(|end| end.max(now + Duration::from_millis(RESIZE_PRESENT_MIN_INTERVAL_MS)))
                .unwrap_or(now + Duration::from_millis(RESIZE_PRESENT_MIN_INTERVAL_MS));
            self.resize_repaint_deadline = Some(deadline);
            if !self.dragging && !self.resizing {
                self.update_pointer_cursor();
            }
            return;
        }
        let now = Instant::now();
        let dt_ms = self
            .last_tick
            .map(|last| (now - last).as_secs_f64() * 1000.0)
            .unwrap_or(16.0)
            .clamp(0.0, 250.0);
        self.last_tick = Some(now);

        // 平滑滚轮：本帧消耗剩余冲量的一部分并下发一次 Wheel。
        let (wheel_step_x, wheel_step_y) = take_smooth_wheel_step(&mut self.wheel_pending);
        let wheel_pos = self.wheel_pos;
        let mut clear_wheel_pending = false;

        let (tick, ime_rect) = {
            let Some(session) = self.session.as_mut() else {
                return;
            };
            // 后台 fetch 结果：以 `fetch_host` 事件投递给 JS 的请求回调，
            // 让网络操作在 Rust 线程池完成后干回来（不卡 QuickJS 主线程）。
            if let Some(fetch_host) = self.fetch_host.as_ref() {
                let results = fetch_host.borrow().poll();
                if std::env::var_os("ZEN_FETCH_TRACE").is_some() && !results.is_empty() {
                    eprintln!(
                        "[lx-fetch] poll {} results (pending={})",
                        results.len(),
                        fetch_host.borrow().pending()
                    );
                }
                for result in results {
                    let payload = match result.outcome {
                        Ok(value) => {
                            format!("{{\"id\":{},\"ok\":true,\"value\":{}}}", result.id, value)
                        }
                        Err(error) => {
                            let escaped = json_string_literal(&error);
                            format!("{{\"id\":{},\"ok\":false,\"error\":{escaped}}}", result.id)
                        }
                    };
                    session.deliver(zenith_runtime::HostEvent {
                        name: "fetch_host".to_owned(),
                        payload_json: payload,
                    });
                }
            }
            // 后台 lx_http（渲染层回退分支）结果：以 `lx_http` 事件回派给 JS 回调。
            if let Some(lx_http_host) = self.lx_http_host.as_ref() {
                for (id, outcome) in lx_http_host.poll() {
                    let payload = match outcome {
                        Ok(value) => format!("{{\"id\":{id},\"ok\":true,\"value\":{value}}}"),
                        Err(error) => {
                            let escaped = json_string_literal(&error);
                            format!("{{\"id\":{id},\"ok\":false,\"error\":{escaped}}}")
                        }
                    };
                    session.deliver(zenith_runtime::HostEvent {
                        name: "lx_http".to_owned(),
                        payload_json: payload,
                    });
                }
            }
            // 后台 worker.main（Node 子进程）结果：以 `worker_main` 事件回派给 JS 回调。
            if let Some(worker_host) = self.worker_host.as_ref() {
                let results = worker_host.borrow().poll();
                for (id, outcome) in results {
                    let payload = match outcome {
                        Ok(value) => format!("{{\"id\":{id},\"ok\":true,\"value\":{value}}}"),
                        Err(error) => {
                            let escaped = json_string_literal(&error);
                            format!("{{\"id\":{id},\"ok\":false,\"error\":{escaped}}}")
                        }
                    };
                    session.deliver(zenith_runtime::HostEvent {
                        name: "worker_main".to_owned(),
                        payload_json: payload,
                    });
                }
            }
            if wheel_step_x != 0.0 || wheel_step_y != 0.0 {
                // 平滑动画逐帧步进只滚动/派发 scroll，不再合成 WheelEvent。
                if !session.scroll_by(wheel_pos.0, wheel_pos.1, wheel_step_x, wheel_step_y) {
                    // 指针下没有可滚动容器：丢弃剩余冲量。
                    clear_wheel_pending = true;
                }
            }
            // 远程图片：先注入已下载完成的字节（有新图会标脏重绘），
            // 再取走本帧布局发现的新 URL 派发给后台下载。
            for result in self.image_host.borrow().poll() {
                match result.outcome {
                    Ok(bytes) => {
                        if session.register_remote_image(&result.url, bytes) {
                            if std::env::var_os("ZEN_IMAGE_TRACE").is_some() {
                                eprintln!("[lx-image] registered {}", result.url);
                            }
                        }
                    }
                    Err(error) => {
                        if std::env::var_os("ZEN_IMAGE_TRACE").is_some() {
                            eprintln!("[lx-image] failed {} ({error})", result.url);
                        }
                    }
                }
            }
            let t_tick = Instant::now();
            // 自渲染视频帧：把宿主解码线程的最新帧注入运行时
            // （首帧建 Scene，后续只换同一 ContentId 的纹理）。
            let video_frames = self.video_host.borrow_mut().take_frames();
            for frame in video_frames {
                session.register_video_frame(&frame.key, frame.width, frame.height, frame.pixels);
            }
            let tick = match session.tick(dt_ms) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("[lx] tick 失败：{e}");
                    return;
                }
            };
            // 本帧布局/场景构建时遇到的未下载远程图片 URL：派发后台下载。
            for url in session.take_pending_remote_image_urls() {
                self.image_host.borrow_mut().submit(&url);
            }
            let ime_rect = session.ime_cursor_rect_css();
            if std::env::var_os("ZEN_VUE_DEMO").is_none()
                && std::env::var_os("ZEN_QQMUSIC_CLONE").is_none()
                && self.ticks < 3
            {
                eprintln!("[lx] tick#{} 耗时 {:?}", self.ticks, t_tick.elapsed());
            }
            if std::env::var_os("ZEN_TICK_TRACE").is_some() {
                let timings = tick.timings;
                eprintln!(
                    "[lx] trace tick#{} tick={:?} layers={} advance={}us layout={}us rects={}us scene={}us",
                    self.ticks,
                    t_tick.elapsed(),
                    tick.scene.layers.len(),
                    timings.advance_us,
                    timings.layout_us,
                    timings.rects_us,
                    timings.scene_us,
                );
            }
            // L2/L3 诊断 dump：在某帧布局完成后导出指定元素的计算样式与几何盒。
            // 用法：ZEN_L2L3_DUMP=/tmp/zenith.json ZEN_L2L3_SELECTORS='...' \
            //       ZEN_L2L3_AT_TICK=2（默认 2，等 ResizeObserver 收敛） ./run.sh
            if let Ok(path) = std::env::var("ZEN_L2L3_DUMP") {
                let at_tick = std::env::var("ZEN_L2L3_AT_TICK")
                    .ok()
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(2);
                if self.ticks == at_tick {
                    let sel_env = std::env::var("ZEN_L2L3_SELECTORS").unwrap_or_default();
                    let selectors: Vec<&str> = if sel_env.trim().is_empty() {
                        vec!["html", "body", "#root", "#app"]
                    } else {
                        sel_env
                            .split(',')
                            .map(|s| s.trim())
                            .filter(|s| !s.is_empty())
                            .collect()
                    };
                    let json = session.dump_diagnostics_json(&selectors);
                    match std::fs::write(&path, json.as_bytes()) {
                        Ok(()) => eprintln!(
                            "[lx] L2/L3 dump 已写入 {path}（{} 个选择器）",
                            selectors.len()
                        ),
                        Err(e) => eprintln!("[lx] L2/L3 dump 写入失败: {e}"),
                    }
                    if std::env::var_os("ZEN_BOOT_DIAG").is_some() {
                        let diag = session.eval(
                            r#"JSON.stringify({
                                hash: location.hash,
                                rootChildren: (document.getElementById('root')||{}).childElementCount,
                                appChildren: (document.getElementById('app')||{}).childElementCount,
                                errors: (window.__pocErrors||[]).slice(0,12),
                                invoke: window.__invokeSeen || {},
                                hasVue: !!(window.Vue),
                                bodyText: (document.body.innerText||'').slice(0,120)
                            })"#,
                        );
                        eprintln!("[boot-diag] {diag}");
                    }
                }
            }
            // 调试：在指定 tick 执行一段 JS 并打印结果（ZEN_EVAL_JS / ZEN_EVAL_AT_TICK）。
            if let Ok(js) = std::env::var("ZEN_EVAL_JS") {
                let at_tick = std::env::var("ZEN_EVAL_AT_TICK")
                    .ok()
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(2);
                if self.ticks == at_tick {
                    eprintln!("[lx] eval@{at_tick}: {}", session.eval(&js));
                }
            }
            // 调试：指定 tick 后再 eval 一次（验证异步事件回填后的状态）。
            if let (Ok(js), Some(later)) = (
                std::env::var("ZEN_EVAL_JS_LATER"),
                std::env::var("ZEN_EVAL_AT_TICK_LATER")
                    .ok()
                    .and_then(|s| s.parse::<u64>().ok()),
            ) {
                if self.ticks == later {
                    eprintln!("[lx] eval@{later}: {}", session.eval(&js));
                }
            }
            (tick, ime_rect)
        };
        if clear_wheel_pending {
            self.wheel_pending = (0.0, 0.0);
        }

        let zenith_runtime::TickResult {
            scene,
            pending,
            retired,
            ..
        } = tick;
        // 本帧被 LRU 淘汰/覆盖的纹理 id：在 compose 之后（本帧不再引用后）释放后端纹理。
        let mut retired = retired;
        let scene_same = pending.is_empty()
            && self
                .last_presented
                .as_ref()
                .is_some_and(|last| Rc::ptr_eq(last, &scene));
        if !scene_same {
            let Some(backend) = self.backend.as_mut() else {
                return;
            };
            if !pending.is_empty() {
                // 新字形/图片全部进一笔 WebRender transaction，避免逐张上传尖峰。
                backend.register_rgba_images(
                    pending
                        .into_iter()
                        .map(|(id, image)| (id, image.width, image.height, image.pixels)),
                );
            }
            // 先拿到 compose 结果，再释放本帧被 LRU 淘汰/覆盖的旧纹理；
            // `backend` 在此最后一次使用，随后 match 里的 `self.schedule()` 可再借 `&mut self`。
            let outcome = backend.compose_outcome(&scene);
            for id in retired.drain(..) {
                backend.unregister_texture(id);
            }
            match outcome {
                Ok(DrawOutcome::Presented | DrawOutcome::Skipped) => {}
                Ok(DrawOutcome::Deferred) => {
                    self.schedule();
                    return;
                }
                Err(e) => {
                    eprintln!("[lx] compose 失败：{e}");
                    self.schedule();
                    return;
                }
            }

            if self.tenbit.is_none() && !self.frame_dumped {
                // 带 ZEN_EVAL_JS 时，等 eval 那帧之后再 dump（否则永远只能拍到 eval 之前的画面）。
                let eval_done = match std::env::var("ZEN_EVAL_JS") {
                    Ok(js) if !js.is_empty() => {
                        let at_tick = std::env::var("ZEN_EVAL_AT_TICK")
                            .ok()
                            .and_then(|s| s.parse::<u64>().ok())
                            .unwrap_or(2);
                        self.ticks > at_tick
                    }
                    _ => true,
                };
                if eval_done {
                    // 可选：把 dump 推迟到指定 tick（等网络/异步响应回填后拍画面）。
                    // `ZEN_FRAME_DUMP_AT_MS` 按真实毫秒（自启动）更稳健：动画/过渡会
                    // 让 tick 速率随帧率变化，按 tick 计容易在页面尚未就绪时截到中间帧。
                    let dump_at = std::env::var("ZEN_FRAME_DUMP_AT_TICK")
                        .ok()
                        .and_then(|s| s.parse::<u64>().ok());
                    let dump_at_ms = std::env::var("ZEN_FRAME_DUMP_AT_MS")
                        .ok()
                        .and_then(|s| s.parse::<u64>().ok());
                    let dump_ready = match dump_at_ms {
                        Some(ms) => self.started_at.elapsed().as_millis() as u64 >= ms,
                        None => dump_at.map_or(true, |t| self.ticks >= t),
                    };
                    if dump_ready {
                        if std::env::var_os("ZEN_FRAME_DUMP_DIAG").is_some() {
                            if let Some(sess) = self.session.as_mut() {
                                eprintln!("[lx] dump-diag: {}", sess.eval("JSON.stringify({dsText:((window.dom_style||{}).innerText||'').slice(0,60), dsParent:!!((window.dom_style||{}).parentNode), appBg:getComputedStyle(document.getElementById('app')||document.body).backgroundColor, rootPrimary:getComputedStyle(document.documentElement).getPropertyValue('--color-primary'), mainBg:getComputedStyle(document.documentElement).getPropertyValue('--color-main-background'), playerBg:(function(){var p=document.getElementById('player');return p?getComputedStyle(p).backgroundColor:'none';})(), styleCount:document.querySelectorAll('style').length})"));
                            }
                        }
                        if let Ok(path) = std::env::var("ZEN_FRAME_DUMP") {
                            if !path.is_empty() {
                                self.frame_dumped = true;
                                if let Some(backend) = self.backend.as_mut() {
                                    match backend.read_rgba8() {
                                        Ok(rgba) => {
                                            let (w, h) = self.phys_size;
                                            match zenith_surface::write_png(
                                                std::path::Path::new(&path),
                                                w,
                                                h,
                                                &rgba,
                                            ) {
                                                Ok(()) => eprintln!("[lx] 帧已 dump：{path}"),
                                                Err(e) => {
                                                    eprintln!("[lx] 帧 dump 写 PNG 失败：{e}")
                                                }
                                            }
                                        }
                                        Err(e) => eprintln!("[lx] 帧 dump 读回失败：{e}"),
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if self.tenbit.is_some() {
                if let Some(tenbit) = self.tenbit.as_mut() {
                    if let Err(e) = tenbit.present_frame() {
                        eprintln!("[lx] 10bit present 失败：{e}");
                    }
                }
            } else if let Some(window_gl) = self.window_gl.as_mut() {
                window_gl.gl().finish();
                if let Ok(()) = window_gl.swap_buffers() {
                    // ok
                }
            }
            self.last_presented = Some(Rc::clone(&scene));
            self.last_present_at = Some(Instant::now());
            self.resize_repaint_deadline = None;
        } else if !retired.is_empty() {
            // scene_same（无新图/复用上一帧 scene）时仍可能有被淘汰的旧纹理（如远程图片
            // 注入触发的失效），在本次无 compose 的情况下直接释放。
            if let Some(backend) = self.backend.as_mut() {
                for id in retired.drain(..) {
                    backend.unregister_texture(id);
                }
            }
        }

        self.sync_ime_cursor_area(ime_rect);
        if !self.dragging && !self.resizing {
            // 布局/滚动后内容可能移动，按最新 hit_rects 刷新鼠标光标。
            self.update_pointer_cursor();
        }
        self.ticks += 1;
        if self.ticks == 1 {
            eprintln!("[lx] 首帧已提交（scene 层={}）", scene.layers.len());
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        // 默认无系统窗口边框（对齐 lx-music Electron `frame: false`）：
        // 标题栏与最小化/关闭按钮由页面自绘；调试可用 ZEN_NATIVE_DECORATIONS=1 恢复。
        // 默认为透明窗口（方案 B）：让页面 `.transparent` 的 8px 阴影留白真正透出桌面；
        // 环境不具备透明合成时可用 ZEN_OPAQUE_WINDOW=1 回退不透明铺满（方案 A）。
        let native_decorations = std::env::var_os("ZEN_NATIVE_DECORATIONS").is_some();
        self.frameless = !native_decorations;
        let transparent = std::env::var_os("ZEN_OPAQUE_WINDOW").is_none();
        self.transparent = transparent;
        let clear_color = if transparent {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            [0.0, 0.0, 0.0, 1.0]
        };
        eprintln!(
            "[lx] 窗口模式：{}",
            if transparent {
                "透明（方案 B）"
            } else {
                "不透明（方案 A）"
            }
        );
        let attrs = {
            let base = winit::window::WindowAttributes::default()
                .with_title("LX Music · zenith-runtime self-render")
                .with_decorations(native_decorations)
                .with_transparent(transparent);
            match parse_window_size() {
                Some((w, h)) => base.with_inner_size(winit::dpi::PhysicalSize::new(w, h)),
                None => match hosts::state::saved_window_size() {
                    Some((w, h)) => base.with_inner_size(winit::dpi::LogicalSize::new(w, h)),
                    None => base.with_inner_size(winit::dpi::LogicalSize::new(
                        DEFAULT_WIDTH,
                        DEFAULT_HEIGHT,
                    )),
                },
            }
        };
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("[lx] 创建窗口失败：{e}");
                event_loop.exit();
                return;
            }
        };
        // 允许输入法事件（Wayland/X11 中文等组合输入）；普通按键事件不受影响。
        window.set_ime_allowed(true);
        let phys = window.inner_size();
        let phys_w = phys.width.max(1);
        let phys_h = phys.height.max(1);
        let scale = window.scale_factor() as f32;
        let scale = if scale > 0.0 { scale } else { 1.0 };
        let css_w = phys_w as f32 / scale;
        let css_h = phys_h as f32 / scale;
        eprintln!("[lx] 物理={phys_w}x{phys_h} scale={scale} CSS={css_w}x{css_h}");
        self.phys_size = (phys_w, phys_h);
        self.viewport = (css_w, css_h);
        self.scale = scale;
        self.resize_pending = false;

        // 阶段 1（ZEN_VUE_DEMO=1）：Vue 3 演示；阶段 2（默认）：内嵌真实前端
        // （dist/ 打包进二进制、renderer.js 为 QuickJS 字节码）；
        // 阶段 3（ZEN_QQMUSIC_CLONE=1）：QQ音乐 UI 复刻（qqmusic-clone/ 目录）。
        let clone = std::env::var_os("ZEN_QQMUSIC_CLONE").is_some();
        let demo = std::env::var_os("ZEN_VUE_DEMO").is_some();
        let real = !clone && !demo;
        let html = if clone {
            let p = match std::env::var("ZEN_QQMUSIC_HTML") {
                Ok(path) if !path.is_empty() => std::path::PathBuf::from(path),
                _ => std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../qqmusic-clone/index.html"),
            };
            std::fs::read_to_string(&p).unwrap_or_else(|_| HTML.to_owned())
        } else if real {
            shims::embedded::asset_str("index.html").unwrap_or_else(|| {
                eprintln!("[lx] 内嵌前端缺少 index.html，回退演示 HTML");
                HTML.to_owned()
            })
        } else {
            HTML.to_owned()
        };
        if real {
            eprintln!(
                "[lx] 真实前端（内嵌）：{} 个资源，{} 字节",
                shims::embedded::EMBEDDED_COUNT,
                shims::embedded::EMBEDDED_TOTAL_BYTES
            );
        }
        let inline_scripts = if real {
            extract_inline_scripts(&html)
        } else {
            Vec::new()
        };
        let boot = if clone {
            let p =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../qqmusic-clone/app.js");
            let app_js = std::fs::read_to_string(&p).unwrap_or_default();
            vec![BootStep::Sloppy(app_js), BootStep::DrainJobs(16)]
        } else if real {
            // 默认走构建期预编译的 QuickJS 字节码（内嵌 renderer.jsc）；
            // 取证/调试（ZEN_REAL_TRACE 或 ZEN_JS_SOURCE=1）回退到内嵌源码动态编译。
            let use_source = std::env::var_os("ZEN_REAL_TRACE").is_some()
                || std::env::var_os("ZEN_JS_SOURCE").is_some();
            let renderer_step = if use_source {
                let renderer_js = shims::embedded::asset_str("renderer.js").unwrap_or_else(|| {
                    eprintln!("[lx] 内嵌前端缺少 renderer.js");
                    String::new()
                });
                // QuickJS 不支持 ES2021 逻辑赋值运算符：先降级语法（取证用）。
                let (renderer_js, n_qq, n_or, n_and) =
                    shims::renderer_source::degrade_logical_assignment(&renderer_js);
                eprintln!(
                    "[lx] 真实前端模式（内嵌源码）：renderer.js {} 字节，逻辑赋值降级 ??={} ||={} &&={}",
                    renderer_js.len(),
                    n_qq,
                    n_or,
                    n_and
                );
                // 去掉末尾 sourceMappingURL 单行注释（否则包裹进 try 块会吞掉 } catch）。
                let mut renderer_js = shims::renderer_source::strip_source_mapping(&renderer_js);
                // 取证：在挂载链路上注入 console.log 标记，定位 tick 内卡点。
                if std::env::var_os("ZEN_REAL_TRACE").is_some() {
                    renderer_js = renderer_js
                        .replace(
                            "(0,H.PL)().then(e=>",
                            "console.log('TRACE getSetting'),(0,H.PL)().then(e=>",
                        )
                        .replace(
                            ";const t=(0,s.createApp)(zt);",
                            ";console.log('TRACE before createApp');const t=(0,s.createApp)(zt);",
                        )
                        .replace(
                            "t.use(Ot).use(j.a),U(t),h(t),t.mount(\"#root\")",
                            "console.log('TRACE use'),t.use(Ot).use(j.a),console.log('TRACE after use'),U(t),console.log('TRACE after U'),h(t),console.log('TRACE after h'),t.mount(\"#root\"),console.log('TRACE mounted')",
                        )
                        .replace(
                            "(0,H.eM)().then(r=>{const c=r.cmdParams[\"proxy-server\"];",
                            "(0,H.eM)().then(r=>{console.log('TRACE env-cb', typeof r, r && typeof r.cmdParams);const c=r.cmdParams[\"proxy-server\"];",
                        )
                        .replace(
                            "}(0,H.MR)().then(t=>{e.push({",
                            "}console.log('TRACE pre-MR'),(0,H.MR)().then(t=>{console.log('TRACE MR-cb', typeof t, t && typeof t.url),e.push({",
                        )
                        .replace(
                            ",a().then(()=>{o(),s(r)",
                            ",console.log('TRACE pre-a'),a().then(()=>{console.log('TRACE a-cb'),o(),s(r)",
                        )
                        .replace(
                            ",o(),s(r),l(r),t(),n(),i(),(0,H.E7)(),$t(),window.lx.isProd",
                            ",console.log('TRACE cb1'),o(),console.log('TRACE cb2'),s(r),console.log('TRACE cb3'),l(r),console.log('TRACE cb4'),t(),console.log('TRACE cb5'),n(),console.log('TRACE cb6'),i(),console.log('TRACE cb7'),(0,H.E7)(),console.log('TRACE cb8'),$t(),console.log('TRACE cb9'),window.lx.isProd",
                        )
                        .replace(
                            "if(c)return L(l(k(c),{state:\"object\"==typeof c?l({},o,c.state):o,force:a,replace:r}),t||n);",
                            "if(c){try{var _rc=(globalThis.__rc=(globalThis.__rc||0)+1);if(_rc<=15)console.log('TRACE redirect#'+_rc,JSON.stringify(c).slice(0,160));}catch(e2){}}if(c)return L(l(k(c),{state:\"object\"==typeof c?l({},o,c.state):o,force:a,replace:r}),t||n);",                    )
                        .replace(
                            "if(e){if(ne(e,2))return L(",
                            "if(e){try{if(ne(e,2))console.log('TRACE navfail type='+e.type+' msg='+e.message+' to='+JSON.stringify(e.to).slice(0,200))}catch(_){}if(ne(e,2))return L(",
                        );
                    eprintln!("[lx] TRACE 注入完成");
                }
                // 取证：try-catch 包裹，捕获真实错误 stack 到 window.__pocErrors。
                let wrapped = shims::renderer_source::wrap_renderer(&renderer_js);
                // 取证：导出实际喂给 QuickJS 的脚本，使栈上的字节偏移能精确对回源码。
                if std::env::var_os("ZEN_REAL_TRACE").is_some() {
                    let _ = std::fs::write("/tmp/lx-wrapped.js", &wrapped);
                }
                BootStep::Sloppy(wrapped)
            } else {
                eprintln!(
                    "[lx] 真实前端模式（内嵌 jsc）：renderer.jsc {} 字节（renderer.js {} 字节）",
                    shims::embedded::RENDERER_JSC_BYTES,
                    shims::embedded::asset("renderer.js")
                        .map(|bytes| bytes.len())
                        .unwrap_or(0)
                );
                BootStep::SloppyBytecode(shims::embedded::RENDERER_JSC)
            };
            let real_shim = real_shim(!transparent, true);
            let mut boot = vec![
                BootStep::Sloppy(real_shim),
                BootStep::Sloppy(NODE_SHIM.to_owned()),
                BootStep::Sloppy(USER_API_SHIM.to_owned()),
                BootStep::DrainJobs(16),
            ];
            if std::env::var_os("ZEN_REAL_TRACE").is_some() {
                boot.push(BootStep::Sloppy(TRACE_PROBE.to_owned()));
            }
            // index.html 内联引导脚本（定义 window.setLang/setTheme 等）先于 renderer.js。
            for script in &inline_scripts {
                boot.push(BootStep::Sloppy(script.clone()));
            }
            if !inline_scripts.is_empty() {
                eprintln!(
                    "[lx] 已排入 {} 段 index.html 内联脚本",
                    inline_scripts.len()
                );
                boot.push(BootStep::DrainJobs(16));
                // lx-music 的 index.html 里 `window.setTheme` 只改 `window.dom_style.innerText`，
                // 而把 dom_style 挂到 body 只在启动参数带 `theme=` 时发生（真实 Electron
                // 主进程会注入）。自渲染没有 theme=，所以包一层：每次 setTheme 都确保挂载。
                boot.push(BootStep::Sloppy(
                    r#"(function(){var o=window.setTheme;if(typeof o!=='function')return;var prevKeys=[];window.setTheme=function(colors){try{o(colors)}catch(e){};try{if(window.dom_style&&!window.dom_style.parentNode&&document.body)document.body.appendChild(window.dom_style)}catch(e){};try{var r=document.documentElement;var nextKeys=[];for(var k in colors){if(Object.prototype.hasOwnProperty.call(colors,k)){r.style.setProperty(k,colors[k]);nextKeys.push(k)}}for(var i=0;i<prevKeys.length;i++){var pk=prevKeys[i];if(Object.prototype.hasOwnProperty.call(colors,pk))continue;r.style.removeProperty(pk)}prevKeys=nextKeys}catch(e){}};})()"#.to_owned(),
                ));
            }
            boot.push(renderer_step);
            // `window.lx.worker.main` 替换层：renderer.js 启动后 `window.lx` 已建好，
            // 把 worker.main 的每个方法转成宿主 `worker_main` 调用。
            boot.push(BootStep::Sloppy(WORKER_SHIM.to_owned()));
            // 不在 boot 里 drain：把 microtask（getSetting().then → app.mount）留到 tick，
            // 便于在 Rust 侧观测 / 定位卡点。
            boot
        } else {
            vec![
                BootStep::Sloppy(VUE_GLOBAL.to_owned()),
                BootStep::DrainJobs(16),
                BootStep::Sloppy(VUE_APP.to_owned()),
                BootStep::DrainJobs(16),
                BootStep::PrewarmFrames(1),
            ]
        };
        let css = if clone {
            let p =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../qqmusic-clone/style.css");
            let c = std::fs::read_to_string(&p).unwrap_or_default();
            eprintln!("[lx] QQ音乐复刻模式：CSS {} 字节", c.len());
            c
        } else if real {
            // 真实模式：内嵌 index.html 里 <link> 引用的那个 CSS。
            //
            // dist 会保留多个带 hash 的旧 CSS；build.rs 只内嵌 index.html 实际
            // 引用的那张，这里按同一引用取，避免读到旧样式。
            let css_name = extract_stylesheet_href(&html);
            let found = css_name.as_deref().and_then(shims::embedded::asset_str);
            match found {
                Some(css) => {
                    eprintln!(
                        "[lx] 已加载内嵌 CSS {}（{} 字节）",
                        css_name.as_deref().unwrap_or("?"),
                        css.len()
                    );
                    css
                }
                None => {
                    eprintln!("[lx] 内嵌前端缺少 index.html 引用的 CSS，回退演示 CSS");
                    CSS.to_owned()
                }
            }
        } else {
            CSS.to_owned()
        };
        // 自绘标题栏的窗口控制：渲染进程 `ipcRenderer.send/invoke` 经
        // `__zenithHostInvoke("lx_window", ...)` 到达这里，直接操作 winit 窗口。
        let host_window = Arc::clone(&window);
        let host_proxy = self.proxy.clone();
        let host_router = Rc::new(RefCell::new(hosts::router::HostRouter::new()));
        self.fetch_host = Some(host_router.borrow().fetch_host());
        self.lx_http_host = Some(host_router.borrow().lx_http_host());
        self.worker_host = Some(host_router.borrow().worker_host());
        let host_router_for_invoke = Rc::clone(&host_router);
        let video_host_for_invoke = Rc::clone(&self.video_host);
        let host_invoke: zenith_runtime::HostInvoke =
            Rc::new(RefCell::new(move |name: &str, payload: &str| {
                let t_invoke = std::time::Instant::now();
                let out = (|| -> Result<String, String> {
                    if name == "lx_video" {
                        return video_host_for_invoke.borrow_mut().handle(payload);
                    }
                    if name != "lx_window" {
                        return host_router_for_invoke.borrow_mut().dispatch(name, payload);
                    }
                    match payload {
                        "close" | "quit" => {
                            let _ = host_proxy.send_event(UserEvent::Close);
                        }
                        "minimize" => host_window.set_minimized(true),
                        "min_toggle" => {
                            if host_window.is_minimized() == Some(true) {
                                host_window.set_minimized(false);
                                host_window.set_visible(true);
                                host_window.focus_window();
                            } else {
                                host_window.set_minimized(true);
                            }
                        }
                        "maximize" => {
                            let maximized = host_window.is_maximized();
                            host_window.set_maximized(!maximized);
                        }
                        "focus" => {
                            host_window.set_visible(true);
                            host_window.focus_window();
                        }
                        "hide_toggle" => {
                            if host_window.is_visible().unwrap_or(true) {
                                host_window.set_visible(false);
                            } else {
                                host_window.set_visible(true);
                                host_window.focus_window();
                            }
                        }
                        other => {
                            if let Some(flag) = other.strip_prefix("fullscreen:") {
                                let on = flag == "1" || flag == "true";
                                host_window.set_fullscreen(if on {
                                    Some(winit::window::Fullscreen::Borderless(None))
                                } else {
                                    None
                                });
                            } else if let Some(dims) = other.strip_prefix("set_window_size:") {
                                // 设置页「窗口尺寸」：Electron `setBounds({width,height})` 的
                                // 逻辑尺寸（DIP/CSS px），winit 按当前 scale 转物理像素。
                                let (w, h) = parse_window_size_spec(dims)
                                    .ok_or_else(|| format!("无效窗口尺寸：{dims}"))?;
                                if host_window.is_maximized() {
                                    host_window.set_maximized(false);
                                }
                                let _ = host_window
                                    .request_inner_size(winit::dpi::LogicalSize::new(w, h));
                            } else if let Some(url) = other.strip_prefix("open_url:") {
                                // 外部浏览器打开（在线视频等）：只允许 http(s)，
                                // 子进程独立回收，不阻塞事件循环。
                                if !(url.starts_with("http://") || url.starts_with("https://")) {
                                    return Err(format!("拒绝打开非 http(s) 链接：{url}"));
                                }
                                let child = std::process::Command::new("xdg-open")
                                    .arg(url)
                                    .stdin(std::process::Stdio::null())
                                    .stdout(std::process::Stdio::null())
                                    .stderr(std::process::Stdio::null())
                                    .spawn()
                                    .map_err(|error| format!("打开浏览器失败：{error}"))?;
                                std::thread::spawn(move || {
                                    let mut child = child;
                                    let _ = child.wait();
                                });
                            } else {
                                return Err(format!("未知窗口操作：{other}"));
                            }
                        }
                    }
                    Ok("true".to_owned())
                })();
                if std::env::var_os("ZEN_HOST_PROBE").is_some() {
                    let ms = t_invoke.elapsed().as_secs_f64() * 1000.0;
                    if ms >= 3.0 {
                        eprintln!(
                            "[lx-host-probe] {name} {:.1}ms cmd={}",
                            ms,
                            &payload[..payload.len().min(120)]
                        );
                    }
                }
                out
            }));
        let mut options = SessionOptions::new(html, css, css_w, css_h)
            .with_scale(scale)
            .with_boot(boot)
            .with_host_invoke(host_invoke);
        // 图片/字体等本地资源：真实前端模式下用构建期内嵌的内存资产表，
        // 让 `background-image: url(./theme_images/...)` 之类的相对 URL 能被
        // `GlyphCache::asset()` 从二进制里解析出字节，不再依赖 `dist/` 目录。
        if real {
            options = options.with_assets(zenith_runtime::MemoryAssets::from_static(
                shims::embedded::EMBEDDED_TABLE,
            ));
        } else if clone {
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../qqmusic-clone");
            options =
                options.with_asset_store(Box::new(zenith_runtime::DiskAssetStore::new([root])));
        }
        eprintln!("[lx] Session 创建开始…");
        let t_session = Instant::now();
        let mut session = match LxSession::new(options) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[lx] Session 启动失败：{e}");
                event_loop.exit();
                return;
            }
        };
        eprintln!("[lx] Session 创建完成（{:?}）", t_session.elapsed());
        if std::env::var_os("ZEN_SUBTREE_CACHE").is_some() {
            session.set_subtree_cache_enabled(true);
        }

        // WindowGl：EGL window surface + GL context（保持 current）。
        let window_gl = match WindowGl::new_with_transparent(&window, (phys_w, phys_h), transparent)
        {
            Ok(g) => g,
            Err(e) => {
                eprintln!("[lx] 创建 WindowGl 失败：{e}");
                event_loop.exit();
                return;
            }
        };
        let gl = window_gl.gl();
        let _ = window_gl.set_swap_interval(1);

        // 先试 10bit（WebRender→DMA-BUF→wgpu 10bit→surface），失败回退 8bit GL 直出。
        let try_10bit = std::env::var_os("ZEN_NO_10BIT").is_none();
        // DMA-BUF 目标常驻且保留上帧像素：启用 WebRender 原生 partial present，
        // 滚动时只重画内部脏区 tile（静态侧栏/顶栏/播放器不进脏区）。
        // 可用 ZEN_NO_PARTIAL_COMPOSE=1 关闭（排错/兼容）。
        let partial_compose = std::env::var_os("ZEN_NO_PARTIAL_COMPOSE").is_none();
        if try_10bit {
            match TenBitGl::new_with_transparent(
                gl.clone(),
                Arc::clone(&window),
                phys_w,
                phys_h,
                transparent,
            ) {
                Ok(tenbit) => {
                    // 关键：建 WebRender 后端前把 DMA-BUF FBO 持久绑定，
                    // 让 WebRender 记录它为 default_draw_fbo，此后每帧渲到 DMA-BUF。
                    tenbit.make_current();
                    match WebRenderBackend::with_options(
                        gl.clone(),
                        OutputInfo {
                            size: [phys_w, phys_h],
                            scale: scale as f64,
                        },
                        zenith_runtime::webrender::WebRenderOptions {
                            surface_origin_is_top_left: true,
                            enable_gpu_markers: false,
                            clear_color,
                            partial_compose,
                            ..Default::default()
                        },
                    ) {
                        Ok(mut backend) => {
                            backend.set_external_target(Some(Box::new(tenbit.external_target())));
                            eprintln!(
                                "[lx] GPU wgpu 合成渲染启用（surface={} is_10bit={} transparent={} partial_compose={}）",
                                tenbit.surface_format(),
                                tenbit.is_10bit(),
                                transparent,
                                partial_compose
                            );
                            self.session = Some(session);
                            self.window_gl = Some(window_gl);
                            self.tenbit = Some(tenbit);
                            self.backend = Some(backend);
                            self.window = Some(window);
                            self.schedule();
                            return;
                        }
                        Err(e) => eprintln!("[lx] 10bit WebRender 后端失败，回退 8bit：{e}"),
                    }
                }
                Err(e) => eprintln!("[lx] 10bit 不可用，回退 8bit：{e}"),
            }
        }

        let backend = match WebRenderBackend::with_options(
            gl,
            OutputInfo {
                size: [phys_w, phys_h],
                scale: scale as f64,
            },
            zenith_runtime::webrender::WebRenderOptions {
                surface_origin_is_top_left: true,
                enable_gpu_markers: false,
                clear_color,
                ..Default::default()
            },
        ) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("[lx] WebRender 后端失败：{e}");
                event_loop.exit();
                return;
            }
        };
        self.session = Some(session);
        self.window_gl = Some(window_gl);
        self.backend = Some(backend);
        self.window = Some(window);
        self.schedule();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => {
                self.persist_state_snapshot();
                event_loop.exit();
            }
            WindowEvent::RedrawRequested => self.redraw(),
            WindowEvent::CursorMoved { position, .. } => {
                // winit 给的是物理像素；命中/布局用 CSS 像素（CSS = 物理 / scale）。
                let scale = self
                    .window
                    .as_ref()
                    .map(|w| w.scale_factor() as f32)
                    .filter(|s| *s > 0.0)
                    .unwrap_or(1.0);
                self.cursor_phys = Some((position.x, position.y));
                self.mouse_pos = (position.x as f32 / scale, position.y as f32 / scale);
                // 边缘 resize 与页面 CSS cursor 都只依赖当前位置；即使
                // dragging/resizing 状态残留，也必须按新位置重算，否则从边缘
                // 进入内容区后 resize 光标不会取消。
                self.update_pointer_cursor();
                // 左键按住时把移动派发到页面，让输入框能做原生风格拖选
                // （pointerdown 记录锚点 → pointermove 按方向扩选）。
                // 普通移动走轻量 mousemove：更新 hover（CSS :hover）+ 派发 DOM mousemove，
                // 让 tooltip / slider 等前端监听工作；仅 hover 目标变化或 JS 改 DOM 时标脏。
                let (x, y) = self.mouse_pos;
                if self.scrollbar_dragging {
                    if let Some(session) = self.session.as_mut() {
                        let _ = session.scrollbar_drag_move(x, y);
                    }
                } else if let Some(session) = self.session.as_mut() {
                    if self.left_down && !self.dragging && !self.resizing {
                        session.dispatch_pointer(x, y, "pointermove");
                    } else {
                        let _ = session.dispatch_mousemove_light(x, y);
                    }
                }
                // 指针移动可能只改了 JS 状态 / 画布录制（DOM revision 不变）：
                // 请求一帧由 tick 判定（无变化时命中缓存 Scene 并跳过后段提交）。
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let scale = self
                    .window
                    .as_ref()
                    .map(|w| w.scale_factor() as f32)
                    .filter(|s| *s > 0.0)
                    .unwrap_or(1.0);
                let (dx, dy) = wheel_delta(delta, scale);
                // 不直接在事件里改 scrollTop：把冲量累计到下一帧按指数衰减逐帧下发，
                // 避免每档 40px 瞬跳与高频事件下重复跑 JS 滚动查找。
                self.wheel_pending.0 += dx;
                self.wheel_pending.1 += dy;
                self.wheel_pos = self.mouse_pos;
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let (x, y) = self.mouse_pos;
                if button == MouseButton::Left && state == ElementState::Pressed {
                    // 新的一次按下必然结束上一次交互（即使合成器抓取期间没送回 release）。
                    self.dragging = false;
                    self.resizing = false;
                    self.scrollbar_dragging = false;
                    // 标题栏 drag 区与边缘热区在顶部重叠：先判 drag 区，命中则优先拖窗口，
                    // 不与边缘缩放抢按下——否则标题栏靠近边缘处会变成缩放、拖起来不灵敏。
                    let scrollbar = self
                        .session
                        .as_ref()
                        .is_some_and(|session| session.pointer_is_scrollbar(x, y));
                    let draggable = self
                        .session
                        .as_ref()
                        .is_some_and(|session| session.pointer_is_draggable(x, y));
                    let target = pointer_target_with_scrollbar(
                        scrollbar,
                        draggable,
                        self.resize_direction_at(x, y),
                    );
                    if !matches!(target, PointerTarget::DragWindow) {
                        self.last_titlebar_press = None;
                    }
                    match target {
                        PointerTarget::DragWindow => {
                            let now = Instant::now();
                            let double_click = self.last_titlebar_press.is_some_and(|previous| {
                                is_titlebar_double_click(previous, now, (x, y))
                            });
                            self.dragging = true;
                            if double_click {
                                self.last_titlebar_press = None;
                                // 对齐 Electron/Chromium：标题栏 drag 区双击最大化/还原。
                                // 全屏时不切换（前端 fullscreen 已把标题栏标成 no-drag）。
                                if let Some(window) = &self.window {
                                    if window.fullscreen().is_none() {
                                        let maximized = window.is_maximized();
                                        window.set_maximized(!maximized);
                                        window.request_redraw();
                                    }
                                }
                                return;
                            }
                            self.last_titlebar_press = Some((now, (x, y)));
                            if let Some(window) = &self.window {
                                if let Err(error) = window.drag_window() {
                                    eprintln!("[lx] 拖动窗口失败：{error}");
                                }
                            }
                            return;
                        }
                        PointerTarget::Resize(direction) => {
                            // 自绘无边框窗口：边缘热区交给合成器做交互式缩放，不向页面派发。
                            if let Some(window) = self.window.clone() {
                                match window.drag_resize_window(direction) {
                                    Ok(()) => {
                                        self.resizing = true;
                                        return;
                                    }
                                    Err(error) => eprintln!("[lx] 拖动边缘缩放失败：{error}"),
                                }
                            }
                        }
                        PointerTarget::Page => {}
                    }
                    if matches!(target, PointerTarget::Page) {
                        let started = self
                            .session
                            .as_mut()
                            .is_some_and(|session| session.scrollbar_drag_start(x, y));
                        if started {
                            self.scrollbar_dragging = true;
                            return;
                        }
                    }
                }
                if button == MouseButton::Left && state == ElementState::Released {
                    self.left_down = false;
                    if self.scrollbar_dragging {
                        self.scrollbar_dragging = false;
                        if let Some(session) = self.session.as_mut() {
                            session.scrollbar_drag_end();
                        }
                        self.update_pointer_cursor();
                        if let Some(window) = &self.window {
                            window.request_redraw();
                        }
                        return;
                    }
                    if self.dragging || self.resizing {
                        self.dragging = false;
                        self.resizing = false;
                        // 拖动/缩放结束后立即按当前位置恢复光标，不能把边缘
                        // resize 图标留在内容区。
                        self.update_pointer_cursor();
                        return;
                    }
                }
                if button == MouseButton::Right && state == ElementState::Pressed {
                    self.last_titlebar_press = None;
                }
                let Some(session) = self.session.as_mut() else {
                    return;
                };
                match button {
                    MouseButton::Left => match state {
                        ElementState::Pressed => {
                            self.left_down = true;
                            session.dispatch_pointer(x, y, "pointerdown");
                        }
                        ElementState::Released => {
                            session.dispatch_pointer(x, y, "pointerup");
                            session.dispatch_pointer(x, y, "click");
                        }
                    },
                    MouseButton::Right => {
                        if state == ElementState::Pressed {
                            session.dispatch_pointer(x, y, "contextmenu");
                        }
                    }
                    _ => {}
                }
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let key = dom_key_name(&event.logical_key);
                let dom_kind = match event.state {
                    ElementState::Pressed => "keydown",
                    ElementState::Released => "keyup",
                };
                let suppress_text = self.modifiers.control_key()
                    || self.modifiers.alt_key()
                    || self.modifiers.super_key();
                let mut text: Option<String> = None;
                if event.state == ElementState::Pressed && !suppress_text {
                    if let Some(raw) = event.text.as_deref() {
                        let filtered: String = raw.chars().filter(|ch| !ch.is_control()).collect();
                        if !filtered.is_empty() {
                            text = Some(filtered);
                        }
                    }
                    if text.is_none() && matches!(&event.logical_key, Key::Named(NamedKey::Space)) {
                        text = Some(" ".to_owned());
                    }
                }
                let ctrl = self.modifiers.control_key();
                let shift = self.modifiers.shift_key();
                let alt = self.modifiers.alt_key();
                let meta = self.modifiers.super_key();
                if let Some(session) = self.session.as_mut() {
                    session.dispatch_key_with_text_modifiers(
                        &key,
                        "",
                        dom_kind,
                        text.as_deref(),
                        ctrl,
                        shift,
                        alt,
                        meta,
                    );
                }
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                if let Some(session) = self.session.as_mut() {
                    session.dispatch_text_input(&text);
                }
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::Resized(_) => self.on_resize(),
            WindowEvent::ScaleFactorChanged { .. } => self.on_resize(),
            _ => {}
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        if matches!(event, UserEvent::Close) {
            self.persist_state_snapshot();
            event_loop.exit();
            return;
        }
        if self.window.is_some() {
            // 帧节奏由 `about_to_wait → schedule_next` 决定：有立即工作才再请求重绘，
            // 否则休眠到最近定时器/rAF 到期，不再空闲连续重绘。
            self.redraw();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.schedule_next(event_loop);
    }
}

fn main() {
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .expect("创建事件循环");
    let proxy = event_loop.create_proxy();
    let mut app = App::new(proxy);
    event_loop.run_app(&mut app).expect("事件循环运行失败");
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::event::MouseScrollDelta;

    #[test]
    fn vue_dynamic_component_switch_back_keeps_content() {
        // 复现设置页 `<component :is>`：切走再切回基本设置，内容区应仍有内容。
        let app_js = r#"
(function(){
  var Basic = { template: '<dt id="basic">基本</dt><dd id="basic-dd">内容A</dd><dd id="basic-dd2">内容B</dd>' };
  var Play  = { template: '<dt id="play">播放</dt><dd id="play-dd">播放内容</dd>' };
  var app = Vue.createApp({
    components: { SettingBasic: Basic, SettingPlay: Play },
    setup: function(){
      var cur = Vue.ref('SettingBasic');
      var contentRef = Vue.ref(null);
      window.__switch = function(which){
        cur.value = 'Setting' + which;
        Vue.nextTick(function(){
          if (contentRef.value) contentRef.value.scrollTo({ top: 0, behavior: 'smooth' });
        });
      };
      window.__setScroll = function(v){ if (contentRef.value) contentRef.value.scrollTop = v; };
      window.__getScroll = function(){ return contentRef.value ? contentRef.value.scrollTop : -1; };
      return { cur: cur, contentRef: contentRef };
    },
    template: '<div><div id="content" ref="contentRef" style="height:60px;overflow-y:auto"><dl id="box"><component :is="cur" /></dl></div></div>'
  });
  app.mount('#app');
})();
"#;
        let options = SessionOptions::new(HTML, "", 600.0, 400.0).with_boot(vec![
            BootStep::Sloppy(VUE_GLOBAL.to_owned()),
            BootStep::DrainJobs(16),
            BootStep::Sloppy(app_js.to_owned()),
            BootStep::DrainJobs(16),
        ]);
        let mut session = LxSession::new(options).expect("session");
        let _ = session.tick(16.0);

        // 首次打开：基本设置有内容。
        let first = session.eval("document.getElementById('basic-dd') ? document.getElementById('basic-dd').textContent : 'EMPTY'");
        assert_eq!(first, "内容A", "首次打开应有内容");

        // 切到播放，再切回基本设置。
        session.eval("window.__switch('Play')");
        let _ = session.tick(16.0).expect("tick");
        session.eval("window.__switch('Basic')");
        let _ = session.tick(16.0).expect("tick");

        let back = session.eval("document.getElementById('basic-dd') ? document.getElementById('basic-dd').textContent : 'EMPTY'");
        assert_eq!(back, "内容A", "切回基本设置后内容不应丢失");
        let child_count = session.eval("document.getElementById('box').children.length");
        assert_eq!(child_count, "3", "切回后 dl 应保留 3 个子节点(dt+dd+dd)");
        // 模拟用户滚动后切换：scrollTo(0) 应复位，避免旧偏移把内容移出视口。
        session.eval("window.__setScroll(40)");
        let _ = session.tick(16.0);
        session.eval("window.__switch('Play')");
        let _ = session.tick(16.0);
        session.eval("window.__switch('Basic')");
        let _ = session.tick(16.0);
        let scroll = session.eval("String(window.__getScroll())");
        assert_eq!(scroll, "0", "切回后滚动应复位为 0，实际={scroll}");
    }

    #[test]
    fn json_string_literal_escapes_clipboard_text() {
        assert_eq!(json_string_literal("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
    }

    #[test]
    fn cursor_kind_maps_to_winit_icons() {
        assert_eq!(cursor_icon_for(CursorKind::Text), CursorIcon::Text);
        assert_eq!(cursor_icon_for(CursorKind::Pointer), CursorIcon::Pointer);
        assert_eq!(cursor_icon_for(CursorKind::Auto), CursorIcon::Default);
        assert_eq!(
            cursor_icon_for(CursorKind::NotAllowed),
            CursorIcon::NotAllowed
        );
    }

    #[test]
    fn node_shim_http_streams_and_buffers() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut request = [0u8; 2048];
            let _ = stream.read(&mut request);
            let body = "/* @name local-source */\nconsole.log('ok')";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        });
        let host_invoke: zenith_runtime::HostInvoke = Rc::new(RefCell::new(
            |name: &str, payload: &str| -> Result<String, String> {
                if name == "lx_http" {
                    hosts::http::request_json(payload)
                } else {
                    Err(format!("未知宿主调用：{name}"))
                }
            },
        ));
        let test_js = format!(
            r#"(function(){{
  var http = require('http');
  var stream = require('stream');
  var url = require('url');
  var Buffer = globalThis.Buffer;
  function finish(value) {{ window.__nodeTest = value; }}
  var req = http.request({{
    protocol: 'http:', hostname: '127.0.0.1', port: {port},
    path: '/source.js', method: 'get', headers: {{ accept: '*/*', 'user-agent': 'zenith-test' }}
  }}, function(res) {{
    var chunks = [];
    res.on('readable', function() {{
      var chunk;
      while ((chunk = res.read()) !== null) {{ chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk)); }}
    }});
    res.on('end', function() {{
      var pass = new stream.PassThrough();
      var piped = [];
      pass.on('readable', function() {{
        var chunk;
        while ((chunk = pass.read()) !== null) piped.push(chunk.toString('utf8'));
      }});
      pass.on('end', function() {{
        finish({{
          status: res.statusCode,
          contentType: res.headers['content-type'],
          body: Buffer.concat(chunks).toString('utf8'),
          piped: piped.join(''),
          resolved: url.resolve('https://example.com/a/b.js', '../c.js'),
          base64: Buffer.from('hello').toString('base64'),
          hex: Buffer.from('ff', 'hex').toString('hex')
        }});
      }});
      pass.write(Buffer.from('pipe-ok'));
      pass.end();
    }});
  }});
  req.on('error', function(error) {{ finish({{ error: String(error && error.message || error) }}); }});
  req.end();
}})();"#
        );
        let options = SessionOptions::new(HTML, "", 600.0, 400.0)
            .with_boot(vec![
                BootStep::Sloppy(NODE_SHIM.to_owned()),
                BootStep::Sloppy(test_js),
                BootStep::DrainJobs(8),
            ])
            .with_host_invoke(host_invoke);
        let mut session = LxSession::new(options).expect("node shim session");
        let _ = session.tick(16.0);
        let raw = session.eval("JSON.stringify(window.__nodeTest || null)");
        let _ = server.join();
        let value: serde_json::Value = serde_json::from_str(&raw).expect("node test json");
        assert_eq!(value["status"], 200, "{value}");
        assert_eq!(value["contentType"], "text/plain; charset=utf-8");
        assert_eq!(value["body"], "/* @name local-source */\nconsole.log('ok')");
        assert_eq!(value["piped"], "pipe-ok");
        assert_eq!(value["resolved"], "https://example.com/c.js");
        assert_eq!(value["base64"], "aGVsbG8=");
        assert_eq!(value["hex"], "ff");
    }

    #[test]
    fn node_shim_crypto_and_zlib_route_to_rust_host() {
        // 渲染层 `require('crypto')` / `require('zlib')` 路由到 Rust 宿主：
        // AES-ECB、md5、randomBytes、zlib inflate/deflateRaw 经 `lx_crypto` / `lx_zlib` 执行。
        let host_invoke: zenith_runtime::HostInvoke = Rc::new(RefCell::new(
            |name: &str, payload: &str| -> Result<String, String> {
                match name {
                    "lx_crypto" => hosts::crypto::handle_crypto(payload),
                    "lx_zlib" => hosts::crypto::handle_zlib(payload),
                    other => Err(format!("未知宿主调用：{other}")),
                }
            },
        ));
        let test_js = r#"(function(){
  var crypto = require('crypto');
  var zlib = require('zlib');
  var Buffer = globalThis.Buffer;
  var result = {};
  // 酷我 wbdCrypto 同款 key（aes-128-ecb）。
  var key = Buffer.from([112,87,39,61,199,250,41,191,57,68,45,114,221,94,140,228]);
  var plain = Buffer.from('{"id":16}');
  try {
    var cipher = crypto.createCipheriv('aes-128-ecb', key, '');
    var encrypted = Buffer.concat([cipher.update(plain), cipher.final()]);
    result.encryptedHex = encrypted.toString('hex');
    var decipher = crypto.createDecipheriv('aes-128-ecb', key, '');
    var decrypted = Buffer.concat([decipher.update(encrypted), decipher.final()]);
    result.roundtrip = decrypted.toString('utf8');
  } catch (e) {
    result.cryptoErr = String(e && e.message || e);
  }
  result.md5Hex = crypto.createHash('md5').update('abc').digest('hex');
  result.md5BufferIsBuffer = Buffer.isBuffer(crypto.createHash('md5').update('abc').digest());
  result.randomLen = crypto.randomBytes(16).length;
  var z = zlib.deflate(Buffer.from('hello zlib'));
  var out = null;
  zlib.inflate(z, function(err, buf){ if (!err) out = buf.toString('utf8'); });
  result.inflated = out;
  var raw = null;
  zlib.deflateRaw(Buffer.from('raw'), function(err, buf){ if (!err) raw = buf.length; });
  result.rawLen = raw;
  window.__cryptoTest = result;
})();"#;
        let options = SessionOptions::new(HTML, "", 600.0, 400.0)
            .with_boot(vec![
                BootStep::Sloppy(NODE_SHIM.to_owned()),
                BootStep::Sloppy(test_js.to_owned()),
                BootStep::DrainJobs(8),
            ])
            .with_host_invoke(host_invoke);
        let mut session = LxSession::new(options).expect("crypto shim session");
        let _ = session.tick(16.0);
        let raw = session.eval("JSON.stringify(window.__cryptoTest || null)");
        let value: serde_json::Value = serde_json::from_str(&raw).expect("crypto test json");
        assert_eq!(value["roundtrip"], "{\"id\":16}", "{value}");
        assert!(value["encryptedHex"].as_str().expect("hex").len() > 0);
        assert_eq!(value["md5Hex"], "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(value["md5BufferIsBuffer"], true);
        assert_eq!(value["randomLen"], 16);
        assert_eq!(value["inflated"], "hello zlib");
        assert!(value["rawLen"].as_u64().expect("rawLen") > 0);
    }

    #[test]
    fn music_url_cache_ipc_returns_neutral_values_not_chain() {
        let real_shim = real_shim(true, false);
        let test_js = r#"(function(){
  var ipc = require('electron').ipcRenderer;
  window.__ipcResult = {};
  Promise.all([
    ipc.invoke('winMain_get_music_url', 'kw_1_128k').then(function(v){
      window.__ipcResult.cacheType = typeof v;
    }),
    ipc.invoke('get_music_url_count').then(function(v){
      window.__ipcResult.count = v;
    }),
    ipc.invoke('get_other_source', 'kw').then(function(v){
      window.__ipcResult.otherLength = v && v.length;
    })
  ]);
})()"#;
        let host_invoke: zenith_runtime::HostInvoke = Rc::new(RefCell::new(
            |name: &str, _payload: &str| -> Result<String, String> {
                Err(format!("未知宿主调用：{name}"))
            },
        ));
        let options = SessionOptions::new(HTML, "", 600.0, 400.0)
            .with_boot(vec![
                BootStep::Sloppy(real_shim),
                BootStep::Sloppy(test_js.to_owned()),
                BootStep::DrainJobs(8),
            ])
            .with_host_invoke(host_invoke);
        let mut session = LxSession::new(options).expect("ipc session");
        let _ = session.tick(16.0);
        assert_eq!(
            session.eval("String(window.__ipcResult.cacheType)"),
            "undefined",
            "winMain_get_music_url 必须返回 undefined，不能返回 truthy 的 chain 代理"
        );
        assert_eq!(session.eval("String(window.__ipcResult.count)"), "0");
        assert_eq!(session.eval("String(window.__ipcResult.otherLength)"), "0");
    }

    #[test]
    fn dislike_ipc_returns_sets_and_chain_has_no_vue_raw() {
        let real_shim = real_shim(true, false);
        let test_js = r#"(function(){
  var ipc = require('electron').ipcRenderer;
  window.__dislikeTest = {};
  ipc.invoke('dislike_get_dislike_music_infos').then(function(info){
    window.__dislikeTest.hasSets = !!(info && info.musicNames instanceof Set &&
      info.singerNames instanceof Set && info.names instanceof Set);
    window.__dislikeTest.ruleCount = info
      ? info.musicNames.size + info.singerNames.size + info.names.size
      : -1;
    window.__dislikeTest.rulesType = typeof (info && info.rules);
  });
  // 未 mock 的 invoke 返回 chain 代理；chain.__v_raw 不能返回链桩自身，
  // 否则渲染层 Vue 的 toRaw() 会无限递归（上一首/下一首报 RangeError）。
  ipc.invoke('__unknown_ipc_for_chain_test').then(function(chain){
    window.__dislikeTest.chainRawType = typeof chain.__v_raw;
    window.__dislikeTest.chainIsReactive = chain.__v_isReactive;
  });
})()"#;
        let host_invoke: zenith_runtime::HostInvoke = Rc::new(RefCell::new(
            |name: &str, _payload: &str| -> Result<String, String> {
                Err(format!("未知宿主调用：{name}"))
            },
        ));
        let options = SessionOptions::new(HTML, "", 600.0, 400.0)
            .with_boot(vec![
                BootStep::Sloppy(real_shim),
                BootStep::Sloppy(test_js.to_owned()),
                BootStep::DrainJobs(8),
            ])
            .with_host_invoke(host_invoke);
        let mut session = LxSession::new(options).expect("dislike ipc session");
        let _ = session.tick(16.0);
        assert_eq!(
            session.eval("String(window.__dislikeTest.hasSets)"),
            "true",
            "dislike_get_dislike_music_infos 必须返回带 Set 的结果"
        );
        assert_eq!(session.eval("String(window.__dislikeTest.ruleCount)"), "0");
        assert_eq!(
            session.eval("String(window.__dislikeTest.rulesType)"),
            "string"
        );
        assert_eq!(
            session.eval("String(window.__dislikeTest.chainRawType)"),
            "undefined",
            "chain.__v_raw 必须为 undefined，避免 Vue toRaw 无限递归"
        );
        assert_eq!(
            session.eval("String(window.__dislikeTest.chainIsReactive)"),
            "false"
        );
    }

    #[test]
    fn player_list_add_updates_cache_and_emits_event() {
        let real_shim = real_shim(true, false);
        let test_js = r#"(function(){
  var ipc = require('electron').ipcRenderer;
  window.__listTest = { events: [] };
  ipc.on('player_list_music_add', function(event, params){
    window.__listTest.events.push(params);
  });
  Promise.all([
    ipc.invoke('player_list_music_get', 'default').then(function(list){
      window.__listTest.beforeLength = list && list.length;
    }),
    ipc.invoke('player_list_music_add', {
      id: 'default', musicInfos: [{ id: 'kw_1', name: '测试歌曲' }]
    }).then(function(){
      return ipc.invoke('player_list_music_get', 'default');
    }).then(function(list){
      window.__listTest.afterLength = list && list.length;
      window.__listTest.songId = list && list[0] && list[0].id;
    }),
    ipc.invoke('player_list_music_add', {
      id: 'love', musicInfos: [{ id: 'kw_1', name: '测试歌曲' }]
    })
  ]).then(function(){
    return Promise.all([
      ipc.invoke('player_list_music_get_list_ids', 'kw_1'),
      ipc.invoke('player_list_music_check_exist', { listId: 'love', musicInfoId: 'kw_1' }),
      ipc.invoke('player_list_music_check_exist', { listId: 'default', musicInfoId: 'kw_2' }),
      ipc.invoke('player_list_music_remove', { listId: 'love', ids: ['kw_1'] }).then(function(){
        return ipc.invoke('player_list_music_get', 'love');
      }),
      ipc.invoke('player_list_get')
    ]);
  }).then(function(res){
    window.__listTest.foundIds = res[0];
    window.__listTest.existLove = res[1];
    window.__listTest.existMissing = res[2];
    window.__listTest.loveAfterRemove = res[3] && res[3].length;
    window.__listTest.userListsIsArray = Array.isArray(res[4]);
  });
})()"#;
        let options = SessionOptions::new(HTML, "", 600.0, 400.0).with_boot(vec![
            BootStep::Sloppy(real_shim),
            BootStep::Sloppy(test_js.to_owned()),
            BootStep::DrainJobs(8),
        ]);
        let mut session = LxSession::new(options).expect("list ipc session");
        let _ = session.tick(16.0);
        assert_eq!(session.eval("String(window.__listTest.beforeLength)"), "0");
        assert_eq!(session.eval("String(window.__listTest.afterLength)"), "1");
        assert_eq!(session.eval("String(window.__listTest.songId)"), "kw_1");
        assert_eq!(session.eval("String(window.__listTest.events.length)"), "2");
        assert_eq!(
            session.eval("String(window.__listTest.events[0].id)"),
            "default"
        );
        assert_eq!(
            session
                .eval("String(window.__listTest.foundIds && window.__listTest.foundIds.join(','))"),
            "default,love"
        );
        assert_eq!(session.eval("String(window.__listTest.existLove)"), "true");
        assert_eq!(
            session.eval("String(window.__listTest.existMissing)"),
            "false"
        );
        assert_eq!(
            session.eval("String(window.__listTest.loveAfterRemove)"),
            "0"
        );
        assert_eq!(
            session.eval("String(window.__listTest.userListsIsArray)"),
            "true"
        );
    }

    #[test]
    fn builtin_source_is_preloaded_and_default() {
        let real_shim = real_shim(true, true);
        let test_js = r#"(function(){
  var ipc = require('electron').ipcRenderer;
  window.__builtinTest = {};
  Promise.all([
    ipc.invoke('common_get_app_setting').then(function(s){
      window.__builtinTest.apiSource = s && s['common.apiSource'];
    }),
    ipc.invoke('winMain_get_user_api_list').then(function(list){
      window.__builtinTest.listLength = list && list.length;
      window.__builtinTest.name = list && list[0] && list[0].name;
    })
  ]);
})()"#;
        let options = SessionOptions::new(HTML, "", 600.0, 400.0).with_boot(vec![
            BootStep::Sloppy(real_shim),
            BootStep::Sloppy(test_js.to_owned()),
            BootStep::DrainJobs(8),
        ]);
        let mut session = LxSession::new(options).expect("builtin source session");
        let _ = session.tick(16.0);
        let api_source = session.eval("String(window.__builtinTest.apiSource || '')");
        assert!(
            api_source.starts_with("user_api_"),
            "默认音源应指向内置 user_api：{api_source}"
        );
        assert_eq!(session.eval("String(window.__builtinTest.listLength)"), "1");
        assert!(session
            .eval("String(window.__builtinTest.name || '')")
            .contains("豆包"));
    }

    #[test]
    fn worker_shim_invokes_rust_worker_main() {
        // 模拟 renderer.js 启用 `window.lx` 后的状态，再注入 WORKER_SHIM，
        // 验证 `window.lx.worker.main` 的每个方法会走 __zenithHostInvoke("worker_main")。
        let test_js = r#"(function(){
  window.lx = { worker: { main: {}, download: {} } };
})();"#
            .to_owned();
        let host_invoke: zenith_runtime::HostInvoke = Rc::new(RefCell::new(
            |name: &str, payload: &str| -> Result<String, String> {
                if name == "worker_main" {
                    hosts::worker::handle(payload)
                } else {
                    Err(format!("未知宿主调用：{name}"))
                }
            },
        ));
        let b64 = hosts::worker::base64_encode("万与专业".as_bytes());
        let test_js2 = format!(
            r#"(function(){{
  var result = {{ hasMain: !!(window.lx && window.lx.worker && window.lx.worker.main) }};
  var b64 = '{b64}';
  window.__workerTest = result;
  window.lx.worker.main.langS2t(b64).then(function(out) {{
    result.s2tB64 = out;
  }}).catch(function(e) {{ result.error = String(e && e.message || e); }});
  var list = [
    {{ id: '1', name: '晴天', singer: '周杰伦', source: 'kw', interval: '04:00', meta: {{ albumName: 'a' }} }},
    {{ id: '2', name: '晴天 (Live)', singer: '周杰伦', source: 'kw', interval: '04:00', meta: {{ albumName: 'a' }} }},
    {{ id: '3', name: '稻香', singer: '周杰伦', source: 'kw', interval: '03:30', meta: {{ albumName: 'a' }} }}
  ];
  window.lx.worker.main.sortListMusicInfo(list, 'down', 'name', 'zh-CN').then(function(sorted) {{
    result.sorted = sorted.map(function(m){{ return m.id; }});
  }}).catch(function(e){{ result.error2 = String(e && e.message || e); }});
  window.lx.worker.main.filterDuplicateMusic(list, true).then(function(dup) {{
    result.dup = dup.map(function(m){{ return m.id; }});
  }}).catch(function(e){{ result.error3 = String(e && e.message || e); }});
  window.lx.worker.main.filterMusicList({{
    listId: 'default', list: list, playedList: [],
    playerMusicInfo: list[1],
    dislikeInfo: {{ names: [], musicNames: ['晴天 (live)'], singerNames: [] }},
    isNext: false
  }}).then(function(filtered) {{
    result.filteredCount = filtered.filteredList.length;
  }}).catch(function(e){{ result.error4 = String(e && e.message || e); }});
}})();"#
        );
        let options = SessionOptions::new(HTML, "", 600.0, 400.0)
            .with_boot(vec![
                BootStep::Sloppy(test_js),
                BootStep::Sloppy(WORKER_SHIM.to_owned()),
                BootStep::Sloppy(test_js2),
                BootStep::DrainJobs(16),
            ])
            .with_host_invoke(host_invoke);
        let mut session = LxSession::new(options).expect("worker shim session");
        for _ in 0..8 {
            let _ = session.tick(16.0);
        }
        let raw = session.eval("JSON.stringify(window.__workerTest || null)");
        let value: serde_json::Value = serde_json::from_str(&raw).expect("worker test json");
        let s2t_b64 = value["s2tB64"].as_str().unwrap_or("");
        let s2t_plain =
            String::from_utf8(hosts::worker::base64_decode(s2t_b64)).unwrap_or_default();
        assert_eq!(value["hasMain"], true, "{value}");
        assert_eq!(s2t_plain, "萬與專業", "{value}");
        assert_eq!(value["sorted"], serde_json::json!(["3", "2", "1"]));
        assert_eq!(value["dup"], serde_json::json!(["1", "2"]));
        assert_eq!(value["filteredCount"], 2);
    }

    #[test]
    fn user_api_import_list_and_remove_ipc() {
        let test_js = r#"(function(){
  var ipc = require('electron').ipcRenderer;
  var script = '/*\n * @name 测试源\n * @description 在线导入测试\n * @author tester\n * @version 1.2.3\n */\nvar testSource = 1;';
  var result = {};
  ipc.invoke('winMain_get_user_api_list').then(function(list){
    result.before = list.length;
    return ipc.invoke('winMain_import_user_api', script);
  }).then(function(imported){
    result.apiInfo = imported.apiInfo;
    result.afterImport = imported.apiList.length;
    return ipc.invoke('winMain_get_user_api_list');
  }).then(function(list){
    result.afterGet = list.length;
    result.first = list[0];
    return ipc.invoke('winMain_remove_user_api', [list[0].id]);
  }).then(function(list){
    result.afterRemove = list.length;
    window.__userApiTest = result;
  }).catch(function(error){
    window.__userApiTest = { error: String(error && error.message || error) };
  });
})();"#;
        let real_shim = real_shim(true, false);
        let options = SessionOptions::new(HTML, "", 600.0, 400.0).with_boot(vec![
            BootStep::Sloppy(real_shim),
            BootStep::Sloppy(NODE_SHIM.to_owned()),
            BootStep::Sloppy(test_js.to_owned()),
            BootStep::DrainJobs(16),
        ]);
        let mut session = LxSession::new(options).expect("user api session");
        let _ = session.tick(16.0);
        let raw = session.eval("JSON.stringify(window.__userApiTest || null)");
        let value: serde_json::Value = serde_json::from_str(&raw).expect("user api json");
        assert_eq!(value["before"], 0, "{value}");
        assert_eq!(value["apiInfo"]["name"], "测试源");
        assert_eq!(value["apiInfo"]["author"], "tester");
        assert_eq!(value["apiInfo"]["version"], "1.2.3");
        assert_eq!(value["afterImport"], 1);
        assert_eq!(value["afterGet"], 1);
        assert_eq!(value["first"]["description"], "在线导入测试");
        assert_eq!(value["afterRemove"], 0);
    }

    #[test]
    fn audio_shim_music_element_state_machine_events() {
        use serde_json::Value;
        let status_calls = Rc::new(RefCell::new(0u32));
        let calls = Rc::clone(&status_calls);
        let host_invoke: zenith_runtime::HostInvoke = Rc::new(RefCell::new(
            move |name: &str, payload: &str| -> Result<String, String> {
                if name != "lx_audio" {
                    return Err(format!("未知宿主调用：{name}"));
                }
                let value: Value = serde_json::from_str(payload).map_err(|e| e.to_string())?;
                match value["cmd"].as_str().unwrap_or("") {
                    "load" => Ok("{}".to_owned()),
                    "status" => {
                        let mut count = calls.borrow_mut();
                        *count += 1;
                        let status = match *count {
                            1 => serde_json::json!({"state":"loading","ready":false,"paused":true,"time":0.0,"duration":0.0}),
                            2 => serde_json::json!({"state":"playing","ready":true,"paused":false,"time":0.25,"duration":3.0}),
                            3 => serde_json::json!({"state":"playing","ready":true,"paused":false,"time":1.0,"duration":3.0}),
                            _ => serde_json::json!({"state":"ended","ready":true,"paused":true,"time":3.0,"duration":3.0}),
                        };
                        Ok(status.to_string())
                    }
                    "seek" => Ok(serde_json::json!({"state":"playing","ready":true,"paused":false,"time":1.5,"duration":3.0}).to_string()),
                    _ => Ok("{}".to_owned()),
                }
            },
        ));
        let test_js = r#"(function(){
  window.__events = [];
  var audio = new Audio();
  window.__audio = audio;
  ['loadstart','durationchange','loadedmetadata','loadeddata','canplay','canplaythrough','play','playing','pause','timeupdate','seeking','seeked','ended','error','emptied','waiting'].forEach(function(type){
    audio.addEventListener(type, function(){ window.__events.push(type); });
  });
  var probe = new Audio();
  window.__methods = {
    removeAttribute: typeof probe.removeAttribute,
    setSinkId: typeof probe.setSinkId,
    paused: probe.paused,
    readyState: probe.readyState
  };
  probe.setSinkId('default');
  audio.autoplay = true;
  audio.volume = 0.5;
  audio.src = 'https://example.test/song.mp3';
})();"#;
        let options = SessionOptions::new(HTML, "", 600.0, 400.0)
            .with_boot(vec![
                BootStep::Sloppy(test_js.to_owned()),
                BootStep::DrainJobs(16),
            ])
            .with_host_invoke(host_invoke);
        let mut session = LxSession::new(options).expect("audio shim session");
        for _ in 0..40 {
            let _ = session.tick(16.0);
        }
        let raw = session.eval(
            r#"JSON.stringify({
                events: window.__events,
                ended: window.__audio.ended,
                paused: window.__audio.paused,
                currentTime: window.__audio.currentTime,
                duration: window.__audio.duration,
                readyState: window.__audio.readyState,
                networkState: window.__audio.networkState,
                methods: window.__methods
            })"#,
        );
        let value: Value = serde_json::from_str(&raw).expect("audio state json");
        let events: Vec<&str> = value["events"]
            .as_array()
            .expect("events array")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for expected in [
            "loadstart",
            "durationchange",
            "loadedmetadata",
            "loadeddata",
            "canplay",
            "play",
            "playing",
            "timeupdate",
            "pause",
            "ended",
        ] {
            assert!(
                events.contains(&expected),
                "缺少事件 {expected}: {events:?}"
            );
        }
        assert_eq!(value["ended"], true, "{value}");
        assert_eq!(value["paused"], true, "{value}");
        assert_eq!(value["readyState"], 4, "{value}");
        assert_eq!(value["networkState"], 2, "{value}");
        assert!((value["currentTime"].as_f64().unwrap_or(0.0) - 3.0).abs() < 0.01);
        assert!((value["duration"].as_f64().unwrap_or(0.0) - 3.0).abs() < 0.01);
        assert_eq!(value["methods"]["removeAttribute"], "function");
        assert_eq!(value["methods"]["setSinkId"], "function");
        assert_eq!(value["methods"]["paused"], true, "{value}");
    }

    #[test]
    fn user_api_shim_imports_source_and_relays_request_via_node() {
        use serde_json::Value;
        use std::io::{Read, Write};
        use std::net::TcpListener;
        if !std::path::Path::new("/run/current-system/sw/bin/node").is_file()
            && std::process::Command::new("node")
                .arg("--version")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|s| !s.success())
                .unwrap_or(true)
        {
            return;
        }
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).ok();
            let deadline = Instant::now() + Duration::from_secs(6);
            loop {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut request = [0u8; 2048];
                        let _ = stream.read(&mut request);
                        let body = r#"{"url":"https://example.com/m1.mp3"}"#;
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(response.as_bytes());
                        break;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        if Instant::now() >= deadline {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        let test_js = format!(
            r#"(function(){{
  var ipc = require('electron').ipcRenderer;
  var src = '/*\n * @name 集成源\n * @description desc\n * @author test\n * @version 1.0\n */\n' +
    'var lx = globalThis.lx;\n' +
    'lx.on("request", function(req){{\n' +
    '  if (req.action !== "musicUrl") return Promise.reject(new Error("unsupported"));\n' +
    '  return new Promise(function(resolve, reject){{\n' +
    '    lx.request("http://127.0.0.1:{port}/song/" + req.info.musicInfo.id + ".json", {{ method: "get" }}, function(err, resp, body){{\n' +
    '      if (err) return reject(err); resolve(body.url);\n' +
    '    }});\n' +
    '  }});\n' +
    '}});\n' +
    'lx.send("inited", {{ sources: {{ kw: {{ type: "music", actions: ["musicUrl"], qualitys: ["128k"] }} }} }});';
  var state = {{ statuses: [], result: null, error: null, imported: null }};
  ipc.on('winMain_user_api_status', function(event, status){{
    state.statuses.push(status);
    if (status && status.status && !state.requested) {{
      state.requested = true;
      ipc.invoke('winMain_request_user_api', {{
        requestKey: 'k1',
        data: {{ source: 'kw', action: 'musicUrl', info: {{ type: '128k', musicInfo: {{ id: 'm1' }} }} }}
      }}).then(function(res){{ state.result = res; window.__userApiTest = state; }})
        .catch(function(err){{ state.error = String(err && err.message || err); window.__userApiTest = state; }});
    }}
    if (status && !status.status) window.__userApiTest = state;
  }});
  ipc.invoke('winMain_import_user_api', src).then(function(imported){{
    state.imported = imported.apiInfo;
    return ipc.invoke('winMain_set_user_api', imported.apiInfo.id);
  }}).catch(function(err){{ state.error = String(err && err.message || err); window.__userApiTest = state; }});
}})();"#,
            port = port
        );
        let mut host = hosts::user_api::UserApiHost::new();
        let host_invoke: zenith_runtime::HostInvoke = Rc::new(RefCell::new(
            move |name: &str, payload: &str| -> Result<String, String> {
                if name == "lx_user_api" {
                    host.handle(payload)
                } else {
                    Err(format!("未知宿主调用：{name}"))
                }
            },
        ));
        let real_shim = real_shim(true, false);
        let options = SessionOptions::new(HTML, "", 600.0, 400.0)
            .with_boot(vec![
                BootStep::Sloppy(real_shim),
                BootStep::Sloppy(NODE_SHIM.to_owned()),
                BootStep::Sloppy(USER_API_SHIM.to_owned()),
                BootStep::Sloppy(test_js),
                BootStep::DrainJobs(16),
            ])
            .with_host_invoke(host_invoke);
        let mut session = LxSession::new(options).expect("user api integration session");
        let mut raw = String::from("null");
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let _ = session.tick(16.0);
            raw = session.eval("JSON.stringify(window.__userApiTest || null)");
            if raw != "null" {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = server.join();
        let value: Value = serde_json::from_str(&raw).expect("user api integration json");
        assert_eq!(value["error"], Value::Null, "{value}");
        assert_eq!(value["imported"]["name"], "集成源", "{value}");
        let statuses = value["statuses"].as_array().cloned().unwrap_or_default();
        assert!(
            statuses.iter().any(|status| status["status"] == true
                && status["apiInfo"]["name"] == "集成源"
                && status["apiInfo"]["sources"]["kw"]["actions"][0] == "musicUrl"),
            "{value}"
        );
        assert_eq!(
            value["result"]["data"]["url"], "https://example.com/m1.mp3",
            "{value}"
        );
        assert_eq!(value["result"]["data"]["type"], "128k", "{value}");
    }

    #[test]
    fn edge_resize_direction_detects_edges_and_corners() {
        let (w, h) = (1000.0, 600.0);
        // 透明模式：8px 留白 + 6px 内侧热区 = 14px。
        let margin = RESIZE_BORDER + TRANSPARENT_SHADOW_PADDING;
        assert_eq!(
            edge_resize_direction(1.0, 1.0, w, h, margin),
            Some(ResizeDirection::NorthWest)
        );
        assert_eq!(
            edge_resize_direction(999.0, 1.0, w, h, margin),
            Some(ResizeDirection::NorthEast)
        );
        assert_eq!(
            edge_resize_direction(1.0, 599.0, w, h, margin),
            Some(ResizeDirection::SouthWest)
        );
        assert_eq!(
            edge_resize_direction(999.0, 599.0, w, h, margin),
            Some(ResizeDirection::SouthEast)
        );
        assert_eq!(
            edge_resize_direction(500.0, 1.0, w, h, margin),
            Some(ResizeDirection::North)
        );
        assert_eq!(
            edge_resize_direction(500.0, 599.0, w, h, margin),
            Some(ResizeDirection::South)
        );
        assert_eq!(
            edge_resize_direction(1.0, 300.0, w, h, margin),
            Some(ResizeDirection::West)
        );
        // 可见边缘在 8px 处，必须命中（此前 6px 热区漏掉）。
        assert_eq!(
            edge_resize_direction(10.0, 300.0, w, h, margin),
            Some(ResizeDirection::West)
        );
        assert_eq!(
            edge_resize_direction(999.0, 300.0, w, h, margin),
            Some(ResizeDirection::East)
        );
        assert_eq!(edge_resize_direction(500.0, 300.0, w, h, margin), None);
        // 热区外 1px 不再命中。
        assert_eq!(edge_resize_direction(15.0, 300.0, w, h, margin), None);
        // 不透明模式无透明留白：仅 6px 内缩热区。
        assert_eq!(
            edge_resize_direction(5.0, 300.0, w, h, RESIZE_BORDER),
            Some(ResizeDirection::West)
        );
        assert_eq!(
            edge_resize_direction(10.0, 300.0, w, h, RESIZE_BORDER),
            None
        );
        // 零尺寸/小窗口封顶。
        assert_eq!(edge_resize_direction(1.0, 1.0, 0.0, 100.0, margin), None);
        assert_eq!(
            edge_resize_direction(1.0, 1.0, 4.0, 4.0, margin),
            Some(ResizeDirection::NorthWest)
        );
    }

    #[test]
    fn wheel_delta_negates_winit_sign_and_scales_pixels() {
        // winit 正值（向上滚动）→ DOM 负 deltaY（scrollTop 减小）。
        assert_eq!(
            wheel_delta(MouseScrollDelta::LineDelta(0.0, 1.0), 1.0),
            (0.0, -40.0)
        );
        assert_eq!(
            wheel_delta(MouseScrollDelta::LineDelta(1.0, -2.0), 1.0),
            (-40.0, 80.0)
        );
        // PixelDelta 物理像素 → CSS 像素，且取反。
        let px = wheel_delta(
            MouseScrollDelta::PixelDelta(winit::dpi::PhysicalPosition::new(20.0, -30.0)),
            2.0,
        );
        assert_eq!(px, (-10.0, 15.0));
    }

    #[test]
    fn smooth_wheel_step_decays_pending_exactly_and_symmetrically() {
        let mut pending = (0.0f32, 40.0f32);
        let mut total = 0.0f32;
        let mut steps = 0;
        while pending.1 != 0.0 && steps < 100 {
            let (dx, dy) = take_smooth_wheel_step(&mut pending);
            assert_eq!(dx, 0.0);
            assert!(dy > 0.0, "步长应为正");
            total += dy;
            steps += 1;
        }
        assert_eq!(pending, (0.0, 0.0), "剩余冲量应最终清零");
        assert!((total - 40.0).abs() < 0.001, "总位移应等于输入：{total}");
        assert!((5..=20).contains(&steps), "单档应平滑为多帧：{steps}");

        // 负方向（向上滚）对称。
        let mut up = (0.0f32, -40.0f32);
        let mut total_up = 0.0f32;
        while up.1 != 0.0 {
            let (_, dy) = take_smooth_wheel_step(&mut up);
            total_up += dy;
        }
        assert!((total_up + 40.0).abs() < 0.001, "向上总位移：{total_up}");
    }

    #[test]
    fn pointer_target_drag_region_wins_over_edge_resize() {
        // 标题栏 drag 区在顶部 14px 热区内：即使边缘命中，也应优先拖窗口。
        assert_eq!(
            pointer_target(true, Some(ResizeDirection::North)),
            PointerTarget::DragWindow
        );
        assert_eq!(
            pointer_target(true, Some(ResizeDirection::NorthWest)),
            PointerTarget::DragWindow
        );
        // 非 drag 区仍按边缘缩放。
        assert_eq!(
            pointer_target(false, Some(ResizeDirection::North)),
            PointerTarget::Resize(ResizeDirection::North)
        );
        assert_eq!(
            pointer_target(false, Some(ResizeDirection::West)),
            PointerTarget::Resize(ResizeDirection::West)
        );
    }

    #[test]
    fn scrollbar_target_wins_over_edge_resize() {
        // 最右侧滚动条落在边缘热区内：滚动条优先，不能变成缩放/拖窗。
        assert_eq!(
            pointer_target_with_scrollbar(true, false, Some(ResizeDirection::East)),
            PointerTarget::Page
        );
        assert_eq!(
            pointer_target_with_scrollbar(true, true, Some(ResizeDirection::East)),
            PointerTarget::Page
        );
        // 非滚动条时仍保持 drag > resize > page。
        assert_eq!(
            pointer_target_with_scrollbar(false, false, Some(ResizeDirection::East)),
            PointerTarget::Resize(ResizeDirection::East)
        );
        assert_eq!(
            pointer_target_with_scrollbar(false, true, Some(ResizeDirection::East)),
            PointerTarget::DragWindow
        );
        // 非 drag 区且不在边缘：交给页面。
        assert_eq!(pointer_target(false, None), PointerTarget::Page);
        // drag 区但不在边缘：仍是拖窗口。
        assert_eq!(pointer_target(true, None), PointerTarget::DragWindow);
    }

    #[test]
    fn titlebar_double_click_uses_time_and_distance_thresholds() {
        let start = Instant::now();
        let within_time = start + Duration::from_millis(TITLEBAR_DOUBLE_CLICK_MS);
        // 时间内、位置偏移在容差内：双击。
        assert!(is_titlebar_double_click(
            (start, (10.0, 20.0)),
            within_time,
            (12.0, 22.0)
        ));
        // 超过时间阈值：不算双击。
        assert!(!is_titlebar_double_click(
            (start, (10.0, 20.0)),
            start + Duration::from_millis(TITLEBAR_DOUBLE_CLICK_MS + 1),
            (10.0, 20.0)
        ));
        // 位移超过容差（例如拖过窗口后再点）：不算双击。
        assert!(!is_titlebar_double_click(
            (start, (10.0, 20.0)),
            within_time,
            (10.0 + TITLEBAR_DOUBLE_CLICK_DISTANCE + 1.0, 20.0)
        ));
    }

    #[test]
    fn set_app_setting_broadcasts_config_change() {
        let real_shim = real_shim(true, false);
        let test_js = r#"(function(){
  var ipc = require('electron').ipcRenderer;
  window.__cfgChanged = [];
  ipc.on('winMain_on_config_change', function(event, setting){
    window.__cfgChanged.push(setting['player.soundEffect.convolution.fileName']);
  });
  ipc.invoke('common_set_app_setting', {
    'player.soundEffect.convolution.fileName': 'bright_hall.wav',
    'player.soundEffect.convolution.mainGain': 20
  });
  ipc.invoke('common_get_app_setting').then(function(s){
    window.__cfgGet = s['player.soundEffect.convolution.mainGain'];
  });
})()"#;
        let host_invoke: zenith_runtime::HostInvoke = Rc::new(RefCell::new(
            |name: &str, _payload: &str| -> Result<String, String> {
                Err(format!("未知宿主调用：{name}"))
            },
        ));
        let options = SessionOptions::new(HTML, "", 600.0, 400.0)
            .with_boot(vec![
                BootStep::Sloppy(real_shim),
                BootStep::Sloppy(test_js.to_owned()),
                BootStep::DrainJobs(8),
            ])
            .with_host_invoke(host_invoke);
        let mut session = LxSession::new(options).expect("config ipc session");
        let _ = session.tick(16.0);
        assert_eq!(
            session.eval("String(window.__cfgChanged[0])"),
            "bright_hall.wav",
            "set_app_setting 必须回发 on_config_change 更新 appSetting"
        );
        assert_eq!(session.eval("String(window.__cfgGet)"), "20");
    }

    #[test]
    fn state_snapshot_roundtrips_shim_state() {
        let snapshot_slot: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
        let slot_for_host = Rc::clone(&snapshot_slot);
        let host_invoke: zenith_runtime::HostInvoke = Rc::new(RefCell::new(
            move |name: &str, payload: &str| -> Result<String, String> {
                if name == "lx_state" && payload == "load" {
                    return Ok(json_string_literal(&slot_for_host.borrow()));
                }
                Err(format!("未知宿主调用：{name}"))
            },
        ));

        let save_js = r#"(function(){
  var ipc = require('electron').ipcRenderer;
  ipc.invoke('common_set_app_setting', {'player.volume': 0.37, 'common.langId': 'zh-cn'});
  ipc.send('winMain_save_data', { path: 'viewPrevState', data: { url: '/search', query: { source: 'kw' } } });
  ipc.send('winMain_save_data', { path: 'playInfo', data: { listId: 'default', index: 0, time: 1, maxTime: 2 } });
  ipc.invoke('player_list_music_add', { id: 'default', musicInfos: [{ id: 'song1', name: '歌1', singer: 'S1', source: 'kw', interval: '03:00', meta: {} }] });
  ipc.invoke('player_list_add', { position: -1, listInfos: [{ id: 'userlist_snap', name: '快照列表' }] });
  ipc.invoke('player_list_music_add', { id: 'userlist_snap', musicInfos: [{ id: 'song2', name: '歌2', singer: 'S2', source: 'kw', interval: '04:00', meta: {} }] });
  window.lxData = { playMusicInfo: { listId: 'default', isTempPlay: false }, playInfo: { playIndex: 0 } };
  window.__snapJson = JSON.stringify(__zenithBuildStateSnapshot());
})()"#;
        let options = SessionOptions::new(HTML, "", 600.0, 400.0)
            .with_boot(vec![
                BootStep::Sloppy(real_shim(true, false)),
                BootStep::Sloppy(save_js.to_owned()),
                BootStep::DrainJobs(8),
            ])
            .with_host_invoke(Rc::clone(&host_invoke));
        let mut session = LxSession::new(options).expect("snapshot session");
        let snap_json = session.eval("window.__snapJson");
        let snap: serde_json::Value = serde_json::from_str(&snap_json).expect("快照应是合法 JSON");
        assert_eq!(snap["appSetting"]["player.volume"], serde_json::json!(0.37));
        assert_eq!(snap["appSetting"]["common.langId"], "zh-cn");
        assert_eq!(snap["data"]["viewPrevState"]["url"], "/search");
        assert_eq!(snap["playerLists"]["default"][0]["id"], "song1");
        assert_eq!(snap["playerLists"]["userlist_snap"][0]["id"], "song2");
        assert_eq!(snap["playerUserLists"][0]["name"], "快照列表");
        assert_eq!(snap["data"]["playInfo"]["listId"], "default");
        assert_eq!(snap["data"]["playInfo"]["index"], 0);
        *snapshot_slot.borrow_mut() = snap_json;

        let restore_js = r#"(function(){
  var ipc = require('electron').ipcRenderer;
  window.__restored = {};
  ipc.invoke('common_get_app_setting').then(function(s){
    window.__restored.volume = s['player.volume'];
    window.__restored.lang = s['common.langId'];
  });
  ipc.invoke('winMain_get_data', 'viewPrevState').then(function(s){
    window.__restored.viewUrl = s && s.url;
  });
  ipc.invoke('player_list_music_get', 'default').then(function(list){
    window.__restored.defaultSong = list[0] && list[0].id;
  });
  ipc.invoke('player_list_get').then(function(lists){
    window.__restored.userListName = lists[0] && lists[0].name;
  });
  ipc.invoke('player_list_music_get', 'userlist_snap').then(function(list){
    window.__restored.userSong = list[0] && list[0].id;
  });
})()"#;
        let options = SessionOptions::new(HTML, "", 600.0, 400.0)
            .with_boot(vec![
                BootStep::Sloppy(real_shim(true, false)),
                BootStep::Sloppy(restore_js.to_owned()),
                BootStep::DrainJobs(16),
            ])
            .with_host_invoke(host_invoke);
        let mut session = LxSession::new(options).expect("restore session");
        let restored_json = session.eval("JSON.stringify(window.__restored)");
        let restored: serde_json::Value =
            serde_json::from_str(&restored_json).expect("恢复结果应是合法 JSON");
        assert_eq!(restored["volume"], serde_json::json!(0.37));
        assert_eq!(restored["lang"], "zh-cn");
        assert_eq!(restored["viewUrl"], "/search");
        assert_eq!(restored["defaultSong"], "song1");
        assert_eq!(restored["userListName"], "快照列表");
        assert_eq!(restored["userSong"], "song2");
    }

    #[test]
    fn embedded_frontend_is_complete() {
        let html = shims::embedded::asset_str("index.html").expect("内嵌 index.html");
        let css = extract_stylesheet_href(&html).expect("index.html 应引用 CSS");
        assert!(
            shims::embedded::asset(&css).is_some(),
            "内嵌 CSS 缺失：{css}"
        );
        assert!(
            shims::embedded::asset("renderer.js").is_some(),
            "内嵌 renderer.js 应存在"
        );
        assert!(
            !shims::embedded::RENDERER_JSC.is_empty(),
            "内嵌 renderer.jsc 不应为空"
        );
    }
}
