//! 自渲染视频宿主（`lx_video` 通道）：ffmpeg 解码视频流 → 原始 RGBA 帧。
//!
//! 渲染层的 `<video src="video://<key>">` 被运行时当图片层绘制；帧由本模块的
//! ffmpeg 子进程解码后暂存，主循环 `take_frames()` 取出并调用
//! `RuntimeSession::register_video_frame` 注入（首帧建 Scene，后续只换纹理）。
//!
//! 命令（JSON）：
//! - `play {key,url,width,height}`：从当前时间开始解码（已在播则忽略）；
//! - `pause {key}` / `seek {key,time}` / `stop {key}`；
//! - `status {key}` → `{time, ended, error}`。
//!
//! 暂停/跳转以「杀子进程 + 重启 ffmpeg（`-ss time`）」实现；`-re` 按原始
//! 帧率读输入，帧号换算媒体时间。

use std::collections::HashMap;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

const FPS: u64 = 30;
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
const MAX_WIDTH: u32 = 1280;

/// 一帧待注入运行时的视频帧（预乘 RGBA8；ffmpeg 输出 alpha=255，与原值一致）。
pub struct VideoFrame {
    pub key: String,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

struct Running {
    child: Arc<Mutex<Option<Child>>>,
    alive: Arc<AtomicBool>,
    frames: Arc<AtomicU64>,
    /// 本次解码起始时间（秒）。
    base: f64,
}

struct KeyState {
    url: String,
    width: u32,
    height: u32,
    /// 当前/暂停时的媒体时间基准（秒）。
    base: f64,
    playing: bool,
    ended: bool,
    error: Option<String>,
    running: Option<Running>,
}

impl KeyState {
    /// 当前媒体时间（秒）。
    fn time(&self) -> f64 {
        match self.running.as_ref() {
            Some(running) if self.playing => {
                running.base + running.frames.load(Ordering::Relaxed) as f64 / FPS as f64
            }
            _ => self.base,
        }
    }
}

/// 视频宿主：多路 key 的 ffmpeg 解码与帧暂存。
#[derive(Default)]
pub struct VideoHost {
    frames: Arc<Mutex<HashMap<String, VideoFrame>>>,
    states: HashMap<String, KeyState>,
}

fn is_bilibili(url: &str) -> bool {
    url.contains("bilivideo") || url.contains("hdslb") || url.contains("bilibili") || url.contains("mountaintoys")
}

/// 启动 ffmpeg 解码子进程；返回子进程句柄与帧计数/存活标志。
fn spawn_decode(
    key: String,
    url: String,
    width: u32,
    height: u32,
    start_secs: f64,
    frames_map: Arc<Mutex<HashMap<String, VideoFrame>>>,
) -> Result<(Arc<Mutex<Option<Child>>>, Arc<AtomicBool>, Arc<AtomicU64>), String> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-v", "error", "-nostdin", "-re"]);
    cmd.args(["-user_agent", USER_AGENT]);
    if is_bilibili(&url) {
        cmd.args(["-referer", "https://www.bilibili.com/"]);
    }
    if start_secs > 0.05 {
        cmd.args(["-ss", &format!("{start_secs:.3}")]);
    }
    cmd.args(["-i", &url, "-an"]);
    cmd.args(["-vf", &format!("scale={width}:{height}")]);
    cmd.args(["-pix_fmt", "rgba", "-f", "rawvideo", "-r", &FPS.to_string()]);
    cmd.arg("pipe:1");
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|error| format!("启动 ffmpeg 失败：{error}"))?;
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        return Err("ffmpeg 没有 stdout 管道".to_owned());
    };
    let child = Arc::new(Mutex::new(Some(child)));
    let alive = Arc::new(AtomicBool::new(true));
    let frames = Arc::new(AtomicU64::new(0));
    let alive_thread = Arc::clone(&alive);
    let frames_thread = Arc::clone(&frames);
    thread::spawn(move || {
        let frame_bytes = (width as usize) * (height as usize) * 4;
        let mut buf = vec![0u8; frame_bytes];
        while alive_thread.load(Ordering::Relaxed) {
            if stdout.read_exact(&mut buf).is_err() {
                break;
            }
            frames_thread.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut map) = frames_map.lock() {
                // 只保留最新帧：主循环没取走旧帧时直接覆盖（避免积压）。
                map.insert(
                    key.clone(),
                    VideoFrame {
                        key: key.clone(),
                        width,
                        height,
                        pixels: buf.clone(),
                    },
                );
            }
        }
        alive_thread.store(false, Ordering::Relaxed);
    });
    Ok((child, alive, frames))
}

/// 停掉一路正在解码的 ffmpeg 并回收子进程。
fn stop_running(running: &Running) {
    running.alive.store(false, Ordering::Relaxed);
    if let Ok(mut guard) = running.child.lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl VideoHost {
    /// 新建宿主。
    pub fn new() -> Self {
        Self::default()
    }

    /// 处理 `lx_video` 通道命令；返回值为响应值 JSON（外层信封由运行时封装）。
    pub fn handle(&mut self, payload: &str) -> Result<String, String> {
        let value: serde_json::Value =
            serde_json::from_str(payload).map_err(|error| format!("lx_video 参数不是 JSON：{error}"))?;
        let cmd = value.get("cmd").and_then(|v| v.as_str()).unwrap_or("");
        let key = value
            .get("key")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned();
        if key.is_empty() {
            return Err("lx_video 缺少 key".to_owned());
        }
        match cmd {
            "play" => {
                self.cmd_play(&value, &key)?;
                self.ok_status(&key)
            }
            "pause" => {
                self.cmd_pause(&key);
                self.ok_status(&key)
            }
            "seek" => {
                let time = value.get("time").and_then(|v| v.as_f64()).unwrap_or(0.0);
                self.cmd_seek(&key, time.max(0.0))?;
                self.ok_status(&key)
            }
            "stop" => {
                if let Some(state) = self.states.remove(&key) {
                    if let Some(running) = state.running {
                        stop_running(&running);
                    }
                }
                if let Ok(mut map) = self.frames.lock() {
                    map.remove(&key);
                }
                Ok("{}".to_owned())
            }
            "status" => self.ok_status(&key),
            other => Err(format!("未知 lx_video 命令：{other}")),
        }
    }

    fn ok_status(&self, key: &str) -> Result<String, String> {
        let Some(state) = self.states.get(key) else {
            return Ok("{\"time\":0,\"ended\":false,\"error\":null}".to_owned());
        };
        let status = serde_json::json!({
            "time": state.time(),
            "ended": state.ended,
            "error": state.error,
        });
        Ok(status.to_string())
    }

    fn cmd_play(&mut self, value: &serde_json::Value, key: &str) -> Result<(), String> {
        let existing_url = self.states.get(key).map(|state| state.url.clone());
        let url = value
            .get("url")
            .and_then(|v| v.as_str())
            .map(str::to_owned)
            .filter(|url| !url.is_empty())
            .or(existing_url)
            .ok_or_else(|| "lx_video play 缺少 url".to_owned())?;
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err("lx_video play 只支持 http(s) 视频流".to_owned());
        }
        let width = value
            .get("width")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let height = value
            .get("height")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let (width, height) = normalize_size(width, height);
        let base = self.states.get(key).map_or(0.0, |state| state.time());
        let state = self.states.entry(key.to_owned()).or_insert_with(|| KeyState {
            url: url.clone(),
            width,
            height,
            base,
            playing: false,
            ended: false,
            error: None,
            running: None,
        });
        if state.playing {
            return Ok(());
        }
        state.url = url.clone();
        state.width = width;
        state.height = height;
        state.base = base;
        state.ended = false;
        state.error = None;
        self.start_running(key, base)?;
        if let Some(state) = self.states.get_mut(key) {
            state.playing = true;
        }
        Ok(())
    }

    fn start_running(&mut self, key: &str, base: f64) -> Result<(), String> {
        let Some(state) = self.states.get(key) else {
            return Err("lx_video 内部状态缺失".to_owned());
        };
        let (child, alive, frames) = match spawn_decode(
            key.to_owned(),
            state.url.clone(),
            state.width,
            state.height,
            base,
            Arc::clone(&self.frames),
        ) {
            Ok(parts) => parts,
            Err(error) => {
                if let Some(state) = self.states.get_mut(key) {
                    state.error = Some(error.clone());
                    state.playing = false;
                    state.running = None;
                }
                return Err(error);
            }
        };
        if let Some(state) = self.states.get_mut(key) {
            state.running = Some(Running {
                child,
                alive,
                frames,
                base,
            });
        }
        Ok(())
    }

    fn cmd_pause(&mut self, key: &str) {
        let Some(state) = self.states.get_mut(key) else {
            return;
        };
        if !state.playing {
            return;
        }
        let time = state.time();
        state.base = time;
        state.playing = false;
        if let Some(running) = state.running.take() {
            stop_running(&running);
        }
    }

    fn cmd_seek(&mut self, key: &str, time: f64) -> Result<(), String> {
        let Some(state) = self.states.get_mut(key) else {
            return Err("lx_video seek：未知 key".to_owned());
        };
        let was_playing = state.playing;
        state.base = time;
        state.ended = false;
        state.error = None;
        if let Some(running) = state.running.take() {
            stop_running(&running);
        }
        state.playing = false;
        if was_playing {
            self.start_running(key, time)?;
            if let Some(state) = self.states.get_mut(key) {
                state.playing = true;
            }
        }
        Ok(())
    }

    /// 取走所有最新待注入帧（按 key 去重：只保留每路最新一帧）。
    pub fn take_frames(&mut self) -> Vec<VideoFrame> {
        let mut out = Vec::new();
        if let Ok(mut map) = self.frames.lock() {
            for (_, frame) in map.drain() {
                out.push(frame);
            }
        }
        // 解码线程已退出的会话：更新 ended 状态（不主动回头重启）。
        for state in self.states.values_mut() {
            if !state.playing {
                continue;
            }
            let finished = state
                .running
                .as_ref()
                .is_some_and(|running| !running.alive.load(Ordering::Relaxed));
            if finished {
                state.base = state.time();
                state.playing = false;
                state.ended = true;
                state.running = None;
            }
        }
        out
    }

    /// 是否有视频正在播放（主循环据此保持 16ms 心跳轮询新帧）。
    pub fn is_active(&self) -> bool {
        self.states.values().any(|state| state.playing)
    }
}

/// 规范化输出尺寸：宽度上限 `MAX_WIDTH`，高宽按 16 的倍数对齐、尺寸非零。
fn normalize_size(width: u32, height: u32) -> (u32, u32) {
    let (width, height) = if width > 0 && height > 0 {
        (width, height)
    } else {
        (640, 360)
    };
    let (width, height) = if width > MAX_WIDTH {
        let scaled = height.saturating_mul(MAX_WIDTH) / width;
        (MAX_WIDTH, scaled.max(2))
    } else {
        (width, height)
    };
    let even = |value: u32| (value.max(2) / 2) * 2;
    (even(width), even(height))
}

#[cfg(test)]
mod tests {
    use super::normalize_size;

    #[test]
    fn normalize_size_defaults_and_caps() {
        assert_eq!(normalize_size(0, 0), (640, 360));
        assert_eq!(normalize_size(852, 480), (852, 480));
        assert_eq!(normalize_size(1920, 1080), (1280, 720));
    }
}
