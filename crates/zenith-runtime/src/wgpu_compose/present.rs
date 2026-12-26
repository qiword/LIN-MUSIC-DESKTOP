//! 第 3 步：wgpu 10bit surface present。
//!
//! 用 winit 窗口创建 wgpu surface，优先选 10bit 格式（`Rgb10a2Unorm`），
//! 把合成结果 blit 到 surface 当前纹理并 present。
//!
//! ```text
//! 10bit Rgb10a2Unorm 源纹理 → 全屏 blit shader → surface 当前纹理 → queue.present()
//! ```

#![allow(unsafe_code)]

use wgpu::{TextureFormat, TextureUsages};

use crate::wgpu_compose::compose::{ComposeError, HDR_PEAK_NITS, OutputMode, WgpuCompositor};

/// 候选 surface 格式，按优先级：真 10bit 优先，回退 8bit。
const FORMAT_CANDIDATES: [TextureFormat; 3] = [
    TextureFormat::Rgb10a2Unorm,
    TextureFormat::Bgra8UnormSrgb,
    TextureFormat::Bgra8Unorm,
];

/// 透明窗口候选 surface 格式：`Rgb10a2Unorm` 的 alpha 只有 2bit（4 档），
/// 阴影/圆角抗锯齿会出现 alpha 阶梯；透明模式优先 8bit，10bit 作最后回退。
const TRANSPARENT_FORMAT_CANDIDATES: [TextureFormat; 3] = [
    TextureFormat::Bgra8UnormSrgb,
    TextureFormat::Bgra8Unorm,
    TextureFormat::Rgb10a2Unorm,
];

/// wgpu surface 呈现器。
pub struct WgpuPresenter {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    format: TextureFormat,
    is_10bit: bool,
    /// 输出编码档位。
    mode: OutputMode,
    /// HDR PQ 目标峰值亮度（nit）；仅 [`OutputMode::HdrPq`] 生效。
    peak_nits: f32,
    /// 按 surface 格式构建的输出 pipeline（线性 `Rgba16Float` → 目标编码 + 抖动）。
    output_pipeline: wgpu::RenderPipeline,
}

impl WgpuPresenter {
    /// 取当前 surface 帧（处理 Outdated 重配、Timeout/Occluded/Lost）。
    fn acquire_frame(&self, device: &wgpu::Device) -> Result<wgpu::SurfaceTexture, ComposeError> {
        match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) => Ok(t),
            wgpu::CurrentSurfaceTexture::Suboptimal(t) => Ok(t),
            wgpu::CurrentSurfaceTexture::Outdated => {
                // 配置过期：重配后重试一次。
                self.surface.configure(device, &self.config);
                match self.surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(t)
                    | wgpu::CurrentSurfaceTexture::Suboptimal(t) => Ok(t),
                    _ => Err(ComposeError::Backend(
                        "surface Outdated（重配后仍失败）".to_owned(),
                    )),
                }
            }
            wgpu::CurrentSurfaceTexture::Timeout => {
                Err(ComposeError::Backend("surface Timeout".to_owned()))
            }
            wgpu::CurrentSurfaceTexture::Occluded => {
                Err(ComposeError::Backend("surface Occluded".to_owned()))
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                Err(ComposeError::Backend("surface Lost".to_owned()))
            }
            _ => Err(ComposeError::Backend("surface 未知状态".to_owned())),
        }
    }

    /// 在给定窗口上创建 surface 并选格式（优先 10bit）。`width`/`height` 为物理像素尺寸。
    pub fn new<W>(
        compositor: &WgpuCompositor,
        window: std::sync::Arc<W>,
        width: u32,
        height: u32,
    ) -> Result<Self, ComposeError>
    where
        W: wgpu::rwh::HasWindowHandle + wgpu::rwh::HasDisplayHandle + Send + Sync + 'static,
    {
        Self::new_with_transparent(compositor, window, width, height, false)
    }

    /// 同 [`Self::new`]，`transparent` 为真时按透明窗口配置（优先 8bit surface
    /// 并选择支持透明合成的 `CompositeAlphaMode`）。
    pub fn new_with_transparent<W>(
        compositor: &WgpuCompositor,
        window: std::sync::Arc<W>,
        width: u32,
        height: u32,
        transparent: bool,
    ) -> Result<Self, ComposeError>
    where
        W: wgpu::rwh::HasWindowHandle + wgpu::rwh::HasDisplayHandle + Send + Sync + 'static,
    {
        let instance = compositor.instance();
        let surface = instance
            .create_surface(window)
            .map_err(|e| ComposeError::Backend(format!("create_surface 失败：{e}")))?;
        let adapter = compositor.adapter();
        let caps = surface.get_capabilities(adapter);

        // 选格式：在 format_capabilities 里找候选。
        let format_candidates: &[TextureFormat] = if transparent {
            &TRANSPARENT_FORMAT_CANDIDATES
        } else {
            &FORMAT_CANDIDATES
        };
        let mut chosen = None;
        for cand in format_candidates.iter().copied() {
            if caps.formats.contains(&cand) {
                chosen = Some(cand);
                break;
            }
        }
        // 若 formats 里没有，再查 format_capabilities。
        if chosen.is_none() {
            for cand in format_candidates.iter().copied() {
                if caps.format_capabilities.iter().any(|fc| fc.format == cand) {
                    chosen = Some(cand);
                    break;
                }
            }
        }
        let format =
            chosen.ok_or_else(|| ComposeError::Backend("surface 没有可用格式".to_owned()))?;
        let is_10bit = matches!(format, TextureFormat::Rgb10a2Unorm);
        if transparent && is_10bit {
            eprintln!(
                "[wgpu-present] 透明窗口回退到 10bit（Rgb10a2Unorm alpha 仅 2bit），alpha 会有阶梯"
            );
        }
        // HDR 档：`ZEN_HDR=1` 且 surface 支持 Bt2100Pq 色彩空间且格式为 10bit 时启用。
        let hdr_requested = std::env::var_os("ZEN_HDR").is_some();
        let hdr_supported = hdr_requested
            && is_10bit
            && caps.format_capabilities.iter().any(|fc| {
                fc.format == format
                    && fc
                        .color_spaces
                        .contains(wgpu::SurfaceColorSpaces::BT2100_PQ)
            });
        let mode = OutputMode::for_format(format, hdr_supported);
        if hdr_requested && !hdr_supported {
            eprintln!("[wgpu-present] ZEN_HDR=1 但 surface 不支持 BT2100_PQ 或非 10bit，回退 SDR");
        }
        let peak_nits = std::env::var("ZEN_HDR_PEAK_NITS")
            .ok()
            .and_then(|s| s.parse::<f32>().ok())
            .filter(|v| *v > 0.0)
            .unwrap_or(HDR_PEAK_NITS);
        // surface 是否把该格式标为 sRGB 色彩空间。
        let supports_srgb = caps.format_capabilities.iter().any(|fc| {
            fc.format == format && fc.color_spaces.contains(wgpu::SurfaceColorSpaces::SRGB)
        });
        let color_space = if mode.is_hdr() {
            wgpu::SurfaceColorSpace::Bt2100Pq
        } else if supports_srgb {
            // 显式标注 sRGB，避免合成器把 sRGB 编码值当线性解码。
            wgpu::SurfaceColorSpace::Srgb
        } else {
            wgpu::SurfaceColorSpace::Auto
        };

        // PresentMode 选择：默认优先 Mailbox（不阻塞队列、最新帧覆盖旧帧，拖动缩放时
        // 不卡在 acquire），不支持时退回 Fifo。ZEN_PRESENT_MODE 可强制覆盖（排错/对比用）。
        let caps_present_modes = &caps.present_modes;
        let present_mode = match std::env::var("ZEN_PRESENT_MODE").ok().as_deref() {
            Some("immediate") => wgpu::PresentMode::Immediate,
            Some("mailbox") => wgpu::PresentMode::Mailbox,
            Some("fifo_relaxed") | Some("fifo") => wgpu::PresentMode::Fifo,
            _ => {
                if caps_present_modes.contains(&wgpu::PresentMode::Mailbox) {
                    wgpu::PresentMode::Mailbox
                } else {
                    wgpu::PresentMode::Fifo
                }
            }
        };
        // 透明窗口：Wayland 合成器按 surface alpha 合成，显式选透明 alpha 模式。
        let alpha_mode = if transparent {
            [
                wgpu::CompositeAlphaMode::PreMultiplied,
                wgpu::CompositeAlphaMode::PostMultiplied,
                wgpu::CompositeAlphaMode::Inherit,
            ]
            .into_iter()
            .find(|mode| caps.alpha_modes.contains(mode))
            .unwrap_or_else(|| {
                eprintln!(
                    "[wgpu-present] surface 不支持透明 alpha 合成（支持 {:?}），继续按不透明 present",
                    caps.alpha_modes
                );
                wgpu::CompositeAlphaMode::Auto
            })
        } else {
            wgpu::CompositeAlphaMode::Auto
        };
        let config = wgpu::SurfaceConfiguration {
            usage: TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space,
            width: width.max(1),
            height: height.max(1),
            present_mode,
            desired_maximum_frame_latency: 1,
            alpha_mode,
            view_formats: vec![],
        };
        surface.configure(compositor.device(), &config);
        let output_pipeline = compositor.build_output_pipeline_for(format);

        if mode.is_hdr() {
            eprintln!("[wgpu-present] HDR PQ 输出已启用（peak_nits={peak_nits}）");
        }

        Ok(Self {
            surface,
            config,
            format,
            is_10bit,
            mode,
            peak_nits,
            output_pipeline,
        })
    }

    /// 调整 surface 尺寸（窗口 resize 时调用并重新 configure）。
    ///
    /// 传 0（如最小化）时忽略，保持当前配置；调用方应传入有效尺寸。
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        if self.config.width != width || self.config.height != height {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(device, &self.config);
        }
    }

    /// surface 格式是否为真 10bit（`Rgb10a2Unorm`）。
    pub fn is_10bit(&self) -> bool {
        self.is_10bit
    }

    /// 当前 surface 格式。
    pub fn format(&self) -> TextureFormat {
        self.format
    }

    /// 把线性 `Rgba16Float` 合成结果编码输出到 surface 并 present。
    ///
    /// `source` 是 `compose_10bit` 返回的线性离屏纹理（尺寸与 surface 一致）。
    pub fn present(
        &self,
        compositor: &WgpuCompositor,
        source: &wgpu::Texture,
    ) -> Result<(), ComposeError> {
        let device = compositor.device();
        let queue = compositor.queue();
        let frame = self.acquire_frame(device)?;

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        // 第二遍：线性 → 目标编码 + 抖动。
        compositor.compose_output(
            source,
            &view,
            &self.output_pipeline,
            self.config.width,
            self.config.height,
            self.mode,
            self.peak_nits,
        )?;
        queue.present(frame);
        Ok(())
    }

    /// 单层 Fast Path：把导入的 DMA-BUF 纹理一步 blit 到 surface 并 present，
    /// 跳过 fp16 离屏那一遍。`content_w/content_h` 必须是 WebRender 实际渲染的内容尺寸
    /// （不能用 `config.width`，否则 swapchain 与内容滞后时裁错区域露黑边）。
    pub fn present_fast(
        &self,
        compositor: &WgpuCompositor,
        content_w: u32,
        content_h: u32,
    ) -> Result<(), ComposeError> {
        let device = compositor.device();
        let queue = compositor.queue();
        let frame = self.acquire_frame(device)?;
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        // 一步：导入纹理 → 交换链（linear→sRGB + 抖动），无中间 fp16 blit。
        // 用传入的内容尺寸算 scale = content/capacity，与 full path 一致。
        compositor.compose_output_fast(
            &view,
            &self.output_pipeline,
            content_w,
            content_h,
            self.mode,
            self.peak_nits,
        )?;
        queue.present(frame);
        Ok(())
    }

    /// 当前输出编码档位。
    pub fn output_mode(&self) -> OutputMode {
        self.mode
    }
}
