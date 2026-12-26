//! 自定义源（UserApi）宿主（`lx_user_api` 通道）。
//!
//! 每个源在独立的进程内 QuickJS `Runtime` 中执行（与主渲染页隔离），注入最小
//! `window.lx` 沙箱。命令：
//! - `load { info, script }`：新建运行时并执行源脚本；
//! - `request { requestKey, data }`：调用脚本注册的 request 处理函数（后台 HTTP）；
//! - `stop`：销毁当前运行时（切换源时递增 generation 丢弃旧事件）。
//!
//! 脚本事件（`lx.send('inited' | 'updateAlert')`、请求结果）写入队列，由主循环 `poll` 取出。
//! `lx.utils.crypto/zlib` 由 Rust 实现；`lx.request` 走宿主 `reqwest` 桥。

use rquickjs::{Coerced, Context, Ctx, Function, Object, Runtime};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// 是否开启 `ZEN_USERAPI_TRACE`（首次读环境变量后缓存；用户脚本 console 调用频繁）。
fn user_api_trace_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("ZEN_USERAPI_TRACE").is_some())
}

struct Queue {
    entries: Mutex<VecDeque<(u64, Value)>>,
}

/// 异步 HTTP 任务状态：`lx.request` 提交到后台线程池执行，结果写入 `results`，
/// 由主循环 `poll` 取回后回投给 QuickJS（避免主线程同步阻塞）。
struct HttpState {
    next_id: AtomicU64,
    /// (generation, 请求 id, 响应 JSON 文本)。
    results: Mutex<VecDeque<(u64, u64, String)>>,
}

impl HttpState {
    fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            results: Mutex::new(VecDeque::new()),
        }
    }

    /// 提交一次异步 HTTP 请求，返回请求 id（供 JS 侧 pending 表匹配）。
    fn submit(self: &Arc<Self>, generation: u64, payload: String) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let state = Arc::clone(self);
        crate::infra::task::shared().submit(move || {
            let result = match crate::hosts::http::request_json(&payload) {
                Ok(body) => body,
                Err(error) => json!({ "error": error }).to_string(),
            };
            if let Ok(mut queue) = state.results.lock() {
                queue.push_back((generation, id, result));
            }
        });
        id
    }
}

impl Queue {
    fn new() -> Self {
        Self {
            entries: Mutex::new(VecDeque::new()),
        }
    }

    fn push(&self, generation: u64, value: Value) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.push_back((generation, value));
        }
    }

    fn clear(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.clear();
        }
    }
}

/// 对外自定义源宿主，由 selfrender HostInvoke 闭包独占。
///
/// 每次 `load` 新建独立的 QuickJS `Runtime`/`Context`，旧会话通过 generation 丢弃。
pub struct UserApiHost {
    queue: Arc<Queue>,
    http: Arc<HttpState>,
    generation: u64,
    runtime: Option<Runtime>,
    context: Option<Context>,
    exited: bool,
}

impl UserApiHost {
    pub fn new() -> Self {
        Self {
            queue: Arc::new(Queue::new()),
            http: Arc::new(HttpState::new()),
            generation: 0,
            runtime: None,
            context: None,
            exited: false,
        }
    }

    /// 处理一条来自 JS 的 JSON 命令。
    pub fn handle(&mut self, payload: &str) -> Result<String, String> {
        let value: Value = serde_json::from_str(payload)
            .map_err(|error| format!("自定义源请求参数不是有效 JSON：{error}"))?;
        let cmd = value
            .get("cmd")
            .and_then(Value::as_str)
            .ok_or_else(|| "自定义源请求缺少 cmd".to_owned())?;
        match cmd {
            "load" => self.load(&value),
            "request" => self.request(&value),
            "stop" => {
                self.stop_current();
                Ok("{}".to_owned())
            }
            "poll" => self.poll(),
            other => Err(format!("未知自定义源命令：{other}")),
        }
    }

    fn stop_current(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.queue.clear();
        self.context = None;
        self.runtime = None;
        self.exited = false;
    }

    fn load(&mut self, value: &Value) -> Result<String, String> {
        self.stop_current();
        let info = value.get("info").cloned().unwrap_or_else(|| json!({}));
        let script = value.get("script").and_then(Value::as_str).unwrap_or("");
        let generation = self.generation;
        let queue = Arc::clone(&self.queue);
        let info_json = info.to_string();
        let script_text = script.to_owned();
        let runtime =
            Runtime::new().map_err(|error| format!("创建自定义源 QuickJS 运行时失败：{error}"))?;
        runtime.set_memory_limit(128 * 1024 * 1024);
        runtime.set_max_stack_size(1024 * 1024);
        let context = Context::full(&runtime)
            .map_err(|error| format!("创建自定义源 QuickJS 上下文失败：{error}"))?;

        let info_for_js = info.clone();
        let init_result: Result<(), String> = context.with(|ctx| {
            setup_sandbox(&ctx)?;
            install_native_helpers(&ctx, &self.http, generation)?;
            install_lx(&ctx, &info_for_js, &script_text, &queue, generation)
                .map_err(|error| format!("安装 window.lx 失败：{error}"))?;
            // 脚本执行（与原 Node 版一致：10s 初始化兜底由 poll 检查）。
            let mut options = rquickjs::context::EvalOptions::default();
            options.filename = Some("user-api.js".to_owned());
            match ctx.eval_with_options::<Coerced<String>, _>(script, options) {
                Ok(_) => Ok(()),
                Err(error) => Err(js_error_message(&ctx, error)),
            }
        });
        let context = Some(context);
        let mut init_error = init_result.err();
        if let Some(error) = init_error.take() {
            if !ctx_has_init_emitted(context.as_ref(), &info_json) {
                let message = error.chars().take(1024).collect::<String>();
                queue.push(
                    generation,
                    json!({ "type": "init", "status": false, "message": message }),
                );
            }
        }
        self.runtime = Some(runtime);
        self.context = context;
        self.exited = false;
        Ok("{}".to_owned())
    }

    fn request(&mut self, value: &Value) -> Result<String, String> {
        let Some(context) = self.context.as_ref() else {
            return Err("自定义源未运行".to_owned());
        };
        let request_key = value
            .get("requestKey")
            .and_then(Value::as_str)
            .unwrap_or("");
        let data = value.get("data").cloned().unwrap_or_else(|| json!({}));
        let generation = self.generation;
        let queue = Arc::clone(&self.queue);
        let request_key_owned = request_key.to_owned();
        context.with(|ctx| {
            if let Err(error) = handle_request_in_js(&ctx, &request_key_owned, &data, &queue, generation) {
                queue.push(
                    generation,
                    json!({ "type": "response", "requestKey": request_key_owned, "status": false, "message": error }),
                );
            }
        });
        // 推进微任务队列（Promise then 回调）。
        let _ = self.drain_jobs();
        Ok("{}".to_owned())
    }

    fn poll(&mut self) -> Result<String, String> {
        // 先把后台线程完成的 HTTP 结果回投给 QuickJS，再推进微任务。
        self.deliver_http_results();
        let _ = self.drain_jobs();
        let mut events: Vec<Value> = Vec::new();
        if let Ok(mut entries) = self.queue.entries.lock() {
            events.reserve(entries.len());
            for (generation, value) in entries.drain(..) {
                if generation == self.generation {
                    events.push(value);
                }
            }
        }
        Ok(json!({ "events": events }).to_string())
    }

    /// 把后台线程已完成的 `lx.request` 结果回投给 QuickJS（调用 JS 侧
    /// `__lx_http_deliver(id, resultJson)`）。旧 generation 的结果直接丢弃。
    fn deliver_http_results(&mut self) {
        let results: Vec<(u64, String)> = {
            let mut out = Vec::new();
            if let Ok(mut queue) = self.http.results.lock() {
                out.reserve(queue.len());
                for (generation, id, result) in queue.drain(..) {
                    if generation == self.generation {
                        out.push((id, result));
                    }
                }
            }
            out
        };
        if results.is_empty() {
            return;
        }
        let Some(context) = self.context.as_ref() else {
            return;
        };
        context.with(|ctx| {
            for (id, result) in results {
                let literal = serde_json::to_string(&result).unwrap_or_else(|_| "\"\"".to_owned());
                let script = format!(
                    "if (typeof globalThis.__lx_http_deliver === 'function') globalThis.__lx_http_deliver({id}, {literal});"
                );
                let _ = ctx.eval::<(), _>(script);
            }
        });
    }

    /// 在 QuickJS 上下文中推进待办微任务（Promise then / queueMicrotask）与到期定时器。
    fn drain_jobs(&mut self) -> Result<(), String> {
        let Some(context) = self.context.as_ref() else {
            return Ok(());
        };
        context.with(|ctx| {
            // 跑一次定时器/初始化兜底，再推微任务（与 Node 事件循环同序）。
            let _ = ctx.eval::<(), _>(
                "if (typeof globalThis.__lx_init_check === 'function') globalThis.__lx_init_check();",
            );
            let _ = ctx.drain_jobs();
        });
        Ok(())
    }
}

impl Default for UserApiHost {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for UserApiHost {
    fn drop(&mut self) {
        self.stop_current();
    }
}

/// 判断脚本是否已经调用过 `lx.send('inited')`（通过 JS 侧状态标记）。
fn ctx_has_init_emitted(context: Option<&Context>, _info_json: &str) -> bool {
    let Some(context) = context else {
        return false;
    };
    context.with(|ctx| {
        ctx.eval::<bool, _>(
            "(typeof globalThis.__lxInitEmitted === 'boolean') ? globalThis.__lxInitEmitted : false",
        )
        .unwrap_or(false)
    })
}

/// 把 rquickjs 错误转成脚本可读的消息。
fn js_error_message(ctx: &Ctx<'_>, error: rquickjs::Error) -> String {
    match error {
        rquickjs::Error::Exception => {
            let value = ctx.catch();
            if let Some(exception) = value.as_exception() {
                if let Some(message) = exception.message() {
                    return message;
                }
            }
            value
                .get::<Coerced<String>>()
                .map(|coerced| coerced.0)
                .unwrap_or_else(|_| "unknown error".to_owned())
        }
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------------------
// 沙箱：最小 window / document / process / 定时器桩
// ---------------------------------------------------------------------------
const SANDBOX_SCRIPT: &str = r#"
(function () {
  var noop = function () {};
  function elementStub() {
    return {
      style: {},
      setAttribute: noop,
      getAttribute: function () { return null; },
      removeAttribute: noop,
      appendChild: noop,
      removeChild: noop,
      addEventListener: noop,
      removeEventListener: noop,
      dispatchEvent: noop,
    };
  }
  var documentStub = {
    createElement: elementStub,
    createElementNS: elementStub,
    createTextNode: function () { return {}; },
    getElementById: function () { return null; },
    querySelector: function () { return null; },
    querySelectorAll: function () { return []; },
    addEventListener: noop,
    removeEventListener: noop,
    body: elementStub(),
    head: elementStub(),
    documentElement: elementStub(),
    cookie: "",
    readyState: "complete",
    title: "User api",
    URL: "app://lx-user-api/",
  };
  var processStub = {
    env: {},
    platform: "linux",
    arch: "x64",
    versions: { node: "24.0.0", electron: "43.0.0" },
    argv: [],
    cwd: function () { return "/"; },
    nextTick: function (fn) {
      var args = Array.prototype.slice.call(arguments, 1);
      Promise.resolve().then(function () { fn.apply(null, args); });
    },
    on: noop,
    off: noop,
    once: noop,
    removeListener: noop,
    hrtime: function (prev) {
      var now = Date.now();
      var ms = now - (prev ? prev[0] * 1000 + prev[1] / 1e6 : now);
      return [Math.floor(ms / 1000), Math.floor((ms % 1000) * 1e6)];
    },
  };
  var UA = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
  var g = globalThis;
  g.window = g;
  g.self = g;
  g.global = g;
  function __lx_log(level, args) {
    var parts = [];
    for (var i = 0; i < args.length; i++) {
      var a = args[i];
      if (typeof a === "string") parts.push(a);
      else if (a instanceof Error) parts.push(a.stack || a.message || String(a));
      else if (a && typeof a === "object") {
        try { parts.push(JSON.stringify(a)); } catch (e) { parts.push(String(a)); }
      } else parts.push(String(a));
    }
    __lx_console(level, parts.join(" "));
  }
  g.console = {
    log: function () { __lx_log("log", arguments); }, info: function () { __lx_log("info", arguments); },
    warn: function () { __lx_log("warn", arguments); }, error: function () { __lx_log("error", arguments); },
    debug: function () { __lx_log("log", arguments); }, trace: function () { __lx_log("log", arguments); },
    dir: function () { __lx_log("log", arguments); }, table: function () { __lx_log("log", arguments); },
  };
  g.document = documentStub;
  g.process = processStub;
  g.navigator = {
    userAgent: UA,
    language: "zh-CN",
    languages: ["zh-CN", "zh"],
    platform: "Linux x86_64",
    onLine: true,
  };
  g.location = {
    href: "app://lx-user-api/",
    origin: "app://lx-user-api",
    protocol: "app:",
    host: "lx-user-api",
    hostname: "lx-user-api",
    port: "",
    pathname: "/",
    search: "",
    hash: "",
  };
  g.TextEncoder = function () { this.encode = function (s) { return g.__lx_utf8_encode(String(s)); }; };
  g.TextDecoder = function () { this.decode = function (b) { return g.__lx_utf8_decode(b); }; };
  g.atob = function (value) { return __lx_base64_decode(String(value)); };
  g.btoa = function (value) { return __lx_base64_encode(String(value)); };
  g.module = { exports: {} };
  g.exports = g.module.exports;
  g.require = function (name) {
    throw new Error("require is not available in user api: " + String(name));
  };
  // 简易定时器：由宿主 tick 驱动（见 __lx_tick_timers）。
  g.__lxTimers = [];
  g.__lxTimerSeq = 1;
  g.setTimeout = function (fn, delay) {
    var args = Array.prototype.slice.call(arguments, 2);
    var id = g.__lxTimerSeq++;
    g.__lxTimers.push({ id: id, fn: fn, args: args, at: Date.now() + (Number(delay) || 0), interval: 0 });
    return id;
  };
  g.clearTimeout = function (id) {
    g.__lxTimers = g.__lxTimers.filter(function (t) { return t.id !== id; });
  };
  g.setInterval = function (fn, delay) {
    var args = Array.prototype.slice.call(arguments, 2);
    var id = g.__lxTimerSeq++;
    g.__lxTimers.push({ id: id, fn: fn, args: args, at: Date.now() + (Number(delay) || 0), interval: Number(delay) || 0 });
    return id;
  };
  g.clearInterval = g.clearTimeout;
  g.setImmediate = function (fn) {
    var args = Array.prototype.slice.call(arguments, 1);
    Promise.resolve().then(function () { fn.apply(null, args); });
  };
  g.clearImmediate = noop;
  g.queueMicrotask = function (fn) { Promise.resolve().then(fn); };
  g.__lx_tick_timers = function () {
    var now = Date.now();
    var due = [];
    var rest = [];
    for (var i = 0; i < g.__lxTimers.length; i++) {
      var t = g.__lxTimers[i];
      if (t.at <= now) due.push(t);
      else rest.push(t);
    }
    g.__lxTimers = rest;
    for (var j = 0; j < due.length; j++) {
      var timer = due[j];
      try { timer.fn.apply(null, timer.args); } catch (e) { console.error('timer error: ' + (e && (e.message || String(e))) + ' | ' + (e && e.stack)); }
      if (timer.interval > 0) {
        timer.at = now + timer.interval;
        g.__lxTimers.push(timer);
      }
    }
  };
})();
"#;

/// 初始化最小沙箱全局（document/process/console/定时器等）。
fn setup_sandbox(ctx: &Ctx<'_>) -> Result<(), String> {
    ctx.eval::<(), _>(SANDBOX_SCRIPT.to_owned())
        .map_err(|error| format!("初始化自定义源沙箱失败：{}", js_error_message(ctx, error)))
}

/// 安装 `window.lx` 的静态字段（`utils.crypto/zlib/buffer` 由 JS 侧 helper 接管）。
fn install_lx(
    ctx: &Ctx<'_>,
    info: &Value,
    script: &str,
    queue: &Arc<Queue>,
    generation: u64,
) -> Result<(), String> {
    let globals = ctx.globals();
    let lx = Object::new(ctx.clone()).map_err(|error| error.to_string())?;
    let utils = Object::new(ctx.clone()).map_err(|error| error.to_string())?;
    utils
        .set(
            "crypto",
            Object::new(ctx.clone()).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    utils
        .set("zlib", Object::new(ctx.clone()).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    utils
        .set(
            "buffer",
            Object::new(ctx.clone()).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    lx.set("utils", utils).map_err(|error| error.to_string())?;
    let events = json!({ "request": "request", "inited": "inited", "updateAlert": "updateAlert" });
    let events_obj = ctx
        .json_parse(events.to_string())
        .map_err(|error| error.to_string())?;
    lx.set("EVENT_NAMES", events_obj)
        .map_err(|error| error.to_string())?;
    lx.set("version", "2.0.0")
        .map_err(|error| error.to_string())?;
    lx.set("env", "desktop")
        .map_err(|error| error.to_string())?;
    let info_obj = ctx
        .json_parse(info.to_string())
        .map_err(|error| error.to_string())?;
    lx.set("currentScriptInfo", info_obj)
        .map_err(|error| error.to_string())?;
    lx.set("__scriptText", script)
        .map_err(|error| error.to_string())?;

    // emit：脚本把协议事件 JSON 字符串交给宿主队列。
    let emit_queue = Arc::clone(queue);
    let emit_generation = generation;
    lx.set(
        "__emit",
        Function::new(ctx.clone(), move |payload: Coerced<String>| {
            if let Ok(value) = serde_json::from_str::<Value>(&payload.0) {
                emit_queue.push(emit_generation, value);
            }
        }),
    )
    .map_err(|error| error.to_string())?;

    globals.set("lx", lx).map_err(|error| error.to_string())?;
    ctx.eval::<(), _>(SAFE_HELPER_SCRIPT.to_owned())
        .map_err(|error| format!("安装 lx helper 失败：{}", js_error_message(ctx, error)))?;
    Ok(())
}

/// 安装 Rust 原生函数（`__lx_*`）。
///
/// 接口统一用字符串传参（UTF-8 文本或 hex），由 JS 侧 helper 负责字节 ↔ 字符串：
/// - `__lx_md5(text) -> hex`
/// - `__lx_random_bytes(hexLen) -> hex`
/// - `__lx_aes_encrypt(inputHex, mode, keyHex, ivHex) -> hex`
/// - `__lx_zlib_inflate(dataHex) -> resultHex`
/// - `__lx_zlib_deflate(dataHex) -> hex`
/// - `__lx_http_async(requestJson) -> requestId`（后台线程执行，结果经 `poll` 回投）
fn install_native_helpers(
    ctx: &Ctx<'_>,
    http: &Arc<HttpState>,
    generation: u64,
) -> Result<(), String> {
    let globals = ctx.globals();
    let err = |error: rquickjs::Error| format!("注册原生函数失败：{error}");

    globals
        .set(
            "__lx_console",
            Function::new(
                ctx.clone(),
                |level: Coerced<String>, args: Coerced<String>| {
                    if user_api_trace_enabled() {
                        eprintln!("[lx-user-api][{}] {}", level.0, args.0);
                    }
                },
            ),
        )
        .map_err(err)?;
    globals
        .set(
            "__lx_md5",
            Function::new(ctx.clone(), |text: Coerced<String>| -> String {
                md5_hex(&text.0)
            }),
        )
        .map_err(err)?;
    globals
        .set(
            "__lx_random_bytes",
            Function::new(ctx.clone(), |len: Coerced<f64>| -> String {
                let count = len.0.clamp(0.0, 65536.0) as usize;
                hex_of(&random_bytes(count))
            }),
        )
        .map_err(err)?;
    globals
        .set(
            "__lx_aes_encrypt",
            Function::new(
                ctx.clone(),
                |input_hex: Coerced<String>,
                 mode: Coerced<String>,
                 key_hex: Coerced<String>,
                 iv_hex: Coerced<String>|
                 -> String {
                    match hex_decode(&input_hex.0)
                        .and_then(|input| hex_decode(&key_hex.0).map(|key| (input, key)))
                        .and_then(|(input, key)| hex_decode(&iv_hex.0).map(|iv| (input, key, iv)))
                        .and_then(|(input, key, iv)| aes_cbc_encrypt(&input, &mode.0, &key, &iv))
                    {
                        Ok(bytes) => hex_of(&bytes),
                        Err(error) => format!("ERR:{error}"),
                    }
                },
            ),
        )
        .map_err(err)?;
    globals
        .set(
            "__lx_zlib_inflate",
            Function::new(ctx.clone(), |data_hex: Coerced<String>| -> String {
                match hex_decode(&data_hex.0).and_then(|bytes| inflate_bytes(&bytes)) {
                    Ok(bytes) => hex_of(&bytes),
                    Err(error) => format!("ERR:{error}"),
                }
            }),
        )
        .map_err(err)?;
    globals
        .set(
            "__lx_zlib_deflate",
            Function::new(ctx.clone(), |data_hex: Coerced<String>| -> String {
                match hex_decode(&data_hex.0).and_then(|bytes| deflate_bytes(&bytes)) {
                    Ok(bytes) => hex_of(&bytes),
                    Err(error) => format!("ERR:{error}"),
                }
            }),
        )
        .map_err(err)?;
    let http_submit = Arc::clone(http);
    globals
        .set(
            "__lx_http_async",
            Function::new(ctx.clone(), move |payload: Coerced<String>| -> f64 {
                http_submit.submit(generation, payload.0) as f64
            }),
        )
        .map_err(err)?;
    Ok(())
}

const SAFE_HELPER_SCRIPT: &str = r#"
(function () {
  var g = globalThis;

  // ---- 最小 Buffer 实现（Uint8Array 子集，满足 lx.utils.buffer / toString 用法）----
  function LxBuffer() {}
  LxBuffer.prototype = Object.create(Uint8Array.prototype);
  LxBuffer.prototype.toString = function (encoding) {
    var enc = String(encoding || "utf8").toLowerCase();
    var bytes = Array.prototype.slice.call(this);
    if (enc === "hex") {
      var hex = "";
      for (var i = 0; i < bytes.length; i++) {
        hex += (bytes[i] < 16 ? "0" : "") + bytes[i].toString(16);
      }
      return hex;
    }
    if (enc === "base64") return g.__lx_base64_encode(bytes);
    if (enc === "binary" || enc === "latin1") {
      var out = "";
      for (var j = 0; j < bytes.length; j++) out += String.fromCharCode(bytes[j]);
      return out;
    }
    return g.__lx_utf8_decode(bytes);
  };
  function makeBuffer(bytesLike) {
    var arr = bytesLike instanceof Uint8Array ? bytesLike : new Uint8Array(bytesLike || []);
    Object.setPrototypeOf(arr, LxBuffer.prototype);
    return arr;
  }
  function fromValue(value) {
    if (value instanceof Uint8Array) return makeBuffer(value);
    if (typeof value === "string") return makeBuffer(g.__lx_utf8_encode(value));
    if (value instanceof ArrayBuffer) return makeBuffer(new Uint8Array(value));
    if (Array.isArray(value)) return makeBuffer(new Uint8Array(value));
    return makeBuffer(g.__lx_utf8_encode(String(value)));
  }
  g.Buffer = LxBuffer;
  g.Buffer.isBuffer = function (value) { return value instanceof LxBuffer; };
  g.Buffer.from = function (value, encoding) {
    if (typeof value === "string" && encoding) {
      var enc = String(encoding).toLowerCase();
      if (enc === "hex") {
        var bytes = [];
        for (var i = 0; i + 1 < value.length; i += 2) bytes.push(parseInt(value.substr(i, 2), 16));
        return makeBuffer(new Uint8Array(bytes));
      }
      if (enc === "base64") return makeBuffer(g.__lx_base64_decode(value));
      if (enc === "binary" || enc === "latin1") {
        var raw = [];
        for (var j = 0; j < value.length; j++) raw.push(value.charCodeAt(j) & 0xff);
        return makeBuffer(new Uint8Array(raw));
      }
    }
    if (value instanceof ArrayBuffer) return makeBuffer(new Uint8Array(value));
    if (value instanceof Uint8Array) return makeBuffer(value);
    if (Array.isArray(value)) return makeBuffer(new Uint8Array(value));
    if (typeof value === "number") return makeBuffer(new Uint8Array(value));
    return makeBuffer(g.__lx_utf8_encode(String(value)));
  };
  g.Buffer.alloc = function (size) { return makeBuffer(new Uint8Array(size)); };
  g.Buffer.concat = function (list) {
    var total = 0;
    for (var i = 0; i < list.length; i++) total += list[i].length;
    var out = new Uint8Array(total);
    var offset = 0;
    for (var j = 0; j < list.length; j++) {
      out.set(list[j], offset);
      offset += list[j].length;
    }
    return makeBuffer(out);
  };

  g.__lxInitEmitted = false;
  g.__lxInitedCalled = false;
  g.__lxShowedUpdateAlert = false;
  g.__lxRequestHandler = null;
  g.__lxInitDeadline = Date.now() + 10000;
  g.__lx_init_check = function () {
    g.__lx_tick_timers();
    if (!g.__lxInitEmitted && Date.now() > g.__lxInitDeadline) {
      g.__lxInitEmitted = true;
      g.lx.__emit(JSON.stringify({ type: "init", status: false, message: "自定义源脚本未调用 lx.send('inited', ...)" }));
    }
  };

  // lx.utils.buffer：Buffer 对象工厂
  if (g.lx && g.lx.utils) {
    g.lx.utils.buffer = {
      from: function (value, encoding) { return g.Buffer.from(value, encoding); },
      bufToString: function (buf, encoding) {
        var target = buf instanceof Uint8Array ? makeBuffer(buf) : g.Buffer.from(buf, "binary");
        return target.toString(encoding || "utf8");
      },
    };
  }

  // 把 {ok, value} 的 Rust 返回解成 JS 值/错误
  function unwrap(result) {
    if (typeof result === "string" && result.indexOf("ERR:") === 0) {
      throw new Error(result.slice(4));
    }
    return result;
  }

  function toHex(value) {
    if (typeof value === "string") return bytesToHex(g.__lx_utf8_encode(value));
    if (value instanceof Uint8Array) return bytesToHex(Array.prototype.slice.call(value));
    if (typeof value === "number") return String(value);
    return bytesToHex(g.__lx_utf8_encode(String(value == null ? "" : value)));
  }
  function toBytes(value) {
    if (value instanceof Uint8Array) return Array.prototype.slice.call(value);
    if (typeof value === "string") return Array.prototype.slice.call(g.__lx_utf8_encode(value));
    return [];
  }
  function bytesToHex(bytes) {
    var hex = "";
    for (var i = 0; i < bytes.length; i++) {
      hex += (bytes[i] < 16 ? "0" : "") + bytes[i].toString(16);
    }
    return hex;
  }
  function hexToBytes(hex) {
    var out = [];
    var text = String(hex || "");
    for (var i = 0; i + 1 < text.length; i += 2) out.push(parseInt(text.substr(i, 2), 16));
    return out;
  }

  if (g.lx && g.lx.utils && g.lx.utils.crypto) {
    g.lx.utils.crypto.md5 = function (input) {
      return g.__lx_md5(String(input));
    };
    g.lx.utils.crypto.randomBytes = function (size) {
      return g.Buffer.from(g.__lx_random_bytes(Number(size) || 0), "hex");
    };
    g.lx.utils.crypto.aesEncrypt = function (input, mode, key, iv) {
      var result = g.__lx_aes_encrypt(toHex(input), String(mode), toHex(key), toHex(iv));
      if (typeof result === "string" && result.indexOf("ERR:") === 0) throw new Error(result.slice(4));
      return g.Buffer.from(result, "hex");
    };
    g.lx.utils.crypto.rsaEncrypt = function () {
      throw new Error("rsaEncrypt 尚未实现");
    };
  }

  if (g.lx && g.lx.utils && g.lx.utils.zlib) {
    g.lx.utils.zlib.inflate = function (buf) {
      return Promise.resolve().then(function () {
        var result = g.__lx_zlib_inflate(toHex(buf));
        if (typeof result === "string" && result.indexOf("ERR:") === 0) throw new Error(result.slice(4));
        return g.Buffer.from(result, "hex");
      });
    };
    g.lx.utils.zlib.deflate = function (buf) {
      return Promise.resolve().then(function () {
        var result = g.__lx_zlib_deflate(toHex(buf));
        if (typeof result === "string" && result.indexOf("ERR:") === 0) throw new Error(result.slice(4));
        return g.Buffer.from(result, "hex");
      });
    };
  }

  // lx.send / lx.on / lx.request
  if (g.lx) {
    g.lx.send = function (eventName, data) {
      return new Promise(function (resolve, reject) {
        if (eventName === "inited") {
          if (g.__lxInitedCalled) { reject(new Error("Script is inited")); return; }
          g.__lxInitedCalled = true;
          try {
            var sources = g.__lxHandleInitData(data || {});
            g.__lxInitEmitted = true;
            g.lx.__emit(JSON.stringify({ type: "init", status: true, sources: sources }));
          } catch (e) {
            g.__lxInitEmitted = true;
            g.lx.__emit(JSON.stringify({ type: "init", status: false, message: String((e && e.message) || e).slice(0, 1024) }));
          }
          resolve();
          return;
        }
        if (eventName === "updateAlert") {
          if (g.__lxShowedUpdateAlert) { reject(new Error("The update alert can only be called once.")); return; }
          g.__lxShowedUpdateAlert = true;
          if (!data || typeof data !== "object") { reject(new Error("parameter format error.")); return; }
          if (!data.log || typeof data.log !== "string") { reject(new Error("log is required.")); return; }
          var text = data.log.length > 1024 ? data.log.slice(0, 1024) + "..." : data.log;
          var updateUrl = undefined;
          if (typeof data.updateUrl === "string" && /^https?:\/\//.test(data.updateUrl)) {
            updateUrl = data.updateUrl.length > 1024 ? data.updateUrl.slice(0, 1024) : data.updateUrl;
          }
          g.lx.__emit(JSON.stringify({ type: "updateAlert", log: text, updateUrl: updateUrl }));
          resolve();
          return;
        }
        reject(new Error("The event is not supported: " + String(eventName)));
      });
    };
    g.lx.on = function (eventName, handler) {
      if (eventName === "request") {
        g.__lxRequestHandler = handler;
        return Promise.resolve();
      }
      return Promise.reject(new Error("The event is not supported: " + String(eventName)));
    };
    // 异步 `lx.request`：提交到宿主后台线程池（`__lx_http_async`），立即返回；
    // 结果由主循环 `poll` 经 `__lx_http_deliver(id, result)` 回投，避免阻塞 UI 主线程。
    // 返回一个 abort 函数（对齐 Electron 版 preload 的返回值形状）。
    g.__lxHttpPending = {};
    g.lx.request = function (url, options, callback) {
      if (typeof options === "function") { callback = options; options = {}; }
      options = options || {};
      var id = g.__lx_http_async(JSON.stringify({
        url: String(url),
        method: options.method || "GET",
        headers: options.headers || {},
        body: typeof options.body === "string" ? options.body : (options.body == null ? "" : JSON.stringify(options.body)),
        timeoutMs: options.timeout || options.response_timeout || 15000,
      }));
      var key = String(id);
      g.__lxHttpPending[key] = callback;
      return function () { delete g.__lxHttpPending[key]; };
    };
    g.__lx_http_deliver = function (id, result) {
      var key = String(id);
      var callback = g.__lxHttpPending[key];
      delete g.__lxHttpPending[key];
      if (typeof callback !== "function") return;
      var done = function (err, res, body) {
        callback.call(g.lx, err || null, res || null, body === undefined ? null : body);
      };
      var parsed;
      try { parsed = JSON.parse(result); } catch (e) { done(new Error("HTTP 响应解析失败"), null, null); return; }
      if (parsed && parsed.error) { done(new Error(parsed.error), null, null); return; }
      var status = parsed.status || 0;
      var resp = { statusCode: status, statusMessage: "", headers: parsed.headers || {}, body: parsed.body };
      var text = parsed.body == null ? "" : String(parsed.body);
      var bodyValue = text;
      try { bodyValue = JSON.parse(text); } catch (e) {}
      resp.body = bodyValue;
      done(null, resp, bodyValue);
    };
  }

  g.__lxHandleInitData = function (data) {
    var allSources = ["kw", "kg", "tx", "wy", "mg", "local"];
    var disabled = { tx: true };
    var supportQualitys = {
      kw: ["128k", "320k", "flac", "flac24bit"],
      kg: ["128k", "320k", "flac", "flac24bit"],
      tx: ["128k", "320k", "flac", "flac24bit"],
      wy: ["128k", "320k", "flac", "flac24bit"],
      mg: ["128k", "320k", "flac", "flac24bit"],
      local: [],
    };
    var supportActions = {
      kw: ["musicUrl"], kg: ["musicUrl"], tx: ["musicUrl"],
      wy: ["musicUrl"], mg: ["musicUrl"], xm: ["musicUrl"],
      local: ["musicUrl", "lyric", "pic"],
    };
    var sources = data.sources || {};
    var out = {};
    for (var i = 0; i < allSources.length; i++) {
      var source = allSources[i];
      if (disabled[source]) continue;
      var userSource = sources[source];
      if (!userSource || userSource.type !== "music") continue;
      var uActions = Array.isArray(userSource.actions) ? userSource.actions : [];
      var uQualitys = Array.isArray(userSource.qualitys) ? userSource.qualitys : [];
      out[source] = {
        type: "music",
        actions: supportActions[source].filter(function (a) { return uActions.indexOf(a) >= 0; }),
        qualitys: supportQualitys[source].filter(function (q) { return uQualitys.indexOf(q) >= 0; }),
      };
    }
    return out;
  };

  // 请求处理：调用处理器并按 action 校验结果。
  g.__lx_handle_request = function (key, source, action, data) {
    var info = data && data.info;
    if (!g.__lxRequestHandler) {
      g.lx.__emit(JSON.stringify({ type: "response", requestKey: key, status: false, message: "Request event is not defined" }));
      return;
    }
    if (source === "tx") {
      g.lx.__emit(JSON.stringify({ type: "response", requestKey: key, status: false, message: "QQ 音源不可用，已移除" }));
      return;
    }
    var fail = function (err) {
      g.lx.__emit(JSON.stringify({ type: "response", requestKey: key, status: false, message: String((err && err.message) || err).slice(0, 1024) }));
    };
    var emitOk = function (result) {
      g.lx.__emit(JSON.stringify({ type: "response", requestKey: key, status: true, result: result }));
    };
    try {
      Promise.resolve(g.__lxRequestHandler.call(g, { source: source, action: action, info: info })).then(function (response) {
        try {
          var result;
          if (action === "musicUrl") {
            if (typeof response !== "string" || response.length > 2048 || !/^https?:/.test(response)) throw new Error("failed");
            result = { source: source, action: action, data: { type: info && info.type, url: response } };
          } else if (action === "lyric") {
            if (typeof response !== "object" || response === null || typeof response.lyric !== "string" || response.lyric.length > 51200) throw new Error("failed");
            result = { source: source, action: action, data: {
              lyric: response.lyric,
              tlyric: typeof response.tlyric === "string" && response.tlyric.length < 5120 ? response.tlyric : null,
              rlyric: typeof response.rlyric === "string" && response.rlyric.length < 5120 ? response.rlyric : null,
              lxlyric: typeof response.lxlyric === "string" && response.lxlyric.length < 8192 ? response.lxlyric : null,
            }};
          } else if (action === "pic") {
            if (typeof response !== "string" || response.length > 2048 || !/^https?:/.test(response)) throw new Error("failed");
            result = { source: source, action: action, data: response };
          } else {
            throw new Error("failed");
          }
          emitOk(result);
        } catch (err) {
          fail(err);
        }
      }, function (err) { fail(err); });
    } catch (err) {
      fail(err);
    }
  };

  // base64 / utf8 辅助（纯 JS 实现，不依赖运行环境的 TextEncoder）
  g.__lx_utf8_encode = function (text) {
    var str = String(text);
    var out = [];
    for (var i = 0; i < str.length; i++) {
      var code = str.charCodeAt(i);
      if (code < 0x80) out.push(code);
      else if (code < 0x800) {
        out.push(0xc0 | (code >> 6), 0x80 | (code & 0x3f));
      } else if (code >= 0xd800 && code <= 0xdbff && i + 1 < str.length) {
        var next = str.charCodeAt(++i);
        var cp = 0x10000 + ((code - 0xd800) << 10) + (next - 0xdc00);
        out.push(0xf0 | (cp >> 18), 0x80 | ((cp >> 12) & 0x3f), 0x80 | ((cp >> 6) & 0x3f), 0x80 | (cp & 0x3f));
      } else {
        out.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 0x3f), 0x80 | (code & 0x3f));
      }
    }
    return new Uint8Array(out);
  };
  g.__lx_utf8_decode = function (bytes) {
    var arr = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
    var out = "";
    var i = 0;
    while (i < arr.length) {
      var b0 = arr[i++];
      if (b0 < 0x80) out += String.fromCharCode(b0);
      else if ((b0 & 0xe0) === 0xc0 && i < arr.length) out += String.fromCharCode(((b0 & 0x1f) << 6) | (arr[i++] & 0x3f));
      else if ((b0 & 0xf0) === 0xe0 && i + 1 < arr.length) out += String.fromCharCode(((b0 & 0x0f) << 12) | ((arr[i++] & 0x3f) << 6) | (arr[i++] & 0x3f));
      else if ((b0 & 0xf8) === 0xf0 && i + 2 < arr.length) {
        var cp = ((b0 & 0x07) << 18) | ((arr[i++] & 0x3f) << 12) | ((arr[i++] & 0x3f) << 6) | (arr[i++] & 0x3f);
        cp -= 0x10000;
        out += String.fromCharCode(0xd800 + (cp >> 10), 0xdc00 + (cp & 0x3ff));
      }
    }
    return out;
  };
  g.__lx_base64_encode = function (bytes) {
    var table = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    var out = "";
    for (var i = 0; i < bytes.length; i += 3) {
      var b0 = bytes[i], b1 = i + 1 < bytes.length ? bytes[i + 1] : 0, b2 = i + 2 < bytes.length ? bytes[i + 2] : 0;
      out += table[b0 >> 2];
      out += table[((b0 & 3) << 4) | (b1 >> 4)];
      out += i + 1 < bytes.length ? table[((b1 & 15) << 2) | (b2 >> 6)] : "=";
      out += i + 2 < bytes.length ? table[b2 & 63] : "=";
    }
    return out;
  };
  g.__lx_base64_decode = function (text) {
    var table = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    var out = [];
    var buffer = 0, bits = 0;
    for (var i = 0; i < text.length; i++) {
      var c = text.charAt(i);
      if (c === "=") break;
      var index = table.indexOf(c);
      if (index < 0) continue;
      buffer = (buffer << 6) | index;
      bits += 6;
      if (bits >= 8) {
        bits -= 8;
        out.push((buffer >> bits) & 0xff);
      }
    }
    return new Uint8Array(out);
  };
})();
"#;

/// 处理一条 `request` 命令：调用脚本注册的处理函数并收集其 Promise 结果。
fn handle_request_in_js(
    ctx: &Ctx<'_>,
    request_key: &str,
    data: &Value,
    queue: &Arc<Queue>,
    generation: u64,
) -> Result<(), String> {
    let _ = queue;
    let _ = generation;
    let source = data.get("source").and_then(Value::as_str).unwrap_or("");
    let action = data.get("action").and_then(Value::as_str).unwrap_or("");
    let key_json = serde_json::to_string(request_key).map_err(|error| error.to_string())?;
    let source_json = serde_json::to_string(source).map_err(|error| error.to_string())?;
    let action_json = serde_json::to_string(action).map_err(|error| error.to_string())?;
    let data_json = data.to_string();
    // 在 JS 侧处理响应（用独立脚本避免花括号转义）：先调用处理器，再按 action 校验。
    let script = format!(
        "globalThis.__lx_handle_request({key_json}, {source_json}, {action_json}, {data_json});"
    );
    ctx.eval::<(), _>(script)
        .map_err(|error| js_error_message(ctx, error))
}

// crypto / zlib 薄封装（实现见 `crate::hosts::crypto` / `crate::infra::codec`）

use crate::infra::codec::{hex_decode, hex_of, md5_hex, random_bytes};
use crate::hosts::crypto::{aes_encrypt as aes_cbc_encrypt, deflate_bytes, inflate_bytes};

pub(crate) fn find_node() -> Option<PathBuf> {
    for candidate in [
        "/run/current-system/sw/bin/node",
        "/usr/bin/node",
        "/usr/local/bin/node",
    ] {
        if Path::new(candidate).is_file() {
            return Some(PathBuf::from(candidate));
        }
    }
    match Command::new("node")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(status) if status.success() => Some(PathBuf::from("node")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::{Duration, Instant};

    fn wait_event(host: &mut UserApiHost, want: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut all = Vec::new();
        while Instant::now() < deadline {
            let raw = host.handle(r#"{"cmd":"poll"}"#).expect("poll");
            let value: Value = serde_json::from_str(&raw).expect("poll json");
            if let Some(events) = value["events"].as_array() {
                for event in events {
                    if event["type"] == want {
                        return event.clone();
                    }
                    all.push(event.clone());
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("未等到事件 {want}，已收到：{all:?}");
    }

    #[test]
    fn bridge_inits_and_answers_music_url_request() {
        let script = r#"
const lx = globalThis.lx;
lx.on('request', function (req) {
  if (req.action === 'musicUrl') {
    return new Promise(function (resolve) {
      setTimeout(function () {
        var aes = lx.utils.crypto.aesEncrypt(
          lx.utils.buffer.from('hello'),
          'aes-128-cbc',
          lx.utils.buffer.from('0CoJUm6Qyw8W8jud'),
          lx.utils.buffer.from('0102030405060708')
        ).toString('hex');
        lx.utils.zlib.deflate(lx.utils.buffer.from('hello')).then(function (deflated) {
          return lx.utils.zlib.inflate(deflated);
        }).then(function (inflated) {
          resolve(
            'https://example.com/' + req.info.musicInfo.id + '.mp3' +
            '?md5=' + lx.utils.crypto.md5('abc') +
            '&b64=' + lx.utils.buffer.from('hello').toString('base64') +
            '&aes=' + aes +
            '&z=' + inflated.toString()
          );
        }).catch(function (err) {
          resolve('https://example.com/fail?' + (err && err.message));
        });
      }, 10);
    });
  }
  return Promise.reject(new Error('unsupported action'));
});
lx.send('inited', {
  sources: {
    kw: { type: 'music', actions: ['musicUrl'], qualitys: ['128k', '320k'] }
  }
});
"#;
        let mut host = UserApiHost::new();
        host.handle(
            &json!({
                "cmd": "load",
                "info": { "id": "user_api_test", "name": "测试源" },
                "script": script,
            })
            .to_string(),
        )
        .expect("load");
        let init = wait_event(&mut host, "init");
        assert_eq!(init["status"], true, "{init}");
        let sources = &init["sources"];
        assert_eq!(sources["kw"]["type"], "music");
        assert_eq!(sources["kw"]["actions"][0], "musicUrl");
        assert_eq!(sources["kw"]["qualitys"], json!(["128k", "320k"]));

        host.handle(
            &json!({
                "cmd": "request",
                "requestKey": "request__1",
                "data": {
                    "source": "kw",
                    "action": "musicUrl",
                    "info": { "type": "128k", "musicInfo": { "id": "song1" } }
                }
            })
            .to_string(),
        )
        .expect("request");
        let response = wait_event(&mut host, "response");
        assert_eq!(response["requestKey"], "request__1", "{response}");
        assert_eq!(response["status"], true, "{response}");
        assert_eq!(
            response["result"]["data"]["url"],
            "https://example.com/song1.mp3?md5=900150983cd24fb0d6963f7d28e17f72&b64=aGVsbG8=&aes=f89f50def2f32c616eaa5585421dd3dc&z=hello"
        );
        assert_eq!(response["result"]["data"]["type"], "128k");
    }

    #[test]
    fn builtin_source_initializes_and_declares_kw() {
        let mut host = UserApiHost::new();
        host.handle(
            &json!({
                "cmd": "load",
                "info": { "id": "user_api_builtin", "name": "豆包" },
                "script": include_str!("../../assets/builtin_source.js"),
            })
            .to_string(),
        )
        .expect("load builtin source");
        let init = wait_event(&mut host, "init");
        assert_eq!(init["status"], true, "{init}");
        assert_eq!(init["sources"]["kw"]["type"], "music");
        assert_eq!(init["sources"]["kw"]["actions"][0], "musicUrl");
        assert!(init["sources"]["kw"]["qualitys"].is_array());
        assert!(
            init["sources"].get("tx").is_none(),
            "QQ 音源不可用，必须从声明中移除：{init}"
        );

        host.handle(
            &json!({
                "cmd": "request",
                "requestKey": "tx__1",
                "data": { "source": "tx", "action": "musicUrl", "info": { "type": "128k", "musicInfo": { "id": "x" } } }
            })
            .to_string(),
        )
        .expect("tx request");
        let rejected = wait_event(&mut host, "response");
        assert_eq!(rejected["status"], false, "{rejected}");
        assert!(
            rejected["message"]
                .as_str()
                .unwrap_or("")
                .contains("QQ 音源不可用"),
            "{rejected}"
        );
    }

    #[test]
    fn bridge_reports_init_error_for_throwing_script() {
        let mut host = UserApiHost::new();
        host.handle(
            &json!({
                "cmd": "load",
                "info": { "id": "user_api_bad", "name": "错误源" },
                "script": "throw new Error('boom init');",
            })
            .to_string(),
        )
        .expect("load");
        let init = wait_event(&mut host, "init");
        assert_eq!(init["status"], false, "{init}");
        assert!(
            init["message"].as_str().unwrap_or("").contains("boom init"),
            "{init}"
        );
    }

    #[test]
    fn lx_request_is_async_and_delivered_on_poll() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = thread::spawn(move || {
            listener.set_nonblocking(true).ok();
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut buf = [0u8; 1024];
                        let _ = stream.read(&mut buf);
                        // 故意慢：若 lx.request 同步阻塞，下方 elapsed 断言会失败。
                        thread::sleep(Duration::from_millis(300));
                        let body = r#"{"url":"https://example.com/async.mp3"}"#;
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
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let script = format!(
            r#"
const lx = globalThis.lx;
lx.on('request', function (req) {{
  if (req.action !== 'musicUrl') return Promise.reject(new Error('unsupported'));
  return new Promise(function (resolve, reject) {{
    var abort = lx.request('http://127.0.0.1:{port}/song.json', {{ method: 'get' }}, function (err, resp, body) {{
      if (err) return reject(err);
      resolve(body.url);
    }});
    if (typeof abort !== 'function') reject(new Error('lx.request 应返回 abort 函数'));
  }});
}});
lx.send('inited', {{ sources: {{ kw: {{ type: 'music', actions: ['musicUrl'], qualitys: ['128k'] }} }} }});
"#,
            port = port
        );
        let mut host = UserApiHost::new();
        host.handle(
            &json!({
                "cmd": "load",
                "info": { "id": "user_api_async", "name": "异步源" },
                "script": script,
            })
            .to_string(),
        )
        .expect("load");
        let init = wait_event(&mut host, "init");
        assert_eq!(init["status"], true, "{init}");

        let started = Instant::now();
        host.handle(
            &json!({
                "cmd": "request",
                "requestKey": "async__1",
                "data": {
                    "source": "kw",
                    "action": "musicUrl",
                    "info": { "type": "128k", "musicInfo": { "id": "song-async" } }
                }
            })
            .to_string(),
        )
        .expect("request");
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(200),
            "lx.request 必须异步提交，不能阻塞主线程（实际 {:?}）",
            elapsed
        );

        let response = wait_event(&mut host, "response");
        assert_eq!(response["requestKey"], "async__1", "{response}");
        assert_eq!(response["status"], true, "{response}");
        assert_eq!(
            response["result"]["data"]["url"], "https://example.com/async.mp3",
            "{response}"
        );
        let _ = server.join();
    }
}
