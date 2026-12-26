//! 构建脚本：把前端 `dist/` 产物嵌入二进制，并把 `renderer.js` 预编译为
//! QuickJS 字节码（`.jsc`：`JS_Eval(COMPILE_ONLY)` + `JS_WriteObject` 产出）。
//!
//! 运行时由 `src/shims/embedded.rs` include 生成的 `embedded_frontend.rs`：
//! - HTML / CSS / 图片 / 字体 / 音频等走内嵌内存资产表；
//! - `renderer.js` 走 `BootStep::SloppyBytecode`（免源码解析与编译）。
//! 这样 `lx-selfrender` 不再依赖 `../dist/`，可单独拷贝执行。

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[path = "src/shims/frontend_html.rs"]
mod frontend_html;
#[path = "src/shims/renderer_source.rs"]
mod renderer_source;

/// 把路径转成可放进 Rust 字符串字面量的形式（转义 `\` 与 `"`）。
fn rust_str(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

/// 递归收集目录下所有文件，返回 (相对路径, 绝对路径)。
fn collect_files(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, path));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// 把一段全局脚本编译为 QuickJS 字节码（compile-only：只编译、不执行）。
fn compile_script_bytecode(source: &str, filename: &str) -> Vec<u8> {
    use rquickjs::qjs;
    use rquickjs::{Context, Runtime};

    let rt = Runtime::new().expect("初始化 rquickjs Runtime（build.rs）");
    let ctx = Context::full(&rt).expect("初始化 rquickjs Context（build.rs）");
    let c_filename = std::ffi::CString::new(filename).expect("filename");
    ctx.with(|ctx| unsafe {
        let mut input = source.as_bytes().to_vec();
        input.push(0);
        let raw_ctx = ctx.as_raw().as_ptr();
        let func = qjs::JS_Eval(
            raw_ctx,
            input.as_ptr().cast(),
            source.len() as _,
            c_filename.as_ptr(),
            (qjs::JS_EVAL_TYPE_GLOBAL | qjs::JS_EVAL_FLAG_COMPILE_ONLY) as i32,
        );
        if qjs::JS_IsException(func) {
            let exception = ctx.catch();
            let message = exception
                .as_exception()
                .and_then(|exc| exc.message())
                .unwrap_or_else(|| "未知 JS 编译错误".to_owned());
            panic!("编译 {filename} 为 QuickJS 字节码失败：{message}");
        }
        let mut len: u64 = 0;
        // 剥离源码文本以减小体积；保留 debug（文件名/行号）便于运行期定位错误。
        let flags = (qjs::JS_WRITE_OBJ_BYTECODE | qjs::JS_WRITE_OBJ_STRIP_SOURCE) as i32;
        let buf = qjs::JS_WriteObject(raw_ctx, &mut len, func, flags);
        qjs::JS_FreeValue(raw_ctx, func);
        if buf.is_null() {
            panic!("写出 {filename} 字节码失败");
        }
        let out = std::slice::from_raw_parts(buf, len as usize).to_vec();
        qjs::js_free(raw_ctx, buf.cast());
        out
    })
}

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dist = manifest.join("..").join("dist");
    assert!(
        dist.is_dir(),
        "前端产物目录不存在：{}（先在仓库根运行 `bun run build:renderer`）",
        dist.display()
    );
    println!("cargo:rerun-if-changed={}", dist.display());

    let all_files = collect_files(&dist);
    let html = all_files
        .iter()
        .find(|(rel, _)| rel == "index.html")
        .and_then(|(_, path)| fs::read_to_string(path).ok())
        .expect("dist/index.html 不存在或不可读");
    let referenced_css = frontend_html::extract_stylesheet_href(&html);

    let files: Vec<(String, PathBuf)> = all_files
        .into_iter()
        .filter(|(rel, _)| {
            // source map / license 不需要进二进制。
            if rel.ends_with(".map") || rel.ends_with(".LICENSE.txt") {
                return false;
            }
            // Electron 主进程包：自渲染的宿主能力由 Rust 实现，不需要 main.js。
            if rel == "main.js" {
                return false;
            }
            // dist 会保留历史 hash 的 CSS；只内嵌 index.html 实际引用的那张。
            if rel.ends_with(".css") {
                return referenced_css.as_deref() == Some(rel.as_str());
            }
            true
        })
        .collect();

    assert!(
        files.iter().any(|(rel, _)| rel == "renderer.js"),
        "dist/renderer.js 不存在"
    );
    match referenced_css.as_deref() {
        Some(css) => assert!(
            files.iter().any(|(rel, _)| rel == css),
            "index.html 引用的 CSS 不存在：{css}"
        ),
        None => panic!("dist/index.html 未找到 <link rel=stylesheet> 引用"),
    }

    // renderer.js → QuickJS 字节码（降级/去 sourceMap/包 try-catch 后只编译不执行）。
    let renderer_source =
        fs::read_to_string(dist.join("renderer.js")).expect("读取 dist/renderer.js 失败");
    let prepared = renderer_source::prepare_renderer_for_bytecode(&renderer_source);
    let jsc = compile_script_bytecode(&prepared, "renderer.js");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let jsc_file = out_dir.join("renderer.jsc");
    fs::write(&jsc_file, &jsc).expect("写 renderer.jsc 失败");

    let mut total_bytes = 0usize;
    let mut entries = String::new();
    for (rel, abs) in &files {
        total_bytes += fs::metadata(abs).map(|m| m.len() as usize).unwrap_or(0);
        entries.push_str(&format!(
            "    (\"{}\", include_bytes!(\"{}\")),\n",
            rel,
            rust_str(abs)
        ));
    }

    let generated = format!(
        r#"// @generated by build.rs — 内嵌前端 `dist/` 产物与 `renderer.js` QuickJS 字节码。
/// 构建期内嵌的前端文件数量。
pub const EMBEDDED_COUNT: usize = {count};
/// 构建期内嵌的前端文件总字节数。
pub const EMBEDDED_TOTAL_BYTES: usize = {total};

/// 内嵌文件表（相对 `dist/` 路径 → 静态字节）。
pub const EMBEDDED_TABLE: &[(&str, &[u8])] = &[
{entries}];

/// `renderer.js` 的 QuickJS 字节码（构建期 `JS_Eval(COMPILE_ONLY)` + `JS_WriteObject`）。
pub const RENDERER_JSC: &[u8] = include_bytes!("{jsc}");
/// `renderer.js` 字节码长度。
pub const RENDERER_JSC_BYTES: usize = {jsc_len};
"#,
        count = files.len(),
        total = total_bytes,
        entries = entries,
        jsc = rust_str(&jsc_file),
        jsc_len = jsc.len(),
    );
    fs::write(out_dir.join("embedded_frontend.rs"), generated)
        .expect("写 embedded_frontend.rs 失败");

    println!(
        "cargo:warning=lx-selfrender: 内嵌 {} 个前端文件（{} 字节）；renderer.js {} 字节 → jsc {} 字节",
        files.len(),
        total_bytes,
        renderer_source.len(),
        jsc.len()
    );
}
