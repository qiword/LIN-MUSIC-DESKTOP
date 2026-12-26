//! HTTP 桥（`lx_http` / `fetch_host`）：在后台线程执行请求并回投 JS。
//!
//! 请求/响应均为 JSON 文本；`fetch_host` 与 `lx_http` 异步提交后立即返回任务 id，
//! 主循环每帧 `poll()` 取回结果并以同名宿主事件回派。
//! URL 限定 `http(s)`，不向页面暴露任意命令执行。
//!
//! 请求：`{"method":"GET","url":"...","headers":{...},"body":"","timeoutMs":15000}`
//! 响应：`{"status":200,"url":"...","headers":{...},"body":"..."}`
//! 提交返回：`{"id":7}`；完成事件负载：`{"id":7,"ok":true,"value":{...}}` 或 `{"id":7,"ok":false,"error":"..."}`。

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use reqwest::blocking::Client;
use reqwest::redirect::Policy;

/// 一次请求的规范化参数（同步/异步共用）。
struct RequestSpec {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    body: String,
    timeout_ms: f64,
}

/// 解析请求 JSON 并做安全校验（URL 仅限 http(s)、拦截 QQ 域名、方法头合法）。
fn parse_request(payload: &str) -> Result<RequestSpec, String> {
    let request: serde_json::Value = serde_json::from_str(payload)
        .map_err(|error| format!("HTTP 请求参数不是有效 JSON：{error}"))?;
    let method = request
        .get("method")
        .and_then(|value| value.as_str())
        .map(|value| value.trim().to_ascii_uppercase())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "GET".to_owned());
    if !method
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
    {
        return Err("非法 HTTP 方法".to_owned());
    }
    let url = request
        .get("url")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "HTTP 请求缺少 URL".to_owned())?;
    let url_lower = url.to_ascii_lowercase();
    if !(url_lower.starts_with("http://") || url_lower.starts_with("https://")) {
        return Err("仅支持 http/https 请求".to_owned());
    }
    // QQ 音源当前不可用：上游签名接口频繁失败，且在搜索/换源链路里制造大量
    // 无效请求与错误。这里在 HTTP 桥统一拦截，避免继续访问 QQ 域名。
    if url_lower.contains("y.qq.com") || url_lower.contains("qq.com/cgi-bin/musics") {
        return Err("QQ 音源不可用，已移除".to_owned());
    }
    let timeout_ms = request
        .get("timeoutMs")
        .and_then(|value| value.as_f64())
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(15_000.0)
        .clamp(100.0, 120_000.0);
    let body = request
        .get("body")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_owned();
    let mut headers: Vec<(String, String)> = Vec::new();
    if let Some(map) = request.get("headers").and_then(|value| value.as_object()) {
        for (name, value) in map {
            let name = name.trim();
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
            {
                continue;
            }
            let value = match value {
                serde_json::Value::String(text) => text.clone(),
                serde_json::Value::Number(number) => number.to_string(),
                serde_json::Value::Bool(flag) => flag.to_string(),
                _ => continue,
            };
            if value.contains('\r') || value.contains('\n') {
                continue;
            }
            headers.push((name.to_owned(), value));
        }
    }
    Ok(RequestSpec {
        method,
        url: url.to_owned(),
        headers,
        body,
        timeout_ms,
    })
}

/// 构造一次请求用的客户端（超时、重定向、压缩由 reqwest 处理）。
///
/// 共享同一 `Client`：rustls 配置 + 连接池只需建一次（每请求新建代价高且丢失
/// 连接复用）；单次请求的 total timeout 由 `RequestBuilder::timeout` 覆盖。
fn shared_client() -> Result<Client, String> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .redirect(Policy::limited(5))
                .build()
                .map_err(|error| format!("创建 HTTP 客户端失败：{error}"))
        })
        .clone()
}

/// 把 reqwest 错误映射成稳定的中文提示。
fn describe_request_error(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        return "请求超时".to_owned();
    }
    if error.is_connect() {
        return "无法连接到服务器".to_owned();
    }
    if error.is_redirect() {
        return "重定向次数过多".to_owned();
    }
    format!("HTTP 请求失败：{error}")
}

/// 执行一次已校验的 HTTP 请求（reqwest，rustls），返回响应 JSON 文本。
fn execute_request(spec: &RequestSpec) -> Result<String, String> {
    let RequestSpec {
        method,
        url,
        headers,
        body,
        timeout_ms,
    } = spec;
    let client = shared_client()?;
    let mut builder = match method.as_str() {
        "GET" => client.get(url),
        "POST" => client.post(url),
        "PUT" => client.put(url),
        "DELETE" => client.delete(url),
        "HEAD" => client.head(url),
        "PATCH" => client.patch(url),
        other => client.request(
            reqwest::Method::from_bytes(other.as_bytes())
                .map_err(|error| format!("非法 HTTP 方法：{error}"))?,
            url,
        ),
    };
    let mut has_content_type = false;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("content-type") {
            has_content_type = true;
        }
        builder = builder.header(name, value);
    }
    if !body.is_empty() {
        if !has_content_type {
            builder = builder.header("content-type", "application/x-www-form-urlencoded");
        }
        builder = builder.body(body.clone());
    }
    let builder = builder.timeout(Duration::from_millis((*timeout_ms).max(100.0) as u64));
    let response = builder
        .send()
        .map_err(|error| describe_request_error(&error))?;
    let status = response.status();
    let final_url = response.url().to_string();
    let mut out_headers: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in response.headers() {
        let key = name.as_str().to_ascii_lowercase();
        if matches!(
            key.as_str(),
            "content-encoding" | "content-length" | "transfer-encoding"
        ) {
            // 响应体已由 reqwest 解压；长度/编码与解压后的体不再对应。
            continue;
        }
        if let Ok(text) = value.to_str() {
            match out_headers.entry(key) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(text.to_owned());
                }
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    let existing = entry.get_mut();
                    if !existing.is_empty() {
                        existing.push_str(", ");
                    }
                    existing.push_str(text);
                }
            }
        }
    }
    let bytes = response
        .bytes()
        .map_err(|error| describe_request_error(&error))?;
    let body_text = String::from_utf8_lossy(&bytes);
    Ok(serde_json::json!({
        "status": status.as_u16(),
        "url": final_url,
        "headers": out_headers,
        "body": body_text,
    })
    .to_string())
}

/// 执行一次同步 HTTP 请求，返回响应 JSON 文本。
pub fn request_json(payload: &str) -> Result<String, String> {
    let spec = parse_request(payload)?;
    execute_request(&spec)
}

// ---------------------------------------------------------------------------
// 异步 `lx_http`（渲染层回退分支）：提交到 `task::shared()` 后台线程池
// ---------------------------------------------------------------------------

/// 完成结果队列共享引用（id, 结果）——避免重复写出长类型。
type HttpResultQueue = Arc<Mutex<VecDeque<(u64, Result<String, String>)>>>;

/// `lx_http` 的异步宿主：把原本在主线程同步执行的 `request_json` 提交到
/// `crate::infra::task::shared()` 后台线程池，立即返回请求 id；结果由主循环 `poll()`
/// 取回后以 `lx_http` 事件回派（避免渲染层 HTTP 回退分支阻塞 UI）。
pub struct LxHttpHost {
    next_id: AtomicU64,
    in_flight: AtomicUsize,
    results: HttpResultQueue,
}

impl LxHttpHost {
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            in_flight: AtomicUsize::new(0),
            results: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    /// 提交一次异步请求，返回请求 id（JS 侧 pending 表按它匹配）。
    pub fn submit(&self, payload: &str) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.in_flight.fetch_add(1, Ordering::Relaxed);
        let payload = payload.to_owned();
        let results = Arc::clone(&self.results);
        crate::infra::task::shared().submit(move || {
            let outcome = request_json(&payload);
            if let Ok(mut queue) = results.lock() {
                queue.push_back((id, outcome));
            }
        });
        id
    }

    /// 非阻塞取出已完成结果（供主循环每帧调用）。
    pub fn poll(&self) -> Vec<(u64, Result<String, String>)> {
        let mut out = Vec::new();
        if let Ok(mut queue) = self.results.lock() {
            out.reserve(queue.len());
            out.extend(queue.drain(..));
        }
        if !out.is_empty() {
            self.in_flight.fetch_sub(out.len(), Ordering::Relaxed);
        }
        out
    }

    /// 在途 + 已完成待取的数量（供主循环决定是否短心跳唤醒）。
    pub fn pending(&self) -> usize {
        self.in_flight.load(Ordering::Relaxed)
    }
}

impl Default for LxHttpHost {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// 后台线程池异步 fetch（`fetch_host`）
// --------------------------------------------------------------------------

/// 一条已完成的异步请求结果（等主循环 `poll()` 取走并派发事件）。
pub struct FetchResult {
    pub id: u64,
    pub outcome: Result<String, String>,
}

struct FetchShared {
    queue: Mutex<VecDeque<FetchResult>>,
}

/// 后台 fetch 宿主：线程池 + 完成队列。
///
/// 对应 Electron 主进程里 `needle` 在 Node 线程池里发请求、结果经 IPC 回渲染层；
/// 这里用固定大小的工作线程 + 完成队列，JS 主线程零阻塞。
#[allow(clippy::type_complexity)]
pub struct FetchHost {
    shared: Arc<FetchShared>,
    jobs: Arc<Mutex<VecDeque<(u64, RequestSpec)>>>,
    wake: Arc<Condvar>,
    next_id: u64,
}

impl FetchHost {
    /// 创建工作线程池（默认 6 个 worker，可覆盖 `ZEN_FETCH_WORKERS`）。
    pub fn new() -> Self {
        let workers = std::env::var("ZEN_FETCH_WORKERS")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|n| *n > 0 && *n <= 32)
            .unwrap_or(6);
        let shared = Arc::new(FetchShared {
            queue: Mutex::new(VecDeque::new()),
        });
        let jobs: Arc<Mutex<VecDeque<(u64, RequestSpec)>>> = Arc::new(Mutex::new(VecDeque::new()));
        let wake = Arc::new(Condvar::new());
        for index in 0..workers {
            let shared = Arc::clone(&shared);
            let jobs = Arc::clone(&jobs);
            let wake = Arc::clone(&wake);
            let _ = thread::Builder::new()
                .name(format!("lx-fetch-{index}"))
                .spawn(move || loop {
                    let job = {
                        let mut guard = match jobs.lock() {
                            Ok(guard) => guard,
                            Err(_) => return,
                        };
                        loop {
                            if let Some(job) = guard.pop_front() {
                                break job;
                            }
                            guard = match wake.wait(guard) {
                                Ok(guard) => guard,
                                Err(_) => return,
                            };
                        }
                    };
                    let (id, spec) = job;
                    let outcome = execute_request(&spec);
                    if let Ok(mut queue) = shared.queue.lock() {
                        queue.push_back(FetchResult { id, outcome });
                    }
                });
        }
        Self {
            shared,
            jobs,
            wake,
            next_id: 1,
        }
    }

    /// 提交一次异步请求（参数校验失败立即返回错误；成功返回任务编号）。
    pub fn submit(&mut self, payload: &str) -> Result<u64, String> {
        let spec = parse_request(payload)?;
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        if let Ok(mut guard) = self.jobs.lock() {
            guard.push_back((id, spec));
            self.wake.notify_one();
        }
        Ok(id)
    }

    /// 非阻塞取出所有已完成结果（供主循环每帧调用）。
    pub fn poll(&self) -> Vec<FetchResult> {
        let mut out = Vec::new();
        if let Ok(mut queue) = self.shared.queue.lock() {
            out.reserve(queue.len());
            out.extend(queue.drain(..));
        }
        out
    }

    /// 尚未完成的任务数（诊断用）。
    pub fn pending(&self) -> usize {
        let jobs = self.jobs.lock().map(|g| g.len()).unwrap_or(0);
        let results = self.shared.queue.lock().map(|g| g.len()).unwrap_or(0);
        jobs + results
    }
}

impl Default for FetchHost {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_json_rejects_non_http_url() {
        assert!(request_json("{\"url\":\"file:///etc/passwd\"}").is_err());
        assert!(request_json("not json").is_err());
    }

    #[test]
    fn request_json_rejects_qq_source_urls() {
        let err = request_json("{\"url\":\"https://u.y.qq.com/cgi-bin/musics.fcg?sign=x\"}")
            .expect_err("QQ 源必须被拦截");
        assert!(err.contains("QQ 音源不可用"), "{err}");
    }

    #[test]
    fn fetch_host_runs_requests_off_thread_and_polls_results() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request);
                let body = "async-ok";
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        let mut host = FetchHost::new();
        let payload = format!(
            "{{\"method\":\"GET\",\"url\":\"http://127.0.0.1:{port}/a\",\"timeoutMs\":5000}}"
        );
        let first = host.submit(&payload).expect("submit first");
        let second = host.submit(&payload).expect("submit second");
        assert_ne!(first, second, "任务编号应递增");
        // 非法 URL 在提交时就报错，不进线程池。
        assert!(host.submit("{\"url\":\"file:///etc/passwd\"}").is_err());
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut done = Vec::new();
        while Instant::now() < deadline && done.len() < 2 {
            for result in host.poll() {
                let value: serde_json::Value =
                    serde_json::from_str(&result.outcome.expect("request outcome")).expect("json");
                assert_eq!(value["status"], 200);
                assert_eq!(value["body"], "async-ok");
                done.push(result.id);
            }
            thread::sleep(Duration::from_millis(10));
        }
        server.join().expect("server");
        done.sort_unstable();
        let mut expected = vec![first, second];
        expected.sort_unstable();
        assert_eq!(done, expected, "两个任务都应完成并被轮询到");
        assert_eq!(host.pending(), 0);
    }

    #[test]
    fn lx_http_host_runs_on_task_pool_and_polls_result() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            let body = "lx-http-ok";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        });
        let host = LxHttpHost::new();
        let payload = format!(
            "{{\"method\":\"GET\",\"url\":\"http://127.0.0.1:{port}/x\",\"timeoutMs\":5000}}"
        );
        let started = Instant::now();
        let id = host.submit(&payload);
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "submit 应立即返回"
        );
        assert_eq!(host.pending(), 1);
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut found = None;
        while Instant::now() < deadline {
            for (rid, outcome) in host.poll() {
                if rid == id {
                    found = Some(outcome);
                }
            }
            if found.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        server.join().expect("server");
        let value: serde_json::Value =
            serde_json::from_str(&found.expect("result").expect("outcome")).expect("json");
        assert_eq!(value["status"], 200);
        assert_eq!(value["body"], "lx-http-ok");
        assert_eq!(host.pending(), 0);
    }

    #[test]
    fn request_json_fetches_from_local_http_server() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            let body = "hello from local";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        });
        let payload = format!(
            "{{\"method\":\"GET\",\"url\":\"http://127.0.0.1:{port}/script.js\",\"headers\":{{\"accept\":\"*/*\"}},\"timeoutMs\":5000}}"
        );
        let raw = request_json(&payload).expect("request_json");
        let value: serde_json::Value = serde_json::from_str(&raw).expect("json");
        assert_eq!(value["status"], 200);
        assert_eq!(value["body"], "hello from local");
        assert_eq!(
            value["headers"]["content-type"],
            "text/plain; charset=utf-8"
        );
        server.join().expect("server");
    }
}
