//! 内存资产表与 `app://` 静态资源协议。
//!
//! 前端资产（HTML/CSS/JS/字体/图片）在构建期用 `include_bytes!` 嵌入二进制，
//! 运行时直接从本表返回字节，不写临时目录、不经 HTTP。

use std::collections::BTreeMap;
use std::fmt;

/// 应用资产 origin：`app://localhost/`。
pub const APP_ORIGIN: &str = "app://localhost";

/// `app://` 协议前缀。
const APP_PREFIX: &str = "app://";

/// 一次成功解析的资产。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAsset {
    /// 归一化后的相对路径（不含前导 `/`）。
    pub path: std::borrow::Cow<'static, str>,
    /// 资产字节。
    pub bytes: &'static [u8],
    /// 根据扩展名推断的 MIME。
    pub mime: &'static str,
}

/// 资产解析错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetError {
    /// URL 不是 `app://` 形式。
    InvalidUrl(String),
    /// URL 使用了非 `localhost` 的 host。
    UnknownHost(String),
    /// 路径试图越出资产根（`..` 或反斜杠）。
    ForbiddenPath(String),
    /// 资产表里没有这个路径。
    NotFound(String),
}

impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(url) => write!(f, "不是合法的 app:// URL：{url}"),
            Self::UnknownHost(host) => write!(f, "未知的 app:// host：{host}"),
            Self::ForbiddenPath(path) => write!(f, "非法资产路径：{path}"),
            Self::NotFound(path) => write!(f, "找不到资产：{path}"),
        }
    }
}

impl std::error::Error for AssetError {}

/// 内存资产表：相对路径 → 编译期内嵌字节。
///
/// key 是 `&'static str`：路径由构建期静态表登记，避免每个 key 堆分配。
#[derive(Debug, Default, Clone)]
pub struct MemoryAssets {
    entries: BTreeMap<&'static str, &'static [u8]>,
}

impl MemoryAssets {
    /// 空资产表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 从静态表构建（与 `build.rs` 生成的 `ASSETS` 同形）。
    ///
    /// 非规范或非法路径会被忽略并打印警告，便于发现构建期路径错误。
    pub fn from_static(entries: &[(&'static str, &'static [u8])]) -> Self {
        let mut assets = Self::new();
        for &(path, bytes) in entries {
            if !assets.insert_static(path, bytes) {
                eprintln!("[assets] 非规范资产路径被忽略：{path}");
            }
        }
        assets
    }

    /// 登记一块静态资产（路径须可归一化到 `'static` 切片；非法或非规范路径忽略）。
    ///
    /// 返回是否成功插入。
    pub fn insert_static(&mut self, path: &'static str, bytes: &'static [u8]) -> bool {
        // 只有 `Cow::Borrowed` 能作为 `'static` key 存入表；
        // 含 `//` / `.` 段等需新建 String 的路径应在构建期归一化。
        if let Ok(std::borrow::Cow::Borrowed(key)) = normalize_path(path) {
            self.entries.insert(key, bytes);
            true
        } else {
            false
        }
    }

    /// 资产数量。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 按相对路径直接查找。
    pub fn get(&self, path: &str) -> Option<&'static [u8]> {
        let path = normalize_path(path).ok()?;
        self.entries.get(path.as_ref()).copied()
    }

    /// 按 `app://localhost/...` URL 解析资产。
    ///
    /// 忽略查询串与片段；空路径默认 `index.html`。
    pub fn resolve(&self, url: &str) -> Result<ResolvedAsset, AssetError> {
        let path = parse_app_url(url)?;
        let Some((key, bytes)) = self.entries.get_key_value(path.as_ref()) else {
            return Err(AssetError::NotFound(path.into_owned()));
        };
        Ok(ResolvedAsset {
            mime: mime_for(key),
            path: std::borrow::Cow::Borrowed(key),
            bytes,
        })
    }

    /// 把相对路径转成规范的 `app://localhost/...` URL。
    pub fn url_for(path: &str) -> Result<String, AssetError> {
        let path = normalize_path(path)?;
        Ok(format!("{APP_ORIGIN}/{}", path.as_ref()))
    }
}

/// 解析 `app://localhost/<path>`，返回归一化后的相对路径。
pub fn parse_app_url(url: &str) -> Result<std::borrow::Cow<'_, str>, AssetError> {
    let rest = url
        .strip_prefix(APP_PREFIX)
        .ok_or_else(|| AssetError::InvalidUrl(url.to_owned()))?;
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let (host, path) = match rest.split_once('/') {
        Some((host, path)) => (host, path),
        None => (rest, ""),
    };
    if host != "localhost" {
        return Err(AssetError::UnknownHost(host.to_owned()));
    }
    let path = if path.is_empty() { "index.html" } else { path };
    normalize_path(path)
}

/// 归一化资产相对路径，并拒绝路径穿越。
///
/// 已经规范的路径返回 `Cow::Borrowed`（零堆分配），仅含 `..`/`.`/空段等
/// 需重建的路径才分配新 `String`。
fn normalize_path(raw: &str) -> Result<std::borrow::Cow<'_, str>, AssetError> {
    if raw.contains('\\') {
        return Err(AssetError::ForbiddenPath(raw.to_owned()));
    }
    let trimmed = raw.trim_start_matches('/');
    if trimmed.is_empty() {
        return Err(AssetError::NotFound(raw.to_owned()));
    }
    if is_normalized(trimmed) {
        return Ok(std::borrow::Cow::Borrowed(trimmed));
    }
    let mut out = String::with_capacity(trimmed.len());
    for segment in trimmed.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(AssetError::ForbiddenPath(raw.to_owned()));
        }
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(segment);
    }
    if out.is_empty() {
        return Err(AssetError::NotFound(raw.to_owned()));
    }
    Ok(std::borrow::Cow::Owned(out))
}

/// 判断路径是否已规范（无 `..`、`.` 段、空段、前导/尾部 `/`）。
///
/// 按段判定（`split('/')` 无堆分配），使 `icons/a..b.png` 这类段内
/// 含 `..` 的合法文件名也走零分配快速路径。
fn is_normalized(path: &str) -> bool {
    if path.is_empty() || path == "." || path.starts_with('/') || path.ends_with('/') {
        return false;
    }
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return false;
        }
    }
    true
}

/// 按扩展名推断 MIME。
fn mime_for(path: &str) -> &'static str {
    let extension = path.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    if extension.eq_ignore_ascii_case("html") || extension.eq_ignore_ascii_case("htm") {
        "text/html; charset=utf-8"
    } else if extension.eq_ignore_ascii_case("css") {
        "text/css; charset=utf-8"
    } else if extension.eq_ignore_ascii_case("js") || extension.eq_ignore_ascii_case("mjs") {
        "text/javascript; charset=utf-8"
    } else if extension.eq_ignore_ascii_case("json") {
        "application/json"
    } else if extension.eq_ignore_ascii_case("svg") {
        "image/svg+xml"
    } else if extension.eq_ignore_ascii_case("png") {
        "image/png"
    } else if extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg") {
        "image/jpeg"
    } else if extension.eq_ignore_ascii_case("webp") {
        "image/webp"
    } else if extension.eq_ignore_ascii_case("gif") {
        "image/gif"
    } else if extension.eq_ignore_ascii_case("woff2") {
        "font/woff2"
    } else if extension.eq_ignore_ascii_case("woff") {
        "font/woff"
    } else if extension.eq_ignore_ascii_case("ttf") {
        "font/ttf"
    } else if extension.eq_ignore_ascii_case("wasm") {
        "application/wasm"
    } else {
        "application/octet-stream"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assets() -> MemoryAssets {
        MemoryAssets::from_static(&[
            ("index.html", b"<html>"),
            ("shell.js", b"console.log(1)"),
            ("Theme/Icon/logo.png", b"PNG"),
            ("css/main.css", b"body{}"),
        ])
    }

    #[test]
    fn resolves_embedded_assets_with_mime() {
        let assets = assets();
        let html = assets.resolve("app://localhost/index.html").expect("html");
        assert_eq!(html.bytes, b"<html>");
        assert_eq!(html.mime, "text/html; charset=utf-8");
        assert_eq!(html.path, "index.html");

        let js = assets
            .resolve("app://localhost/shell.js?x=1#frag")
            .expect("js");
        assert_eq!(js.bytes, b"console.log(1)");
        assert_eq!(js.mime, "text/javascript; charset=utf-8");
    }

    #[test]
    fn empty_app_path_defaults_to_index() {
        let assets = assets();
        let resolved = assets.resolve("app://localhost/").expect("index");
        assert_eq!(resolved.path, "index.html");
    }

    #[test]
    fn rejects_unknown_host_and_other_schemes() {
        let assets = assets();
        assert_eq!(
            assets.resolve("http://localhost/index.html"),
            Err(AssetError::InvalidUrl(
                "http://localhost/index.html".to_owned()
            ))
        );
        assert_eq!(
            assets.resolve("app://example.com/index.html"),
            Err(AssetError::UnknownHost("example.com".to_owned()))
        );
    }

    #[test]
    fn rejects_path_traversal() {
        let assets = assets();
        assert!(matches!(
            assets.resolve("app://localhost/../secret"),
            Err(AssetError::ForbiddenPath(_))
        ));
        assert!(matches!(
            assets.resolve("app://localhost/a/../../b"),
            Err(AssetError::ForbiddenPath(_))
        ));
        assert!(matches!(assets.get("a\\b"), None));
    }

    #[test]
    fn missing_asset_reports_not_found() {
        let assets = assets();
        assert!(matches!(
            assets.resolve("app://localhost/nope.js"),
            Err(AssetError::NotFound(_))
        ));
    }

    #[test]
    fn normalizes_leading_slashes_and_builds_urls() {
        let assets = assets();
        assert_eq!(assets.get("/Theme/Icon/logo.png"), Some(&b"PNG"[..]));
        assert_eq!(
            MemoryAssets::url_for("/css/main.css").expect("url"),
            "app://localhost/css/main.css"
        );
        assert_eq!(
            assets
                .resolve("app://localhost///css/main.css")
                .expect("css")
                .bytes,
            b"body{}"
        );
    }

    #[test]
    fn parse_app_url_boundary_cases() {
        // 无 `/`：默认 index.html。
        assert_eq!(
            parse_app_url("app://localhost"),
            Ok(std::borrow::Cow::Borrowed("index.html"))
        );
        // 带 query 但无 `/`：query 被截断，仍默认 index.html。
        assert_eq!(
            parse_app_url("app://localhost?x=1#frag"),
            Ok(std::borrow::Cow::Borrowed("index.html"))
        );
        // 空 host。
        assert_eq!(
            parse_app_url("app://"),
            Err(AssetError::UnknownHost(String::new()))
        );
        // 无 app:// 前缀。
        assert_eq!(
            parse_app_url("localhost/index.html"),
            Err(AssetError::InvalidUrl("localhost/index.html".to_owned()))
        );
        // 多个斜杠 + `.` 段 + query/fragment 组合。
        assert_eq!(
            parse_app_url("app://localhost///css/./main.css?v=1#top"),
            Ok(std::borrow::Cow::Borrowed("css/main.css"))
        );
        // 反斜杠与 `..` 一律拒绝。
        assert!(matches!(
            parse_app_url("app://localhost/a\\b"),
            Err(AssetError::ForbiddenPath(_))
        ));
        assert!(matches!(
            parse_app_url("app://localhost/a/../b"),
            Err(AssetError::ForbiddenPath(_))
        ));
    }

    #[test]
    fn normalize_path_equivalence_and_errors() {
        for (raw, expected) in [
            ("a/b.css", "a/b.css"),
            ("/a/b.css", "a/b.css"),
            ("///a/b.css", "a/b.css"),
            ("a//b.css", "a/b.css"),
            ("a/./b.css", "a/b.css"),
            ("./a/b.css", "a/b.css"),
            ("a/b.css/", "a/b.css"),
        ] {
            assert_eq!(normalize_path(raw).as_deref(), Ok(expected), "raw={raw}");
        }
        for raw in ["", "/", "///", ".", "./"] {
            assert!(
                matches!(normalize_path(raw), Err(AssetError::NotFound(_))),
                "raw={raw}"
            );
        }
        for raw in ["../a", "a/../b", "a\\b", "/..\\secret"] {
            assert!(
                matches!(normalize_path(raw), Err(AssetError::ForbiddenPath(_))),
                "raw={raw}"
            );
        }
    }

    #[test]
    fn mime_for_extension_case_and_fallback() {
        assert_eq!(mime_for("index.HTML"), "text/html; charset=utf-8");
        assert_eq!(mime_for("a/b.CSS"), "text/css; charset=utf-8");
        assert_eq!(mime_for("a/b.MJS"), "text/javascript; charset=utf-8");
        assert_eq!(mime_for("a/b.JPEG"), "image/jpeg");
        assert_eq!(mime_for("a/b.WOFF2"), "font/woff2");
        assert_eq!(mime_for("a/b.WASM"), "application/wasm");
        assert_eq!(mime_for("noext"), "application/octet-stream");
        assert_eq!(mime_for("a.unknownext"), "application/octet-stream");
    }

    #[test]
    fn is_normalized_matches_full_normalization() {
        // 快速路径判定必须与慢路径结果一致：
        // `is_normalized(p) == true` 时 `normalize_path(p)` 结果应等于 p。
        let cases = [
            "a/b.css",
            "index.html",
            "Theme/Icon/logo.png",
            "fonts/.hidden",
            "a.b/c..d",
            "a/./b.css",
            "a//b.css",
            "./a.css",
            "a/.",
            ".",
            "a/b.css/",
            "",
            "a/../b",
        ];
        for p in cases {
            let fast = is_normalized(p);
            let norm = normalize_path(p).ok().map(|c| c.into_owned());
            if fast {
                assert_eq!(norm.as_deref(), Some(p), "快速路径误判：{p}");
            }
            // 慢路径允许保守判定（如文件名含 `..` 子串，仍归一化为原串）。
        }
    }

    #[test]
    fn insert_static_ignores_forbidden_paths_and_allows_normalization() {
        let mut assets = MemoryAssets::new();
        assert!(!assets.insert_static("../secret", b"bad"));
        assert!(!assets.insert_static("a\\b", b"bad"));
        assert!(assets.insert_static("/css/main.css", b"body{}"));
        // 需重建 String 的非规范路径（含 `//` / `.` 段）在静态表里被忽略。
        assert!(!assets.insert_static("css//nested.css", b"bad"));
        assert!(!assets.insert_static("css/./ignored.css", b"bad"));
        // 段内含 `..` 的合法文件名不能被误当作路径穿越而忽略。
        assert!(assets.insert_static("icons/a..b.png", b"ok"));
        assert_eq!(assets.len(), 2);
        assert_eq!(assets.get("css/main.css"), Some(&b"body{}"[..]));
        assert_eq!(assets.get("icons/a..b.png"), Some(&b"ok"[..]));
    }
}
