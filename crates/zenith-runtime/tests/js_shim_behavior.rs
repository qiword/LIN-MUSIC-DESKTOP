//! 浏览器 JS shim 的行为回归：`dom_shim.js` / `browser_shim.js`。
//!
//! 覆盖：类型化数组随机填充、动画调度、包装/观察者登记表、虚拟时钟、焦点伪类。

use zenith_runtime::{Document, JsRuntime, RuntimeSession, SessionOptions};

fn eval(js: &mut JsRuntime, script: &str) -> String {
    js.eval(script).expect("eval")
}

#[test]
fn crypto_get_random_values_fills_full_element_width() {
    let mut js = JsRuntime::new().expect("js runtime");
    let max: u32 = eval(
        &mut js,
        "(function(){ const a = new Uint32Array(8); crypto.getRandomValues(a); let m = 0; for (const v of a) if (v > m) m = v; return String(m); })()",
    )
    .parse()
    .expect("max");
    assert!(
        max > 255,
        "Uint32Array 应填满 32 位随机值，当前最大值 {max}"
    );
    // Uint8Array 仍逐字节填充。
    let bytes = eval(
        &mut js,
        "(function(){ const a = new Uint8Array(4); crypto.getRandomValues(a); return a.every(function(v){ return v >= 0 && v <= 255; }) ? 'ok' : 'bad'; })()",
    );
    assert_eq!(bytes, "ok");
}

#[test]
fn paused_animation_does_not_keep_scheduler_busy() {
    let mut js = JsRuntime::with_document(Document::parse_html(
        "<html><body><div id=\"box\">x</div></body></html>",
    ))
    .expect("js runtime");
    eval(
        &mut js,
        "globalThis.__anim = new Animation(new KeyframeEffect(document.getElementById('box'), [{opacity:'0'},{opacity:'1'}], {duration: 1000}));",
    );
    eval(&mut js, "globalThis.__anim.play();");
    assert!(js.pending_tasks() >= 1, "运行中的动画应计入调度");
    let running_due = js.next_task_due_ms().expect("动画到期时间");
    assert!(running_due >= 0.0);
    eval(&mut js, "globalThis.__anim.pause();");
    assert_eq!(js.pending_tasks(), 0, "暂停的动画不应让调度器保持忙碌");
    assert_eq!(js.next_task_due_ms(), None, "暂停后无待调度到期时间");
    eval(&mut js, "globalThis.__anim.play();");
    assert!(js.pending_tasks() >= 1, "恢复播放后重新计入调度");
    eval(&mut js, "globalThis.__anim.cancel();");
    assert_eq!(js.pending_tasks(), 0);
}

#[test]
fn wrappers_cache_releases_removed_nodes() {
    let mut js =
        JsRuntime::with_document(Document::parse_html("<html><body id=\"b\"></body></html>"))
            .expect("js runtime");
    let before: i32 = eval(&mut js, "String(__zenithWrapperCount())")
        .parse()
        .expect("count");
    eval(
        &mut js,
        "(function(){ const b = document.body; for (let i = 0; i < 40; i++) { const d = document.createElement('div'); d.textContent = 'x'; b.appendChild(d); } return b.children.length; })()",
    );
    let created: i32 = eval(&mut js, "String(__zenithWrapperCount())")
        .parse()
        .expect("count");
    assert!(
        created >= before + 40,
        "创建 40 个子元素应各有包装（{before}→{created}）"
    );
    eval(&mut js, "document.body.innerHTML = '';");
    let after: i32 = eval(&mut js, "String(__zenithWrapperCount())")
        .parse()
        .expect("count");
    assert!(
        after < created - 30,
        "清空 40 个子节点后包装缓存应释放大部分（创建时 {created}，清空后 {after}）"
    );
    // 重复一轮：清空后的稳定水位不应随轮次增长。
    eval(
        &mut js,
        "(function(){ const b = document.body; for (let i = 0; i < 40; i++) { const d = document.createElement('div'); b.appendChild(d); } return b.children.length; })()",
    );
    eval(&mut js, "document.body.innerHTML = '';");
    let after_second: i32 = eval(&mut js, "String(__zenithWrapperCount())")
        .parse()
        .expect("count");
    assert_eq!(
        after_second, after,
        "重复创建并清空 40 个子节点，包装缓存水位不应增长"
    );
    // removeChild 同样释放对应包装。
    let with_removed: i32 = eval(
        &mut js,
        "(function(){ const d = document.createElement('div'); document.body.appendChild(d); const before = __zenithWrapperCount(); document.body.removeChild(d); return String(before - __zenithWrapperCount()); })()",
    )
    .parse()
    .expect("count");
    assert_eq!(with_removed, 1, "removeChild 后对应包装应释放");
}

#[test]
fn resize_observer_disconnect_removes_registration() {
    let mut js = JsRuntime::with_document(Document::parse_html("<html><body>hello</body></html>"))
        .expect("js runtime");
    let initial: i32 = eval(&mut js, "String(__zenithResizeObserverCount())")
        .parse()
        .expect("count");
    eval(
        &mut js,
        "globalThis.__ro = new ResizeObserver(function(){}); __ro.observe(document.body);",
    );
    let observing: i32 = eval(&mut js, "String(__zenithResizeObserverCount())")
        .parse()
        .expect("count");
    assert_eq!(observing, initial + 1);
    eval(&mut js, "globalThis.__ro.disconnect();");
    let after: i32 = eval(&mut js, "String(__zenithResizeObserverCount())")
        .parse()
        .expect("count");
    assert_eq!(after, initial, "disconnect 后应从观察者登记表移除");
}

#[test]
fn audio_fallback_current_time_follows_virtual_clock() {
    let mut js = JsRuntime::new().expect("js runtime");
    // 模拟宿主不认识 lx_audio：audioHostCall 返回 null，进入 fallback 模式。
    eval(
        &mut js,
        "globalThis.__zenithHostInvoke = function(){ return JSON.stringify({ok:false, error:'未知宿主调用'}); }; globalThis.__audio = new Audio('x');",
    );
    js.advance_time(1.0).expect("propagate fallback load timer");
    eval(&mut js, "globalThis.__audio.play().catch(function(){});");
    let started: f64 = eval(&mut js, "String(__zenithNow())").parse().expect("now");
    js.advance_time(1000.0).expect("advance virtual clock 1s");
    let current_time: f64 = eval(&mut js, "String(globalThis.__audio.currentTime)")
        .parse()
        .expect("currentTime");
    let elapsed = (eval(&mut js, "String(__zenithNow())")
        .parse::<f64>()
        .expect("now"))
        - started;
    assert!(elapsed >= 1000.0, "虚拟时钟应推进 1s（实际 {elapsed}ms）");
    assert!(
        current_time > 0.9,
        "fallback 播放的 currentTime 应跟随虚拟时钟推进（实际 {current_time}s）"
    );
}

#[test]
fn audio_pause_stops_status_polling() {
    let mut js = JsRuntime::new().expect("js runtime");
    eval(
        &mut js,
        r#"(function(){
            globalThis.__audioCmds = [];
            globalThis.__zenithHostInvoke = function(name, payload){
                const req = JSON.parse(payload);
                globalThis.__audioCmds.push(req.cmd);
                if (req.cmd === 'load') return JSON.stringify({ok:true, value:{duration: 10}});
                if (req.cmd === 'status') return JSON.stringify({ok:true, value:{state:'paused', duration:10, time:0, ready:true}});
                return JSON.stringify({ok:true, value:{}});
            };
            globalThis.__audio = new Audio('x');
        })()"#,
    );
    eval(&mut js, "globalThis.__audio.play().catch(function(){});");
    js.advance_time(250.0).expect("advance playing");
    let while_playing: usize = eval(
        &mut js,
        "String(globalThis.__audioCmds.filter(function(c){return c==='status';}).length)",
    )
    .parse()
    .expect("status count");
    assert!(
        while_playing >= 1,
        "播放期间应轮询状态（实际 {while_playing}）"
    );
    eval(&mut js, "globalThis.__audio.pause();");
    let before_pause: usize = eval(
        &mut js,
        "String(globalThis.__audioCmds.filter(function(c){return c==='status';}).length)",
    )
    .parse()
    .expect("status count");
    js.advance_time(500.0).expect("advance paused");
    let after_pause: usize = eval(
        &mut js,
        "String(globalThis.__audioCmds.filter(function(c){return c==='status';}).length)",
    )
    .parse()
    .expect("status count");
    assert_eq!(
        after_pause, before_pause,
        "暂停后不应继续轮询状态（{before_pause}→{after_pause}）"
    );
}

#[test]
fn element_focus_updates_css_focus_pseudo_class() {
    let html = r#"<html><body><input id="i"></body></html>"#;
    let css = "#i{background:rgb(1,1,1)} #i:focus{background:rgb(2,2,2)}";
    let mut session =
        RuntimeSession::new(SessionOptions::new(html, css, 200.0, 100.0).with_scale(1.0))
            .expect("session");
    let _ = session.tick(16.0).expect("tick");
    let bg = |session: &RuntimeSession| -> String {
        let dump: serde_json::Value =
            serde_json::from_str(&session.dump_diagnostics_json(&["#i"])).expect("json");
        dump["entries"][0]["l2"]["background_color"]
            .as_str()
            .unwrap_or("null")
            .to_owned()
    };
    assert!(bg(&session).contains("1,1,1"), "初始应是非聚焦底色");
    session.eval("document.getElementById('i').focus()");
    let _ = session.tick(16.0).expect("tick");
    assert!(
        bg(&session).contains("2,2,2"),
        "element.focus() 应使 :focus 样式生效（当前 {}）",
        bg(&session)
    );
    session.eval("document.getElementById('i').blur()");
    let _ = session.tick(16.0).expect("tick");
    assert!(bg(&session).contains("1,1,1"), "blur 后恢复非聚焦样式");
}

#[test]
fn element_focus_updates_js_active_element_and_events() {
    let html = r#"<html><body><input id="i"></body></html>"#;
    let mut js = JsRuntime::with_document(Document::parse_html(html)).expect("js runtime");
    let out = eval(
        &mut js,
        r#"(function(){
            const i = document.getElementById('i');
            let events = [];
            i.addEventListener('focus', function(){ events.push('focus'); });
            i.addEventListener('blur', function(){ events.push('blur'); });
            i.focus();
            const active = document.activeElement === i;
            i.blur();
            return String(active) + ':' + events.join(',') + ':' + (document.activeElement === document.body);
        })()"#,
    );
    assert_eq!(out, "true:focus,blur:true");
}
