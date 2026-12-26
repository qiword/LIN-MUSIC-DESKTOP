//! 远程图片下载宿主：`<img src="http(s)://...">` 与 CSS `url(http(s)://...)`。
//!
//! 主循环从 `RuntimeSession::take_pending_remote_image_urls()` 取 URL 交本模块
//! 后台下载；`poll()` 返回 `(url, bytes)`，由主循环调用 `register_remote_image`
//! 注入。二进制通道（只返回 `Vec<u8>`），与 [`crate::hosts::http::FetchHost`]
//! 的文本响应桥分开。

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use reqwest::blocking::Client;
use reqwest::redirect::Policy;

/// 单张图片最大字节数（防止恶意/异常大图把内存打满）。
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
/// 单张图片下载超时（毫秒）。
const IMAGE_TIMEOUT_MS: u64 = 15_000;
/// 已提交 URL 去重表上限（过长运行后清空，允许旧 URL 再下，避免集合无限增长）。
const SUBMITTED_LIMIT: usize = 4096;

/// 共享图片下载 `Client`（rustls 配置 + 连接池只建一次，避免每张图重建）。
fn shared_client() -> Result<Client, String> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .connect_timeout(Duration::from_millis(5_000))
                .redirect(Policy::limited(5))
                .build()
                .map_err(|error| format!("创建 HTTP 客户端失败：{error}"))
        })
        .clone()
}

/// 一条已完成的图片下载结果。
pub struct ImageFetchResult {
    pub url: String,
    pub outcome: Result<Vec<u8>, String>,
}

struct ImageShared {
    queue: Mutex<VecDeque<ImageFetchResult>>,
}

/// 远程图片下载宿主：线程池 + 完成队列。
pub struct ImageHost {
    shared: Arc<ImageShared>,
    jobs: Arc<Mutex<VecDeque<String>>>,
    wake: Arc<Condvar>,
    /// 已提交过下载的 URL（避免同一 URL 重复派发）。
    submitted: HashSet<String>,
}

impl ImageHost {
    /// 创建工作线程池（默认 4 个 worker，可覆盖 `ZEN_IMAGE_WORKERS`）。
    pub fn new() -> Self {
        let workers = std::env::var("ZEN_IMAGE_WORKERS")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|n| *n > 0 && *n <= 16)
            .unwrap_or(4);
        let shared = Arc::new(ImageShared {
            queue: Mutex::new(VecDeque::new()),
        });
        let jobs: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
        let wake = Arc::new(Condvar::new());
        for index in 0..workers {
            let shared = Arc::clone(&shared);
            let jobs = Arc::clone(&jobs);
            let wake = Arc::clone(&wake);
            let _ = thread::Builder::new()
                .name(format!("lx-image-{index}"))
                .spawn(move || loop {
                    let url = {
                        let mut guard = match jobs.lock() {
                            Ok(guard) => guard,
                            Err(_) => return,
                        };
                        loop {
                            if let Some(url) = guard.pop_front() {
                                break url;
                            }
                            guard = match wake.wait(guard) {
                                Ok(guard) => guard,
                                Err(_) => return,
                            };
                        }
                    };
                    let outcome = download_image(&url);
                    if let Ok(mut queue) = shared.queue.lock() {
                        queue.push_back(ImageFetchResult { url, outcome });
                    }
                });
        }
        Self {
            shared,
            jobs,
            wake,
            submitted: HashSet::new(),
        }
    }

    /// 提交一个图片 URL 下载（已提交过的忽略）。只接受 http(s)。
    pub fn submit(&mut self, url: &str) {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return;
        }
        // 先拿到 owned 字符串再入集合：若入队失败（锁 poison）不把 URL 留在 submitted 里。
        let owned = url.to_owned();
        if let Ok(mut guard) = self.jobs.lock() {
            if self.submitted.len() >= SUBMITTED_LIMIT {
                self.submitted.clear();
            }
            if !self.submitted.insert(owned.clone()) {
                return;
            }
            guard.push_back(owned);
            self.wake.notify_one();
        }
    }

    /// 非阻塞取出所有已完成的下载结果。
    pub fn poll(&self) -> Vec<ImageFetchResult> {
        let mut out = Vec::new();
        if let Ok(mut queue) = self.shared.queue.lock() {
            out.reserve(queue.len());
            out.extend(queue.drain(..));
        }
        out
    }

    /// 尚有未完成的下载（排队 + 结果未取走）。
    pub fn pending(&self) -> usize {
        let jobs = self.jobs.lock().map(|g| g.len()).unwrap_or(0);
        let results = self.shared.queue.lock().map(|g| g.len()).unwrap_or(0);
        jobs + results
    }
}

impl Default for ImageHost {
    fn default() -> Self {
        Self::new()
    }
}

/// 同步下载一张图片（后台线程里执行）。
fn download_image(url: &str) -> Result<Vec<u8>, String> {
    let client = shared_client()?;
    let response = client
        .get(url)
        .timeout(Duration::from_millis(IMAGE_TIMEOUT_MS))
        .send()
        .map_err(|error| format!("图片下载失败：{error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("图片下载失败：HTTP {}", status.as_u16()));
    }
    if let Some(len) = response.content_length() {
        if len as usize > MAX_IMAGE_BYTES {
            return Err(format!("图片过大（{len} 字节）"));
        }
    }
    let bytes = response
        .bytes()
        .map_err(|error| format!("读取图片响应失败：{error}"))?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(format!("图片过大（{} 字节）", bytes.len()));
    }
    if bytes.is_empty() {
        return Err("图片响应为空".to_owned());
    }
    Ok(bytes.to_vec())
}
