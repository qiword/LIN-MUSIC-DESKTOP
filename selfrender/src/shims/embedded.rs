//! 构建期内嵌前端：`dist/` 资产表与预编译的 `renderer.js` 字节码。
//!
//! 由 `build.rs` 生成 `OUT_DIR/embedded_frontend.rs`；运行时不再读取 `dist/`。

include!(concat!(env!("OUT_DIR"), "/embedded_frontend.rs"));

/// 按相对 `dist/` 路径查内嵌资源（容忍前导 `/` 与 `./`）。
pub fn asset(path: &str) -> Option<&'static [u8]> {
    let mut path = path.trim_start_matches('/');
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    EMBEDDED_TABLE
        .iter()
        .find(|(name, _)| *name == path)
        .map(|(_, bytes)| *bytes)
}

/// 以 UTF-8 取内嵌文本资源。
pub fn asset_str(path: &str) -> Option<String> {
    asset(path)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(str::to_owned)
}
