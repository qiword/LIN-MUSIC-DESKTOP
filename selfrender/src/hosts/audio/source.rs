//! 音频源解析：`http(s)://` URL 下载到临时文件，`file://` 转本地路径。
//!
//! 落盘后交给 `decode::DecodedStream` 打开（本地 `Read + Seek` 源）。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use reqwest::blocking::Client;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(60);

/// 已下载的临时音频文件；`Drop` 时删除。
#[derive(Debug)]
pub struct TempAudio {
    pub path: PathBuf,
}

impl Drop for TempAudio {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// 把 URL 解析为可交给 Symphonia 打开的本地源。
pub fn resolve(url: &str) -> Result<(PathBuf, Option<TempAudio>), String> {
    let url = url.trim();
    if url.starts_with("http://") || url.starts_with("https://") {
        let path = download(url)?;
        return Ok((path.clone(), Some(TempAudio { path })));
    }
    let path = url.strip_prefix("file://").unwrap_or(url);
    Ok((PathBuf::from(path), None))
}

/// 创建下载客户端（rustls + 超时 + 浏览器 User-Agent）。
fn client() -> Result<Client, String> {
    Client::builder()
        .user_agent(DEFAULT_USER_AGENT)
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(TOTAL_TIMEOUT)
        // reqwest 默认会在跳转时把 Referer 改写为上一跳 URL；B 站音频流常 302 到
        // 其他域名（如 CDN），该域名仍校验 `Referer: https://www.bilibili.com/`，
        // 被改写后会 403。关掉自动改写，保留手动设置的 Referer。
        .referer(false)
        .build()
        .map_err(|error| format!("创建 HTTP 客户端失败：{error}"))
}

fn download(url: &str) -> Result<PathBuf, String> {
    let client = client()?;
    let mut request = client.get(url);
    // B 站媒体流（DASH/m4s）必须带 Referer，否则返回 403。
    if url.contains("bilivideo") || url.contains("hdslb") || url.contains("bilibili") || url.contains("mountaintoys") {
        request = request.header("Referer", "https://www.bilibili.com/");
    }
    let response = request
        .send()
        .map_err(|error| format!("下载音频失败（{url}）：{error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("下载音频失败（{url}）：HTTP {status}"));
    }
    let bytes = response
        .bytes()
        .map_err(|error| format!("读取音频响应失败（{url}）：{error}"))?;
    if bytes.is_empty() {
        return Err(format!("下载音频失败（{url}）：响应为空"));
    }
    let path = temp_path();
    std::fs::write(&path, &bytes).map_err(|error| format!("写入临时音频文件失败：{error}"))?;
    Ok(path)
}

fn temp_path() -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|dur| dur.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "lx-audio-{}-{nanos}-{seq}.audio",
        std::process::id()
    ))
}

/// 测试辅助：确认本地路径存在。
#[allow(dead_code)]
pub fn local_exists(url: &str) -> bool {
    Path::new(url).is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_local_path_passthrough() {
        let (path, temp) = resolve("/tmp/some-file.mp3").expect("resolve");
        assert!(temp.is_none());
        assert_eq!(path, PathBuf::from("/tmp/some-file.mp3"));
    }

    #[test]
    fn resolve_file_scheme_strips_prefix() {
        let (path, temp) = resolve("file:///tmp/song.flac").expect("resolve");
        assert!(temp.is_none());
        assert_eq!(path, PathBuf::from("/tmp/song.flac"));
    }

    #[test]
    fn resolve_http_reports_error_for_unreachable() {
        // 127.0.0.1:1 拒绝连接 → 返回 Err 而不是 panic。
        let error = resolve("http://127.0.0.1:1/song.mp3").expect_err("should fail");
        assert!(error.contains("下载音频失败"), "error={error}");
    }
}
