//! 六边形分层契约测试：core 动作 / ports 资产业务 / runtime_session::RuntimeSession / 入站适配器。
//!
//! 只覆盖「失败会破坏对外接口」的契约，不重测渲染细节。

#![allow(clippy::panic)]

use std::cell::RefCell;
use std::rc::Rc;

use zenith_runtime::adapter_driven::MemoryAssetStore;
use zenith_runtime::core::{Action, KeyKind, PointerKind};
use zenith_runtime::ports::AssetStore;
use zenith_runtime::{CursorKind, RuntimeSession, SessionOptions};

const HTML: &str = r#"<html><body>
<div id="app" style="width:100px;height:40px">hello</div>
<button id="btn" onclick="globalThis.__clicked = (globalThis.__clicked || 0) + 1">go</button>
<script>globalThis.__booted = 1;</script>
</body></html>"#;

const CSS: &str = "body{margin:0} #app{color: rgb(10, 20, 30)}";

fn session() -> RuntimeSession {
    let options = SessionOptions::new(HTML, CSS, 400.0, 300.0).with_scale(1.0);
    RuntimeSession::new(options).expect("启动会话")
}

#[test]
fn session_boots_and_ticks_with_scene() {
    let mut session = session();
    assert_eq!(session.viewport(), (400.0, 300.0));
    assert_eq!(session.scale(), 1.0);
    // 页面内联脚本由宿主 prelude 之外的方式执行时不会自动跑；这里只需 boot 不致命。
    let tick = session.tick(16.0).expect("tick");
    assert_eq!(tick.scene.size, [400, 300]);
}

#[test]
fn pointer_action_hits_element() {
    let mut session = session();
    let _ = session.tick(16.0).expect("tick");
    // 点击 `#btn` 中心（布局后 rect 在 (0,40) 附近）。
    let outcome = session.apply(Action::Pointer {
        x: 10.0,
        y: 55.0,
        kind: PointerKind::Click,
    });
    // 有布局矩形时命中元素（或至少返回描述串，不 panic）。
    assert!(!outcome.value.is_empty() || outcome.value == "no-target");
}

#[test]
fn rust_hit_test_matches_js_element_from_point_and_dispatches() {
    use zenith_runtime::PointerKind;

    let mut session = session();
    let _ = session.tick(16.0).expect("tick");
    // 命中位置与 JS `document.elementFromPoint` 的结果应一致（都是按钮 #btn）。
    let js_target = session.eval("document.elementFromPoint(10, 55).id");
    assert_eq!(js_target, "btn");
    session.eval(
        "(function(){ globalThis.__clicked = 0; var b = document.getElementById('btn'); b.addEventListener('click', function(){ globalThis.__clicked = (globalThis.__clicked || 0) + 1; }); })()",
    );
    let outcome = session.dispatch_pointer(10.0, 55.0, PointerKind::Click);
    assert!(
        outcome.value.contains("btn"),
        "应命中 #btn：{}",
        outcome.value
    );
    assert_eq!(
        session.eval("String(globalThis.__clicked || 0)"),
        "1",
        "click 监听应被派发一次"
    );

    // 视口内空白处（无元素命中矩形）：不应命中按钮、计数器不变。
    let miss = session.dispatch_pointer(395.0, 295.0, PointerKind::Click);
    assert!(
        !miss.value.contains("btn"),
        "空白处不应命中按钮：{}",
        miss.value
    );
    assert_eq!(session.eval("String(globalThis.__clicked || 0)"), "1");
}

#[test]
fn viewport_and_dpr_actions_mark_layout() {
    let mut session = session();
    let outcome = session.apply(Action::ResizeViewport {
        width: 800.0,
        height: 600.0,
    });
    assert!(outcome.needs_layout);
    assert_eq!(session.viewport(), (800.0, 600.0));
    let outcome = session.apply(Action::SetDevicePixelRatio { scale: 2.0 });
    assert!(outcome.needs_layout);
    assert_eq!(session.scale(), 2.0);
    let tick = session.tick(16.0).expect("tick");
    assert_eq!(tick.scene.size, [1600, 1200]);
}

#[test]
fn eval_action_returns_value() {
    let mut session = session();
    let outcome = session.apply(Action::Eval {
        script: "1 + 2".to_owned(),
    });
    assert_eq!(outcome.value, "3");
}

#[test]
fn key_action_dispatches_without_panic() {
    let mut session = session();
    let _ = session.tick(16.0).expect("tick");
    let outcome = session.apply(Action::Key {
        key: "a".to_owned(),
        code: "KeyA".to_owned(),
        kind: KeyKind::KeyDown,
    });
    assert!(!outcome.value.is_empty());
}

#[test]
fn deliver_invokes_page_listener() {
    let mut session = session();
    session.apply(Action::Eval {
        script: "globalThis.__got = []; window.__zenithDeliverEvent = (n, p) => globalThis.__got.push([n, p]);".to_owned(),
    });
    session.deliver(zenith_runtime::HostEvent {
        name: "reading".to_owned(),
        payload_json: "{\"v\":1}".to_owned(),
    });
    let got = session.eval("JSON.stringify(globalThis.__got)");
    assert!(got.contains("reading"), "收到事件：{got}");
}

#[test]
fn host_invoke_bridge_is_wired() {
    let mut session = session();
    let seen: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let seen_for_host = Rc::clone(&seen);
    session.set_host_invoke(Rc::new(RefCell::new(move |name: &str, payload: &str| {
        seen_for_host.borrow_mut().push(format!("{name}:{payload}"));
        Ok("{\"ok\":true}".to_owned())
    })));
    let result = session.eval("__zenithHostInvoke('ping', '{\"a\":1}')");
    assert!(result.contains("ok"), "返回值：{result}");
    assert_eq!(seen.borrow().len(), 1);
    assert!(seen.borrow()[0].starts_with("ping:"));
}

#[test]
fn memory_asset_store_resolves_app_url() {
    let assets = zenith_runtime::MemoryAssets::from_static(&[("index.html", b"<html></html>")]);
    let store = MemoryAssetStore::new(assets);
    assert_eq!(
        store.resolve("app://localhost/index.html"),
        Some(&b"<html></html>"[..])
    );
    assert_eq!(store.resolve("missing.html"), None);
    assert!(store.is_memory());
}

#[test]
fn memory_asset_store_table_entries() {
    let store = MemoryAssetStore::from_table(&[("_app/x.css", b"body{}")]);
    assert_eq!(store.resolve("/_app/x.css"), Some(&b"body{}"[..]));
}

#[test]
fn adapter_driving_translates_events() {
    assert_eq!(
        zenith_runtime::adapter_driving::input::pointer(1.0, 2.0, "pointerdown"),
        Some(Action::Pointer {
            x: 1.0,
            y: 2.0,
            kind: PointerKind::PointerDown,
        })
    );
    assert_eq!(
        zenith_runtime::adapter_driving::input::pointer(1.0, 2.0, "bogus"),
        None
    );
    assert_eq!(
        zenith_runtime::adapter_driving::viewport::resize_viewport(640.0, 480.0),
        Action::ResizeViewport {
            width: 640.0,
            height: 480.0,
        }
    );
}

#[test]
fn ports_style_and_layout_engines_are_trait_objects() {
    use zenith_runtime::ports::{LayoutEngine, StyleEngine};
    use zenith_runtime::services::stylo::{ParsedStylesheet, StyloEngine};
    use zenith_runtime::services::taffy::LayoutSession;

    // 样式引擎端口：解析 CSS + 计算样式。
    let style_engine: Box<dyn StyleEngine<Sheet = ParsedStylesheet>> = Box::new(StyloEngine);
    let sheet = style_engine.parse_sheet("#app{color: rgb(10, 20, 30); width: 100px}");
    let document = zenith_runtime::parse_html(
        r#"<html><body><div id="app" style="height: 40px">hi</div></body></html>"#,
    );
    let styles = style_engine.compute_styles(&document, &[&sheet], (400.0, 300.0));
    let app = document.get_element_by_id("app").expect("app");
    assert!(styles[app.0 as usize].is_some(), "样式应计算到 #app");
    let color = styles[app.0 as usize].as_ref().unwrap().color;
    assert_eq!((color.r, color.g, color.b), (10, 20, 30));

    // 布局引擎端口：trait 对象驱动布局，返回布局树。
    let mut layout: Box<dyn LayoutEngine<Sheet = ParsedStylesheet>> =
        Box::new(LayoutSession::new());
    let tree = layout.layout(&document, &[&sheet], (400.0, 300.0), None, None);
    assert_eq!(tree.viewport, (400.0, 300.0));
    assert!(tree.root.is_some(), "布局树应有根盒");
}

#[test]
fn ports_text_shaper_is_implemented_by_text_engine() {
    use zenith_runtime::ports::TextShaper;
    use zenith_runtime::services::text::TextEngine;

    let engine = TextEngine::new();
    // 不依赖系统字体：用 `TextShaper` trait 对象调用不会 panic（无字体返回 None）。
    let shaper: &dyn TextShaper = &engine;
    assert!(
        shaper
            .query_font_with_style("No Such Family", 400.0, Default::default(), 100.0)
            .is_none()
    );
    let _ = engine.first_font();
}

#[test]
fn bytecode_modules_load_without_source() {
    use rquickjs::{Context, Module, Runtime as QjsRuntime, WriteOptions};
    use std::collections::BTreeMap;

    // 构建期：把源码编译成 QJS 字节码（`Module::write`）。
    let rt = QjsRuntime::new().expect("rt");
    let ctx = Context::full(&rt).expect("ctx");
    let bytes = ctx
        .with(|ctx| {
            let module = Module::declare(ctx.clone(), "m.js", "export const x = 7;")?;
            module.write(WriteOptions::default())
        })
        .expect("write bytecode");

    // 运行时：只给字节码（源码表为空），模块仍能 import 并求值。
    let mut bytecode: BTreeMap<String, &'static [u8]> = BTreeMap::new();
    bytecode.insert("m.js".to_owned(), Box::leak(bytes.into_boxed_slice()));
    let options =
        zenith_runtime::SessionOptions::new("<html><body></body></html>", "", 200.0, 200.0)
            .with_module_bytecode(bytecode);
    let mut session = zenith_runtime::RuntimeSession::new(options).expect("session");
    let _ = session.apply(zenith_runtime::Action::Eval {
        script: "globalThis.__x = 0; import('/m.js').then(m => { globalThis.__x = m.x; });"
            .to_owned(),
    });
    // 驱动 Promise 队列（`advance_time` 内会 drain_jobs）。
    let _ = session.apply(zenith_runtime::Action::AdvanceTime { dt_ms: 1.0 });
    assert_eq!(session.eval("String(globalThis.__x)"), "7");
}

#[test]
fn script_bytecode_boot_steps_evaluate_sloppy_and_strict() {
    use rquickjs::qjs;
    use rquickjs::{Context, Runtime as QjsRuntime};

    // 构建期：把全局脚本编译成 QuickJS 字节码（`JS_Eval(COMPILE_ONLY)` + `JS_WriteObject`）。
    fn compile_script(source: &str, strict: bool) -> Vec<u8> {
        let rt = QjsRuntime::new().expect("rt");
        let ctx = Context::full(&rt).expect("ctx");
        ctx.with(|ctx| unsafe {
            let mut input = source.as_bytes().to_vec();
            input.push(0);
            let raw_ctx = ctx.as_raw().as_ptr();
            let mut flags = qjs::JS_EVAL_TYPE_GLOBAL | qjs::JS_EVAL_FLAG_COMPILE_ONLY;
            if strict {
                flags |= qjs::JS_EVAL_FLAG_STRICT;
            }
            let func = qjs::JS_Eval(
                raw_ctx,
                input.as_ptr().cast(),
                source.len() as _,
                c"test.js".as_ptr(),
                flags as i32,
            );
            assert!(!qjs::JS_IsException(func), "编译脚本失败");
            let mut len: u64 = 0;
            let buf =
                qjs::JS_WriteObject(raw_ctx, &mut len, func, qjs::JS_WRITE_OBJ_BYTECODE as i32);
            qjs::JS_FreeValue(raw_ctx, func);
            assert!(!buf.is_null(), "写字节码失败");
            let bytes = std::slice::from_raw_parts(buf, len as usize).to_vec();
            qjs::js_free(raw_ctx, buf.cast());
            bytes
        })
    }

    let sloppy: &'static [u8] = Box::leak(
        compile_script(
            "globalThis.__sloppy = (globalThis.__sloppy || 0) + 1; var __sloppyVar = 40;",
            false,
        )
        .into_boxed_slice(),
    );
    let strict: &'static [u8] =
        Box::leak(compile_script("globalThis.__strict = 2;", true).into_boxed_slice());
    let options =
        zenith_runtime::SessionOptions::new("<html><body></body></html>", "", 200.0, 200.0)
            .with_boot(vec![
                zenith_runtime::BootStep::SloppyBytecode(sloppy),
                zenith_runtime::BootStep::StrictBytecode(strict),
            ]);
    let mut session = zenith_runtime::RuntimeSession::new(options).expect("session");
    assert_eq!(session.eval("String(globalThis.__sloppy)"), "1");
    assert_eq!(session.eval("String(__sloppyVar)"), "40");
    assert_eq!(session.eval("String(globalThis.__strict)"), "2");

    // 字节码执行异常应原样带上 JS 错误信息。
    let boom: &'static [u8] =
        Box::leak(compile_script("throw new Error('bytecode-boom');", false).into_boxed_slice());
    let options =
        zenith_runtime::SessionOptions::new("<html><body></body></html>", "", 200.0, 200.0)
            .with_boot(vec![zenith_runtime::BootStep::SloppyBytecode(boom)]);
    let error = match zenith_runtime::RuntimeSession::new(options) {
        Ok(_) => panic!("字节码抛异常时 Session 应创建失败"),
        Err(error) => error.to_string(),
    };
    assert!(
        error.contains("bytecode-boom"),
        "错误信息应包含 JS 异常消息：{sony}",
        sony = error
    );
}

#[test]
fn needs_redraw_goes_idle_after_frame_and_wakes_on_change() {
    let mut session = session();
    // 启动后首帧前需要出帧（初始 active）。
    assert!(session.needs_redraw(), "首帧前应需要出帧");
    let _ = session.tick(16.0).expect("tick");
    // 无 DOM 变更、无定时器：空闲。
    assert!(!session.needs_redraw(), "出帧后无变化应空闲");

    // 有定时器待触发（每 16ms 的 rAF 循环）：需要继续出帧。
    session.apply(Action::Eval {
        script: "globalThis.__raf = requestAnimationFrame(function loop(){ requestAnimationFrame(loop); });"
            .to_owned(),
    });
    assert!(session.needs_redraw(), "有待执行 rAF 时应需要出帧");
    // 取消 rAF 后（DOM 未变）应回到空闲。
    session.apply(Action::Eval {
        script: "cancelAnimationFrame(globalThis.__raf);".to_owned(),
    });
    let _ = session.tick(16.0).expect("tick");
    assert!(!session.needs_redraw(), "取消 rAF 后应回到空闲");

    // DOM 变更（文本变化）：需要出帧。
    session.apply(Action::Eval {
        script: "document.getElementById('app').textContent = 'changed';".to_owned(),
    });
    assert!(session.needs_redraw(), "DOM 变更后应需要出帧");
    let _ = session.tick(16.0).expect("tick");
    assert!(!session.needs_redraw(), "消费变更后应空闲");
    // 视口变化：需要出帧。
    session.set_viewport(640.0, 480.0);
    assert!(session.needs_redraw(), "视口变化后应需要出帧");
}

#[test]
fn render_state_machine_transitions() {
    use zenith_runtime::RenderState;
    let mut session = session();

    // 初始：Dirty（尚未出过帧）。
    assert!(
        matches!(session.render_state(), RenderState::Dirty),
        "启动后应为 Dirty"
    );

    // 出帧 → Clean，且携带 last_scene（复用/diff 基准）。
    let _ = session.tick(16.0).expect("tick");
    match session.render_state() {
        RenderState::Clean {
            last_scene,
            last_committed,
        } => {
            assert!(last_scene.is_some(), "出帧后应记录 last_scene");
            // 无变化时 has_immediate_work 应为 false（指纹与 last_committed 一致）。
            let _ = last_committed;
        }
        RenderState::Dirty => panic!("出帧后应转入 Clean"),
    }
    assert!(
        !session.has_immediate_work(),
        "Clean 且无变化不应有立即工作"
    );

    // 显式失效（deliver 宿主事件）→ 回到 Dirty。
    session.deliver(zenith_runtime::HostEvent {
        name: "x".to_owned(),
        payload_json: "null".to_owned(),
    });
    assert!(
        matches!(session.render_state(), RenderState::Dirty),
        "deliver 后应为 Dirty"
    );

    // 再出帧 → Clean。
    let _ = session.tick(16.0).expect("tick");
    assert!(matches!(session.render_state(), RenderState::Clean { .. }));

    // Dirty 态下即使输入指纹未变也应重建（不复用）：用 eval 不改变 DOM 文本但
    // 显式置 Dirty 后 tick，验证仍产出帧（mark_frame_consumed 重新记录）。
    session.set_device_pixel_ratio(2.0);
    assert!(matches!(session.render_state(), RenderState::Dirty));
    let _ = session.tick(16.0).expect("tick");
    assert!(matches!(session.render_state(), RenderState::Clean { .. }));
}

#[test]
fn unchanged_input_reuses_previous_scene_without_rebuilding() {
    let mut session = session();
    let (first, _) = session.tick_profiled(16.0).expect("首帧 tick");
    assert!(first.metrics.has_dirty(), "首帧应有脏区");

    // 输入指纹未变：复用上一帧 Scene，布局/rect 注入/Scene 重建全部跳过。
    let (second, timings) = session.tick_profiled(16.0).expect("复用 tick");
    assert_eq!(second.scene, first.scene, "复用帧应与上一帧完全一致");
    assert!(!second.metrics.has_dirty(), "复用帧脏区应为 0");
    assert_eq!(timings.layout_us, 0, "不应重跑布局");
    assert_eq!(timings.rects_us, 0, "不应重注入 rect");
    assert_eq!(timings.scene_us, 0, "不应重建 Scene");
    assert!(second.pending.is_empty(), "复用帧不应有新纹理");

    // DOM 变更：revision 变化 → 必须重建并报告脏区。
    session.apply(Action::Eval {
        script: "document.getElementById('app').style.background = 'rgb(255, 0, 0)';".to_owned(),
    });
    let (third, _) = session.tick_profiled(16.0).expect("变更 tick");
    assert_ne!(third.scene, first.scene, "DOM 变更后画面应变化");
    assert!(!third.scene.layers.is_empty(), "背景色变更应产出非空层");
    assert!(third.metrics.has_dirty(), "DOM 变更后应有脏区");
}

#[test]
fn subtree_cache_reuses_unchanged_subtrees_and_matches_full_rebuild() {
    let mut cached = session();
    cached.set_subtree_cache_enabled(true);
    let mut plain = session();
    assert!(!plain.subtree_cache_enabled());

    // 给按钮一个可见背景，使未变的按钮子树本身也有真实层可复用。
    let setup = "document.getElementById('btn').style.background = 'rgb(0, 0, 255)';".to_owned();
    cached.apply(Action::Eval {
        script: setup.clone(),
    });
    plain.apply(Action::Eval { script: setup });
    let first_cached = cached.tick(16.0).expect("cached 首帧");
    let first_plain = plain.tick(16.0).expect("plain 首帧");
    assert_eq!(first_cached.scene, first_plain.scene, "首帧两者应一致");
    assert!(!first_cached.scene.layers.is_empty());
    assert_eq!(
        cached.last_subtree_reuse(),
        (0, 0),
        "首帧仅建立索引，尚无可复用子树"
    );

    // 只改 #app 背景：按钮子树未变，应复用其层切片；输出必须与全量重建一致。
    let script = "document.getElementById('app').style.background = 'rgb(255, 0, 0)';".to_owned();
    cached.apply(Action::Eval {
        script: script.clone(),
    });
    plain.apply(Action::Eval { script });
    let second_cached = cached.tick(16.0).expect("cached 第二帧");
    let second_plain = plain.tick(16.0).expect("plain 第二帧");
    let (nodes, layers) = cached.last_subtree_reuse();
    assert!(nodes >= 1, "应有未变子树被复用，实际 nodes={nodes}");
    assert!(layers >= 1, "应复用至少一层，实际 layers={layers}");
    assert_eq!(plain.last_subtree_reuse(), (0, 0), "关闭缓存不应复用");
    assert_eq!(
        second_cached.scene, second_plain.scene,
        "子树复用输出应与全量重建逐层一致"
    );
    assert_ne!(
        second_cached.scene, first_cached.scene,
        "背景变化应反映到场景"
    );

    // 关闭开关后不再复用，输出仍一致。
    cached.set_subtree_cache_enabled(false);
    let script = "document.getElementById('app').style.background = 'rgb(0, 255, 0)';".to_owned();
    cached.apply(Action::Eval {
        script: script.clone(),
    });
    plain.apply(Action::Eval { script });
    let third_cached = cached.tick(16.0).expect("cached 第三帧");
    let third_plain = plain.tick(16.0).expect("plain 第三帧");
    assert_eq!(cached.last_subtree_reuse(), (0, 0), "关闭后不应再复用");
    assert_eq!(
        third_cached.scene, third_plain.scene,
        "关闭缓存后输出仍应一致"
    );
}

#[test]
fn subtree_cache_invalidates_when_ancestor_context_changes() {
    let mut cached = session();
    cached.set_subtree_cache_enabled(true);
    let mut plain = session();
    let _ = cached.tick(16.0).expect("cached 首帧");
    let _ = plain.tick(16.0).expect("plain 首帧");

    // 祖先 opacity 变化：子子树 LayoutBox 本身不变，但祖先上下文不同，不能复用。
    let script = "document.body.style.opacity = '0.5';".to_owned();
    cached.apply(Action::Eval {
        script: script.clone(),
    });
    plain.apply(Action::Eval { script });
    let a = cached.tick(16.0).expect("cached 第二帧");
    let b = plain.tick(16.0).expect("plain 第二帧");
    assert_eq!(a.scene, b.scene, "祖先上下文变化后应重建子树，输出应一致");
}

#[test]
fn next_wake_ms_reports_earliest_timer_and_immediate_work_is_separate() {
    let mut session = session();
    let _ = session.tick(16.0).expect("tick");
    // 空闲：没有立即工作，也没有待处理定时器。
    assert!(!session.has_immediate_work());
    assert_eq!(session.next_wake_ms(), None);

    // 注册一个 100ms 的 setTimeout：只有定时器 → 不是立即工作，但要报告剩余等待。
    // 注意：`apply(Eval)` 本身会置 `needs_redraw`（脚本可能改 DOM），先用一次
    // 0ms 的 tick 消费掉这个标志，剩下的就只有定时器。
    session.apply(Action::Eval {
        script: "globalThis.__tm = setTimeout(function(){ durable = 1; }, 100);".to_owned(),
    });
    let _ = session.tick(0.0).expect("tick consumes flag");
    assert!(
        !session.has_immediate_work(),
        "只有定时器时不应判为立即工作（靠 WaitUntil 等，不空转）"
    );
    let due = session.next_wake_ms().expect("应有下一唤醒时间");
    assert!((due - 100.0).abs() < 1.0, "剩余应约 100ms，实际 {due}");

    // 推进到定时器到期：定时器回调执行，之后不应再有待唤醒定时器。
    let _ = session.tick(100.0).expect("tick");
    assert_eq!(session.next_wake_ms(), None, "到期的定时器应已消费");

    // 视口变化属于立即工作。
    session.set_viewport(640.0, 480.0);
    assert!(session.has_immediate_work(), "视口变化应是立即工作");
    assert_eq!(session.next_wake_ms(), None);
}

#[test]
fn pointer_drag_region_reads_webkit_app_region() {
    let html = r#"<html><body style="margin:0;padding:0"><div id="bar" style="width:400px;height:40px"><div id="ctl" style="position:absolute;left:0;top:0;width:40px;height:20px">x</div></div></body></html>"#;
    let css = "#bar { -webkit-app-region: drag; } #ctl { -webkit-app-region: no-drag; }";
    let options = SessionOptions::new(html, css, 400.0, 300.0).with_scale(1.0);
    let mut session = RuntimeSession::new(options).expect("启动会话");
    let _ = session.tick(16.0).expect("tick");
    assert!(
        session.pointer_is_draggable(200.0, 20.0),
        "自绘标题栏空白处应可拖动"
    );
    assert!(
        !session.pointer_is_draggable(10.0, 10.0),
        "no-drag 控件区域不应拖动"
    );
    assert!(
        !session.pointer_is_draggable(200.0, 200.0),
        "拖拽区域之外不应拖动"
    );
}

#[test]
fn anchor_url_properties_resolve_relative_and_absolute_hrefs() {
    let html = r##"<html><body><a id="hash" href="#/setting">s</a><a id="ext" href="https://example.com/a/b?q=1#h">e</a></body></html>"##;
    let options = SessionOptions::new(html, "", 400.0, 300.0).with_scale(1.0);
    let mut session = RuntimeSession::new(options).expect("启动会话");
    let out = session.eval(
        "(function(){var a=document.getElementById('hash');var b=document.getElementById('ext');return [a.host,a.hostname,a.pathname,a.hash,a.href,b.host,b.pathname,b.search,b.hash,b.origin,b.href].join('|');})()",
    );
    let parts: Vec<&str> = out.split('|').collect();
    assert_eq!(parts.len(), 11, "{out}");
    assert_eq!(parts[0], "localhost");
    assert_eq!(parts[1], "localhost");
    assert_eq!(parts[2], "/index.html");
    assert_eq!(parts[3], "#/setting");
    assert!(
        parts[4].starts_with("app://localhost/index.html#/setting"),
        "{}",
        parts[4]
    );
    assert_eq!(parts[5], "example.com");
    assert_eq!(parts[6], "/a/b");
    assert_eq!(parts[7], "?q=1");
    assert_eq!(parts[8], "#h");
    assert_eq!(parts[9], "https://example.com");
    assert_eq!(parts[10], "https://example.com/a/b?q=1#h");
}

#[test]
fn hit_test_follows_paint_order_over_deep_underlay() {
    let html = r#"<html><body style="margin:0;padding:0"><div id="page" style="position:relative;width:400px;height:300px"><div style="position:absolute;left:0;top:0;width:400px;height:300px"><div><span id="deep" style="display:inline-block;position:absolute;left:50px;top:50px;width:200px;height:100px">UNDER</span></div></div><div id="overlay" style="position:absolute;left:0;top:0;width:400px;height:300px;z-index:10"><button id="ok" style="position:absolute;left:50px;top:50px;width:100px;height:40px">OK</button></div></div></body></html>"#;
    let options = SessionOptions::new(html, "", 400.0, 300.0).with_scale(1.0);
    let mut session = RuntimeSession::new(options).expect("启动会话");
    let _ = session.tick(16.0).expect("tick");
    assert_eq!(
        session.eval("document.elementFromPoint(70,60).id"),
        "ok",
        "上层覆盖层应命中自身而非底层深嵌套元素"
    );
    let outcome = session.apply(Action::Pointer {
        x: 70.0,
        y: 60.0,
        kind: PointerKind::Click,
    });
    assert_eq!(outcome.value, "BUTTON#ok");
}

#[test]
fn inline_block_buttons_shrink_to_fit_on_one_line() {
    let html = r#"<html><body style="margin:0;padding:0"><div style="width:400px"><button id="a" style="display:inline-block;box-sizing:border-box;min-width:70px;padding:0">关闭</button><button id="b" style="display:inline-block;box-sizing:border-box;min-width:70px;padding:0;margin-left:10px">导入</button></div></body></html>"#;
    let options = SessionOptions::new(html, "", 400.0, 300.0).with_scale(1.0);
    let mut session = RuntimeSession::new(options).expect("启动会话");
    let _ = session.tick(16.0).expect("tick");
    let wa: f32 = session
        .eval("document.getElementById('a').getBoundingClientRect().width.toFixed(2)")
        .parse()
        .expect("wa");
    let wb: f32 = session
        .eval("document.getElementById('b').getBoundingClientRect().width.toFixed(2)")
        .parse()
        .expect("wb");
    let info = session.eval(
        "(function(){var a=document.getElementById('a').getBoundingClientRect();var b=document.getElementById('b').getBoundingClientRect();return [a.x,a.y,b.x,b.y].join(',');})()",
    );
    let vals: Vec<f32> = info
        .split(',')
        .filter_map(|v| v.parse::<f32>().ok())
        .collect();
    assert_eq!(vals.len(), 4, "{info}");
    assert!(wa <= 100.0, "按钮 A 应 shrink-to-fit，实际宽度 {wa}");
    assert!(wb <= 100.0, "按钮 B 应 shrink-to-fit，实际宽度 {wb}");
    assert!((vals[0] - 0.0).abs() < 0.5, "A x={}", vals[0]);
    assert!(
        (vals[2] - (wa + 10.0)).abs() < 0.5,
        "B 应在 A 右侧 10px，x={} wa={wa}",
        vals[2]
    );
    assert!((vals[1] - vals[3]).abs() < 0.5, "两个按钮应在同一行");
}

#[test]
fn pointer_events_none_overlay_does_not_steal_hits_or_focus() {
    // 回归：隐藏 Popup（opacity:0 + pointer-events:none）位于输入框上方时，
    // 既不能拦截点击焦点，后代也不能（pointer-events 继承）。
    let html = r#"<html><body style="margin:0;padding:0">
        <input id="q" style="position:absolute;left:0;top:0;width:200px;height:30px;display:block" value="">
        <div id="popup" style="position:absolute;left:0;top:0;width:300px;height:40px;pointer-events:none">
            <div id="panel" style="width:300px;height:40px"></div>
        </div>
        <div id="ghost" style="position:absolute;left:0;top:0;width:300px;height:40px;visibility:hidden"></div>
    </body></html>"#;
    let options = SessionOptions::new(html, "", 400.0, 300.0).with_scale(1.0);
    let mut session = RuntimeSession::new(options).expect("会话");
    let _ = session.tick(16.0).expect("tick");
    let _ = session.apply(Action::Pointer {
        x: 100.0,
        y: 15.0,
        kind: PointerKind::PointerDown,
    });
    assert_eq!(
        session.eval("String((document.activeElement && document.activeElement.id) || '')"),
        "q",
        "pointer-events:none 的隐藏浮层与 hidden 元素不应抢走输入框焦点"
    );
    assert_eq!(
        session
            .eval("(function(){var e=document.elementFromPoint(100,15);return e ? e.id : '';})()"),
        "q",
        "JS elementFromPoint 也应跳过 pointer-events:none / visibility:hidden 的盒"
    );
}

#[test]
fn pointer_focus_and_keyboard_editing_updates_text_controls() {
    let html = r#"<html><body style="margin:0;padding:0"><input id="i" style="display:block;width:200px;height:30px" value=""><textarea id="t" style="display:block;width:200px;height:60px"></textarea></body></html>"#;
    let options = SessionOptions::new(html, "", 400.0, 300.0).with_scale(1.0);
    let mut session = RuntimeSession::new(options).expect("会话");
    let _ = session.tick(16.0).expect("tick");
    session.eval(
        "window.__inputEvents=0; document.getElementById('i').addEventListener('input', function(){window.__inputEvents++;}); document.getElementById('t').addEventListener('input', function(){window.__tEvents=(window.__tEvents||0)+1;});",
    );

    let _ = session.apply(Action::Pointer {
        x: 10.0,
        y: 10.0,
        kind: PointerKind::PointerDown,
    });
    assert_eq!(
        session.eval("String((document.activeElement && document.activeElement.id) || '')"),
        "i"
    );
    session.dispatch_key_with_text("a", "KeyA", KeyKind::KeyDown, Some("a"));
    session.dispatch_key_with_text("b", "KeyB", KeyKind::KeyDown, Some("b"));
    assert_eq!(session.eval("document.getElementById('i').value"), "ab");
    assert_eq!(
        session.eval("document.getElementById('i').getAttribute('value')"),
        "ab",
        "输入值需同步到 DOM value 属性，布局才能渲染出来"
    );
    assert_eq!(session.eval("String(window.__inputEvents)"), "2");
    session.dispatch_key_with_text("Backspace", "Backspace", KeyKind::KeyDown, None);
    assert_eq!(session.eval("document.getElementById('i').value"), "a");
    assert_eq!(
        session.eval("document.getElementById('i').getAttribute('value')"),
        "a"
    );
    session.dispatch_text_input("中");
    assert_eq!(session.eval("document.getElementById('i').value"), "a中");
    assert_eq!(
        session.eval("document.getElementById('i').getAttribute('value')"),
        "a中"
    );

    let _ = session.apply(Action::Pointer {
        x: 10.0,
        y: 45.0,
        kind: PointerKind::PointerDown,
    });
    assert_eq!(
        session.eval("String((document.activeElement && document.activeElement.id) || '')"),
        "t"
    );
    session.dispatch_key_with_text("x", "KeyX", KeyKind::KeyDown, Some("x"));
    session.dispatch_key_with_text("Enter", "Enter", KeyKind::KeyDown, None);
    session.dispatch_key_with_text("y", "KeyY", KeyKind::KeyDown, Some("y"));
    assert_eq!(session.eval("document.getElementById('t').value"), "x\ny");
    assert_eq!(session.eval("String(window.__tEvents)"), "3");
}

#[test]
fn cursor_at_follows_css_and_servo_ua_defaults() {
    let html = r#"<html><body style="margin:0;padding:0"><input id="text" style="display:block;width:100px;height:20px;padding:0;border:0"><input id="check" type="checkbox" style="display:block;width:20px;height:20px;padding:0;margin:0;border:0"><div id="ptr" style="width:100px;height:40px;cursor:pointer"></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 200.0, 200.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");
    assert_eq!(
        session.cursor_at(10.0, 10.0),
        CursorKind::Text,
        "文本 input 按 Servo UA 默认 cursor:text"
    );
    assert_eq!(
        session.cursor_at(10.0, 25.0),
        CursorKind::Default,
        "checkbox 按 Servo UA 默认 cursor:default"
    );
    assert_eq!(
        session.cursor_at(10.0, 50.0),
        CursorKind::Pointer,
        "CSS cursor:pointer 生效"
    );
    assert_eq!(session.cursor_at(190.0, 190.0), CursorKind::Default);
}

#[test]
fn focused_input_exposes_ime_cursor_rect() {
    let html = r#"<html><body style="margin:0;padding:0"><input id="i" style="display:block;width:120px;height:20px;padding:0;border:0" value="ab"></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 200.0, 100.0).with_scale(1.0))
            .expect("会话");
    assert!(session.ime_cursor_rect_css().is_none());
    session.eval("document.getElementById('i').focus()");
    let _ = session.tick(16.0).expect("tick");
    let rect = session
        .ime_cursor_rect_css()
        .expect("focused input caret rect");
    assert!(rect.0 >= 0.0 && rect.1 >= 0.0);
    assert!(rect.2 >= 1.0 && rect.3 >= 1.0);
}

#[test]
fn input_drag_selection_supports_backward_direction() {
    let html = r#"<html><body style="margin:0;padding:0"><input id="i" style="display:block;width:160px;height:20px;padding:0;border:0;font-size:16px;line-height:20px" value="abcd"></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 400.0, 100.0).with_scale(1.0))
            .expect("会话");
    session.eval("document.getElementById('i').focus()");
    let _ = session.tick(16.0).expect("tick");

    let (end_x, y, _, _) = session.ime_cursor_rect_css().expect("caret rect");
    let selection = |session: &mut RuntimeSession| -> String {
        session.eval(
            "String(document.getElementById('i').selectionStart)+','+String(document.getElementById('i').selectionEnd)+','+String(document.getElementById('i').selectionDirection)",
        )
    };

    // 在文本右端按下：caret 落在末尾，选区折叠。
    session.dispatch_pointer(end_x + 5.0, y, PointerKind::PointerDown);

    assert_eq!(selection(&mut session), "4,4,none");

    // 向左拖到最左：选区 [0,4]，方向 backward（模拟从右到左拖选）。
    session.dispatch_pointer(0.0, y, PointerKind::PointerMove);

    assert_eq!(selection(&mut session), "0,4,backward");

    // 抬起结束拖选；再次移动不应改变选区。
    session.dispatch_pointer(0.0, y, PointerKind::PointerUp);
    session.dispatch_pointer(end_x + 5.0, y, PointerKind::PointerMove);
    assert_eq!(selection(&mut session), "0,4,backward");
}

#[test]
fn plain_mouse_move_updates_hover_background_on_list_items() {
    let html = r#"<html><body style="margin:0;padding:0"><div id="a" class="item">A</div><div id="b" class="item">B</div></body></html>"#;
    let css = ".item{height:20px;background:rgb(1,1,1)} .item:hover{background:rgb(2,2,2)}";
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, css, 200.0, 100.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");

    let bg = |session: &RuntimeSession, selector: &str| -> String {
        let dump: serde_json::Value =
            serde_json::from_str(&session.dump_diagnostics_json(&[selector])).expect("json");
        dump["entries"][0]["l2"]["background_color"]
            .as_str()
            .unwrap_or("null")
            .to_owned()
    };

    // 初始：两项都是默认底色。
    assert!(bg(&session, "#a").contains("1,1,1"));
    assert!(bg(&session, "#b").contains("1,1,1"));

    // 普通鼠标移动（无按键）到第二项：只有第二项变 hover 底色。
    assert!(session.update_hover(10.0, 30.0));
    assert!(bg(&session, "#a").contains("1,1,1"));
    assert!(bg(&session, "#b").contains("2,2,2"));

    // 停在同一项内再移动：hover 未变化，不标脏。
    assert!(!session.update_hover(12.0, 32.0));

    // 移到第一项：hover 转移。
    assert!(session.update_hover(10.0, 10.0));
    assert!(bg(&session, "#a").contains("2,2,2"));
    assert!(bg(&session, "#b").contains("1,1,1"));
}

#[test]
fn hover_reveals_child_actions_via_ancestor_state_rule() {
    // 列表行默认隐藏操作按钮，靠 `.row:hover .actions{display:flex}` 悬停显示。
    // 回归：祖先 hover 让主体计算样式变化（display:none→flex），但主体不在
    // Document 的 dirty 列表里；增量布局必须同步这些 style-changed 节点，
    // 否则纯鼠标 hover 时按钮永远不出现（之前双击触发行 DOM 更新才出现）。
    let html = r#"<html><body style="margin:0;padding:0"><div id="row" class="row"><span id="name">歌名</span><div id="actions" class="actions"><button id="play" class="compact-action">播放</button></div></div></body></html>"#;
    let css = ".row{height:32px;display:flex;align-items:center} .actions{display:none;width:40px;height:20px} .compact-action{width:20px;height:20px;display:block;padding:0} .row:hover .actions{display:flex}";
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, css, 200.0, 100.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");

    let rect = |session: &mut RuntimeSession, id: &str| -> [f32; 4] {
        let raw = session.eval(&format!(
            "(function(){{var e=document.getElementById('{id}');if(!e)return '[]';var r=e.getBoundingClientRect();return JSON.stringify([r.left,r.top,r.width,r.height]);}})()"
        ));
        let value: Vec<f32> = serde_json::from_str(&raw).unwrap_or_default();
        [
            value.first().copied().unwrap_or(0.0),
            value.get(1).copied().unwrap_or(0.0),
            value.get(2).copied().unwrap_or(0.0),
            value.get(3).copied().unwrap_or(0.0),
        ]
    };

    let r0 = rect(&mut session, "actions");
    assert!(
        r0[2] == 0.0 && r0[3] == 0.0,
        "action 区初始 display:none，应为 0 尺寸：{r0:?}"
    );

    // 鼠标移到行内文字（不是 action 区自身）：祖先 :hover 生效，
    // action 区应变为 40×20 并完成布局。
    assert!(session.update_hover(10.0, 10.0));
    let _ = session.tick(16.0).expect("tick hover");
    let r1 = rect(&mut session, "actions");
    assert!(
        r1[2] > 39.0 && r1[3] > 19.0,
        "hover 后 action 区应显示并完成布局（display:flex）：{r1:?}"
    );

    // 鼠标移出：action 区重新隐藏（样式回到 display:none）。
    assert!(session.update_hover(150.0, 90.0));
    let _ = session.tick(16.0).expect("tick out");
    let r2 = rect(&mut session, "actions");
    assert!(
        r2[2] == 0.0 && r2[3] == 0.0,
        "离开后 action 区应隐藏：{r2:?}"
    );
    // 隐藏后的子按钮也不能以「幽灵盒」残留（仍被 convert_box 用旧 taffy 布局
    // 画在父盒原点附近），否则会看到错位的 ▶ + ⋯ 图标。
    let p2 = rect(&mut session, "play");
    assert!(
        p2[2] == 0.0 && p2[3] == 0.0,
        "隐藏后按钮子节点不应再布局/绘制：{p2:?}"
    );

    // 再次移入：action 区与内部按钮恢复正常布局。
    assert!(session.update_hover(10.0, 10.0));
    let _ = session.tick(16.0).expect("tick hover again");
    let r3 = rect(&mut session, "actions");
    let p3 = rect(&mut session, "play");
    assert!(
        r3[2] > 39.0 && p3[2] > 0.0 && p3[0] >= r3[0] - 1.0,
        "重新 hover 后按钮应在 action 区内正常布局：actions={r3:?} play={p3:?}"
    );
}

#[test]
fn light_mousemove_dispatches_dom_event_and_avoids_redundant_dirty() {
    let html = r#"<html><body style="margin:0;padding:0"><div id="a" class="item">A</div><div id="b" class="item">B</div></body></html>"#;
    let css = ".item{height:20px} .item:hover{color:rgb(2,2,2)}";
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, css, 200.0, 100.0).with_scale(1.0))
            .expect("会话");
    session.eval(
        "window.__moves=[]; document.addEventListener('mousemove', function(e){ window.__moves.push([e.target.id, Math.round(e.clientX), Math.round(e.clientY)]); });",
    );
    let _ = session.tick(16.0).expect("tick");

    // 第一次移到第二项：hover 变化 + DOM mousemove 事件派发。
    assert!(session.dispatch_mousemove_light(10.0, 30.0));
    assert_eq!(session.eval("String(window.__moves.length)"), "1");
    assert_eq!(session.eval("String(window.__moves[0][0])"), "b");
    assert_eq!(session.eval("String(window.__moves[0][1])"), "10");
    assert_eq!(session.eval("String(window.__moves[0][2])"), "30");

    // 同一项内再移动：仍派发 mousemove，但 hover 未变化 → 不标脏。
    assert!(!session.dispatch_mousemove_light(12.0, 32.0));
    assert_eq!(session.eval("String(window.__moves.length)"), "2");

    // JS 监听器改 DOM（revision 变化）→ 补标脏并反映在返回值。
    let mut session2 =
        RuntimeSession::new(SessionOptions::new(html, css, 200.0, 100.0).with_scale(1.0))
            .expect("会话2");
    session2.eval(
        "window.__n=0; document.addEventListener('mousemove', function(){ document.getElementById('a').setAttribute('data-n', String(++window.__n)); });",
    );
    let _ = session2.tick(16.0).expect("tick2");
    assert!(session2.dispatch_mousemove_light(10.0, 10.0));
    assert_eq!(
        session2.eval("document.getElementById('a').getAttribute('data-n')"),
        "1"
    );
}

#[test]
fn mousemove_synthesizes_hover_events_titlebar_button_style() {
    // 模拟自绘标题栏按钮：容器监听 mouseover/mouseout，用 e.target 切换 hover class。
    let html = r#"<html><body style="margin:0;padding:0"><div id="bar"><button id="a" style="display:inline-block;width:40px;height:20px;padding:0;border:0">A</button><button id="b" style="display:inline-block;width:40px;height:20px;padding:0;border:0">B</button></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 200.0, 100.0).with_scale(1.0))
            .expect("会话");
    session.eval(
        "window.__log=[]; var bar=document.getElementById('bar'); \
         bar.addEventListener('mouseover', function(e){ window.__log.push('over:'+(e.target.id||'?')); e.target.className='hover'; }); \
         bar.addEventListener('mouseout', function(e){ window.__log.push('out:'+(e.target.id||'?')); e.target.className=''; }); \
         document.getElementById('a').addEventListener('mouseenter', function(){ window.__log.push('enter:a'); }); \
         document.getElementById('a').addEventListener('mouseleave', function(){ window.__log.push('leave:a'); });",
    );
    let _ = session.tick(16.0).expect("tick");

    // 首次移到按钮 a：over + enter，class 置 hover。
    session.dispatch_mousemove_light(10.0, 10.0);
    let log = session.eval("window.__log.join(',')");
    assert!(log.contains("over:a"), "log={log}");
    assert!(log.contains("enter:a"), "log={log}");
    assert_eq!(
        session.eval("document.getElementById('a').className"),
        "hover"
    );

    // 移到按钮 b：a 收到 out + leave，b 收到 over。
    session.dispatch_mousemove_light(50.0, 10.0);
    let log = session.eval("window.__log.join(',')");
    assert!(log.contains("out:a"), "log={log}");
    assert!(log.contains("leave:a"), "log={log}");
    assert!(log.contains("over:b"), "log={log}");
    assert_eq!(session.eval("document.getElementById('a').className"), "");
}

#[test]
fn wheel_scrolls_nearest_overflow_container_and_offsets_children() {
    let html = r#"<html><body style="margin:0;padding:0"><div id="s" style="width:100px;height:50px;overflow:auto"><div id="child" style="height:200px;width:100px"></div></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 200.0, 200.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");
    let before = session.eval("String(document.getElementById('child').getBoundingClientRect().y)");
    let outcome = session.apply(Action::Wheel {
        x: 10.0,
        y: 10.0,
        dx: 0.0,
        dy: 20.0,
    });
    assert!(
        outcome.value.contains("s"),
        "应命中滚动容器：{}",
        outcome.value
    );
    assert_eq!(
        session.eval("String(document.getElementById('s').scrollTop)"),
        "20"
    );
    let _ = session.tick(16.0).expect("tick after wheel");
    let after = session.eval("String(document.getElementById('child').getBoundingClientRect().y)");
    let before_y: f32 = before.parse().expect("before y");
    let after_y: f32 = after.parse().expect("after y");
    assert_eq!(
        (before_y - after_y) as i32,
        20,
        "滚动后子盒应上移 20px（{before} -> {after}）"
    );
}

#[test]
fn repeated_wheel_scrolls_reach_bottom() {
    // 容器 50、内容 200 → 最大 scrollTop=150；连续滚动必须能到底。
    // 回归：scrollHeight 若按已平移的子盒算，会随 scrollTop 递减、永远滚不到底。
    let html = r#"<html><body style="margin:0;padding:0"><div id="s" style="width:100px;height:50px;overflow:auto"><div id="child" style="height:200px;width:100px"></div></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 200.0, 200.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");
    assert_eq!(
        session.eval("String(document.getElementById('s').scrollHeight)"),
        "200"
    );
    for _ in 0..10 {
        session.apply(Action::Wheel {
            x: 10.0,
            y: 10.0,
            dx: 0.0,
            dy: 20.0,
        });
        let _ = session.tick(16.0).expect("tick after wheel");
    }
    assert_eq!(
        session.eval("String(document.getElementById('s').scrollTop)"),
        "150",
        "连续滚动应到达底部最大 scrollTop"
    );
    assert_eq!(
        session.eval("String(document.getElementById('s').scrollHeight)"),
        "200",
        "scrollHeight 不应随滚动缩水"
    );
}

#[test]
fn scroll_height_counts_pointer_events_none_content() {
    // 虚拟列表滚动时内容层会设 pointer-events:none（VirtualizedList contentStyle）。
    // 这类盒不入命中测试，但必须仍在 layoutRects 里撑起 scrollHeight，否则滚不到底。
    let html = r#"<html><body style="margin:0;padding:0"><div id="s" style="width:100px;height:50px;overflow:auto"><div id="content" style="height:200px;pointer-events:none;width:100px"></div></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 200.0, 200.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");
    assert_eq!(
        session.eval("String(document.getElementById('s').scrollHeight)"),
        "200",
        "pointer-events:none 的内容仍应计入 scrollHeight"
    );
    // 不可命中：elementFromPoint 不应返回 content。
    let hit = session.eval(
        "(function(){var el=document.elementFromPoint(10,10); return el ? (el.id || el.tagName) : 'none'})()",
    );
    assert_ne!(
        hit, "content",
        "pointer-events:none 不应被 elementFromPoint 命中"
    );
    for _ in 0..10 {
        session.apply(Action::Wheel {
            x: 10.0,
            y: 10.0,
            dx: 0.0,
            dy: 20.0,
        });
        let _ = session.tick(16.0).expect("tick after wheel");
    }
    assert_eq!(
        session.eval("String(document.getElementById('s').scrollTop)"),
        "150",
        "内容层 pointer-events:none 时仍能滚到底"
    );
}

#[test]
fn clean_tick_reuses_cached_scene_rc_across_consecutive_frames() {
    let mut session = session();
    let first = session.tick(16.0).expect("tick1");
    let second = session.tick(16.0).expect("tick2");
    assert!(
        Rc::ptr_eq(&first.scene, &second.scene),
        "无变化 tick 应复用同一 Scene Rc"
    );
    let third = session.tick(16.0).expect("tick3");
    assert!(
        Rc::ptr_eq(&first.scene, &third.scene),
        "缓存命中后必须把 last_scene 续到下一帧，不能隔帧全量重建"
    );
}

#[test]
fn wheel_at_scroll_boundary_does_not_dirty_clean_session() {
    let html = r#"<html><body style="margin:0;padding:0"><div id="s" style="width:100px;height:50px;overflow:auto"><div id="child" style="height:60px;width:100px"></div></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 200.0, 200.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");
    // 内容 60、容器 50 → 最大 scrollTop=10。一次滚到底。
    session.apply(Action::Wheel {
        x: 10.0,
        y: 10.0,
        dx: 0.0,
        dy: 20.0,
    });
    let _ = session.tick(16.0).expect("tick after scroll");
    assert_eq!(
        session.eval("String(document.getElementById('s').scrollTop)"),
        "10"
    );
    assert!(!session.needs_redraw(), "滚动后已消费应空闲");
    // 已到底再滚：scrollTop 不变 → 不标脏、不触发整帧重建。
    session.apply(Action::Wheel {
        x: 10.0,
        y: 10.0,
        dx: 0.0,
        dy: 20.0,
    });
    assert_eq!(
        session.eval("String(document.getElementById('s').scrollTop)"),
        "10"
    );
    assert!(!session.needs_redraw(), "到底后的空滚不应把 Clean 会话标脏");
}

#[test]
fn hover_follows_scrolled_content_after_layout_without_mouse_move() {
    let html = r#"<html><body style="margin:0;padding:0"><div id="s" style="width:100px;height:40px;overflow:auto"><div id="a" class="item">A</div><div id="b" class="item">B</div><div id="c" class="item">C</div></div></body></html>"#;
    let css = ".item{height:20px;background:rgb(1,1,1)} .item:hover{background:rgb(2,2,2)}";
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, css, 200.0, 100.0).with_scale(1.0))
            .expect("会话");
    session.eval(
        "window.__hover=[]; var s=document.getElementById('s'); \
         s.addEventListener('mouseover', function(e){ window.__hover.push('over:'+(e.target.id||'?')); }); \
         s.addEventListener('mouseout', function(e){ window.__hover.push('out:'+(e.target.id||'?')); });",
    );
    let _ = session.tick(16.0).expect("tick");

    let bg = |session: &RuntimeSession, selector: &str| -> String {
        let dump: serde_json::Value =
            serde_json::from_str(&session.dump_diagnostics_json(&[selector])).expect("json");
        dump["entries"][0]["l2"]["background_color"]
            .as_str()
            .unwrap_or("null")
            .to_owned()
    };

    // 指针移到第二项 b（y=30）：只有 b 变 hover 底色。
    assert!(session.dispatch_mousemove_light(10.0, 30.0));
    let _ = session.tick(16.0).expect("tick after move");
    assert!(bg(&session, "#b").contains("2,2,2"));
    assert!(bg(&session, "#a").contains("1,1,1"));

    // 指针不动，滚轮向下 20px：b 上移离开指针，c 来到指针下（y=30）。
    // 布局后必须按新 hit_rects 重算 hover 并补发边界事件。
    session.apply(Action::Wheel {
        x: 10.0,
        y: 30.0,
        dx: 0.0,
        dy: 20.0,
    });
    let _ = session.tick(16.0).expect("tick after scroll");
    assert!(
        bg(&session, "#b").contains("1,1,1"),
        "滚出指针的旧行应取消 hover 底色"
    );
    assert!(
        bg(&session, "#c").contains("2,2,2"),
        "滚到指针下的新行应获得 hover 底色"
    );
    let log = session.eval("window.__hover.join(',')");
    assert!(log.contains("out:b"), "应补发旧 hover 的 mouseout：{log}");
    assert!(log.contains("over:c"), "应补发新 hover 的 mouseover：{log}");
}

#[test]
fn hover_resyncs_when_pointer_events_restored_after_scroll_settles() {
    // 模拟 lx-music 虚拟列表：滚动期间 content 设 pointer-events:none，
    // 停止后恢复；恢复时没有鼠标移动，仍应按当前指针位置重新 hover。
    let html = r#"<html><body style="margin:0;padding:0"><div id="s" style="width:100px;height:40px;overflow:auto"><div id="list"><div id="a" class="item">A</div><div id="b" class="item">B</div></div></div></body></html>"#;
    let css = ".item{height:20px;background:rgb(1,1,1)} .item:hover{background:rgb(2,2,2)}";
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, css, 200.0, 100.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");
    let bg = |session: &RuntimeSession, selector: &str| -> String {
        let dump: serde_json::Value =
            serde_json::from_str(&session.dump_diagnostics_json(&[selector])).expect("json");
        dump["entries"][0]["l2"]["background_color"]
            .as_str()
            .unwrap_or("null")
            .to_owned()
    };

    assert!(session.dispatch_mousemove_light(10.0, 30.0));
    let _ = session.tick(16.0).expect("tick after move");
    assert!(bg(&session, "#b").contains("2,2,2"));

    // 滚动开始：content 变 pointer-events:none（行盒不可命中）。
    session.eval("document.getElementById('list').style.pointerEvents='none'");
    let _ = session.tick(16.0).expect("tick pointer-events none");
    assert!(
        bg(&session, "#b").contains("1,1,1"),
        "行不可命中时旧 hover 应被清掉"
    );

    // 滚动停止：恢复 pointer-events（无鼠标移动）。
    session.eval("document.getElementById('list').style.pointerEvents=''");
    let _ = session.tick(16.0).expect("tick restore");
    assert!(
        bg(&session, "#b").contains("2,2,2"),
        "pointer-events 恢复后应按静止指针位置重新 hover"
    );
}

#[test]
fn scroll_measure_cache_invalidates_on_layout_revision_change() {
    let html = r#"<html><body style="margin:0;padding:0"><div id="s" style="width:100px;height:50px;overflow:auto"><div id="child" style="height:200px;width:100px"></div></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 200.0, 200.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");
    assert_eq!(
        session.eval("String(document.getElementById('s').scrollHeight)"),
        "200"
    );
    // 内容高度变化 → layout_revision 变 → 缓存必须失效并返回新值。
    session.eval("document.getElementById('child').style.height='80px'");
    let _ = session.tick(16.0).expect("tick after resize");
    assert_eq!(
        session.eval("String(document.getElementById('s').scrollHeight)"),
        "80"
    );
    // 滚动（仅平移，layout_revision 不变）后 scrollHeight 仍保持正确。
    session.apply(Action::Wheel {
        x: 10.0,
        y: 10.0,
        dx: 0.0,
        dy: 10.0,
    });
    let _ = session.tick(16.0).expect("tick after scroll");
    assert_eq!(
        session.eval("String(document.getElementById('s').scrollHeight)"),
        "80"
    );
}

#[test]
fn scroll_by_shifts_container_without_synthetic_wheel_event() {
    let html = r#"<html><body style="margin:0;padding:0"><div id="s" style="width:100px;height:50px;overflow:auto"><div id="child" style="height:200px;width:100px"></div></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 200.0, 200.0).with_scale(1.0))
            .expect("会话");
    session.eval(
        "window.__w=0; window.__sc=0; var s=document.getElementById('s'); \
         s.addEventListener('wheel', function(){ window.__w++; }); \
         s.addEventListener('scroll', function(){ window.__sc++; });",
    );
    let _ = session.tick(16.0).expect("tick");
    assert!(session.scroll_by(10.0, 10.0, 0.0, 20.0), "应命中滚动容器");
    let _ = session.tick(16.0).expect("tick after scroll_by");
    assert_eq!(
        session.eval("String(document.getElementById('s').scrollTop)"),
        "20"
    );
    assert_eq!(
        session.eval("String(window.__w)"),
        "0",
        "不应合成 WheelEvent"
    );
    assert_eq!(
        session.eval("String(window.__sc)"),
        "1",
        "应正常派发 scroll"
    );
}

#[test]
fn scrollbar_thumb_can_be_dragged_with_mouse() {
    let html = r#"<html><body style="margin:0;padding:0"><div id="s" style="width:100px;height:100px;overflow-y:auto"><div id="child" style="height:400px;width:100px"></div></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 200.0, 200.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");
    // 轨道 x=94..100, y=0..100；内容 400/容器 100 → 滑块高 25、行程 75、max_scroll=300。
    assert!(session.pointer_is_scrollbar(97.0, 10.0), "应命中滚动条");
    assert!(
        !session.pointer_is_scrollbar(50.0, 10.0),
        "内容区不应命中滚动条"
    );

    // 按下滑块（y=10，抓取偏移 10），拖到 y=85 → 滑块顶 75 → scrollTop=300。
    assert!(session.scrollbar_drag_start(97.0, 10.0));
    assert!(session.scrollbar_drag_move(97.0, 85.0));
    let _ = session.tick(16.0).expect("tick after drag");
    let top: f32 = session
        .eval("String(document.getElementById('s').scrollTop)")
        .parse()
        .expect("scrollTop");
    assert!(
        (top - 300.0).abs() < 0.5,
        "拖到底 scrollTop 应为 300：{top}"
    );

    // 拖到中间：y=47.5 → 滑块顶 37.5 → scrollTop=150。
    session.scrollbar_drag_move(97.0, 47.5);
    let _ = session.tick(16.0).expect("tick middle");
    let mid: f32 = session
        .eval("String(document.getElementById('s').scrollTop)")
        .parse()
        .expect("scrollTop");
    assert!(
        (mid - 150.0).abs() < 0.5,
        "拖到中间 scrollTop 应为 150：{mid}"
    );
    session.scrollbar_drag_end();
    assert!(
        !session.scrollbar_drag_move(97.0, 20.0),
        "结束后移动不应再滚动"
    );

    // 点击轨道（滑块外，y=80）→ 滑块中心跳到点击处（顶 67.5）→ scrollTop=270。
    assert!(session.scrollbar_drag_start(97.0, 80.0));
    let _ = session.tick(16.0).expect("tick track click");
    let jumped: f32 = session
        .eval("String(document.getElementById('s').scrollTop)")
        .parse()
        .expect("scrollTop");
    assert!((jumped - 270.0).abs() < 0.5, "轨道点击应跳到 270：{jumped}");
    session.scrollbar_drag_end();
}

#[test]
fn scrollbar_drag_resolves_live_geometry_during_drag() {
    let html = r#"<html><body style="margin:0;padding:0"><div id="s" style="width:100px;height:100px;overflow-y:auto"><div id="child" style="height:400px;width:100px"></div></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 200.0, 200.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");
    // 初始：内容 400/容器 100 → 滑块高 25、行程 75、max_scroll=300；在 y=10 按下滑块（抓取偏移 10）。
    assert!(session.scrollbar_drag_start(97.0, 10.0));

    // 拖拽期间内容变高到 800：应改用最新几何（滑块高 24、行程 76、max_scroll=700），
    // 而不是按按下时的旧快照（25/75/300）换算。
    session.eval(
        "document.getElementById('child').setAttribute('style', 'height:800px;width:100px');",
    );
    let _ = session.tick(16.0).expect("tick after grow");
    assert!(session.scrollbar_drag_move(97.0, 85.0));
    let _ = session.tick(16.0).expect("tick after move");
    let top: f32 = session
        .eval("String(document.getElementById('s').scrollTop)")
        .parse()
        .expect("scrollTop");
    let expected = (75.0 / 76.0) * 700.0;
    assert!(
        (top - expected).abs() < 0.5,
        "应按最新滚动条几何换算（期望 {expected}，实际 {top}）"
    );
    session.scrollbar_drag_end();
}

#[test]
fn cursor_auto_respects_user_select_none_on_music_list_text() {
    let html = r#"<html><body style="margin:0;padding:0;user-select:none"><div id="row" style="width:120px;height:30px;font-size:12px;line-height:16px">歌曲标题</div><div id="ptr" style="width:120px;height:30px;cursor:pointer;font-size:12px;line-height:16px">指针行</div><div id="sel" style="width:120px;height:30px;user-select:text;font-size:12px;line-height:16px">可选文字</div><input id="edit" style="display:block;width:120px;height:20px;padding:0;border:0"></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 200.0, 200.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");
    assert_eq!(
        session.cursor_at(5.0, 5.0),
        CursorKind::Default,
        "body user-select:none 下，列表文本的 cursor:auto 不应显示 I-beam"
    );
    assert_eq!(
        session.cursor_at(5.0, 35.0),
        CursorKind::Pointer,
        "列表项显式 cursor:pointer 仍优先"
    );
    assert_eq!(
        session.cursor_at(5.0, 65.0),
        CursorKind::Text,
        "user-select:text 的文本保持 I-beam"
    );
    assert_eq!(
        session.cursor_at(5.0, 95.0),
        CursorKind::Text,
        "文本输入框忽略 user-select:none，仍为 I-beam"
    );
}

#[test]
fn focused_input_caret_blinks_with_servo_period_and_clears_on_blur() {
    let html = r#"<html><body style="margin:0;padding:0"><input id="i" style="display:block;width:120px;height:20px;padding:0;border:0;font-size:10px;line-height:13px;color:rgb(1,2,3)" value="ab"></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 200.0, 100.0).with_scale(1.0))
            .expect("会话");
    let base = session.tick(16.0).expect("tick").scene.layers.len();

    session.eval("document.getElementById('i').focus()");
    let focused = session.tick(16.0).expect("tick");
    assert_eq!(focused.scene.layers.len(), base + 1, "聚焦后追加 caret 层");
    let caret_layer = focused.scene.layers.last().expect("caret 层");
    assert_eq!(caret_layer.rect.0[2], 1.0, "caret 宽 1 CSS px");
    assert!(caret_layer.rect.0[3] >= 12.0, "caret 高度跟随行盒");

    let hidden = session.tick(600.0).expect("tick");
    assert_eq!(hidden.scene.layers.len(), base, "600ms 后闪现相位隐藏");
    let shown = session.tick(600.0).expect("tick");
    assert_eq!(shown.scene.layers.len(), base + 1, "再 600ms 恢复显示");

    // 相位快到时移动选区（ArrowLeft）应重置周期为可见，而不是立即翻转隐藏。
    let _ = session.tick(590.0).expect("tick");
    session.dispatch_key_with_text("ArrowLeft", "ArrowLeft", KeyKind::KeyDown, None);
    let after_move = session.tick(16.0).expect("tick");
    assert_eq!(
        after_move.scene.layers.len(),
        base + 1,
        "选区变化重置 caret 闪烁相位"
    );

    let hidden2 = session.tick(600.0).expect("tick");
    assert_eq!(hidden2.scene.layers.len(), base);
    session.dispatch_key_with_text("ArrowLeft", "ArrowLeft", KeyKind::KeyDown, None);
    let revealed = session.tick(16.0).expect("tick");
    assert_eq!(
        revealed.scene.layers.len(),
        base + 1,
        "隐藏相位下移动光标立即显示"
    );

    session.eval("document.getElementById('i').blur()");
    let blurred = session.tick(16.0).expect("tick");
    assert_eq!(blurred.scene.layers.len(), base, "失焦后 caret 清除");
}

#[test]
fn input_keyboard_select_copy_cut_paste_and_undo() {
    let html = r#"<html><body style="margin:0;padding:0"><input id="i" style="display:block;width:200px;height:20px;padding:0;border:0;font-size:10px;line-height:13px" value="abc"></body></html>"#;
    let clipboard = Rc::new(RefCell::new(String::new()));
    let clip_host = Rc::clone(&clipboard);
    let host: zenith_runtime::ports::HostInvoke =
        Rc::new(RefCell::new(move |name: &str, payload: &str| {
            if name != "lx_clipboard" {
                return Err(format!("未知宿主调用：{name}"));
            }
            if let Some(text) = payload.strip_prefix('w') {
                *clip_host.borrow_mut() = text.to_owned();
                return Ok("true".to_owned());
            }
            if payload == "r" {
                let text = clip_host.borrow().clone();
                let escaped = text
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('\n', "\\n")
                    .replace('\r', "\\r");
                return Ok(format!("\"{escaped}\""));
            }
            Err(format!("未知剪贴板操作：{payload}"))
        }));
    let options = SessionOptions::new(html, "", 200.0, 100.0)
        .with_scale(1.0)
        .with_host_invoke(host);
    let mut session = RuntimeSession::new(options).expect("会话");
    let _ = session.tick(16.0).expect("tick");
    session.eval(
        "window.__mods=null; document.addEventListener('keydown', function(e){ if (e.key === 'a') window.__mods=[e.ctrlKey,e.shiftKey,e.altKey,e.metaKey]; }); document.getElementById('i').focus();",
    );
    let selection = |session: &mut RuntimeSession| -> String {
        session.eval(
            "String(document.getElementById('i').selectionStart)+','+String(document.getElementById('i').selectionEnd)+','+String(document.getElementById('i').selectionDirection)",
        )
    };
    let value = |session: &mut RuntimeSession| session.eval("document.getElementById('i').value");
    assert_eq!(
        selection(&mut session),
        "3,3,none",
        "focus 默认 caret 在末尾"
    );

    // Shift+ArrowLeft 两次：选区 [1,3]，方向 backward。
    session.dispatch_key_with_text_modifiers(
        "ArrowLeft",
        "ArrowLeft",
        KeyKind::KeyDown,
        None,
        false,
        true,
        false,
        false,
    );
    session.dispatch_key_with_text_modifiers(
        "ArrowLeft",
        "ArrowLeft",
        KeyKind::KeyDown,
        None,
        false,
        true,
        false,
        false,
    );
    assert_eq!(selection(&mut session), "1,3,backward");

    // Ctrl+C 复制选区 "bc"。
    session.dispatch_key_with_text_modifiers(
        "c",
        "KeyC",
        KeyKind::KeyDown,
        None,
        true,
        false,
        false,
        false,
    );
    assert_eq!(clipboard.borrow().as_str(), "bc");

    // Ctrl+A 全选，同时 KeyboardEvent.ctrlKey 应可见。
    session.dispatch_key_with_text_modifiers(
        "a",
        "KeyA",
        KeyKind::KeyDown,
        None,
        true,
        false,
        false,
        false,
    );
    assert_eq!(selection(&mut session), "0,3,forward");
    assert_eq!(
        session.eval("JSON.stringify(window.__mods)"),
        "[true,false,false,false]"
    );

    // Ctrl+X 剪切全部：value 清空、剪贴板为 "abc"。
    session.dispatch_key_with_text_modifiers(
        "x",
        "KeyX",
        KeyKind::KeyDown,
        None,
        true,
        false,
        false,
        false,
    );
    assert_eq!(value(&mut session), "");
    assert_eq!(
        session.eval("document.getElementById('i').getAttribute('value')"),
        ""
    );
    assert_eq!(clipboard.borrow().as_str(), "abc");
    assert_eq!(selection(&mut session), "0,0,none");

    // Ctrl+V 粘贴：恢复 "abc"，caret 移到末尾。
    session.dispatch_key_with_text_modifiers(
        "v",
        "KeyV",
        KeyKind::KeyDown,
        None,
        true,
        false,
        false,
        false,
    );
    assert_eq!(value(&mut session), "abc");
    assert_eq!(selection(&mut session), "3,3,none");

    // Ctrl+Z 撤销粘贴；Ctrl+Y 重做；Ctrl+Shift+Z 也可重做。
    session.dispatch_key_with_text_modifiers(
        "z",
        "KeyZ",
        KeyKind::KeyDown,
        None,
        true,
        false,
        false,
        false,
    );
    assert_eq!(value(&mut session), "");
    session.dispatch_key_with_text_modifiers(
        "y",
        "KeyY",
        KeyKind::KeyDown,
        None,
        true,
        false,
        false,
        false,
    );
    assert_eq!(value(&mut session), "abc");
    session.dispatch_key_with_text_modifiers(
        "z",
        "KeyZ",
        KeyKind::KeyDown,
        None,
        true,
        false,
        false,
        false,
    );
    assert_eq!(value(&mut session), "");
    session.dispatch_key_with_text_modifiers(
        "z",
        "KeyZ",
        KeyKind::KeyDown,
        None,
        true,
        true,
        false,
        false,
    );
    assert_eq!(value(&mut session), "abc");
}

#[test]
fn hit_test_respects_ancestor_overflow_clip_above_static_sibling() {
    // 复现播放详情（歌词）页：定位的 `.main` 在绘制顺序上盖过静态 `.footer`，
    // 其内部 `overflow:hidden` 的歌词区里溢出的占位盒虽然几何伸到页脚区域，
    // 但已被祖先裁剪，不能拦截页脚按钮的点击/悬停。
    let html = r#"<html><body style="margin:0;padding:0"><div id="page" style="position:relative;width:300px;height:200px"><div id="main" style="position:relative;height:150px"><div id="clip" style="height:150px;overflow:hidden"><div id="overflow" style="height:300px;width:300px"></div></div></div><div id="footer" style="height:50px"><button id="btn" style="width:80px;height:20px">x</button></div></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 300.0, 200.0).with_scale(1.0))
            .expect("会话");
    session.eval(
        "window.__clicks = []; \
         document.getElementById('overflow').addEventListener('click', function(){ window.__clicks.push('overflow'); }); \
         document.getElementById('btn').addEventListener('click', function(){ window.__clicks.push('btn'); });",
    );
    let _ = session.tick(16.0).expect("tick");

    // 自身几何仍是未裁剪尺寸（getBoundingClientRect / scrollHeight 口径不变）。
    assert_eq!(
        session.eval("String(document.getElementById('overflow').getBoundingClientRect().height)"),
        "300"
    );
    // 裁剪区内仍命中溢出盒；裁剪区外（页脚按钮处）应命中按钮，而非溢出的歌词占位盒。
    assert_eq!(
        session.eval("String(document.elementFromPoint(20, 60).id)"),
        "overflow",
        "裁剪区内溢出的子盒仍可命中"
    );
    assert_eq!(
        session.eval("String(document.elementFromPoint(20, 160).id)"),
        "btn",
        "祖先 overflow:hidden 裁剪区外的按钮应可命中"
    );

    // 端到端点击：裁剪区外按钮收到 click，不会被已裁剪的溢出盒抢走。
    session.dispatch_pointer(20.0, 160.0, PointerKind::Click);
    assert_eq!(
        session.eval("JSON.stringify(window.__clicks)"),
        r#"["btn"]"#
    );
    session.dispatch_pointer(20.0, 60.0, PointerKind::Click);
    assert_eq!(
        session.eval("JSON.stringify(window.__clicks)"),
        r#"["btn","overflow"]"#
    );
}

#[test]
fn pointer_events_synthesize_mouse_compat_and_offset() {
    // 复现音量/进度滑条：组件用 @mousedown + document 的 mousemove/mouseup 拖拽，
    // 并用 `event.offsetX / clientWidth` 计算位置。宿主只派发 pointer* + click，
    // 必须补兼容 MouseEvent 并填 offsetX/offsetY。
    let html = r#"<html><body style="margin:0;padding:0"><div id="mask" style="margin-left:50px;width:100px;height:20px"></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 300.0, 100.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");
    session.eval(
        "window.__drag = { events: [], value: -1, down: false }; \
         var mask = document.getElementById('mask'); \
         var downX = 0, downOffset = 0; \
         mask.addEventListener('pointerdown', function(){ window.__drag.events.push('pointerdown'); }); \
         mask.addEventListener('mousedown', function(e){ \
           window.__drag.events.push('mousedown:' + e.offsetX); \
           downX = e.clientX; downOffset = e.offsetX; window.__drag.down = true; \
         }); \
         document.addEventListener('mousemove', function(e){ \
           if (window.__drag.down) window.__drag.value = downOffset + (e.clientX - downX); \
         }); \
         document.addEventListener('mouseup', function(){ window.__drag.events.push('mouseup'); window.__drag.down = false; });",
    );

    session.dispatch_pointer(70.0, 10.0, PointerKind::PointerDown);
    session.dispatch_pointer(100.0, 10.0, PointerKind::PointerMove);
    session.dispatch_pointer(100.0, 10.0, PointerKind::PointerUp);
    assert_eq!(
        session.eval("window.__drag.events.join(',')"),
        "pointerdown,mousedown:20,mouseup",
        "pointerdown/move/up 应补发 mousedown/mousemove/mouseup，且 offsetX 相对命中元素"
    );
    assert_eq!(
        session.eval("String(window.__drag.value)"),
        "50",
        "document mousemove 应能按 mousedown 起点拖动，值 = 20 + (100-70)"
    );
}

#[test]
fn label_click_activates_checkbox_and_dispatches_input() {
    let html = r#"<html><body style="margin:0;padding:0"><input id="cb" type="checkbox" style="display:none"><label for="cb" style="display:inline-block;width:120px;height:30px"><span style="display:inline-block;width:80px;height:20px">opt</span></label></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 300.0, 100.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");
    session.eval(
        "window.__cbEvents = []; \
         var cb = document.getElementById('cb'); \
         cb.addEventListener('input', function(){ window.__cbEvents.push('input:' + cb.checked); }); \
         cb.addEventListener('change', function(){ window.__cbEvents.push('change'); });",
    );
    // label 覆盖 (0,0)-(120,30)，点击内部 span 应触发关联 checkbox。
    session.dispatch_pointer(20.0, 10.0, PointerKind::Click);
    assert_eq!(
        session.eval("String(document.getElementById('cb').checked)"),
        "true"
    );
    assert_eq!(
        session.eval("window.__cbEvents.join(',')"),
        "input:true,change"
    );
    session.dispatch_pointer(20.0, 10.0, PointerKind::Click);
    assert_eq!(
        session.eval("String(document.getElementById('cb').checked)"),
        "false"
    );
    assert_eq!(
        session.eval("window.__cbEvents.join(',')"),
        "input:true,change,input:false,change"
    );
}

#[test]
fn offset_metrics_feed_context_menu_location() {
    // 复现右键菜单 useMenuLocation：读 dom_menu.offsetParent.clientWidth/Height，
    // 计算菜单贴边修正；offsetParent 不能为 null，offset* 不能恒为 0。
    let html = r#"<html><body style="margin:0;padding:0"><div id="root" style="position:relative;width:300px;height:200px"><ul id="menu" style="position:absolute;left:100px;top:50px;width:96px;height:68px;margin:0;padding:0"><li style="height:34px;margin:0;padding:0">a</li></ul></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 300.0, 200.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");
    assert_eq!(
        session.eval("String((document.getElementById('menu').offsetParent || {}).id)"),
        "root",
        "offsetParent 应返回父级定位容器而非 null"
    );
    assert_eq!(
        session.eval("String(document.getElementById('menu').offsetParent.clientWidth)"),
        "300"
    );
    assert_eq!(
        session.eval("String(document.getElementById('menu').offsetParent.clientHeight)"),
        "200"
    );
    assert_eq!(
        session.eval("String(document.getElementById('menu').offsetLeft)"),
        "100"
    );
    assert_eq!(
        session.eval("String(document.getElementById('menu').offsetTop)"),
        "50"
    );
    assert_eq!(
        session.eval("String(document.getElementById('menu').offsetWidth)"),
        "96"
    );
    assert_eq!(
        session.eval("String(document.getElementById('menu').offsetHeight)"),
        "68"
    );
}

#[test]
fn offset_metrics_refresh_stale_layout_after_dom_mutation() {
    // 复现歌词滚动：useLyric 在 nextTick 里立刻读行盒 offsetTop 计算 scrollTo 目标；
    // offsetTop/offsetLeft 不触发同步布局时会读到插入前的空布局（0）→ 目标变负被钳成 0 →
    // scrollTo 提前返回，歌词一直停在底部不滚动。
    let html = r#"<html><body style="margin:0;padding:0"><div id="box" style="position:relative;width:200px;height:100px;overflow:hidden"><div id="pre" style="height:70px"></div><div id="host"></div></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 200.0, 200.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");
    // 同一脚本里插入新行后立即读 offsetTop（不等下一帧 tick）。
    let top = session.eval(
        "(function(){var d=document.createElement('div');d.id='line';d.style='height:20px';document.getElementById('host').appendChild(d);return String(d.offsetTop);})()",
    );
    assert_eq!(top, "70", "offsetTop 应看到刚插入的行（70px spacer 之后）");
    // 同一脚本里改样式后立即读 offsetLeft。
    let left = session.eval(
        "(function(){document.getElementById('box').style.paddingLeft='12px';return String(document.getElementById('host').offsetLeft);})()",
    );
    assert_eq!(left, "12", "offsetLeft 应看到刚改的 padding");
}

#[test]
fn scroll_height_includes_padding_bottom_for_scroll_container() {
    // 复现设置页：`.setting` 有 padding-bottom，浏览器可滚动区域包含它；
    // 若 JS scrollHeight 漏了 padding-bottom，scrollTop 上限会比滚动条 max_scroll
    // 少一截（拖到底也差 15px）。
    let html = r#"<html><body style="margin:0;padding:0"><div id="box" style="width:200px;height:100px;overflow-y:auto;padding:0 0 15px;box-sizing:border-box"><div id="c" style="width:200px;height:300px"></div></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 200.0, 400.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");
    // 内容 300 + padding-bottom 15 = 315（clientHeight 100）。
    assert_eq!(
        session.eval("String(document.getElementById('box').scrollHeight)"),
        "315",
        "scrollHeight 应包含容器自身 padding-bottom"
    );
    // 拖到底：scrollTop 上限 = scrollHeight - clientHeight = 215。
    session.eval("document.getElementById('box').scrollTop = 99999");
    assert_eq!(
        session.eval("String(document.getElementById('box').scrollTop)"),
        "215",
        "scrollTop 上限应等于含 padding-bottom 的可滚动高度"
    );
    // 内容盒（无内边距）不受影响：仍为内容高度。
    assert_eq!(
        session.eval("String(document.getElementById('c').scrollHeight)"),
        "300"
    );
}

#[test]
fn web_animations_drive_background_size_and_fire_finish() {
    // 仿 FontPlayer：`new Animation(new KeyframeEffect(dom, [{backgroundSize:...},...], {duration, easing}), document.timeline)`
    let mut session = session();
    session.eval(
        r#"(function(){
          var dom = document.getElementById('app');
          dom.style.backgroundSize = '0 100%';
          globalThis.__animDone = 0;
          var effect = new KeyframeEffect(dom, [
            { backgroundSize: '0 100%' },
            { backgroundSize: '100% 100%' }
          ], { duration: 1000, easing: 'linear' });
          var anim = new Animation(effect, document.timeline);
          anim.addEventListener('finish', function(){ globalThis.__animDone = 1; });
          globalThis.__anim = anim;
          anim.play();
        })()"#,
    );
    let _ = session.tick(16.0).expect("tick");
    // 动画中：background-size 已开始插值（> 0 进度）。
    let style1 = session.eval("document.getElementById('app').style.backgroundSize");
    assert!(
        style1.contains('%'),
        "动画应改写 backgroundSize（实际={style1}）"
    );
    // 推进到 1000ms 之后：应 finished 且触发 finish 事件。
    for _ in 0..80 {
        let _ = session.tick(16.0).expect("tick");
    }
    let done = session.eval("String(globalThis.__animDone)");
    assert_eq!(done, "1", "1s 动画推进完应触发 finish");
    assert_eq!(
        session.eval("String(globalThis.__anim.playState)"),
        "finished"
    );
    let final_style = session.eval("document.getElementById('app').style.backgroundSize");
    assert!(
        final_style.contains("100%"),
        "结束时应到 100% 100%（实际={final_style}）"
    );
}

#[test]
fn css_keyframes_animation_drives_computed_style_over_time() {
    // `@keyframes flash` + `animation: flash 100ms linear infinite`：推进时间后
    // 该元素的 opacity 应按关键帧插值变化（CSS 动画由引擎 Rust 侧推进）。
    let html = r#"<html><body><div id="app">x</div></body></html>"#;
    let css = "@keyframes flash { 0% { opacity: 1 } 50% { opacity: 0 } 100% { opacity: 1 } } #app { opacity: 1; animation: flash 100ms linear infinite; }";
    let options = SessionOptions::new(html, css, 200.0, 100.0).with_scale(1.0);
    let mut session = RuntimeSession::new(options).expect("session");
    let sample = |session: &RuntimeSession| -> f32 {
        let json = session.dump_diagnostics_json(&["#app"]);
        let value: serde_json::Value = serde_json::from_str(&json).expect("diag json");
        value["entries"][0]["l2"]["opacity"]
            .as_f64()
            .unwrap_or(-1.0) as f32
    };
    // 记录若干帧的 opacity：应随关键帧变化（1 → 0 → 1 循环），而不是恒为 1。
    let mut samples = Vec::new();
    for _ in 0..8 {
        let _ = session.tick(16.0).expect("tick");
        samples.push(sample(&session));
    }
    let min = samples.iter().cloned().fold(f32::INFINITY, f32::min);
    let max = samples.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    assert!(
        max > 0.9 && min < 0.5,
        "CSS 动画应驱动 opacity 在 1↔0 间变化（samples={samples:?}）"
    );
}

#[test]
fn removing_animation_declaration_clears_stale_animation_style() {
    // Vue 过渡：元素带 `animated fadeIn`（opacity 0→1）时类被移除，动画声明消失。
    // 引擎必须清掉已写入的动画期样式（opacity 中途值），否则整块子树永久半透明。
    let html = r#"<html><body><div id="app" class="run">x</div></body></html>"#;
    let css = "@keyframes fadeIn { from { opacity: 0 } to { opacity: 1 } } #app { opacity: 1; } #app.run { animation: fadeIn 1000ms linear both; }";
    let options = SessionOptions::new(html, css, 200.0, 100.0).with_scale(1.0);
    let mut session = RuntimeSession::new(options).expect("session");
    let opacity = |session: &RuntimeSession| -> f32 {
        let json = session.dump_diagnostics_json(&["#app"]);
        let value: serde_json::Value = serde_json::from_str(&json).expect("diag json");
        value["entries"][0]["l2"]["opacity"]
            .as_f64()
            .unwrap_or(-1.0) as f32
    };
    let _ = session.tick(16.0).expect("tick");
    let _ = session.tick(400.0).expect("tick");
    let mid = opacity(&session);
    assert!(
        mid > 0.2 && mid < 0.8,
        "动画中 opacity 应处于中途（mid={mid}）"
    );
    // 模拟 Vue 移除 enter-active 类（动画声明消失）。
    session.eval("document.getElementById('app').classList.remove('run')");
    // 样式缓存要等本帧布局后刷新动画规格，下一拍动画引擎才能看到声明消失。
    let _ = session.tick(16.0).expect("tick");
    let _ = session.tick(16.0).expect("tick");
    let after = opacity(&session);
    assert!(
        (after - 1.0).abs() < 1e-3,
        "动画声明移除后应回到作者样式 opacity=1，实际 {after}"
    );
}

#[test]
fn geometry_read_in_raf_forces_layout_like_servo() {
    // Servo `window.reflow(ReflowGoal::LayoutQuery(..))`：几何读取必须看到当前 DOM。
    // 先在首帧布局之后才挂载元素（模拟虚拟列表在 rAF 里读 clientHeight），
    // 读取时应同步强排、拿到真实尺寸，而不是上一帧快照里的 0。
    let mut session = session();
    let _ = session.tick(16.0).expect("tick");
    session.eval(
        r#"(function(){
          var d = document.createElement('div');
          d.id = 'probe';
          d.style.height = '100px';
          d.style.width = '120px';
          document.body.appendChild(d);
          globalThis.__probe = [];
          requestAnimationFrame(function(){ globalThis.__probe.push(d.clientHeight); });
        })()"#,
    );
    let _ = session.tick(16.0).expect("tick");
    assert_eq!(
        session.eval("String(globalThis.__probe[0])"),
        "100",
        "rAF 里读新挂载元素的 clientHeight 应触发同步布局并拿到 100"
    );
    // 同一帧内后续读取（DOM 未再变）走快路径，不再重复布局。
    let second = session.eval("String(document.getElementById('probe').offsetWidth)");
    assert_eq!(second, "120", "同帧后续几何读取应一致");
}

#[test]
fn microtask_dom_update_is_visible_to_raf_like_browser_frame_order() {
    // 虚拟列表（LIN-MUSIC-DESKTOP `VirtualizedList.vue`）在第 1 个 rAF 里读到
    // 隐藏态 clientHeight=0 → 只建 1 行；数据到达时 Vue 的 DOM 更新走微任务
    // （Promise.then/nextTick），必须在同一拍的 rAF 之前落地，rAF 才会重新
    // 读到可见高度并重建可见窗口。
    //
    // 浏览器帧序：microtasks → rAF。修复前 zenith-runtime 的 advance 是
    // 「advance_time(跑 rAF) → drain_jobs(跑微任务)」，rAF 看到旧 DOM。
    let css = "#host{width:200px;height:80px} #hidden{display:none}";
    let html = r#"<html><body><div id="host"><div id="hidden"><div id="inner" style="height:40px;width:100px"></div></div></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, css, 400.0, 300.0).with_scale(1.0))
            .expect("启动会话");
    let _ = session.tick(16.0).expect("tick");
    session.eval(
        r#"(function(){
          globalThis.__seen = [];
          var host = document.getElementById('hidden');
          requestAnimationFrame(function(){
            globalThis.__seen.push(document.getElementById('inner').clientHeight);
          });
          // 模拟 Vue 的 DOM 更新：微任务里把父容器从 display:none 切开。
          Promise.resolve().then(function(){
            host.style.display = 'block';
          });
        })()"#,
    );
    let _ = session.tick(16.0).expect("tick");
    assert_eq!(
        session.eval("String(globalThis.__seen[0])"),
        "40",
        "微任务里的 DOM 更新必须先于同一拍 rAF 生效（微任务 → rAF，浏览器帧序）"
    );
}

#[test]
fn virtual_list_rebuilds_visible_window_after_data_arrives() {
    // 完整复现排行榜虚拟列表：首帧 rAF 里 `.scroll` 隐藏（clientHeight=0）→ 只
    // 建 1 行（start=0,end=1）；数据到达 + 容器可见后再调 updateView，应重建
    // 到 ceil(232/37)+1 = 8 行。
    let css = r#"
      #scroll{position:relative;width:200px;overflow-y:auto;height:232px}
      #item{position:absolute;left:0;right:0;height:37px}
      #hidden-parent{display:none;width:300px;height:232px}
    "#;
    let html = r#"<html><body style="margin:0"><div id="host" style="width:300px;height:232px"><div id="hidden-parent"><div id="scroll"><div id="list"></div></div></div></div></body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, css, 400.0, 300.0).with_scale(1.0))
            .expect("启动会话");
    let _ = session.tick(16.0).expect("tick");

    session.eval(
        r#"(function(){
          var listEl = document.getElementById('list');
          var scrollEl = document.getElementById('scroll');
          var START = -1, END = -1, currentEnd = 0;
          function createList(s, e){
            while (listEl.firstChild) listEl.removeChild(listEl.firstChild);
            for (var i = s; i < e; i++) {
              var d = document.createElement('div');
              d.id = 'item';
              d.className = 'list-item';
              d.style.position = 'absolute';
              d.style.left = '0px'; d.style.right = '0px';
              d.style.top = (i * 37) + 'px';
              d.style.height = '37px';
              listEl.appendChild(d);
            }
          }
          globalThis.__updateView = function updateView(){
            var h = scrollEl.clientHeight;
            var end = Math.ceil(h / 37);
            if (end === END) return;
            START = 0; END = end;
            requestAnimationFrame(function(){ createList(0, end + 1); });
          };
          listEl.style.height = (100 * 37) + 'px';
          // 首帧 rAF：容器还 hidden（clientHeight=0）→ end=0 → 1 行。
          requestAnimationFrame(function(){ __updateView(); });
          // 数据到达：微任务里把 hidden-parent 显示出来，然后下一拍 rAF 再 update。
          Promise.resolve().then(function(){
            document.getElementById('hidden-parent').style.display = 'block';
            requestAnimationFrame(function(){ __updateView(); });
          });
        })()"#,
    );
    let _ = session.tick(16.0).expect("tick");
    let _ = session.tick(16.0).expect("tick");
    let _ = session.tick(16.0).expect("tick");
    let count = session.eval("String(document.querySelectorAll('.list-item').length)");
    assert_eq!(
        count, "8",
        "数据到达后虚拟列表应重建到可见窗口行数（ceil(232/37)+1=7+1=8）"
    );
}

/// 1×1 红色 PNG（69 字节）：用于本地图片资源资产的回归测试。
const TINY_PNG: [u8; 69] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92, 0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e,
    0x44, 0xae, 0x42, 0x60, 0x82,
];

#[test]
fn disk_asset_store_serves_local_background_image() {
    // 自渲染宿主此前没给 RuntimeSession 注册任何资产根：本地相对路径的
    // `background-image: url(./bg.png)` 在 GlyphCache::asset() 里拿到 None，
    // 图片层不会生成。注册 DiskAssetStore 后应能解析并产出纹理层。
    use zenith_runtime::ports::LayerContent;

    let dir = std::env::temp_dir().join(format!("zenith_asset_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("创建临时资产目录");
    std::fs::write(dir.join("bg.png"), TINY_PNG).expect("写入测试 PNG");

    let html = r#"<html><body><div id="bg" style="width:40px;height:40px;background-image:url(./bg.png);background-size:cover"></div></body></html>"#;
    let css = "body{margin:0}";
    let store = zenith_runtime::DiskAssetStore::new([dir.clone()]);
    let mut session = RuntimeSession::new(
        SessionOptions::new(html, css, 400.0, 300.0)
            .with_scale(1.0)
            .with_asset_store(Box::new(store)),
    )
    .expect("启动会话");
    let tick = session.tick(16.0).expect("tick");
    let textures = tick
        .scene
        .layers
        .iter()
        .filter(|layer| matches!(layer.content, LayerContent::Texture { .. }))
        .count();
    assert!(
        textures >= 1,
        "注册资产根后本地背景图应产出纹理层（textures={textures}）"
    );

    // 对照：不注册资产根时同一页面不产出图片纹理层。
    let mut no_store = RuntimeSession::new(
        SessionOptions::new(
            r#"<html><body><div id="bg" style="width:40px;height:40px;background-image:url(./bg.png);background-size:cover"></div></body></html>"#,
            css,
            400.0,
            300.0,
        )
        .with_scale(1.0),
    )
    .expect("启动会话");
    let bare = no_store.tick(16.0).expect("tick");
    let bare_textures = bare
        .scene
        .layers
        .iter()
        .filter(|layer| matches!(layer.content, LayerContent::Texture { .. }))
        .count();
    assert_eq!(bare_textures, 0, "未注册资产根时不应产出图片纹理层");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn remote_image_url_is_requested_then_rendered_after_registration() {
    // 远程图片（酷我歌单封面 `http://...`）：首次渲染 asset() 拿不到字节 →
    // 通过 take_pending_remote_image_urls() 交给宿主下载、本帧不出图；
    // 宿主下载完成后 register_remote_image(url, bytes) 注入并标脏 →
    // 下一帧出纹理层。
    use zenith_runtime::ports::LayerContent;

    let url = "http://example.invalid/cover.png";
    let html = format!(
        r#"<html><body><div id="cover" style="width:40px;height:40px"><img id="img" src="{url}" style="width:40px;height:40px;object-fit:cover"></div></body></html>"#
    );
    let css = "body{margin:0}";
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, css, 400.0, 300.0).with_scale(1.0))
            .expect("启动会话");

    let first = session.tick(16.0).expect("tick");
    let first_textures = first
        .scene
        .layers
        .iter()
        .filter(|layer| matches!(layer.content, LayerContent::Texture { .. }))
        .count();
    assert_eq!(first_textures, 0, "未下载的远程图片首次渲染不应出纹理层");
    let pending = session.take_pending_remote_image_urls();
    assert!(
        pending.iter().any(|u| u == url),
        "首次渲染应请求下载远程图片 URL：{pending:?}"
    );
    // 同一 URL 不重复请求。
    let again = session.take_pending_remote_image_urls();
    assert!(again.is_empty(), "已请求过的 URL 不应重复派发：{again:?}");

    let registered = session.register_remote_image(url, TINY_PNG.to_vec());
    assert!(registered, "注入远程图片字节应返回已更新");
    let second = session.tick(16.0).expect("tick");
    let second_textures = second
        .scene
        .layers
        .iter()
        .filter(|layer| matches!(layer.content, LayerContent::Texture { .. }))
        .count();
    assert!(
        second_textures >= 1,
        "注入字节后下一帧应产出图片纹理层（textures={second_textures}）"
    );
    // 再次注入相同字节不触发重绘。
    assert!(!session.register_remote_image(url, TINY_PNG.to_vec()));
}

#[test]
fn wheel_on_non_scrollable_header_does_not_scroll_page() {
    // 回归：自渲染 shim 里 body/html 的 scrollHeight 会把虚拟列表的超高内容
    // 一路传播上来（即使 header/外层 overflow:hidden）。滚轮落在 header 上时，
    // 若只按 JS 的 scrollHeight > clientHeight 判断就会命中 body → 整页滚动、
    // header 跟着滚走。修复：dispatch_scroll 只认 Rust 布局树识别的真实滚动容器
    // （overflow:auto 且内容超高），body 不在其中，应返回 'none'。
    let html = r#"<html><body style="margin:0;padding:0">
      <div id="header" style="height:100px;background:#eee"></div>
      <div id="list" style="height:80px;overflow:auto">
        <div id="content" style="height:600px"></div>
      </div>
    </body></html>"#;
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, "", 200.0, 200.0).with_scale(1.0))
            .expect("会话");
    let _ = session.tick(16.0).expect("tick");

    // 在 header 上滚动：不应命中任何滚动容器（body 的伪 scrollHeight 不算）。
    let on_header = session.apply(Action::Wheel {
        x: 100.0,
        y: 50.0,
        dx: 0.0,
        dy: 40.0,
    });
    assert_eq!(
        on_header.value, "none",
        "header 上滚动不应命中滚动容器（body 不算）：{}",
        on_header.value
    );
    assert_eq!(
        session.eval("String(document.body.scrollTop || 0)"),
        "0",
        "header 上滚动不应让整页滚动"
    );

    // 在列表上滚动：应命中 #list 并滚动它。
    let on_list = session.apply(Action::Wheel {
        x: 100.0,
        y: 130.0,
        dx: 0.0,
        dy: 40.0,
    });
    assert!(
        on_list.value.contains("list"),
        "列表上滚动应命中 #list：{}",
        on_list.value
    );
    assert_eq!(
        session.eval("String(document.getElementById('list').scrollTop)"),
        "40",
        "列表应滚动 40px"
    );
    assert_eq!(
        session.eval("String(document.body.scrollTop || 0)"),
        "0",
        "列表滚动不应带动整页"
    );
}
