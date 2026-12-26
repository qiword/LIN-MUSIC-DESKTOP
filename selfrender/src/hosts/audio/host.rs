//! 音频宿主（`lx_audio` 通道）：解码、播放状态机与 PulseAudio 输出。
//!
//! 解码：Symphonia 输出 s16le/44.1k/stereo（见 [`crate::hosts::audio::decode`]）；
//! 网络 URL 先落临时文件（见 [`crate::hosts::audio::source`]）。
//! 输出：`libpulse-simple`（dlopen）；无 PulseAudio 时回退为静音按 PCM 时长推进。
//!
//! 命令（JSON）：`load {id,url,autoplay,volume,muted,rate,loop}`、`play|pause|stop|destroy`、
//! `seek {time}`、`setVolume|setMuted|setRate|setLoop`、`status` 返回
//! `{state,ready,paused,time,duration,error,errorCode}`；`state` 为
//! `idle|loading|playing|paused|ended|error`。

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void};
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::hosts::audio::decode::{DecodedStream, OUTPUT_SAMPLE_RATE};
use crate::hosts::audio::source;

const SAMPLE_RATE: u32 = OUTPUT_SAMPLE_RATE;
const CHANNELS: u16 = 2;
const BYTES_PER_SEC: f64 = (SAMPLE_RATE as f64) * (CHANNELS as f64) * 2.0;

/// 解码 PCM 帧进入有界队列：8 帧 × 8192B ≈ 370ms 缓冲。
/// decode 端填满后会阻塞（背压），writer 端则按 Pulse 阻塞节拍消费。
const PCM_QUEUE_FRAMES: usize = 8;

/// 解析好的本地音频源（`TempAudio` 随 session 存活，Drop 时删临时文件）。
struct ResolvedSource {
    path: PathBuf,
    _temp: Option<source::TempAudio>,
}

/// 解析状态：由独立 `audio-resolve` 线程填充，probe/decoder 等待。
enum ResolveState {
    Pending,
    Done(Result<Arc<ResolvedSource>, String>),
}

/// 解析槽 + 条件变量；避免 `source::resolve`（网络下载）在音频线程里阻塞。
struct ResolveSlot {
    state: Mutex<ResolveState>,
    cond: Condvar,
}

impl ResolveSlot {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(ResolveState::Pending),
            cond: Condvar::new(),
        })
    }

    /// 记录解析结果并唤醒等待者。
    fn complete(&self, result: Result<Arc<ResolvedSource>, String>) {
        if let Ok(mut state) = self.state.lock() {
            *state = ResolveState::Done(result);
        }
        self.cond.notify_all();
    }

    /// 等待解析结果；代次变化/会话关闭时返回 `None`（调用方应中断）。
    fn wait(&self, session: &AudioSession, generation: u64) -> Option<Result<Arc<ResolvedSource>, String>> {
        let mut state = self.state.lock().ok()?;
        loop {
            if session.generation.load(Ordering::SeqCst) != generation
                || session.closed.load(Ordering::SeqCst)
            {
                return None;
            }
            match &*state {
                ResolveState::Pending => {}
                ResolveState::Done(result) => return Some(result.clone()),
            }
            let (guard, _timeout) = self
                .cond
                .wait_timeout(state, Duration::from_millis(20))
                .ok()?;
            state = guard;
        }
    }

    /// 只等解析结果（不受解码代次变化影响，仅随会话关闭中断）。
    ///
    /// `spawn_probe` 这类后台任务与解码代次无关：`play()` 会递增 `generation`，
    /// 若用 [`Self::wait`] 会在解析完成前被误判为「代次已变」而提前退出，
    /// 导致 `duration` 永远为 0。
    fn wait_resolved(&self, session: &AudioSession) -> Option<Result<Arc<ResolvedSource>, String>> {
        let mut state = self.state.lock().ok()?;
        loop {
            if session.closed.load(Ordering::SeqCst) {
                return None;
            }
            match &*state {
                ResolveState::Pending => {}
                ResolveState::Done(result) => return Some(result.clone()),
            }
            let (guard, _timeout) = self
                .cond
                .wait_timeout(state, Duration::from_millis(20))
                .ok()?;
            state = guard;
        }
    }
}

/// 一条 `load` 建立的播放状态；与 DOM 的 `HTMLMediaElement` 分离（对应 Servo `Player`）。
struct AudioSession {
    /// 当前解码代次；stop/seek/rate 变更时递增，旧 worker / 探针据此放弃结果。
    generation: AtomicU64,
    closed: AtomicBool,
    paused: AtomicBool,
    ended: AtomicBool,
    ready: AtomicBool,
    active: AtomicBool,
    duration_ms: AtomicU64,
    /// 当前解码起点（seek 目标，源时间毫秒）。
    base_ms: AtomicU64,
    /// 本代已写入输出（或静音推进）的 PCM 字节数。
    bytes_written: AtomicU64,
    rate_bits: AtomicU32,
    volume_bits: AtomicU32,
    muted: AtomicBool,
    loop_play: AtomicBool,
    error: Mutex<Option<String>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    /// 解析结果槽（独立线程解析 URL → 本地临时文件，解码线程只等待结果）。
    resolved: Arc<ResolveSlot>,
}

impl AudioSession {
    fn new(volume: f32, muted: bool, rate: f32, loop_play: bool) -> Arc<Self> {
        Arc::new(Self {
            generation: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            paused: AtomicBool::new(true),
            ended: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            active: AtomicBool::new(false),
            duration_ms: AtomicU64::new(0),
            base_ms: AtomicU64::new(0),
            bytes_written: AtomicU64::new(0),
            rate_bits: AtomicU32::new(rate.clamp(0.5, 4.0).to_bits()),
            volume_bits: AtomicU32::new(volume.clamp(0.0, 2.0).to_bits()),
            muted: AtomicBool::new(muted),
            loop_play: AtomicBool::new(loop_play),
            error: Mutex::new(None),
            worker: Mutex::new(None),
            resolved: ResolveSlot::new(),
        })
    }

    fn rate(&self) -> f32 {
        f32::from_bits(self.rate_bits.load(Ordering::Relaxed))
    }

    fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    fn position_sec(&self) -> f64 {
        let duration = self.duration_ms.load(Ordering::Relaxed);
        if self.ended.load(Ordering::Relaxed) && duration > 0 {
            return duration as f64 / 1000.0;
        }
        let base_ms = self.base_ms.load(Ordering::Relaxed) as f64;
        let bytes = self.bytes_written.load(Ordering::Relaxed) as f64;
        let rate = self.rate() as f64;
        let mut ms = base_ms + bytes / BYTES_PER_SEC * rate * 1000.0;
        if duration > 0 && ms > duration as f64 {
            ms = duration as f64;
        }
        (ms / 1000.0).max(0.0)
    }

    fn state_name(&self) -> &'static str {
        if self.error.lock().map(|e| e.is_some()).unwrap_or(false) {
            return "error";
        }
        if self.ended.load(Ordering::Relaxed) {
            return "ended";
        }
        if self.ready.load(Ordering::Relaxed) {
            return if self.paused.load(Ordering::Relaxed) {
                "paused"
            } else {
                "playing"
            };
        }
        if self.active.load(Ordering::Relaxed) {
            return "loading";
        }
        "idle"
    }

    fn status_json(&self) -> Value {
        let error = self.error.lock().ok().and_then(|value| value.clone());
        json!({
            "state": self.state_name(),
            "ready": self.ready.load(Ordering::Relaxed),
            "paused": self.paused.load(Ordering::Relaxed),
            "time": self.position_sec(),
            "duration": self.duration_ms.load(Ordering::Relaxed) as f64 / 1000.0,
            "error": error,
            "errorCode": if error.is_some() { 4 } else { 0 },
        })
    }
}

impl Drop for AudioSession {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        self.generation.fetch_add(1, Ordering::SeqCst);
    }
}

/// 对外音频宿主，由 selfrender 的 HostInvoke 闭包独占（等价 Servo 的媒体 player 集合）。
pub struct AudioHost {
    sessions: HashMap<u32, Arc<AudioSession>>,
}

impl Default for AudioHost {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioHost {
    pub fn new() -> Self {
        Self {
            sessions: HashMap::new(),
        }
    }

    /// 处理一条来自 JS 的 JSON 命令，返回响应 JSON 文本（对象）。
    pub fn handle(&mut self, payload: &str) -> Result<String, String> {
        let value: Value = serde_json::from_str(payload)
            .map_err(|error| format!("音频请求参数不是有效 JSON：{error}"))?;
        let cmd = value
            .get("cmd")
            .and_then(Value::as_str)
            .ok_or_else(|| "音频请求缺少 cmd".to_owned())?;
        let id = value.get("id").and_then(Value::as_u64).unwrap_or(0) as u32;
        match cmd {
            "load" => self.load(id, &value),
            "play" => self.play(id),
            "pause" => self.pause(id),
            "seek" => self.seek(id, &value),
            "stop" | "destroy" => {
                self.destroy(id);
                Ok("{}".to_owned())
            }
            "status" => Ok(self.status(id).to_string()),
            "setVolume" => self.set_volume(id, &value),
            "setMuted" => self.set_muted(id, &value),
            "setRate" => self.set_rate(id, &value),
            "setLoop" => self.set_loop(id, &value),
            other => Err(format!("未知音频命令：{other}")),
        }
    }

    fn load(&mut self, id: u32, value: &Value) -> Result<String, String> {
        let url = value
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let autoplay = value
            .get("autoplay")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let volume = value.get("volume").and_then(Value::as_f64).unwrap_or(1.0) as f32;
        let muted = value.get("muted").and_then(Value::as_bool).unwrap_or(false);
        let rate = value.get("rate").and_then(Value::as_f64).unwrap_or(1.0) as f32;
        let loop_play = value.get("loop").and_then(Value::as_bool).unwrap_or(false);

        if let Some(old) = self.sessions.remove(&id) {
            close_session(&old);
        }
        if url.is_empty() {
            return Ok("{}".to_owned());
        }
        let session = AudioSession::new(volume, muted, rate, loop_play);
        self.sessions.insert(id, Arc::clone(&session));
        spawn_resolver(Arc::clone(&session), url.clone());
        spawn_probe(Arc::clone(&session));

        if autoplay {
            session.paused.store(false, Ordering::SeqCst);
            start_decoder(&session, 0, false);
        }
        Ok("{}".to_owned())
    }

    fn play(&mut self, id: u32) -> Result<String, String> {
        let Some(session) = self.sessions.get(&id).cloned() else {
            return Ok("{}".to_owned());
        };
        if session.error.lock().map(|e| e.is_some()).unwrap_or(false) {
            return Ok("{}".to_owned());
        }
        if session.ended.load(Ordering::SeqCst) {
            // HTMLMediaElement internal play steps：ended 后从头开始。
            session.ended.store(false, Ordering::SeqCst);
            session.base_ms.store(0, Ordering::SeqCst);
            session.bytes_written.store(0, Ordering::SeqCst);
        }
        session.paused.store(false, Ordering::SeqCst);
        if !session.active.load(Ordering::SeqCst) {
            let start_ms = session.base_ms.load(Ordering::SeqCst);
            start_decoder(&session, start_ms, false);
        }
        Ok("{}".to_owned())
    }

    fn pause(&mut self, id: u32) -> Result<String, String> {
        if let Some(session) = self.sessions.get(&id) {
            session.paused.store(true, Ordering::SeqCst);
        }
        Ok("{}".to_owned())
    }

    fn seek(&mut self, id: u32, value: &Value) -> Result<String, String> {
        let Some(session) = self.sessions.get(&id).cloned() else {
            return Ok("{}".to_owned());
        };
        let mut time_ms =
            (value.get("time").and_then(Value::as_f64).unwrap_or(0.0) * 1000.0).max(0.0) as u64;
        let duration = session.duration_ms.load(Ordering::SeqCst);
        if duration > 0 {
            time_ms = time_ms.min(duration);
        }
        let paused = session.paused.load(Ordering::SeqCst);
        session.base_ms.store(time_ms, Ordering::SeqCst);
        session.bytes_written.store(0, Ordering::SeqCst);
        session.ended.store(false, Ordering::SeqCst);
        if let Ok(mut error) = session.error.lock() {
            *error = None;
        }
        if session.active.load(Ordering::SeqCst) {
            start_decoder(&session, time_ms, paused);
        }
        Ok("{}".to_owned())
    }

    fn set_volume(&mut self, id: u32, value: &Value) -> Result<String, String> {
        if let Some(session) = self.sessions.get(&id) {
            let volume = value
                .get("volume")
                .and_then(Value::as_f64)
                .unwrap_or(1.0)
                .clamp(0.0, 2.0) as f32;
            session
                .volume_bits
                .store(volume.to_bits(), Ordering::SeqCst);
        }
        Ok("{}".to_owned())
    }

    fn set_muted(&mut self, id: u32, value: &Value) -> Result<String, String> {
        if let Some(session) = self.sessions.get(&id) {
            session.muted.store(
                value.get("muted").and_then(Value::as_bool).unwrap_or(false),
                Ordering::SeqCst,
            );
        }
        Ok("{}".to_owned())
    }

    fn set_loop(&mut self, id: u32, value: &Value) -> Result<String, String> {
        if let Some(session) = self.sessions.get(&id) {
            session.loop_play.store(
                value.get("loop").and_then(Value::as_bool).unwrap_or(false),
                Ordering::SeqCst,
            );
        }
        Ok("{}".to_owned())
    }

    fn set_rate(&mut self, id: u32, value: &Value) -> Result<String, String> {
        let Some(session) = self.sessions.get(&id).cloned() else {
            return Ok("{}".to_owned());
        };
        let rate = value
            .get("rate")
            .and_then(Value::as_f64)
            .unwrap_or(1.0)
            .clamp(0.5, 4.0) as f32;
        if (session.rate() - rate).abs() < 0.001 {
            return Ok("{}".to_owned());
        }
        let was_active = session.active.load(Ordering::SeqCst);
        let paused = session.paused.load(Ordering::SeqCst);
        let position_ms = (session.position_sec() * 1000.0).max(0.0) as u64;
        session.rate_bits.store(rate.to_bits(), Ordering::SeqCst);
        if was_active {
            start_decoder(&session, position_ms, paused);
        }
        Ok("{}".to_owned())
    }

    fn status(&self, id: u32) -> Value {
        self.sessions
            .get(&id)
            .map(|session| session.status_json())
            .unwrap_or_else(|| {
                json!({
                    "state": "idle", "ready": false, "paused": true,
                    "time": 0.0, "duration": 0.0, "error": null, "errorCode": 0
                })
            })
    }

    fn destroy(&mut self, id: u32) {
        if let Some(session) = self.sessions.remove(&id) {
            close_session(&session);
        }
    }
}

impl Drop for AudioHost {
    fn drop(&mut self) {
        for session in self.sessions.values() {
            close_session(session);
        }
        self.sessions.clear();
    }
}

fn close_session(session: &Arc<AudioSession>) {
    session.closed.store(true, Ordering::SeqCst);
    stop_decoder(session);
}

/// 使当前解码 worker 失效。
///
/// 不在主线程 `join`：旧 worker 可能正阻塞在整文件下载（`reqwest::blocking`，
/// 最长 60s），主线程等它会把 UI 卡死。这里只递增代次并交给后台回收线程
/// `join`；旧 worker 在下一次循环检查看到代次/closed 变化后自行退出。
fn stop_decoder(session: &Arc<AudioSession>) {
    session.generation.fetch_add(1, Ordering::SeqCst);
    session.active.store(false, Ordering::SeqCst);
    if let Ok(mut worker) = session.worker.lock() {
        if let Some(handle) = worker.take() {
            let _ = thread::Builder::new()
                .name("audio-reap".to_owned())
                .spawn(move || {
                    let _ = handle.join();
                });
        }
    }
}

fn start_decoder(session: &Arc<AudioSession>, start_ms: u64, stay_paused: bool) {
    stop_decoder(session);
    if session.closed.load(Ordering::SeqCst) {
        return;
    }
    let generation = session.generation.load(Ordering::SeqCst);
    let session_for_thread = Arc::clone(session);
    session.base_ms.store(start_ms, Ordering::SeqCst);
    session.bytes_written.store(0, Ordering::SeqCst);
    session.ended.store(false, Ordering::SeqCst);
    session.paused.store(stay_paused, Ordering::SeqCst);
    if let Ok(mut error) = session.error.lock() {
        *error = None;
    }
    session.active.store(true, Ordering::SeqCst);

    let handle = thread::Builder::new()
        .name("audio-worker".to_owned())
        .spawn(move || {
            let session = session_for_thread;
            let result = run_worker(&session, generation, start_ms);
            if session.generation.load(Ordering::SeqCst) != generation
                || session.closed.load(Ordering::SeqCst)
            {
                return;
            }
            match result {
                Ok(()) => {
                    session.active.store(false, Ordering::SeqCst);
                }
                Err(message) => {
                    if let Ok(mut error) = session.error.lock() {
                        *error = Some(message);
                    }
                    session.active.store(false, Ordering::SeqCst);
                }
            }
        });
    match handle {
        Ok(handle) => {
            if let Ok(mut worker) = session.worker.lock() {
                *worker = Some(handle);
            }
        }
        Err(error) => {
            if let Ok(mut slot) = session.error.lock() {
                *slot = Some(format!("启动音频线程失败：{error}"));
            }
            session.active.store(false, Ordering::SeqCst);
        }
    }
}

/// 后台解析 URL → 本地源（网络下载/落盘），填充 `session.resolved`。
///
/// 独立于 `audio-worker`：否则网络阻塞会把音频写入节拍卡死（切歌时 UI 卡顿）。
fn spawn_resolver(session: Arc<AudioSession>, url: String) {
    let _ = thread::Builder::new()
        .name("audio-resolve".to_owned())
        .spawn(move || {
            let result = match source::resolve(&url) {
                Ok((path, temp)) => Ok(Arc::new(ResolvedSource {
                    path,
                    _temp: temp,
                })),
                Err(error) => Err(error),
            };
            session.resolved.complete(result);
        });
}

/// 后台读取 duration（Symphonia 解码探测，相当于 Servo media metadata 更新）。
///
/// 先等 `audio-resolve` 拿到本地源，再 probe。
fn spawn_probe(session: Arc<AudioSession>) {
    let _ = thread::Builder::new()
        .name("audio-probe".to_owned())
        .spawn(move || {
            // 探针与解码代次无关：用只随会话关闭中断的等待，避免 play() 递增
            // generation 后把尚未完成的探测误判为过期而丢掉 duration。
            let Some(Ok(resolved)) = session.resolved.wait_resolved(&session) else {
                return;
            };
            let Ok(file) = std::fs::File::open(&resolved.path) else {
                return;
            };
            let Ok(seconds) = crate::hosts::audio::decode::probe_duration_sec(Box::new(file)) else {
                return;
            };
            if !seconds.is_finite() || seconds <= 0.0 {
                return;
            }
            if session.closed.load(Ordering::SeqCst) {
                return;
            }
            session
                .duration_ms
                .store((seconds * 1000.0).round() as u64, Ordering::SeqCst);
            // autoplay=false 时无解码线程：探测到可读媒体后标记 ready（后续 play 再拉流）。
            if !session.active.load(Ordering::SeqCst)
                && !session.ready.load(Ordering::SeqCst)
                && !session.ended.load(Ordering::SeqCst)
                && session.error.lock().map(|e| e.is_none()).unwrap_or(true)
            {
                session.ready.store(true, Ordering::SeqCst);
            }
        });
}

fn run_worker(session: &Arc<AudioSession>, generation: u64, start_ms: u64) -> Result<(), String> {
    let mut start_ms = start_ms;
    let pulse = PulseLibrary::load().ok();
    let mut sink: Option<PulseStream> = None;

    // 等 `audio-resolve` 拿到本地源（网络下载不阻塞本线程）。
    let resolved = match session.resolved.wait(session, generation) {
        None => return Ok(()),
        Some(Err(error)) => return Err(error),
        Some(Ok(resolved)) => resolved,
    };

    loop {
        if session.generation.load(Ordering::SeqCst) != generation
            || session.closed.load(Ordering::SeqCst)
        {
            return Ok(());
        }
        let file = std::fs::File::open(&resolved.path)
            .map_err(|error| format!("打开音频文件失败（{}）：{error}", resolved.path.display()))?;
        let rate = session.rate();
        let mut decoder = DecodedStream::open(Box::new(file), start_ms, rate)?;

        if decoder.duration_sec().is_none() {
            // 容器未声明时长：等首个包解码后再更新（`ready` 置位时 UI 会重读）。
        }

        if sink.is_none() {
            if let Some(lib) = pulse.as_ref() {
                match lib.open() {
                    Ok(stream) => sink = Some(stream),
                    Err(error) => {
                        eprintln!("[lx-audio] PulseAudio 不可用，回退静音时钟推进：{error}");
                    }
                }
            }
        }

        // decode / write 分离：本线程只解码并往有界队列推帧（队列满时阻塞 = 背压）；
        // writer 线程（`run_writer`）持 PulseAudio 流，按 Pulse 阻塞节拍消费。
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(PCM_QUEUE_FRAMES);
        let writer_session = Arc::clone(session);
        let writer_handle = thread::Builder::new()
            .name("audio-writer".to_owned())
            .spawn(move || run_writer(sink, rx, &writer_session, generation));
        let writer_handle = match writer_handle {
            Ok(handle) => handle,
            Err(error) => return Err(format!("启动音频写入线程失败：{error}")),
        };

        let mut stopped_early = false;
        let mut decode_error: Option<String> = None;

        loop {
            if session.generation.load(Ordering::SeqCst) != generation
                || session.closed.load(Ordering::SeqCst)
            {
                stopped_early = true;
                break;
            }
            if !wait_if_paused(session, generation) {
                stopped_early = true;
                break;
            }
            let frame = match decoder.read_pcm(8192) {
                Ok(Some(bytes)) => bytes,
                Ok(None) => break,
                Err(error) => {
                    decode_error = Some(error);
                    break;
                }
            };
            if frame.len() < 4 {
                continue;
            }
            let mut frame = frame;
            let volume = if session.muted.load(Ordering::Relaxed) {
                0.0
            } else {
                session.volume()
            };
            apply_volume_i16(&mut frame, volume);
            session.ready.store(true, Ordering::SeqCst);
            // 队列满时 send 阻塞 = 背压；writer 线程退出后 send 返回 Err 则中断。
            if tx.send(frame).is_err() {
                stopped_early = true;
                break;
            }
        }
        drop(tx);
        // writer 退出时把 Pulse 流还回（写入失败时为 None）。
        sink = writer_handle.join().unwrap_or(None);

        if let Some(error) = decode_error {
            return Err(error);
        }
        if stopped_early
            || session.generation.load(Ordering::SeqCst) != generation
            || session.closed.load(Ordering::SeqCst)
        {
            return Ok(());
        }

        if session.loop_play.load(Ordering::SeqCst) {
            start_ms = 0;
            session.base_ms.store(0, Ordering::SeqCst);
            session.bytes_written.store(0, Ordering::SeqCst);
            continue;
        }
        session.ended.store(true, Ordering::SeqCst);
        session.paused.store(true, Ordering::SeqCst);
        session.ready.store(true, Ordering::SeqCst);
        return Ok(());
    }
}

/// 音频写入线程：持 PulseAudio 流，从 PCM 队列取帧并写（或回退静音推进）。
///
/// 解码线程推动队列（满则背压阻塞），本线程按 Pulse 写入的阻塞节拍消费；
/// 切歌/seek（代次变化）或关闭时在写前再查一次，避免双写。
fn run_writer(
    mut sink: Option<PulseStream>,
    rx: mpsc::Receiver<Vec<u8>>,
    session: &Arc<AudioSession>,
    generation: u64,
) -> Option<PulseStream> {
    let mut flushed = false;
    loop {
        if session.generation.load(Ordering::SeqCst) != generation
            || session.closed.load(Ordering::SeqCst)
        {
            return sink;
        }
        if session.paused.load(Ordering::SeqCst) {
            // 首次进入暂停时冲刷 Pulse 缓冲，避免残留尾音。
            if !flushed {
                if let Some(stream) = sink.as_mut() {
                    let _ = stream.flush();
                }
                flushed = true;
            }
            thread::sleep(Duration::from_millis(5));
            continue;
        }
        flushed = false;
        let frame = match rx.recv_timeout(Duration::from_millis(5)) {
            Ok(frame) => frame,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return sink,
        };
        // 写前再查代次：切歌/seek 后旧 writer 不得多写一帧（约 46ms）与新 writer 同时出声。
        if session.generation.load(Ordering::SeqCst) != generation
            || session.closed.load(Ordering::SeqCst)
        {
            return sink;
        }
        let mut wrote = false;
        let mut write_failure: Option<String> = None;
        if let Some(stream) = sink.as_mut() {
            match stream.write(&frame) {
                Ok(()) => wrote = true,
                Err(error) => write_failure = Some(error),
            }
        }
        if let Some(error) = write_failure {
            eprintln!("[lx-audio] PulseAudio 写入失败（回退静音推进）：{error}");
            sink = None;
        }
        if wrote {
            session
                .bytes_written
                .fetch_add(frame.len() as u64, Ordering::Relaxed);
        } else {
            pace_silent(session, generation, frame.len());
        }
    }
}

/// 暂停时阻塞解码线程：不读解码器、不往队列推帧。
fn wait_if_paused(session: &Arc<AudioSession>, generation: u64) -> bool {
    loop {
        if session.generation.load(Ordering::SeqCst) != generation
            || session.closed.load(Ordering::SeqCst)
        {
            return false;
        }
        if !session.paused.load(Ordering::SeqCst) {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn apply_volume_i16(buffer: &mut [u8], volume: f32) {
    if (volume - 1.0).abs() < 0.002 {
        return;
    }
    // 负音量按 0 处理；>1 允许放大但 clamp 到 i16。
    let gain = if volume.is_finite() {
        volume.max(0.0)
    } else {
        1.0
    };
    for sample in buffer.chunks_exact_mut(2) {
        let [a, b] = sample else { continue };
        let value = i16::from_le_bytes([*a, *b]) as f32 * gain;
        let clamped = value.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        let bytes = clamped.to_le_bytes();
        *a = bytes[0];
        *b = bytes[1];
    }
}

/// 无 Pulse 输出时按 PCM 字节时长推进（分段 5ms，响应暂停/seek/停止）。
fn pace_silent(session: &Arc<AudioSession>, generation: u64, bytes: usize) {
    let total = Duration::from_secs_f64(bytes as f64 / BYTES_PER_SEC);
    let mut active = Duration::ZERO;
    let mut last = Instant::now();
    let mut written = 0usize;
    loop {
        if session.generation.load(Ordering::SeqCst) != generation
            || session.closed.load(Ordering::SeqCst)
        {
            return;
        }
        let now = Instant::now();
        if session.paused.load(Ordering::SeqCst) {
            last = now;
            thread::sleep(Duration::from_millis(5));
            continue;
        }
        active += now.saturating_duration_since(last);
        last = now;
        let fraction = (active.as_secs_f64() / total.as_secs_f64()).min(1.0);
        let progressed = (((bytes as f64) * fraction).floor() as usize) & !3;
        if progressed > written {
            session
                .bytes_written
                .fetch_add((progressed - written) as u64, Ordering::Relaxed);
            written = progressed;
        }
        if active >= total {
            break;
        }
        let remaining = total.saturating_sub(active).min(Duration::from_millis(5));
        thread::sleep(remaining.max(Duration::from_millis(1)));
    }
    if written < bytes {
        session
            .bytes_written
            .fetch_add((bytes - written) as u64, Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------------------
// libpulse-simple（dlopen；不引入编译期 ALSA/Pulse 头文件依赖）
// ---------------------------------------------------------------------------

#[repr(C)]
struct PaSampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[repr(C)]
struct PaBufferAttr {
    maxlength: u32,
    tlength: u32,
    prebuf: u32,
    minreq: u32,
    fragsize: u32,
}

type PaSimpleNew = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    c_int,
    *const c_char,
    *const c_char,
    *const PaSampleSpec,
    *const c_void,
    *const PaBufferAttr,
    *mut c_int,
) -> *mut c_void;
type PaSimpleWrite = unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int;
type PaSimpleFlush = unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int;
type PaSimpleFree = unsafe extern "C" fn(*mut c_void);

struct PulseLibrary {
    _lib: libloading::Library,
    new: PaSimpleNew,
    write: PaSimpleWrite,
    flush: PaSimpleFlush,
    free: PaSimpleFree,
}

impl PulseLibrary {
    fn load() -> Result<Self, String> {
        let candidates = [
            "/run/current-system/sw/lib/libpulse-simple.so.0",
            "libpulse-simple.so.0",
            "/usr/lib/x86_64-linux-gnu/libpulse-simple.so.0",
            "/usr/lib/aarch64-linux-gnu/libpulse-simple.so.0",
            "/usr/lib/libpulse-simple.so.0",
        ];
        let mut last_error = String::new();
        for candidate in candidates {
            match unsafe { libloading::Library::new(candidate) } {
                Ok(lib) => {
                    let new: PaSimpleNew = unsafe {
                        *lib.get::<PaSimpleNew>(b"pa_simple_new\0")
                            .map_err(|e| format!("libpulse-simple 缺少 pa_simple_new：{e}"))?
                    };
                    let write: PaSimpleWrite = unsafe {
                        *lib.get::<PaSimpleWrite>(b"pa_simple_write\0")
                            .map_err(|e| format!("libpulse-simple 缺少 pa_simple_write：{e}"))?
                    };
                    let flush: PaSimpleFlush = unsafe {
                        *lib.get::<PaSimpleFlush>(b"pa_simple_flush\0")
                            .map_err(|e| format!("libpulse-simple 缺少 pa_simple_flush：{e}"))?
                    };
                    let free: PaSimpleFree = unsafe {
                        *lib.get::<PaSimpleFree>(b"pa_simple_free\0")
                            .map_err(|e| format!("libpulse-simple 缺少 pa_simple_free：{e}"))?
                    };
                    return Ok(Self {
                        _lib: lib,
                        new,
                        write,
                        flush,
                        free,
                    });
                }
                Err(error) => last_error = format!("{candidate}: {error}"),
            }
        }
        Err(last_error)
    }

    fn open(&self) -> Result<PulseStream, String> {
        let spec = PaSampleSpec {
            format: 3, // PA_SAMPLE_S16LE
            rate: SAMPLE_RATE,
            channels: CHANNELS as u8,
        };
        let attr = PaBufferAttr {
            maxlength: 65536,
            tlength: 17_640,
            prebuf: 4_410,
            minreq: 2_048,
            fragsize: u32::MAX,
        };
        let mut error_code = 0 as c_int;
        let handle = unsafe {
            (self.new)(
                ptr::null(),
                c"lx-selfrender".as_ptr(),
                1, // PA_STREAM_PLAYBACK
                ptr::null(),
                c"music".as_ptr(),
                &spec,
                ptr::null(),
                &attr,
                &mut error_code,
            )
        };
        if handle.is_null() {
            return Err(format!("pa_simple_new 失败（错误码 {error_code}）"));
        }
        Ok(PulseStream {
            handle,
            write: self.write,
            flush: self.flush,
            free: self.free,
        })
    }
}

struct PulseStream {
    handle: *mut c_void,
    write: PaSimpleWrite,
    flush: PaSimpleFlush,
    free: PaSimpleFree,
}

// SAFETY: `PulseStream` 只被唯一 owner（音频写入线程）持有；跨线程仅 move 所有权，
// 不存在同一 handle 被多线程共享访问。
unsafe impl Send for PulseStream {}

impl PulseStream {
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        let mut error_code = 0 as c_int;
        let result = unsafe {
            (self.write)(
                self.handle,
                bytes.as_ptr() as *const c_void,
                bytes.len(),
                &mut error_code,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(format!("pa_simple_write 失败（错误码 {error_code}）"))
        }
    }

    fn flush(&mut self) -> Result<(), String> {
        let mut error_code = 0 as c_int;
        let result = unsafe { (self.flush)(self.handle, &mut error_code) };
        if result == 0 {
            Ok(())
        } else {
            Err(format!("pa_simple_flush 失败（错误码 {error_code}）"))
        }
    }
}

impl Drop for PulseStream {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.free)(self.handle) };
            self.handle = ptr::null_mut();
        }
    }
}

/// 生成一段静音 WAV（测试/诊断用），保存到临时目录并返回路径与清理守卫。
#[cfg(test)]
fn write_test_wav(seconds: f64) -> (std::path::PathBuf, TempWavGuard) {
    let samples = (SAMPLE_RATE as f64 * CHANNELS as f64 * seconds).round() as u32;
    let data_len = samples * 2;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&(CHANNELS).to_le_bytes());
    bytes.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    bytes.extend_from_slice(&(SAMPLE_RATE * CHANNELS as u32 * 2).to_le_bytes());
    bytes.extend_from_slice(&(CHANNELS * 2).to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    bytes.resize(44 + data_len as usize, 0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let path =
        std::env::temp_dir().join(format!("zenith-audio-{}-{nanos}.wav", std::process::id()));
    let _ = std::fs::write(&path, &bytes);
    let guard = TempWavGuard { path: path.clone() };
    (path, guard)
}

#[cfg(test)]
struct TempWavGuard {
    path: std::path::PathBuf,
}

#[cfg(test)]
impl Drop for TempWavGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_scaling_scales_s16_samples() {
        let mut data = [0x00u8, 0x40, 0x00, 0x40]; // 16384
        apply_volume_i16(&mut data, 0.5);
        assert_eq!(i16::from_le_bytes([data[0], data[1]]), 8192);
        assert_eq!(i16::from_le_bytes([data[2], data[3]]), 8192);
    }

    #[test]
    fn audio_host_plays_local_wav_and_reports_ended() {
        let (wav, _guard) = write_test_wav(0.5);
        let mut host = AudioHost::new();
        host.handle(&json!({
            "cmd":"load","id":1,"url":wav.to_string_lossy().to_string(),"autoplay":true,"volume":0.0,"muted":true
        }).to_string()).expect("load");
        let start = Instant::now();
        let mut saw_playing = false;
        let mut saw_ended = false;
        let mut duration = 0.0;
        while start.elapsed() < Duration::from_secs(8) {
            let status = host.status(1);
            if status["state"] == "playing" || status["state"] == "paused" {
                saw_playing = true;
            }
            duration = status["duration"].as_f64().unwrap_or(0.0);
            if status["state"] == "ended" {
                saw_ended = true;
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let status = host.status(1);
        if !saw_ended {
            eprintln!("audio host test status: {status}");
        }
        assert!(saw_playing || status["state"] == "ended", "status={status}");
        assert!(saw_ended, "expected ended state, status={status}");
        assert!(duration >= 0.4 && duration <= 0.7, "duration={duration}");
        assert_eq!(status["state"], "ended");
        host.destroy(1);
    }
}
