//! `index.html` 解析辅助（`build.rs` 与运行时共用）。
//!
//! 提取内联 `<script>` 与 `<link rel="stylesheet" href=...>` 引用。

/// 提取无 `src` 的内联 `<script>` 内容（作为 boot step 依次执行）。
#[allow(dead_code)]
pub fn extract_inline_scripts(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find("<script") {
        let after = &rest[start + 7..];
        let Some(gt) = after.find('>') else { break };
        let tag = &after[..gt];
        if !tag.contains("src") {
            let body = &after[gt + 1..];
            if let Some(end) = body.find("</script>") {
                out.push(body[..end].to_string());
                rest = &body[end + 9..];
                continue;
            }
        }
        rest = &after[gt + 1..];
    }
    out
}

/// 从 index.html 提取 `<link rel="stylesheet" href="...">` 引用的本地 CSS 文件名。
///
/// dist 会保留多个带 hash 的旧 CSS，必须用 index.html 的实际引用，不能随便取一个。
pub fn extract_stylesheet_href(html: &str) -> Option<String> {
    let mut rest = html;
    while let Some(start) = rest.find("<link") {
        let after = &rest[start + 5..];
        let Some(gt) = after.find('>') else { break };
        let tag = &after[..gt];
        if tag.contains("stylesheet") {
            if let Some(href_pos) = tag.find("href") {
                let value = &tag[href_pos + 4..];
                if let Some(eq) = value.find('=') {
                    let value = value[eq + 1..].trim_start();
                    let href = match value.chars().next() {
                        Some(q @ ('\'' | '"')) => value
                            .get(1..)
                            .unwrap_or("")
                            .split(q)
                            .next()
                            .unwrap_or("")
                            .to_string(),
                        Some(_) => value.split_whitespace().next().unwrap_or("").to_string(),
                        None => String::new(),
                    };
                    if href.ends_with(".css") {
                        return Some(href.rsplit('/').next().unwrap_or(&href).to_string());
                    }
                }
            }
        }
        rest = &after[gt + 1..];
    }
    None
}
