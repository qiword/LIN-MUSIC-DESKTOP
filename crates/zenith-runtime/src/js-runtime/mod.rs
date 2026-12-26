//! QuickJS（`rquickjs`）JS 运行时接入。
//!
//! - 每个 [`JsRuntime`] 拥有独立的 `Runtime` / `Context`（全局对象）；
//! - [`JsRuntime::eval`] 在全局上下文中求值脚本，结果为 Rust 字符串；
//! - [`dom_api`] 安装底层原语，完整的 DOM/浏览器 API 由 JS shim 实现。
//!
//! 唯一保留的 `unsafe`：DOM 回调读取「活动文档」与布局钩子的裸指针（仅在求值期间有效）。

#![allow(unsafe_code)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use rquickjs::{Coerced, Context, Ctx, FromJs, Function, Runtime, Value};

use crate::services::canvas::{CanvasStore, SharedCanvasStore};
use crate::services::dom::Document;

mod dom_api;

/// 内存资产上的 ES 模块加载（`import` / 动态 `import()`）。
pub mod modules;

/// 宿主调用处理器：`(命令名, JSON 负载) -> JSON 结果`。
pub use crate::ports::HostInvoke;

/// JS 运行时错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsError {
    /// 初始化运行时/上下文失败。
    Init(String),
    /// 脚本解析/执行失败。
    Eval(String),
}

impl std::fmt::Display for JsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Init(what) => write!(f, "JS 运行时初始化失败：{what}"),
            Self::Eval(what) => write!(f, "JS 脚本执行失败：{what}"),
        }
    }
}

impl std::error::Error for JsError {}

/// 一个 QuickJS 运行时实例。
pub struct JsRuntime {
    /// 持有上下文（`Context` 内部保留 `Runtime` 的引用计数）。
    context: Context,
    /// 与 JS 共享的文档对象（`document`）。
    document: Document,
    /// 宿主调用处理器（`__zenithHostInvoke`）。
    host_invoke: Rc<RefCell<Option<HostInvoke>>>,
    /// Canvas 2D 光栅化结果（JS bridge 写入，渲染会话读取）。
    canvas_store: SharedCanvasStore,
    /// 按需同步布局钩子（几何读取时强制布局）。
    layout_query_hook: Rc<RefCell<Option<dom_api::LayoutQueryHook>>>,
}

impl JsRuntime {
    /// 创建一个带全新全局对象与标准内建类的运行时。
    pub fn new() -> Result<Self, JsError> {
        Self::with_document(Document::new())
    }

    /// 用给定文档创建运行时；全局对象上会安装 `document` API。
    pub fn with_document(document: Document) -> Result<Self, JsError> {
        Self::create(document, None, None)
    }

    /// 用给定文档 + 内存模块资产表创建运行时。
    ///
    /// 资产表（相对路径 → 源码）供 ES 模块 `import` 与动态 `import()` 使用。
    pub fn with_document_and_modules(
        document: Document,
        modules: BTreeMap<String, String>,
    ) -> Result<Self, JsError> {
        Self::create(document, Some(Rc::new(RefCell::new(modules))), None)
    }

    /// 用给定文档 + 源码资产表 + 预编译字节码表创建运行时。
    ///
    /// 同一路径优先用字节码，没有时回退到源码。
    pub fn with_document_modules_and_bytecode(
        document: Document,
        modules: BTreeMap<String, String>,
        bytecode: BTreeMap<String, &'static [u8]>,
    ) -> Result<Self, JsError> {
        Self::create(
            document,
            Some(Rc::new(RefCell::new(modules))),
            Some(Rc::new(RefCell::new(bytecode))),
        )
    }

    fn create(
        document: Document,
        modules: Option<modules::ModuleAssets>,
        bytecode: Option<modules::ModuleBytecode>,
    ) -> Result<Self, JsError> {
        let runtime = Runtime::new().map_err(|error| JsError::Init(error.to_string()))?;
        if let Some(assets) = modules {
            let mut loader = modules::AssetModuleLoader::new(Rc::clone(&assets));
            if let Some(bytecode) = bytecode {
                loader = loader.with_bytecode(bytecode);
            }
            runtime.set_loader(loader.clone(), loader);
        }
        let context = Context::full(&runtime).map_err(|error| JsError::Init(error.to_string()))?;
        let mut document = document;
        let document_pointer = std::ptr::addr_of_mut!(document);
        let previous = dom_api::set_active_document(document_pointer);
        let host_invoke: Rc<RefCell<Option<HostInvoke>>> = Rc::new(RefCell::new(None));
        let host_invoke_for_js = Rc::clone(&host_invoke);
        let canvas_store: SharedCanvasStore = Rc::new(RefCell::new(CanvasStore::new()));
        let canvas_store_for_js = Rc::clone(&canvas_store);
        let layout_query_hook: Rc<RefCell<Option<dom_api::LayoutQueryHook>>> =
            Rc::new(RefCell::new(None));
        let installed = context.with(|ctx| {
            dom_api::install(&ctx, canvas_store_for_js)?;
            install_host_bridge(&ctx, host_invoke_for_js)
        });
        dom_api::restore_active_document(previous);
        installed.map_err(|error| JsError::Init(error.to_string()))?;
        Ok(Self {
            context,
            document,
            host_invoke,
            canvas_store,
            layout_query_hook,
        })
    }

    /// 注册宿主调用处理器：JS 调 `__zenithHostInvoke(name, payloadJson)` 时调用。
    ///
    /// 参数为 `(命令名, JSON 负载文本)`，返回 `Ok(JSON 结果文本)` 或 `Err(错误文本)`。
    pub fn set_host_invoke(&mut self, handler: HostInvoke) {
        *self.host_invoke.borrow_mut() = Some(handler);
    }

    /// 注册按需同步布局钩子（几何读取时强制布局）。
    pub fn set_layout_query_hook(&mut self, hook: dom_api::LayoutQueryHook) {
        *self.layout_query_hook.borrow_mut() = Some(hook);
    }

    /// 进入 JS 求值：设置活动文档与布局钩子的线程局部指针，返回旧值供退出时恢复。
    fn enter_js(&self) -> (*mut Document, *mut dom_api::LayoutQueryHook) {
        let document_pointer = std::ptr::addr_of!(self.document) as *mut Document;
        let previous_document = dom_api::set_active_document(document_pointer);
        // 钩子以裸指针暴露（单线程求值期生命周期约定，同 ACTIVE_DOCUMENT），
        // 避免 RefMut 跨越 eval。
        let hook_pointer = self
            .layout_query_hook
            .as_ptr()
            .cast::<Option<dom_api::LayoutQueryHook>>();
        let previous_hook = dom_api::set_layout_hook(unsafe {
            // SAFETY: 单线程；钩子生命周期与 JsRuntime 一致，且只在求值期间读。
            match &mut *hook_pointer {
                Some(hook) => hook as *mut dom_api::LayoutQueryHook,
                None => std::ptr::null_mut(),
            }
        });
        (previous_document, previous_hook)
    }

    /// 退出 JS 求值：恢复线程局部指针。
    fn exit_js(previous: (*mut Document, *mut dom_api::LayoutQueryHook)) {
        dom_api::restore_layout_hook(previous.1);
        dom_api::restore_active_document(previous.0);
    }

    /// 访问与 JS 共享的文档。
    pub fn document(&self) -> &Document {
        &self.document
    }

    /// 访问 Canvas 2D 共享存储。
    pub fn canvas_store(&self) -> &SharedCanvasStore {
        &self.canvas_store
    }

    /// 触发 JS 侧把所有脏 canvas 的命令 flush 到 Rust（每帧构图前调用）。
    pub fn flush_canvases(&mut self) {
        let previous = self.enter_js();
        self.context.with(|ctx| {
            if let Ok(function) = ctx.globals().get::<_, Function>("__zenithCanvasFlushAll")
                && let Err(error) = function.call::<_, ()>(())
            {
                eprintln!("[zenith-runtime] __zenithCanvasFlushAll: {error}");
            }
        });
        Self::exit_js(previous);
    }

    /// 可变访问与 JS 共享的文档。
    pub fn document_mut(&mut self) -> &mut Document {
        &mut self.document
    }

    /// 在当前全局上下文内求值一段脚本，返回字符串。
    pub fn eval(&mut self, source: &str) -> Result<String, JsError> {
        let previous = self.enter_js();
        let result = self
            .context
            .with(|ctx| match ctx.eval::<Coerced<String>, _>(source) {
                Ok(coerced) => Ok(coerced.0),
                Err(error) => Err(eval_error_message(&ctx, error)),
            });
        Self::exit_js(previous);
        result.map_err(JsError::Eval)
    }

    /// 以非严格（sloppy）全局脚本模式求值一段脚本。
    ///
    /// 页面内联 `<script>` 默认是 sloppy 模式（允许隐式全局变量、函数声明提升等），
    /// 前端 bootstrap 脚本依赖这一点。
    pub fn eval_sloppy(&mut self, source: &str) -> Result<String, JsError> {
        let previous = self.enter_js();
        let mut options = rquickjs::context::EvalOptions::default();
        options.strict = false;
        let result = self.context.with(|ctx| {
            match ctx.eval_with_options::<Coerced<String>, _>(source, options) {
                Ok(coerced) => Ok(coerced.0),
                Err(error) => Err(eval_error_message(&ctx, error)),
            }
        });
        Self::exit_js(previous);
        result.map_err(JsError::Eval)
    }

    /// 执行构建期预编译的 QuickJS 全局脚本字节码。
    ///
    /// 直接 `JS_ReadObject` + `JS_EvalFunction`，跳过源码解析与编译；
    /// 严格/宽松模式在编译期已确定。
    pub fn eval_bytecode(&mut self, bytecode: &[u8]) -> Result<String, JsError> {
        let previous = self.enter_js();
        let result = self.context.with(|ctx| {
            // SAFETY: 字节码由 `build.rs` 在同一 rquickjs/QuickJS 版本与目标架构下生成。
            let outcome: rquickjs::Result<String> = (|| unsafe {
                let raw_ctx = ctx.as_raw().as_ptr();
                let func = rquickjs::qjs::JS_ReadObject(
                    raw_ctx,
                    bytecode.as_ptr(),
                    bytecode.len() as _,
                    rquickjs::qjs::JS_READ_OBJ_BYTECODE as i32,
                );
                if rquickjs::qjs::JS_IsException(func) {
                    return Err(rquickjs::Error::Exception);
                }
                let value = rquickjs::qjs::JS_EvalFunction(raw_ctx, func);
                if rquickjs::qjs::JS_IsException(value) {
                    return Err(rquickjs::Error::Exception);
                }
                let value = Value::from_raw(ctx.clone(), value);
                let coerced = Coerced::<std::string::String>::from_js(&ctx, value)?;
                Ok(coerced.0)
            })();
            match outcome {
                Ok(text) => Ok(text),
                Err(error) => Err(eval_error_message(&ctx, error)),
            }
        });
        Self::exit_js(previous);
        result.map_err(JsError::Eval)
    }

    /// 以 ES 模块方式执行源码（支持顶层 `import`），并等待入口 promise 落定。
    pub fn eval_module(&mut self, source: &str) -> Result<String, JsError> {
        let previous = self.enter_js();
        let result = self.context.with(|ctx| {
            let promise = ctx
                .eval_promise(source)
                .map_err(|error| eval_error_message(&ctx, error))?;
            // 模块执行完同步部分后返回入口 promise，后续 drain_jobs 继续驱动。
            match promise.finish::<Coerced<String>>() {
                Ok(value) => Ok(value.0),
                Err(error) => Err(eval_error_message(&ctx, error)),
            }
        });
        Self::exit_js(previous);
        result.map_err(JsError::Eval)
    }

    /// 清空 QuickJS 的 Promise 队列（在 eval 之后驱动 `async` 回调）。
    pub fn drain_jobs(&mut self) -> Result<(), JsError> {
        let previous = self.enter_js();
        let result = self.context.with(|ctx| {
            // 先跑完微任务队列（模块加载 / await 回调等），再执行 `drain_jobs`。
            ctx.drain_jobs().map_err(|error| error.to_string())
        });
        Self::exit_js(previous);
        result.map_err(JsError::Eval)
    }

    /// 推进浏览器 shim 的虚拟时钟（毫秒），并按到期时间执行定时器 / rAF 回调。
    ///
    /// 非有限增量按 0 处理（与 `NaN` 增量保持同义：不推进时钟）。
    pub fn advance_time(&mut self, delta_ms: f64) -> Result<(), JsError> {
        let delta_ms = if delta_ms.is_finite() { delta_ms } else { 0.0 };
        let previous = self.enter_js();
        let result = self.context.with(|ctx| {
            let called = ctx
                .globals()
                .get::<_, Function>("__zenithAdvanceTime")
                .and_then(|function| function.call::<_, Coerced<f64>>((delta_ms,)));
            match called {
                Ok(_) => Ok(()),
                Err(error) => Err(eval_error_message(&ctx, error)),
            }
        });
        Self::exit_js(previous);
        result.map_err(JsError::Eval)?;
        self.drain_jobs()
    }

    /// 调用全局无参函数并以数字取值（避免每次 `eval` 解析编译短脚本）。
    fn call_global_f64(&mut self, name: &str) -> Option<f64> {
        let previous = self.enter_js();
        let result = self.context.with(|ctx| {
            ctx.globals()
                .get::<_, Function>(name)
                .ok()
                .and_then(|function| function.call::<_, Coerced<f64>>(()).ok())
                .map(|coerced| coerced.0)
        });
        Self::exit_js(previous);
        result
    }

    /// JS 侧尚未到期的定时器 / rAF 数量（0 表示当前空闲）。
    pub fn pending_tasks(&mut self) -> usize {
        self.call_global_f64("__zenithPendingTasks")
            .map(|value| {
                if value.is_finite() && value > 0.0 {
                    value as usize
                } else {
                    0
                }
            })
            .unwrap_or(0)
    }

    /// 距今最近的定时器 / rAF 到期还需多少毫秒；无待处理任务返回 `None`。
    pub fn next_task_due_ms(&mut self) -> Option<f64> {
        let value = self.call_global_f64("__zenithNextTaskDue")?;
        (value.is_finite() && value >= 0.0).then_some(value)
    }
}

/// 安装宿主调用桥：`__zenithHostInvoke(name, payloadJson)`。
fn install_host_bridge(
    ctx: &Ctx<'_>,
    handler: Rc<RefCell<Option<HostInvoke>>>,
) -> rquickjs::Result<()> {
    let invoke = Function::new(
        ctx.clone(),
        move |name: Coerced<String>, payload: Coerced<String>| -> String {
            let outcome = match handler.borrow().as_ref() {
                Some(host) => (host.borrow_mut())(&name.0, &payload.0),
                None => Err(format!("无宿主处理器（{name}）", name = name.0)),
            };
            match outcome {
                Ok(value) => format!("{{\"ok\":true,\"value\":{value}}}"),
                Err(error) => {
                    let escaped = json_escape(&error);
                    format!("{{\"ok\":false,\"error\":\"{escaped}\"}}")
                }
            }
        },
    )?;
    ctx.globals().set("__zenithHostInvoke", invoke)?;
    Ok(())
}

/// 把文本转义为 JSON 字符串内容（不含外层引号）。
fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out
}

fn eval_error_message(ctx: &Ctx<'_>, error: rquickjs::Error) -> String {
    if matches!(error, rquickjs::Error::Exception) {
        let exception = ctx.catch();
        if let Some(exception) = exception.as_exception()
            && let Some(message) = exception.message()
        {
            return message;
        }
    }
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_basic_scripts() {
        let mut js = JsRuntime::new().expect("创建 JsRuntime");
        assert_eq!(js.eval("40 + 2").expect("eval"), "42");
        assert_eq!(js.eval("'a' + 'b'").expect("eval"), "ab");
    }

    #[test]
    fn reports_eval_failure() {
        let mut js = JsRuntime::new().expect("创建 JsRuntime");
        assert!(js.eval("throw new Error('boom')").is_err());
    }

    #[test]
    fn keeps_global_state_between_evals() {
        let mut js = JsRuntime::new().expect("创建 JsRuntime");
        js.eval("globalThis.counter = 1;").expect("eval");
        assert_eq!(js.eval("globalThis.counter + 1").expect("eval"), "2");
    }

    #[test]
    fn dom_api_reads_existing_document() {
        let document = Document::parse_html(
            "<html><body><div id=\"app\" class=\"card\">Hello</div></body></html>",
        );
        let mut js = JsRuntime::with_document(document).expect("创建 JsRuntime");
        assert_eq!(
            js.eval("document.getElementById('app').tagName")
                .expect("eval"),
            "DIV"
        );
        assert_eq!(
            js.eval("document.getElementById('app').textContent")
                .expect("eval"),
            "Hello"
        );
        assert_eq!(
            js.eval("document.getElementById('app').getAttribute('class')")
                .expect("eval"),
            "card"
        );
        assert_eq!(
            js.eval("document.getElementById('missing') === null")
                .expect("eval"),
            "true"
        );
    }

    #[test]
    fn dom_api_mutates_document() {
        let document = Document::parse_html("<html><body><div id=\"app\"></div></body></html>");
        let mut js = JsRuntime::with_document(document).expect("创建 JsRuntime");
        js.eval(
            "const app = document.getElementById('app');\n\
             const span = document.createElement('span');\n\
             span.setAttribute('class', 'label');\n\
             span.textContent = 'Hello';\n\
             app.appendChild(span);\n\
             app.setAttribute('data-x', '1');",
        )
        .expect("eval");

        let app = js.document().get_element_by_id("app").expect("app");
        assert_eq!(js.document().get_attribute(app, "data-x"), Some("1"));
        assert_eq!(js.document().text_content(app).expect("text"), "Hello");
        let children = js.document().children(app).expect("children").to_vec();
        assert_eq!(children.len(), 1);
        assert_eq!(
            js.document().element(children[0]).map(|e| e.tag_name()),
            Some("span")
        );
        assert_eq!(
            js.document().get_attribute(children[0], "class"),
            Some("label")
        );
        assert_eq!(
            js.eval("document.getElementById('app').textContent")
                .expect("eval"),
            "Hello"
        );
    }

    #[test]
    fn canvas_2d_commands_rasterize_into_store() {
        let document = Document::parse_html("<html><body></body></html>");
        let mut js = JsRuntime::with_document(document).expect("创建 JsRuntime");
        js.eval(
            "const c = document.createElement('canvas');
             c.id = 'cv';
             c.width = 20; c.height = 20;
             document.body.appendChild(c);
             const ctx = c.getContext('2d');
             ctx.fillStyle = '#ff0000';
             ctx.fillRect(0, 0, 20, 20);
             globalThis.__zenithCanvasFlushAll();",
        )
        .expect("eval canvas script");

        let node = js.document().get_element_by_id("cv").expect("canvas 元素");
        let store = js.canvas_store().borrow();
        let image = store.image(node.0).expect("画布图像");
        assert_eq!(image.width, 20);
        assert_eq!(image.height, 20);
        assert_eq!(&image.rgba[0..4], &[255, 0, 0, 255], "左上角应为不透明红");
        assert_eq!(
            &image.rgba[(19 * 20 + 19) * 4..(19 * 20 + 19) * 4 + 4],
            &[255, 0, 0, 255]
        );
    }

    #[test]
    fn inner_html_uses_element_context() {
        // innerHTML 按宿主元素作为 fragment 上下文解析。
        let document = Document::parse_html(
            "<html><body><table><tbody id=\"tb\"></tbody></table></body></html>",
        );
        let mut js = JsRuntime::with_document(document).expect("创建 JsRuntime");
        let result = js
            .eval(
                "const tb = document.getElementById('tb');\n\
                 tb.innerHTML = '<tr><td>A</td></tr>';\n\
                 const tr = tb.firstChild;\n\
                 tr.tagName + ':' + tr.firstChild.tagName + ':' + tr.firstChild.textContent",
            )
            .expect("eval innerHTML");
        assert_eq!(result, "TR:TD:A");
        let doc = js.document();
        let tb = doc.get_element_by_id("tb").expect("tbody");
        let tr = doc.children(tb).expect("children")[0];
        assert_eq!(doc.element(tr).expect("tr").tag_name(), "tr");
        assert_eq!(
            doc.element(doc.children(tr).expect("td")[0])
                .expect("td")
                .tag_name(),
            "td"
        );
    }

    #[test]
    fn virtual_clock_helpers_track_timers_and_rafs() {
        let mut js = JsRuntime::new().expect("创建 JsRuntime");
        assert_eq!(js.pending_tasks(), 0);
        assert_eq!(js.next_task_due_ms(), None);
        js.eval("globalThis.fired = 0; setTimeout(function(){ globalThis.fired++; }, 50);")
            .expect("eval");
        assert!(js.pending_tasks() >= 1, "setTimeout 应计入待处理任务");
        let due = js.next_task_due_ms().expect("待处理任务应有到期时间");
        assert!((due - 50.0).abs() < 1e-6, "due={due}");
        js.advance_time(60.0).expect("advance_time");
        assert_eq!(js.eval("String(globalThis.fired)").expect("eval"), "1");
        assert_eq!(js.pending_tasks(), 0);
        assert_eq!(js.next_task_due_ms(), None);
    }

    #[test]
    fn advance_time_accepts_negative_and_non_finite_without_panicking() {
        let mut js = JsRuntime::new().expect("创建 JsRuntime");
        js.eval("globalThis.fired = 0; setTimeout(function(){ globalThis.fired++; }, 10);")
            .expect("eval");
        js.advance_time(-5.0).expect("负增量");
        js.advance_time(f64::NAN).expect("NaN 增量");
        js.advance_time(f64::INFINITY).expect("无穷增量");
        assert_eq!(js.eval("String(globalThis.fired)").expect("eval"), "0");
        js.advance_time(20.0).expect("advance_time");
        assert_eq!(js.eval("String(globalThis.fired)").expect("eval"), "1");
    }

    #[test]
    fn dom_text_content_replaces_children() {
        let document =
            Document::parse_html("<html><body><div id=\"app\"><b>old</b></div></body></html>");
        let mut js = JsRuntime::with_document(document).expect("创建 JsRuntime");
        js.eval("document.getElementById('app').textContent = 'new';")
            .expect("eval");
        let app = js.document().get_element_by_id("app").expect("app");
        assert_eq!(js.document().text_content(app).expect("text"), "new");
        let children = js.document().children(app).expect("children").to_vec();
        assert_eq!(children.len(), 1);
        assert!(matches!(
            js.document().node(children[0]).map(|n| n.kind()),
            Some(crate::services::dom::NodeKind::Text(_))
        ));
    }
}
