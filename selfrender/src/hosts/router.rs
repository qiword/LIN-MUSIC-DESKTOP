//! 宿主调用路由器：按通道名分发 `__zenithHostInvoke`。
//!
//! 持有有状态的宿主实现（音频、自定义源、fetch、lx_http、worker）；
//! `lx_window` 需要 winit 窗口与事件循环，由 `main.rs` 直接处理。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use crate::hosts::clipboard::{read_system_clipboard, write_system_clipboard};
use crate::hosts::http::{FetchHost, LxHttpHost};
use crate::hosts::user_api::UserApiHost;
use crate::hosts::worker::WorkerHost;
use crate::infra::text::json_string_literal;

/// 是否开启 `ZEN_FETCH_TRACE`（首次读环境变量后缓存，避免每次 dispatch 都扫 environ）。
fn fetch_trace_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("ZEN_FETCH_TRACE").is_some())
}

/// 是否开启 `ZEN_AUDIO_TRACE`（缓存同上；lx_audio 每 100ms 轮询一次，热路径）。
fn audio_trace_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("ZEN_AUDIO_TRACE").is_some())
}

/// 非窗口宿主通道的统一路由器。
pub struct HostRouter {
    audio_host: crate::hosts::audio::host::AudioHost,
    user_api_host: UserApiHost,
    fetch_host: Rc<RefCell<FetchHost>>,
    lx_http_host: Arc<LxHttpHost>,
    worker_host: Rc<RefCell<WorkerHost>>,
}

impl Default for HostRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl HostRouter {
    /// 创建 Router 及其所有有状态宿主。
    pub fn new() -> Self {
        Self {
            audio_host: crate::hosts::audio::host::AudioHost::new(),
            user_api_host: UserApiHost::new(),
            fetch_host: Rc::new(RefCell::new(FetchHost::new())),
            lx_http_host: Arc::new(LxHttpHost::new()),
            worker_host: Rc::new(RefCell::new(WorkerHost::new())),
        }
    }

    /// 与主循环共享的异步 fetch 宿主句柄（每帧 `poll`）。
    pub fn fetch_host(&self) -> Rc<RefCell<FetchHost>> {
        Rc::clone(&self.fetch_host)
    }

    /// 与主循环共享的异步 `lx_http` 宿主句柄（每帧 `poll`）。
    pub fn lx_http_host(&self) -> Arc<LxHttpHost> {
        Arc::clone(&self.lx_http_host)
    }

    /// 与主循环共享的 `worker_main` 宿主句柄（每帧 `poll`）。
    pub fn worker_host(&self) -> Rc<RefCell<WorkerHost>> {
        Rc::clone(&self.worker_host)
    }

    /// 处理一个非窗口宿主调用（`name` 为通道名，`payload` 为 JSON 文本）。
    ///
    /// 成功返回通道协议规定的响应文本；未知通道或参数错误返回 `Err(消息)`。
    pub fn dispatch(&mut self, name: &str, payload: &str) -> Result<String, String> {
        match name {
            "lx_state" => {
                if payload == "load" {
                    let text = crate::hosts::state::load().unwrap_or_default();
                    Ok(json_string_literal(&text))
                } else {
                    Err(format!("未知状态操作：{payload}"))
                }
            }
            "lx_clipboard" => {
                if let Some(text) = payload.strip_prefix('w') {
                    return write_system_clipboard(text).map(|()| "true".to_owned());
                }
                if payload == "r" {
                    return Ok(json_string_literal(&read_system_clipboard()));
                }
                Err(format!("未知剪贴板操作：{payload}"))
            }
            "lx_http" => {
                // 渲染层回退分支也走后台线程池（infra::task::shared()），
                // 立即返回请求 id；结果由主循环以 `lx_http` 事件回派。
                let id = self.lx_http_host.submit(payload);
                Ok(format!("{{\"async\":{id}}}"))
            }
            "lx_crypto" => crate::hosts::crypto::handle_crypto(payload),
            "lx_zlib" => crate::hosts::crypto::handle_zlib(payload),
            "fetch_host" => {
                // 异步 fetch：提交到后台线程池，立即返回任务编号；结果由主循环
                // 以 `fetch_host` 事件回派。
                let submitted = self
                    .fetch_host
                    .borrow_mut()
                    .submit(payload)
                    .map(|id| format!("{{\"id\":{id}}}"));
                if fetch_trace_enabled() {
                    eprintln!("[lx-fetch] submit -> {submitted:?}");
                }
                submitted
            }
            "lx_audio" => {
                if audio_trace_enabled() {
                    eprintln!("[lx-audio] invoke {payload}");
                }
                self.audio_host.handle(payload)
            }
            "lx_user_api" => {
                if audio_trace_enabled() {
                    eprintln!("[lx-user-api] invoke {payload}");
                }
                self.user_api_host.handle(payload)
            }
            "worker_main" => self.worker_host.borrow_mut().handle(payload),
            _ => Err(format!("未知宿主调用：{name}")),
        }
    }
}
