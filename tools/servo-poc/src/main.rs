//! POC：用 `zenith-runtime::ServoEngine` 加载 lx-music-desktop 的 Vue 产物。
//!
//! 目的不是替换成功，而是**低成本取证**：
//!   1. Servo 引擎能否加载 `dist/index.html` 并执行其中的 JS？
//!   2. Vue 应用能否挂载到 `#root`？
//!   3. 会在哪些 API 上失败（Node 集成 / Web Audio / IPC）？
//!
//! 运行（在仓库根，走 nix-shell 提供 Servo dlopen 依赖）：
//!   nix-shell UT61EPLUS-GUI/shell.nix --run \
//!     'cargo run --release --manifest-path LIN-MUSIC-DESKTOP/tools/servo-poc/Cargo.toml'
//!
//! 可选：LX_DIST=/abs/path/to/dist  指定产物目录。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zenith_runtime::{RuntimeConfig, ServoEngine};

/// 收集 eval 回调结果（回调在 Servo 脚本线程，主线程 spin 驱动）。
type Results = Arc<Mutex<Vec<(String, Result<String, String>)>>>;

/// 在 `<head>` 挂树时安装（早于 body 里的 renderer.js），捕获 Vue/Node 初始化错误。
const ERROR_HOOK: &str = r#"
(function(){
  window.__pocErrors = [];
  window.addEventListener('error', function(e){
    try { window.__pocErrors.push(String(e.message || e.error) + ' @ ' + (e.filename||'') + ':' + (e.lineno||0)); }
    catch (_) {}
  }, true);
  window.addEventListener('unhandledrejection', function(e){
    try { window.__pocErrors.push('reject: ' + String(e.reason)); } catch (_) {}
  });
})();
"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let dist = std::env::var("LX_DIST")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest_dir.join("../../dist"));
    let dist = dist.canonicalize().unwrap_or(dist);
    let index = dist.join("index.html");
    if !index.exists() {
        return Err(format!("找不到 Vue 产物：{}（先跑 npm run build）", index.display()).into());
    }

    // index.html 内联脚本读 location.search（os/dark/theme 等），带最小参数模拟真实启动。
    let url = format!(
        "file://{}?os=linux&osver=&dark=true&dt=false",
        index.display()
    );

    let config = RuntimeConfig::new("lx-music-servo-poc", 1280, 800)
        .with_initial_url(&url)
        .with_title("LX Music (Servo POC)");

    println!("[poc] ServoEngine 启动");
    println!("[poc]  URL = {url}");
    println!("[poc]  dist = {}", dist.display());

    let engine = ServoEngine::start(&config, Some(ERROR_HOOK))
        .map_err(|e| format!("Servo 启动失败: {e}"))?;
    println!("[poc] ServoEngine 已启动");

    // 等页面加载与首轮布局（Servo 显示列表要几轮 spin 才下来）。
    let spin_start = Instant::now();
    for i in 0..120 {
        engine.spin();
        std::thread::sleep(Duration::from_millis(10));
        if i % 30 == 0 {
            println!(
                "[poc] spin {:>3}  load_status={}  {:?}",
                i,
                engine.load_status(),
                spin_start.elapsed()
            );
        }
    }
    println!("[poc] 加载完成 load_status={}", engine.load_status());

    // 关键探针：Vue 是否挂载、依赖的 API 是否存在。
    let probes: &[(&str, &str)] = &[
        ("title", "document.title"),
        ("href", "location.href"),
        ("root.childElementCount", "document.getElementById('root') ? document.getElementById('root').childElementCount : -1"),
        ("root.innerHTML.length", "document.getElementById('root') ? document.getElementById('root').innerHTML.length : -1"),
        ("body.textContent.length", "document.body ? document.body.textContent.length : -1"),
        ("canvas count", "document.querySelectorAll('canvas').length"),
        ("typeof require", "typeof require"),
        ("typeof process", "typeof process"),
        ("typeof WebSocket", "typeof WebSocket"),
        ("typeof AudioContext", "typeof (window.AudioContext || window.webkitAudioContext)"),
        ("typeof fetch", "typeof fetch"),
        ("typeof window.lxData", "typeof window.lxData"),
        ("JS errors", "window.__pocErrors ? JSON.stringify(window.__pocErrors) : 'none'"),
        ("navigator.userAgent", "navigator.userAgent"),
    ];

    let results: Results = Arc::new(Mutex::new(Vec::new()));
    for (name, expr) in probes {
        let name = (*name).to_string();
        let cb_results = results.clone();
        let cb_name = name.clone();
        engine
            .eval_with_callback(expr, move |res| {
                cb_results.lock().unwrap().push((cb_name, res));
            })
            .map_err(|e| format!("eval 提交失败 ({expr}): {e}"))?;
        // 等这个回调返回（最多 spin 100 次）。
        for _ in 0..100 {
            engine.spin();
            std::thread::sleep(Duration::from_millis(5));
            if results.lock().unwrap().iter().any(|(n, _)| n == &name) {
                break;
            }
        }
    }

    println!("\n[poc] ===== 探针结果 =====");
    let results = results.lock().unwrap();
    for (name, expr) in probes {
        let val = results
            .iter()
            .find(|(n, _)| n == *name)
            .map(|(_, r)| match r {
                Ok(v) => v.clone(),
                Err(e) => format!("ERR: {e}"),
            })
            .unwrap_or_else(|| "<未返回>".to_string());
        println!("[poc] {:<24} = {}", name, val);
        let _ = expr;
    }
    drop(results);

    // 能否出一帧（DMA-BUF 快照）。
    println!("\n[poc] ===== 出帧 =====");
    let frame = engine.paint_frame();
    match frame {
        Some(f) => println!(
            "[poc] paint_frame OK: {}x{} fourcc=0x{:08x}",
            f.width, f.height, f.fourcc
        ),
        None => println!("[poc] paint_frame 无帧（页面无内容或快照失败）"),
    }

    println!("\n[poc] 完成");
    Ok(())
}
