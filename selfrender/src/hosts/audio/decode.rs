//! 纯 Rust 音频解码（Symphonia）：输出 s16le / 44.1kHz / stereo PCM。
//!
//! 只处理本地 `Read + Seek` 源；时长优先取容器元数据，无则顺序解码估计。

use std::io;

use symphonia::core::audio::Channels;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase};

/// 目标输出采样率（与 `host::SAMPLE_RATE` 保持一致）。
pub const OUTPUT_SAMPLE_RATE: u32 = 44_100;
/// 目标输出声道数。
pub const OUTPUT_CHANNELS: u16 = 2;

/// 解码输出的 PCM 帧流（s16le / 44.1k / stereo，与 AudioHost 输出口径一致）。
pub struct DecodedStream {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    /// 源采样率（用于重采样到 [`OUTPUT_SAMPLE_RATE`]）。
    src_rate: u32,
    /// 源声道数。
    src_channels: usize,
    /// 容器声明的时长（秒）；未知时为 `None`。
    duration_sec: Option<f64>,
    /// 尚未输出的 PCM（小端 s16 字节，立体声交织）。
    pending: Vec<u8>,
    /// 剩余待丢弃的源帧（seek 到目标位置前，不可精确 seek 的源用）。
    skip_frames: u64,
    /// 已喂给源（含 skipped）的源帧计数。
    src_frames_consumed: f64,
    /// 已输出的目标帧计数。
    dst_frames_written: u64,
    /// `atempo` 等价（仅在 `rate != 1.0` 时启用）。
    tempo: Option<Tempo>,
    /// 流是否已到末尾。
    eos: bool,
    /// 复用缓冲：每包的解码 f32 交织、立体声、重采样/变速输出（避免每包重新分配）。
    scratch_interleaved: Vec<f32>,
    scratch_stereo: Vec<f32>,
    scratch_resampled: Vec<f32>,
    scratch_tempo: Vec<f32>,
}

impl DecodedStream {
    /// 打开解码流。`start_ms` 为起始毫秒（seek 后丢弃到该位置的帧），`rate` 为播放速率。
    pub fn open(source: Box<dyn MediaSource>, start_ms: u64, rate: f32) -> Result<Self, String> {
        let mss = MediaSourceStream::new(source, MediaSourceStreamOptions::default());
        let format = symphonia::default::get_probe()
            .probe(
                &Hint::new(),
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(|error| format!("无法识别音频格式：{error}"))?;

        let track = format
            .default_track(TrackType::Audio)
            .or_else(|| format.first_track(TrackType::Audio))
            .ok_or_else(|| "音频流中没有音频轨".to_owned())?;
        let track_id = track.id;
        let codec_params = track
            .codec_params
            .as_ref()
            .and_then(|params| params.audio())
            .cloned()
            .ok_or_else(|| "音频轨缺少编解码参数".to_owned())?;
        let duration_sec = track_duration_sec(track.duration, track.time_base);
        let src_rate = codec_params.sample_rate.unwrap_or(OUTPUT_SAMPLE_RATE).max(1);
        let src_channels = codec_params
            .channels
            .as_ref()
            .map(Channels::count)
            .unwrap_or(OUTPUT_CHANNELS as usize)
            .max(1);

        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&codec_params, &AudioDecoderOptions::default())
            .map_err(|error| format!("不支持该音频编码：{error}"))?;

        let mut stream = Self {
            format,
            decoder,
            track_id,
            src_rate,
            src_channels,
            duration_sec,
            pending: Vec::new(),
            skip_frames: 0,
            src_frames_consumed: 0.0,
            dst_frames_written: 0,
            tempo: if (rate - 1.0).abs() > 0.001 {
                Some(Tempo::new(rate))
            } else {
                None
            },
            eos: false,
            scratch_interleaved: Vec::new(),
            scratch_stereo: Vec::new(),
            scratch_resampled: Vec::new(),
            scratch_tempo: Vec::new(),
        };
        if start_ms > 0 {
            stream.seek_ms(start_ms);
        }
        Ok(stream)
    }

    /// 容器声明的时长（秒）；容器未声明时为 `None`。
    pub fn duration_sec(&self) -> Option<f64> {
        self.duration_sec
    }

    /// 目标位置的 seek：优先容器精确 seek，失败时解码后丢弃帧。
    fn seek_ms(&mut self, start_ms: u64) {
        let target_sec = start_ms as f64 / 1000.0;
        if let Some(time) = Time::try_from_secs_f64(target_sec) {
            if self
                .format
                .seek(
                    SeekMode::Accurate,
                    SeekTo::Time {
                        time,
                        track_id: Some(self.track_id),
                    },
                )
                .is_ok()
            {
                self.decoder.reset();
                self.pending.clear();
                self.skip_frames = 0;
                self.src_frames_consumed = (target_sec * self.src_rate as f64).round();
                self.dst_frames_written = 0;
                return;
            }
        }
        self.decoder.reset();
        self.pending.clear();
        self.skip_frames = (target_sec * self.src_rate as f64).round() as u64;
        self.src_frames_consumed = 0.0;
        self.dst_frames_written = 0;
    }

    /// 读出下一段 PCM 字节（s16le / 44.1k / stereo）。
    ///
    /// 返回 `Ok(None)` 表示流结束。
    pub fn read_pcm(&mut self, want: usize) -> Result<Option<Vec<u8>>, String> {
        while self.pending.len() < want {
            if !self.pump()? {
                break;
            }
        }
        if self.pending.is_empty() {
            return Ok(None);
        }
        let mut chunk_len = self.pending.len().min(want);
        chunk_len &= !3;
        if chunk_len == 0 {
            chunk_len = self.pending.len() & !3;
        }
        if chunk_len == 0 {
            return Ok(None);
        }
        let chunk: Vec<u8> = if chunk_len >= self.pending.len() {
            // 整段输出：直接交还 pending 的缓冲区（不分配、不搬移）。
            std::mem::take(&mut self.pending)
        } else {
            // 部分输出：拆出尾部（剩余），返回头部；仅 tail 重新分配。
            let tail = self.pending.split_off(chunk_len);
            std::mem::replace(&mut self.pending, tail)
        };
        Ok(Some(chunk))
    }

    /// 解出下一个包并追加到 `pending`。返回是否继续读。
    fn pump(&mut self) -> Result<bool, String> {
        if self.eos {
            return Ok(false);
        }
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => {
                    self.eos = true;
                    return Ok(false);
                }
                Err(SymphoniaError::IoError(error))
                    if error.kind() == io::ErrorKind::UnexpectedEof =>
                {
                    self.eos = true;
                    return Ok(false);
                }
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(SymphoniaError::IoError(error)) => {
                    return Err(format!("读取音频包失败：{error}"));
                }
                Err(_) => continue,
            };
            if packet.track_id != self.track_id {
                continue;
            }
            // 解码结果借用 `self.decoder`；先把缓冲转成独立 PCM 再释放借用。
            match self.decoder.decode(&packet) {
                Ok(buffer) => {
                    let frames = buffer.frames();
                    self.scratch_interleaved.clear();
                    self.scratch_interleaved
                        .reserve(frames.saturating_mul(self.src_channels));
                    buffer.copy_to_vec_interleaved(&mut self.scratch_interleaved);
                }
                Err(SymphoniaError::DecodeError(_)) | Err(SymphoniaError::IoError(_)) => continue,
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(error) => return Err(format!("音频解码失败：{error}")),
            };
            if self.scratch_interleaved.is_empty() {
                continue;
            }
            if self.consume_interleaved() {
                return Ok(true);
            }
        }
    }

    /// 把解码出的交织 f32 转为输出 PCM：丢帧 → 立体声 → 重采样 → 变速 → s16le。
    fn consume_interleaved(&mut self) -> bool {
        let channels = self.src_channels.max(1);
        let frames = self.scratch_interleaved.len() / channels;
        if frames == 0 {
            return false;
        }
        // 丢弃 seek 遗留的帧。
        let mut drop_frames = 0usize;
        if self.skip_frames > 0 {
            drop_frames = (self.skip_frames as usize).min(frames);
            self.skip_frames -= drop_frames as u64;
        }
        let start = drop_frames * channels;
        let valid_frames = frames - drop_frames;
        if valid_frames == 0 || start >= self.scratch_interleaved.len() {
            return false;
        }

        let src_rate = self.src_rate;
        let consumed = self.src_frames_consumed;
        let Some(tail) = self.scratch_interleaved.get(start..) else {
            return false;
        };
        to_stereo_f32(tail, channels, valid_frames, &mut self.scratch_stereo);
        resample_linear(
            &self.scratch_stereo,
            src_rate,
            OUTPUT_SAMPLE_RATE,
            consumed,
            &mut self.scratch_resampled,
        );
        self.src_frames_consumed += valid_frames as f64;

        if let Some(tempo) = self.tempo.as_mut() {
            tempo.process(&self.scratch_resampled, &mut self.scratch_tempo);
            self.dst_frames_written += (self.scratch_tempo.len() / 2) as u64;
            append_s16le(&mut self.pending, &self.scratch_tempo);
        } else {
            self.dst_frames_written += (self.scratch_resampled.len() / 2) as u64;
            append_s16le(&mut self.pending, &self.scratch_resampled);
        }
        true
    }
}

/// 容器元数据给出的时长（秒）。
fn track_duration_sec(
    duration: Option<symphonia::core::units::Duration>,
    time_base: Option<TimeBase>,
) -> Option<f64> {
    duration
        .zip(time_base)
        .and_then(|(duration, base)| base.calc_duration(duration))
        .map(|time| time.as_secs_f64())
        .filter(|secs| secs.is_finite() && *secs > 0.0)
}

/// 估计时长（秒）：先读容器元数据；没有声明则顺序解一遍 PCM 计数（不重采样、不变速）。
pub fn probe_duration_sec(source: Box<dyn MediaSource>) -> Result<f64, String> {
    let mss = MediaSourceStream::new(source, MediaSourceStreamOptions::default());
    let mut format = symphonia::default::get_probe()
        .probe(
            &Hint::new(),
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|error| format!("无法识别音频格式：{error}"))?;

    let (track_id, codec_params, duration_sec, sample_rate) = {
        let track = format
            .default_track(TrackType::Audio)
            .or_else(|| format.first_track(TrackType::Audio))
            .ok_or_else(|| "音频流中没有音频轨".to_owned())?;
        let codec_params = track
            .codec_params
            .as_ref()
            .and_then(|params| params.audio())
            .cloned()
            .ok_or_else(|| "音频轨缺少编解码参数".to_owned())?;
        let sample_rate = codec_params.sample_rate.unwrap_or(OUTPUT_SAMPLE_RATE).max(1);
        (
            track.id,
            codec_params,
            track_duration_sec(track.duration, track.time_base),
            sample_rate,
        )
    };
    if let Some(secs) = duration_sec {
        return Ok(secs);
    }

    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&codec_params, &AudioDecoderOptions::default())
        .map_err(|error| format!("不支持该音频编码：{error}"))?;
    let mut solved: u64 = 0;
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(SymphoniaError::IoError(error))
                if error.kind() == io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => break,
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buffer) => solved += buffer.frames() as u64,
            Err(SymphoniaError::DecodeError(_)) | Err(SymphoniaError::IoError(_)) => {}
            Err(SymphoniaError::ResetRequired) => decoder.reset(),
            Err(_) => break,
        }
    }
    Ok(solved as f64 / sample_rate as f64)
}

/// 把交织的源声道 f32 映射为立体声交织 f32（写入调用方提供的缓冲以复用容量）。
fn to_stereo_f32(
    interleaved: &[f32],
    src_channels: usize,
    frames: usize,
    out: &mut Vec<f32>,
) {
    out.clear();
    let need = frames.saturating_mul(2);
    match src_channels {
        1 => {
            out.reserve(need);
            for &sample in interleaved.iter().take(frames) {
                out.push(sample);
                out.push(sample);
            }
        }
        2 => {
            let take = need.min(interleaved.len());
            if let Some(head) = interleaved.get(..take) {
                out.extend_from_slice(head);
            }
            // 末包声道不足时补静音。
            out.resize(need, 0.0);
        }
        count => {
            out.reserve(need);
            for frame in 0..frames {
                let base = frame.saturating_mul(count);
                let left = interleaved.get(base).copied().unwrap_or(0.0);
                let right = interleaved.get(base + 1).copied().unwrap_or(left);
                out.push(left);
                out.push(right);
            }
        }
    }
}

/// 线性插值重采样（输入立体声交织 f32；写入调用方提供的缓冲以复用容量）。
///
/// `src_offset_frames` 是已消费的源帧数，用于保持跨缓冲的相位连续。
fn resample_linear(
    input: &[f32],
    src_rate: u32,
    dst_rate: u32,
    src_offset_frames: f64,
    out: &mut Vec<f32>,
) {
    out.clear();
    if src_rate == dst_rate || input.len() < 2 {
        out.extend_from_slice(input);
        return;
    }
    let src_frames = input.len() / 2;
    let ratio = src_rate as f64 / dst_rate as f64;
    // 本段第一个目标帧对应的源位置（相对段首）。
    let first_dst = (src_offset_frames / ratio).ceil();
    let remaining_src = (src_frames as f64 - (first_dst * ratio - src_offset_frames)).max(0.0);
    let estimate = if ratio > 0.0 {
        ((remaining_src / ratio).ceil() as usize).saturating_add(2).saturating_mul(2)
    } else {
        input.len()
    };
    out.reserve(estimate);
    let mut dst_idx = first_dst as u64;
    loop {
        let src_pos = dst_idx as f64 * ratio - src_offset_frames;
        if src_pos >= src_frames as f64 {
            break;
        }
        let idx = src_pos.floor();
        let frac = (src_pos - idx) as f32;
        let base = idx as usize;
        for channel in 0..2 {
            let s0 = at(input, base, channel);
            let s1 = at(input, base + 1, channel);
            out.push(s0 + (s1 - s0) * frac);
        }
        dst_idx += 1;
    }
}

fn at(input: &[f32], frame: usize, channel: usize) -> f32 {
    input.get(frame * 2 + channel).copied().unwrap_or(0.0)
}

/// f32 立体声交织 → s16le 字节。
fn append_s16le(dst: &mut Vec<u8>, samples: &[f32]) {
    dst.reserve(samples.len() * 2);
    for &sample in samples {
        let clamped = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        dst.extend_from_slice(&clamped.to_le_bytes());
    }
}

/// 变速（`atempo` 等价）：重叠相加的时间伸缩，保留音高。
struct Tempo {
    rate: f32,
    window: usize,
    overlap: usize,
    carry: Vec<f32>,
    position: f64,
    /// 拼接 carry + 输入的复用缓冲。
    scratch: Vec<f32>,
}

impl Tempo {
    fn new(rate: f32) -> Self {
        let window = (OUTPUT_SAMPLE_RATE as usize / 25).max(256); // ~40ms
        Self {
            rate: rate.clamp(0.5, 4.0),
            window,
            overlap: window / 2,
            carry: Vec::new(),
            position: 0.0,
            scratch: Vec::new(),
        }
    }

    /// 处理一段立体声交织 f32，输出写入 `out`（复用容量）。
    fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        out.clear();
        let in_frames = input.len() / 2;
        if in_frames == 0 {
            return;
        }
        let mut source = std::mem::take(&mut self.scratch);
        source.clear();
        source.reserve(self.carry.len() + input.len());
        source.extend_from_slice(&self.carry);
        source.extend_from_slice(input);
        let src_frames = source.len() / 2;
        let win = self.window;
        let overlap = self.overlap;
        // 分析步长 = 合成步长 * rate，使输出时长 = 输入 / rate。
        let hop = (win as f64 * self.rate as f64).max(1.0);
        let mut pos = self.position;
        let mut first = true;
        loop {
            let start = pos.floor() as usize;
            if start.saturating_add(win) > src_frames {
                break;
            }
            if first {
                first = false;
                out.resize(win * 2, 0.0);
                for i in 0..win {
                    if let (Some(dst), Some(src)) = (
                        out.get_mut(i * 2..i * 2 + 2),
                        source.get((start + i) * 2..(start + i) * 2 + 2),
                    ) {
                        dst.copy_from_slice(src);
                    }
                }
            } else {
                let base = out.len() / 2 - overlap;
                out.resize((base + win) * 2, 0.0);
                for i in 0..win {
                    let env = if i < overlap && overlap > 0 {
                        i as f32 / overlap as f32
                    } else {
                        1.0
                    };
                    let dst = (base + i) * 2;
                    let src_base = (start + i) * 2;
                    let (Some(src), Some(target)) = (
                        source
                            .get(src_base..src_base + 2)
                            .and_then(|s| <&[f32; 2]>::try_from(s).ok()),
                        out.get_mut(dst..dst + 2)
                            .and_then(|t| <&mut [f32; 2]>::try_from(t).ok()),
                    ) else {
                        continue;
                    };
                    target[0] += src[0] * env;
                    target[1] += src[1] * env;
                }
            }
            pos += hop;
        }
        // 保留尾部供下一段继续。
        let keep_from = pos.floor() as usize;
        let keep_start = keep_from.saturating_mul(2);
        if keep_from < src_frames {
            self.carry.clear();
            if let Some(tail) = source.get(keep_start..) {
                self.carry.extend_from_slice(tail);
            }
            self.position = pos - keep_from as f64;
        } else {
            self.carry.clear();
            self.position = 0.0;
        }
        self.scratch = source;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// 构造带正弦音的 16-bit stereo WAV 字节（44.1k / 0.25s）。
    fn test_wav(seconds: f64, rate: u32) -> Vec<u8> {
        let frames = (rate as f64 * seconds).round() as u32;
        let data_len = frames * 2 * 2;
        let mut bytes = Vec::with_capacity(44 + data_len as usize);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&rate.to_le_bytes());
        bytes.extend_from_slice(&(rate * 2 * 2).to_le_bytes());
        bytes.extend_from_slice(&4u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            let phase = 2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate as f32;
            let sample = (phase.sin() * 12000.0) as i16;
            bytes.extend_from_slice(&sample.to_le_bytes());
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    }

    fn wav_source(seconds: f64, rate: u32) -> Box<dyn MediaSource> {
        Box::new(Cursor::new(test_wav(seconds, rate)))
    }

    #[test]
    fn probe_duration_reads_container_duration() {
        let secs = probe_duration_sec(wav_source(0.25, 44_100)).expect("probe");
        assert!((secs - 0.25).abs() < 0.01, "secs={secs}");
    }

    #[test]
    fn decoded_stream_yields_s16le_stereo_at_44k() {
        let mut stream = DecodedStream::open(wav_source(0.25, 44_100), 0, 1.0).expect("open");
        assert!((stream.duration_sec().unwrap_or(0.0) - 0.25).abs() < 0.01);
        let mut total = 0usize;
        let mut first = Vec::new();
        while let Some(chunk) = stream.read_pcm(8192).expect("read") {
            assert_eq!(chunk.len() % 4, 0, "帧边界应按 4 字节对齐");
            if first.is_empty() {
                first = chunk.clone();
            }
            total += chunk.len();
        }
        // 0.25s * 44100 * 2ch * 2byte = 44100 字节。
        assert!((total as i64 - 44_100).abs() < 2_000, "total={total}");
        assert!(first.len() >= 4);
        // 非全是静音：至少有非零样本。
        let nonzero = first
            .chunks_exact(2)
            .any(|pair| i16::from_le_bytes([pair[0], pair[1]]) != 0);
        assert!(nonzero, "解码出的 PCM 不应全是静音");
    }

    #[test]
    fn decoded_stream_seek_skips_prefix() {
        let mut from_start = DecodedStream::open(wav_source(0.5, 44_100), 0, 1.0).expect("open");
        let mut total_start = 0usize;
        while let Some(chunk) = from_start.read_pcm(8192).expect("read") {
            total_start += chunk.len();
        }
        let mut from_half = DecodedStream::open(wav_source(0.5, 44_100), 250, 1.0).expect("open");
        let mut total_half = 0usize;
        while let Some(chunk) = from_half.read_pcm(8192).expect("read") {
            total_half += chunk.len();
        }
        assert!(
            total_half < total_start,
            "seek 后应少产出约一半：start={total_start} half={total_half}"
        );
    }

    #[test]
    fn resample_linear_maps_48k_to_44k() {
        // 48k 输入 4800 帧（0.1s）→ 44.1k 输出约 4410 帧（8820 个样本）。
        let input: Vec<f32> = (0..4800)
            .flat_map(|i| {
                let v = (i as f32 / 4800.0).sin();
                [v, v]
            })
            .collect();
        let mut out = Vec::new();
        resample_linear(&input, 48_000, 44_100, 0.0, &mut out);
        let frames = out.len() / 2;
        assert!((frames as i64 - 4410).abs() < 3, "frames={frames}");
    }
}
