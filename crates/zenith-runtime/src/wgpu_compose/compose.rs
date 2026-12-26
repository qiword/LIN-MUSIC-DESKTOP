//! wgpu 侧：DMA-BUF 纹理导入 + 10bit 合成。
//!
//! 两步提升：
//! 1. `device.as_hal::<Vulkan>()` → `Vulkan::texture_from_dmabuf_fd()`（外部内存导入）
//! 2. `device.create_texture_from_hal::<Vulkan>()` → 安全 `wgpu::Texture`
//!
//! 之后把这张 8bit sRGB 预乘纹理作为普通采样纹理，画进 `Rgb10a2Unorm` 的
//! 10bit 目标；混合在线性空间进行（sRGB 格式硬件解码），输出真 10bit。

use std::os::fd::{FromRawFd, OwnedFd};

use wgpu::hal::api::Vulkan;
use wgpu::{TextureDescriptor, TextureFormat, TextureUsages, TextureUses};

use crate::wgpu_compose::dmabuf::DmaBufSlice;

/// IEEE 754 half (binary16) → f32。
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h >> 15) & 0x1) as u32;
    let exp = ((h >> 10) & 0x1F) as u32;
    let frac = (h & 0x3FF) as u32;
    let bits = if exp == 0 {
        if frac == 0 {
            sign << 31
        } else {
            let mut e = 127 - 15 + 1i32;
            let mut f = frac;
            while f & 0x400 == 0 {
                f <<= 1;
                e -= 1;
            }
            f &= 0x3FF;
            (sign << 31) | ((e as u32) << 23) | (f << 13)
        }
    } else if exp == 0x1F {
        (sign << 31) | (0xFF << 23) | (frac << 13)
    } else {
        (sign << 31) | ((exp + 112) << 23) | (frac << 13)
    };
    f32::from_bits(bits)
}

/// `Rgba16Float`（4×half，小端，8 字节/像素）→ 8bit RGBA（线性值 clamp 到 [0,1]）。
/// 用于线性离屏缓冲读回后的诊断解码。
pub fn decode_rgba16f_to_rgba8(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() / 2);
    for px in raw.chunks_exact(8) {
        let q = |h: [u8; 2]| {
            let v = f16_to_f32(u16::from_le_bytes(h));
            (v.clamp(0.0, 1.0) * 255.0).round() as u8
        };
        out.extend_from_slice(&[
            q([px[0], px[1]]),
            q([px[2], px[3]]),
            q([px[4], px[5]]),
            q([px[6], px[7]]),
        ]);
    }
    out
}

/// 线性 `Rgba16Float` readback → 8bit sRGB RGBA（linear→sRGB 编码后量化）。
pub fn decode_linear_rgba16f_to_srgb8(raw: &[u8]) -> Vec<u8> {
    fn to_srgb(c: f32) -> f32 {
        let x = c.clamp(0.0, 1.0);
        if x <= 0.0031308 {
            x * 12.92
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        }
    }
    let mut out = Vec::with_capacity(raw.len() / 2);
    for px in raw.chunks_exact(8) {
        let e = |h: [u8; 2]| (to_srgb(f16_to_f32(u16::from_le_bytes(h))) * 255.0).round() as u8;
        let a =
            |h: [u8; 2]| (f16_to_f32(u16::from_le_bytes(h)).clamp(0.0, 1.0) * 255.0).round() as u8;
        out.extend_from_slice(&[
            e([px[0], px[1]]),
            e([px[2], px[3]]),
            e([px[4], px[5]]),
            a([px[6], px[7]]),
        ]);
    }
    out
}

/// 合成错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposeError {
    Backend(String),
    InvalidSize,
}

impl std::fmt::Display for ComposeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Backend(what) => write!(f, "wgpu 合成错误：{what}"),
            Self::InvalidSize => write!(f, "合成尺寸非法"),
        }
    }
}
impl std::error::Error for ComposeError {}

/// wgpu 10bit 合成器。持有 wgpu device/queue（带 DMA-BUF 外部内存 feature）。
///
/// 内部用 `Mutex` 只为 `&self` 方法提供内部可变性；**不是并发安全的保证**：
/// 所有方法应在同一线程按顺序调用（`compose_10bit` 的 `offscreen(width, height)`
/// 与后续取 `off.view` 之间存在按尺寸校验的假设）。
pub struct WgpuCompositor {
    /// 保留 instance 供创建 surface（present 用）。
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    bind_group_layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    /// 第一遍合成的 content-scale uniform（采样区/BO 容量比例，over-allocate 时 <1）。
    compose_scale_uniform: wgpu::Buffer,
    /// 最终输出管线的 bind group layout（供 presenter 按 surface 格式构建 pipeline）。
    output_bind_group_layout: wgpu::BindGroupLayout,
    /// 输出 uniform（encode_srgb / is_10bit / size）；每帧 write 一次。
    /// `compose_output` 与 `compose_output_fast` 共享此 buffer，两路径**互斥**（同一帧只调一个）。
    output_uniform: wgpu::Buffer,
    /// 输出管线用的 Nearest 采样器（构造时创建一次，`compose_output` 与
    /// fast path 共享）。
    output_sampler: wgpu::Sampler,
    /// 复用的线性离屏缓冲（按尺寸缓存，避免每帧重建）。
    offscreen: std::sync::Mutex<Option<Offscreen>>,
    /// 缓存的 DMA-BUF 导入帧（按 BO 身份复用）。
    imported: std::sync::Mutex<Option<ImportedFrame>>,
    /// 异步 GL→Vulkan 同步的持久后台收尾线程（字段最后声明：Drop 时先显式 drain，
    /// 后台线程持的原始句柄始终有效）。
    #[cfg(unix)]
    sync_worker: std::sync::Mutex<Option<SyncWorker>>,
}

/// 一帧 GL→Vulkan 同步的收尾任务：等 wgpu 队列空闲后销毁临时
/// command pool / semaphore。
///
/// 持有裸 `ash::Device` / `Queue` 句柄：**必须在 wgpu device 存活期间完成**
/// （`WgpuCompositor::drop` / `drain_sync_waiters` 先 drain 再释放 device）。
#[cfg(unix)]
struct SyncWaitJob {
    device: ash::Device,
    queue: ash::vk::Queue,
    pool: ash::vk::CommandPool,
    semaphore: ash::vk::Semaphore,
}

/// 持久收尾 worker：避免每帧 spawn 线程与 JoinHandle 堆积。
#[cfg(unix)]
struct SyncWorker {
    sender: std::sync::mpsc::Sender<SyncWaitJob>,
    handle: std::thread::JoinHandle<()>,
}

/// 缓存的线性 `Rgba16Float` 离屏合成缓冲（尺寸不变时复用）。
pub struct Offscreen {
    width: u32,
    height: u32,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

/// 缓存的 DMA-BUF 导入帧：绑定到一块 GBM BO 的常驻 GPU 资源。
///
/// 以 BO 身份（`bo_key`）+ 尺寸判同：BO 复用时 `texture`/`view`/`bind_group`/
/// `sampler` 不重建，热路径只需一次全屏 draw；resize 换 BO 后重新 import。
pub struct ImportedFrame {
    /// BO 身份（fd 数值 + 尺寸组合）。
    bo_key: u64,
    width: u32,
    height: u32,
    /// 保持导入纹理 / view / sampler 存活（`bind_group` 引用它们）。
    #[allow(dead_code)]
    texture: wgpu::Texture,
    #[allow(dead_code)]
    view: wgpu::TextureView,
    #[allow(dead_code)]
    sampler: wgpu::Sampler,
    bind_group: wgpu::BindGroup,
    /// 单层 Fast Path 用：导入纹理直接绑到输出管线 layout 的 bind group
    /// （binding0=view, binding1=output sampler, binding2=output uniform）。
    fast_bind_group: wgpu::BindGroup,
}

impl Drop for WgpuCompositor {
    fn drop(&mut self) {
        // 字段析构前先 drain，确保后台线程不再使用 wgpu device 的原始 Vulkan 句柄。
        #[cfg(unix)]
        self.drain_sync_waiters();
    }
}

impl WgpuCompositor {
    /// 创建 device 并请求 `VULKAN_EXTERNAL_MEMORY_DMA_BUF` feature。
    pub fn new() -> Result<Self, ComposeError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            flags: wgpu::InstanceFlags::default(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            backend_options: wgpu::BackendOptions::default(),
            display: None,
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| ComposeError::Backend(format!("没有可用的 Vulkan 适配器：{e}")))?;

        let needed = wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF;
        if !adapter.features().contains(needed) {
            return Err(ComposeError::Backend(
                "适配器不支持 VULKAN_EXTERNAL_MEMORY_DMA_BUF".to_owned(),
            ));
        }
        let features = adapter.features() & needed;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("zenith-wgpu-compose"),
            required_features: features,
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
            experimental_features: wgpu::ExperimentalFeatures::default(),
            trace: wgpu::Trace::default(),
        }))
        .map_err(|e| ComposeError::Backend(format!("创建 wgpu device 失败：{e}")))?;

        let (bind_group_layout, pipeline) = Self::build_pipeline(&device);
        let compose_scale_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("zenith-compose-scale-uniform"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (output_bind_group_layout, output_uniform) = Self::build_output_pipeline(&device);
        let output_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("zenith-output-sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            bind_group_layout,
            pipeline,
            compose_scale_uniform,
            output_bind_group_layout,
            output_uniform,
            output_sampler,
            offscreen: std::sync::Mutex::new(None),
            imported: std::sync::Mutex::new(None),
            #[cfg(unix)]
            sync_worker: std::sync::Mutex::new(None),
        })
    }

    /// wgpu instance（供创建 surface）。
    pub fn instance(&self) -> &wgpu::Instance {
        &self.instance
    }

    /// wgpu adapter。
    pub fn adapter(&self) -> &wgpu::Adapter {
        &self.adapter
    }

    /// wgpu device。
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// wgpu queue。
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    fn build_pipeline(device: &wgpu::Device) -> (wgpu::BindGroupLayout, wgpu::RenderPipeline) {
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("zenith-compose-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("zenith-compose-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("zenith-compose-shader"),
            source: wgpu::ShaderSource::Wgsl(COMPOSE_SHADER.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("zenith-compose-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    // 第一遍：合成进线性 `Rgba16Float` 离屏缓冲（非 10bit，避免 2bit alpha）。
                    format: TextureFormat::Rgba16Float,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        (bgl, pipeline)
    }

    /// 构建最终输出管线所需的 bind group layout 与 uniform buffer（不含 pipeline，
    /// pipeline 由 presenter 按 surface 格式构建）。
    ///
    /// uniform 携带 encode_srgb / is_10bit / size 三个参数。
    fn build_output_pipeline(device: &wgpu::Device) -> (wgpu::BindGroupLayout, wgpu::Buffer) {
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("zenith-output-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("zenith-output-uniform"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // 实际目标格式 pipeline 由 presenter 按 surface 格式构建。
        (bgl, uniform)
    }
}

/// 把 `OutputUniform` 序列化为 32 字节（小端），对齐 WGSL uniform 布局。
fn output_uniform_bytes(u: &OutputUniform) -> [u8; 32] {
    let mut b = [0u8; 32];
    b[0..4].copy_from_slice(&u.mode.to_le_bytes());
    b[4..8].copy_from_slice(&u.hdr.to_le_bytes());
    b[8..12].copy_from_slice(&u.width.to_le_bytes());
    b[12..16].copy_from_slice(&u.height.to_le_bytes());
    b[16..20].copy_from_slice(&u.peak_nits.to_le_bytes());
    b[20..24].copy_from_slice(&u.scale_x.to_le_bytes());
    b[24..28].copy_from_slice(&u.scale_y.to_le_bytes());
    // pad 占最后 4 字节：与 `#[repr(C)]` 的 OutputUniform 布局对齐（WGSL 未读）。
    b[28..32].copy_from_slice(&u.pad.to_le_bytes());
    b
}

/// 输出编码档位（互斥，非法态不可表示）。
///
/// 决定第二遍输出 shader 如何把线性 `Rgba16Float` 合成结果编码到交换链：
/// - [`OutputMode::SrgbHardware`]：目标为 `*Srgb` 格式，硬件存储自动编码，直通；
/// - [`OutputMode::SdrSoftware`]：非 sRGB 的 8bit SDR → shader 手动 linear→sRGB，无抖动；
/// - [`OutputMode::Sdr10Bit`]：10bit SDR → linear→sRGB + 蓝噪声抖动；
/// - [`OutputMode::HdrPq`]：BT.2100 PQ → 色域矩阵 + 按峰值亮度缩放 + linear→PQ + 抖动。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputMode {
    /// 目标自带 sRGB 硬件编码，shader 直通。
    SrgbHardware,
    /// 非 sRGB 的 8bit SDR：shader 手动 linear→sRGB。
    SdrSoftware,
    /// 10bit SDR：linear→sRGB + 蓝噪声抖动。
    Sdr10Bit,
    /// HDR10（BT.2100 PQ）：色域矩阵 + 亮度映射 + PQ 编码 + 抖动。
    HdrPq,
}

impl OutputMode {
    /// 按 surface 格式与是否请求 HDR 推导输出档位。
    ///
    /// `hdr` 为真且格式为 10bit 时选 [`OutputMode::HdrPq`]，否则按格式选 SDR 档。
    pub fn for_format(format: TextureFormat, hdr: bool) -> Self {
        match format {
            TextureFormat::Bgra8UnormSrgb | TextureFormat::Rgba8UnormSrgb => {
                OutputMode::SrgbHardware
            }
            TextureFormat::Rgb10a2Unorm => {
                if hdr {
                    OutputMode::HdrPq
                } else {
                    OutputMode::Sdr10Bit
                }
            }
            _ => OutputMode::SdrSoftware,
        }
    }

    /// 是否为 HDR（PQ）档。
    pub fn is_hdr(self) -> bool {
        matches!(self, OutputMode::HdrPq)
    }

    /// 是否需要 10bit 量化抖动。
    pub fn dithers(self) -> bool {
        matches!(self, OutputMode::Sdr10Bit | OutputMode::HdrPq)
    }

    /// 对应 shader 的编码模式枚举值（与 WGSL `Uniforms.mode` 对齐）。
    fn shader_mode(self) -> u32 {
        match self {
            OutputMode::SrgbHardware => 0,
            OutputMode::SdrSoftware => 1,
            OutputMode::Sdr10Bit => 2,
            OutputMode::HdrPq => 3,
        }
    }
}

/// 输出 uniform 的内存布局（与 WGSL `Uniforms` 对齐：mode + hdr + size + peak_nits）。
#[repr(C)]
#[derive(Clone, Copy)]
struct OutputUniform {
    /// 编码模式（见 [`OutputMode::shader_mode`]）。
    mode: u32,
    /// 保留字段（当前由 peak_nits 驱动）。
    hdr: u32,
    width: f32,
    height: f32,
    /// HDR PQ 编码的目标峰值亮度（nit）；SDR 档忽略。
    peak_nits: f32,
    /// fast path 的内容缩放（content/capacity）；完整路径为 1.0。
    scale_x: f32,
    scale_y: f32,
    pad: f32,
}

/// HDR 默认参考峰值亮度（nit）。SDR 内容映射到该峰值做 tone-mapping 前的缩放。
pub const HDR_PEAK_NITS: f32 = 1000.0;

impl WgpuCompositor {
    /// 把 DMA-BUF 导入为安全 `wgpu::Texture`（Rgba8UnormSrgb）。
    pub fn import(&self, slice: &DmaBufSlice) -> Result<wgpu::Texture, ComposeError> {
        let width = slice.width();
        let height = slice.height();
        if width == 0 || height == 0 {
            return Err(ComposeError::InvalidSize);
        }
        let fd = slice
            .dup_fd()
            .map_err(|e| ComposeError::Backend(format!("dup dmabuf fd 失败：{e}")))?;

        let hal_desc = wgpu::hal::TextureDescriptor {
            label: Some("zenith-imported-dmabuf"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // WebRender 输出的 ARGB8888（DRM AR24）内存字节序是 B,G,R,A，
            // 对应 Vulkan BGRA 格式；sRGB 让采样器硬件解码到线性空间。
            format: wgpu::TextureFormat::Bgra8UnormSrgb,
            usage: TextureUses::RESOURCE,
            memory_flags: wgpu::hal::MemoryFlags::empty(),
            view_formats: vec![],
        };

        // 1) hal device：DMA-BUF fd 导入为 VkImage 并包装成 hal texture。
        let hal_texture = {
            let guard = unsafe { self.device.as_hal::<Vulkan>() }
                .ok_or_else(|| ComposeError::Backend("拿不到 Vulkan hal device".to_owned()))?;
            unsafe {
                guard.texture_from_dmabuf_fd(
                    fd,
                    &hal_desc,
                    slice.modifier(),
                    slice.stride() as u64,
                    slice.offset() as u64,
                )
            }
            .map_err(|e| ComposeError::Backend(format!("Vulkan DMA-BUF 导入失败：{e:?}")))?
        };

        // 2) 提升回安全 wgpu::Texture。
        let wgpu_desc = TextureDescriptor {
            label: Some("zenith-imported-dmabuf"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TextureFormat::Bgra8UnormSrgb,
            usage: TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        };
        let texture = unsafe {
            self.device.create_texture_from_hal::<Vulkan>(
                hal_texture,
                &wgpu_desc,
                TextureUses::RESOURCE,
            )
        };
        Ok(texture)
    }

    /// 确保缓存的导入帧与当前 BO 一致；不一致（首次 / resize 换 BO）则重建
    /// `Texture + View + Sampler + BindGroup` 并存入缓存。
    ///
    /// BO 复用期间热路径不再每帧 import / 建 view / 建 bind group。
    pub fn ensure_imported(&self, slice: &DmaBufSlice) -> Result<(), ComposeError> {
        let width = slice.width();
        let height = slice.height();
        if width == 0 || height == 0 {
            return Err(ComposeError::InvalidSize);
        }
        let identity = slice.identity();
        // 命中缓存：BO 身份 + 尺寸均一致，直接复用。
        {
            let guard = self
                .imported
                .lock()
                .map_err(|_| ComposeError::Backend("imported 锁 poisoned".to_owned()))?;
            if let Some(frame) = guard.as_ref() {
                if frame.bo_key == identity && frame.width == width && frame.height == height {
                    return Ok(());
                }
            }
        }
        // 未命中：import 纹理 + 建 view/sampler/bind group，整体替换缓存。
        let texture = self.import(slice)?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = self.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("zenith-compose-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("zenith-compose-bindgroup"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.compose_scale_uniform.as_entire_binding(),
                },
            ],
        });
        // 单层 Fast Path：导入 view 绑到输出管线 layout，供 compose_output_fast 一步上屏。
        let fast_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("zenith-fast-output-bindgroup"),
            layout: &self.output_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.output_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.output_uniform.as_entire_binding(),
                },
            ],
        });
        let frame = ImportedFrame {
            bo_key: identity,
            width,
            height,
            texture,
            view,
            sampler,
            bind_group,
            fast_bind_group,
        };
        let mut guard = self
            .imported
            .lock()
            .map_err(|_| ComposeError::Backend("imported 锁 poisoned".to_owned()))?;
        *guard = Some(frame);
        Ok(())
    }

    /// 丢弃导入缓存（可在 resize 换 BO 前调用；ensure_imported 会自动重建）。
    ///
    /// 先 drain 异步同步收尾：旧 BO 即将释放，必须确保针对它的队列等待已结束。
    pub fn invalidate_imported(&self) {
        self.drain_sync_waiters();
        if let Ok(mut guard) = self.imported.lock() {
            *guard = None;
        }
    }

    /// 返回复用的线性 `Rgba16Float` 离屏合成缓冲（按尺寸缓存）。
    ///
    /// 所有层都在无截断的 16bit 线性浮点空间混合，避免 `Rgb10a2Unorm` 2bit
    /// alpha 的锯齿与二次色带；最终由 [`Self::compose_output`] 编码上屏。
    pub fn offscreen(&self, width: u32, height: u32) -> Result<(u32, u32), ComposeError> {
        if width == 0 || height == 0 {
            return Err(ComposeError::InvalidSize);
        }
        let mut guard = self
            .offscreen
            .lock()
            .map_err(|_| ComposeError::Backend("offscreen 锁 poisoned".to_owned()))?;
        let need_rebuild = guard
            .as_ref()
            .map_or(true, |o| o.width != width || o.height != height);
        if need_rebuild {
            let texture = self.device.create_texture(&TextureDescriptor {
                label: Some("zenith-linear-offscreen"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: TextureFormat::Rgba16Float,
                usage: TextureUsages::RENDER_ATTACHMENT
                    | TextureUsages::TEXTURE_BINDING
                    | TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            *guard = Some(Offscreen {
                width,
                height,
                texture,
                view,
            });
        }
        Ok((width, height))
    }

    /// 把缓存的导入帧合成进线性 `Rgba16Float` 离屏缓冲（第一遍）。
    ///
    /// 需先调 [`Self::ensure_imported`]。热路径复用缓存 bind group，只做一次全屏 draw。
    pub fn compose_10bit(&self, width: u32, height: u32) -> Result<wgpu::Texture, ComposeError> {
        self.offscreen(width, height)?;
        // 写 content-scale：内容区占 BO 容量的比例（over-allocate 时 <1）。
        {
            let imported = self
                .imported
                .lock()
                .map_err(|_| ComposeError::Backend("imported 锁 poisoned".to_owned()))?;
            let frame = imported
                .as_ref()
                .ok_or_else(|| ComposeError::Backend("未先 ensure_imported".to_owned()))?;
            let sx = (width as f32) / (frame.width.max(1) as f32);
            let sy = (height as f32) / (frame.height.max(1) as f32);
            let bytes = {
                let mut b = [0u8; 16];
                b[0..4].copy_from_slice(&sx.to_le_bytes());
                b[4..8].copy_from_slice(&sy.to_le_bytes());
                b
            };
            self.queue
                .write_buffer(&self.compose_scale_uniform, 0, &bytes);
        }
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("zenith-compose-encoder"),
            });
        // 一次持 imported + offscreen 锁完成 uniform 写入、render pass 与 texture clone，
        // 减少锁竞争与重复查表。
        let texture = {
            let imported = self
                .imported
                .lock()
                .map_err(|_| ComposeError::Backend("imported 锁 poisoned".to_owned()))?;
            let frame = imported
                .as_ref()
                .ok_or_else(|| ComposeError::Backend("未先 ensure_imported".to_owned()))?;
            let sx = (width as f32) / (frame.width.max(1) as f32);
            let sy = (height as f32) / (frame.height.max(1) as f32);
            let mut bytes = [0u8; 16];
            bytes[0..4].copy_from_slice(&sx.to_le_bytes());
            bytes[4..8].copy_from_slice(&sy.to_le_bytes());
            self.queue
                .write_buffer(&self.compose_scale_uniform, 0, &bytes);
            let off = self
                .offscreen
                .lock()
                .map_err(|_| ComposeError::Backend("offscreen 锁 poisoned".to_owned()))?;
            let off = off
                .as_ref()
                .ok_or_else(|| ComposeError::Backend("offscreen 缓存缺失".to_owned()))?;
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("zenith-compose-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &off.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &frame.bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
            off.texture.clone()
        };
        self.queue.submit(std::iter::once(encoder.finish()));
        Ok(texture)
    }

    /// 第二遍：把线性 `Rgba16Float` 合成结果按 `mode` 编码输出到 `target_view`。
    ///
    /// `mode` 决定传递函数 / 色域矩阵 / 抖动（见 [`OutputMode`]）；`peak_nits` 仅在
    /// [`OutputMode::HdrPq`] 下生效。`pipeline` 必须由调用方按 `target` 实际格式预先构建。
    pub fn compose_output(
        &self,
        source: &wgpu::Texture,
        target: &wgpu::TextureView,
        pipeline: &wgpu::RenderPipeline,
        width: u32,
        height: u32,
        mode: OutputMode,
        peak_nits: f32,
    ) -> Result<(), ComposeError> {
        let uniform = OutputUniform {
            mode: mode.shader_mode(),
            hdr: mode.is_hdr() as u32,
            width: width as f32,
            height: height as f32,
            peak_nits: if mode.is_hdr() {
                peak_nits
            } else {
                HDR_PEAK_NITS
            },
            // 完整路径源已是内容尺寸的 fp16，无需缩放。
            scale_x: 1.0,
            scale_y: 1.0,
            pad: 0.0,
        };
        self.queue
            .write_buffer(&self.output_uniform, 0, &output_uniform_bytes(&uniform));
        let src_view = source.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("zenith-output-bindgroup"),
            layout: &self.output_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&src_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.output_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.output_uniform.as_entire_binding(),
                },
            ],
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("zenith-output-encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("zenith-output-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit(std::iter::once(encoder.finish()));
        Ok(())
    }

    /// 输出管线所需（供 presenter 按 surface 格式构建 pipeline）。
    pub fn output_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.output_bind_group_layout
    }

    /// 单层 Fast Path：把导入的 DMA-BUF 纹理一步 blit 到 `target_view`，
    /// 跳过 `compose_10bit` 的 fp16 离屏那一遍（适用于只有 WebRender 单层的帧）。
    ///
    /// 需先 `ensure_imported`。源为 `Bgra8UnormSrgb`，采样时硬件解码到线性，
    /// `mode` 的编码与完整路径一致，不会双重编码。
    pub fn compose_output_fast(
        &self,
        target: &wgpu::TextureView,
        pipeline: &wgpu::RenderPipeline,
        width: u32,
        height: u32,
        mode: OutputMode,
        peak_nits: f32,
    ) -> Result<(), ComposeError> {
        // 取缓存的 fast bind group（指向导入纹理），用其容量算 content/capacity 缩放。
        let guard = self
            .imported
            .lock()
            .map_err(|_| ComposeError::Backend("imported 锁 poisoned".to_owned()))?;
        let frame = guard
            .as_ref()
            .ok_or_else(|| ComposeError::Backend("未先 ensure_imported".to_owned()))?;
        let sx = (width as f32) / (frame.width.max(1) as f32);
        let sy = (height as f32) / (frame.height.max(1) as f32);
        let uniform = OutputUniform {
            mode: mode.shader_mode(),
            hdr: mode.is_hdr() as u32,
            width: width as f32,
            height: height as f32,
            peak_nits: if mode.is_hdr() {
                peak_nits
            } else {
                HDR_PEAK_NITS
            },
            // fast path 直接采导入纹理（BO 容量），需缩到内容区。
            scale_x: sx,
            scale_y: sy,
            pad: 0.0,
        };
        self.queue
            .write_buffer(&self.output_uniform, 0, &output_uniform_bytes(&uniform));
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("zenith-fast-output-encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("zenith-fast-output-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &frame.fast_bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit(std::iter::once(encoder.finish()));
        Ok(())
    }

    /// 按目标格式构建输出 pipeline（fragment 目标 = 交换链格式）。
    pub fn build_output_pipeline_for(&self, format: TextureFormat) -> wgpu::RenderPipeline {
        let shader = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("zenith-output-shader-target"),
                source: wgpu::ShaderSource::Wgsl(OUTPUT_SHADER.into()),
            });
        let layout = self
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("zenith-output-layout-target"),
                bind_group_layouts: &[Some(&self.output_bind_group_layout)],
                immediate_size: 0,
            });
        self.device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("zenith-output-pipeline-target"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
    }

    /// 共享前段：把 `sync_fd` 导入为 Vulkan semaphore 并在同一 queue 提交
    /// 「空命令 + wait semaphore」，返回待回收的临时资源。失败时已自行清理。
    #[cfg(all(feature = "wgpu-compose", unix))]
    fn submit_gl_sync_wait(
        &self,
        sync_fd: std::os::fd::OwnedFd,
    ) -> Result<SyncWaitJob, ComposeError> {
        use std::os::fd::IntoRawFd;
        let guard = unsafe { self.device.as_hal::<Vulkan>() }
            .ok_or_else(|| ComposeError::Backend("拿不到 Vulkan hal device".to_owned()))?;
        let instance = guard.shared_instance().raw_instance();
        let raw_device = guard.raw_device();
        let raw_queue = guard.raw_queue();
        let queue_index = guard.queue_index();

        let ext = ash::khr::external_semaphore_fd::Device::new(instance, raw_device);

        let fd_raw = sync_fd.into_raw_fd();
        let semaphore =
            unsafe { raw_device.create_semaphore(&ash::vk::SemaphoreCreateInfo::default(), None) }
                .map_err(|e| ComposeError::Backend(format!("create_semaphore 失败：{e:?}")))?;

        let import_info = ash::vk::ImportSemaphoreFdInfoKHR {
            semaphore,
            flags: ash::vk::SemaphoreImportFlags::default(),
            handle_type: ash::vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD,
            fd: fd_raw,
            ..Default::default()
        };
        let import_result = unsafe { ext.import_semaphore_fd(&import_info) };
        if import_result.is_err() {
            unsafe {
                raw_device.destroy_semaphore(semaphore, None);
                let _ = std::fs::File::from_raw_fd(fd_raw);
            }
            return Err(ComposeError::Backend(format!(
                "vkImportSemaphoreFdKHR 失败：{import_result:?}"
            )));
        }

        let pool_info = ash::vk::CommandPoolCreateInfo {
            queue_family_index: queue_index,
            ..Default::default()
        };
        let pool = unsafe { raw_device.create_command_pool(&pool_info, None) }
            .map_err(|e| ComposeError::Backend(format!("create_command_pool 失败：{e:?}")))?;
        let alloc_info = ash::vk::CommandBufferAllocateInfo {
            command_pool: pool,
            level: ash::vk::CommandBufferLevel::PRIMARY,
            command_buffer_count: 1,
            ..Default::default()
        };
        let cbs = unsafe { raw_device.allocate_command_buffers(&alloc_info) }
            .map_err(|e| ComposeError::Backend(format!("allocate_command_buffers 失败：{e:?}")))?;
        let cb = *cbs
            .first()
            .ok_or_else(|| ComposeError::Backend("allocate_command_buffers 返回空".to_owned()))?;
        let begin_result = unsafe {
            raw_device.begin_command_buffer(cb, &ash::vk::CommandBufferBeginInfo::default())
        };
        if let Err(e) = begin_result {
            unsafe {
                raw_device.destroy_command_pool(pool, None);
                raw_device.destroy_semaphore(semaphore, None);
            }
            return Err(ComposeError::Backend(format!(
                "begin_command_buffer 失败：{e:?}"
            )));
        }
        let end_result = unsafe { raw_device.end_command_buffer(cb) };
        if let Err(e) = end_result {
            unsafe {
                raw_device.destroy_command_pool(pool, None);
                raw_device.destroy_semaphore(semaphore, None);
            }
            return Err(ComposeError::Backend(format!(
                "end_command_buffer 失败：{e:?}"
            )));
        }

        let wait_semaphores = [semaphore];
        let wait_stages = [ash::vk::PipelineStageFlags::TOP_OF_PIPE];
        let cbs_arr = [cb];
        let submit = ash::vk::SubmitInfo {
            wait_semaphore_count: 1,
            p_wait_semaphores: wait_semaphores.as_ptr(),
            p_wait_dst_stage_mask: wait_stages.as_ptr(),
            command_buffer_count: 1,
            p_command_buffers: cbs_arr.as_ptr(),
            ..Default::default()
        };
        let submit_result =
            unsafe { raw_device.queue_submit(raw_queue, &[submit], ash::vk::Fence::null()) };
        if let Err(e) = submit_result {
            unsafe {
                raw_device.destroy_command_pool(pool, None);
                raw_device.destroy_semaphore(semaphore, None);
            }
            return Err(ComposeError::Backend(format!("vkQueueSubmit 失败：{e:?}")));
        }
        Ok(SyncWaitJob {
            device: raw_device.clone(),
            queue: raw_queue,
            pool,
            semaphore,
        })
    }

    /// 回收一个同步等待任务：等队列空闲后销毁临时 pool / semaphore。
    #[cfg(all(feature = "wgpu-compose", unix))]
    fn finish_sync_wait(job: SyncWaitJob) {
        unsafe {
            let _ = job.device.queue_wait_idle(job.queue);
            job.device.destroy_command_pool(job.pool, None);
            job.device.destroy_semaphore(job.semaphore, None);
        }
    }

    /// 第 2 步：让 wgpu 的 GPU 队列等待 GL 导出的 sync_file fd。
    ///
    /// 用 ash 对 wgpu-hal 的同一 Vulkan queue 提交一次「空命令 + wait semaphore」，
    /// 使后续 wgpu 的 submit 在 GL fence 完成后再开始。
    ///
    /// 本方法不阻塞 CPU：资源回收在后台线程完成；复用/释放 GBM BO 前调用
    /// [`Self::drain_sync_waiters`] 等待收尾。
    #[cfg(all(feature = "wgpu-compose", unix))]
    pub fn wait_for_gl_sync_async(
        &self,
        sync_fd: std::os::fd::OwnedFd,
    ) -> Result<(), ComposeError> {
        let job = self.submit_gl_sync_wait(sync_fd)?;
        // 资源回收交给持久后台 worker，避免每帧 spawn 线程。
        let mut slot = self
            .sync_worker
            .lock()
            .map_err(|_| ComposeError::Backend("sync_worker 锁 poisoned".to_owned()))?;
        if slot.is_none() {
            let (sender, receiver) = std::sync::mpsc::channel::<SyncWaitJob>();
            let handle = match std::thread::Builder::new()
                .name("zenith-gl-vk-sync".to_owned())
                .spawn(move || {
                    while let Ok(job) = receiver.recv() {
                        Self::finish_sync_wait(job);
                    }
                }) {
                Ok(handle) => handle,
                Err(error) => {
                    drop(slot);
                    // 创建线程失败：同步回收本帧临时资源。
                    Self::finish_sync_wait(job);
                    return Err(ComposeError::Backend(format!(
                        "创建 GL→Vulkan 同步回收线程失败：{error}"
                    )));
                }
            };
            *slot = Some(SyncWorker { sender, handle });
        }
        if let Some(worker) = slot.as_ref() {
            if let Err(error) = worker.sender.send(job) {
                // worker 已退出：在当前线程同步回收，并清掉 dead worker（下次重建）。
                Self::finish_sync_wait(error.0);
                if let Some(SyncWorker { sender, handle }) = slot.take() {
                    drop(sender);
                    let _ = handle.join();
                }
            }
        }
        Ok(())
    }

    /// 等待所有已排队的异步 GL→Vulkan 同步收尾完成（关闭通道并 join worker）。
    ///
    /// 在复用/释放被等待的 GBM BO 前（resize）、析构前，或任何需要确认 GL 内容
    /// 已可被 Vulkan 读的同步点调用。无 worker 时零开销。
    #[cfg(all(feature = "wgpu-compose", unix))]
    pub fn drain_sync_waiters(&self) {
        let worker = {
            let Ok(mut slot) = self.sync_worker.lock() else {
                return;
            };
            slot.take()
        };
        if let Some(SyncWorker { sender, handle }) = worker {
            drop(sender);
            let _ = handle.join();
        }
    }

    /// 第 2 步（同步版）：等待 GL sync fd 完成并立即回收资源。
    ///
    /// 先排空历史异步收尾任务，再用 ash 对 wgpu-hal 的同一 Vulkan queue 提交
    /// 「空命令 + wait semaphore」，使后续 wgpu 的 submit 在 GL fence 完成后开始。
    #[cfg(all(feature = "wgpu-compose", unix))]
    pub fn wait_for_gl_sync(&self, sync_fd: OwnedFd) -> Result<(), ComposeError> {
        // 同步语义前提：先排空异步收尾任务，保证本次等待覆盖此前所有提交。
        self.drain_sync_waiters();
        let job = self.submit_gl_sync_wait(sync_fd)?;
        Self::finish_sync_wait(job);
        Ok(())
    }

    /// 把纹理读回为原始字节（`Rgba16Float`=8 字节/像素、`Rgb10a2Unorm`/`Bgra8*`=4）。
    /// 供 PNG 诊断验证；读回会先 drain 异步同步收尾。
    ///
    /// 失败（map 失败、`get_mapped_range` 失败等）返回 `Err`，不 panic。
    #[cfg(all(feature = "wgpu-compose", unix))]
    pub fn readback_10bit(
        &self,
        texture: &wgpu::Texture,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, ComposeError> {
        // 先排空后台收尾，保证此前 GL→Vulkan 同步已落地。
        self.drain_sync_waiters();
        let bpp = match texture.format() {
            TextureFormat::Rgba16Float => 8,
            _ => 4,
        };
        let bpr = width * bpp;
        let padded = bpr.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("zenith-10bit-readback"),
            size: padded as u64 * height as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("zenith-readback-encoder"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(std::iter::once(encoder.finish()));

        let slice = buffer.slice(..);
        // 0=pending, 1=ok, 2=failed。
        let state = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
        let flag = std::sync::Arc::clone(&state);
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let next = if r.is_ok() { 1 } else { 2 };
            flag.store(next, std::sync::atomic::Ordering::Release);
        });
        while state.load(std::sync::atomic::Ordering::Acquire) == 0 {
            let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        }
        if state.load(std::sync::atomic::Ordering::Acquire) != 1 {
            return Err(ComposeError::Backend("10bit readback map 失败".to_owned()));
        }
        let mapped = slice
            .get_mapped_range()
            .map_err(|e| ComposeError::Backend(format!("get_mapped_range 失败：{e:?}")))?;
        let mut rgba = Vec::with_capacity(bpr as usize * height as usize);
        for row in 0..height as usize {
            let start = row * padded as usize;
            rgba.extend_from_slice(&mapped[start..start + bpr as usize]);
        }
        drop(mapped);
        buffer.unmap();
        Ok(rgba)
    }
}

const COMPOSE_SHADER: &str = r#"
struct VSOut {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VSOut {
    // 全屏三角形
    let x = f32((idx << 1u) & 2u);
    let y = f32(idx & 2u);
    var out: VSOut;
    out.pos = vec4f(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2f(x, y);
    return out;
}

@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

// content_scale：采样区占 BO 容量的比例（over-allocate 时 <1，否则 =1）。
struct ComposeUniforms {
    scale: vec2f,
    _pad: vec2f,
};
@group(0) @binding(2) var<uniform> cu: ComposeUniforms;

// 蓝噪声哈希（无需额外纹理）。
fn hash21(p: vec2f) -> f32 {
    var q = fract(p * vec2f(123.34, 456.21));
    q += dot(q, q + 45.32);
    return fract(q.x * q.y);
}

@fragment
fn fs_main(in: VSOut) -> @location(0) vec4f {
    // sRGB 纹理由硬件解码到线性空间；预乘 alpha 直通写入 Rgba16Float 线性缓冲。
    // UV 按 content_scale 收缩到内容区。
    let c = textureSample(tex, samp, in.uv * cu.scale);
    return vec4f(c.rgb, c.a);
}
"#;

/// 最终输出着色器：线性 `Rgba16Float` → 目标编码（sRGB / 直通）+ 蓝噪声抖动。
///
/// 目标格式决定编码路径：
/// - `Rgb10a2Unorm` / `Bgra8Unorm`（非 sRGB 交换链）：需手动 linear→sRGB 编码；
/// - `Bgra8UnormSrgb`：硬件存储路径自动编码，shader 直通；
/// - HDR（预留）：linear→PQ 可在此扩展。
const OUTPUT_SHADER: &str = r#"
struct VSOut {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VSOut {
    let x = f32((idx << 1u) & 2u);
    let y = f32(idx & 2u);
    var out: VSOut;
    out.pos = vec4f(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2f(x, y);
    return out;
}

@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

struct Uniforms {
    mode: u32,       // 0=硬件sRGB直通 1=软件sRGB 2=10bit SDR(sRGB+抖动) 3=HDR PQ
    hdr: u32,        // 1 = HDR 档（与 mode==3 等价，显式位便于调试）
    width: f32,      // 目标像素宽（抖动哈希用）
    height: f32,     // 目标像素高
    peak_nits: f32,  // HDR PQ 目标峰值亮度（nit）
    scale_x: f32,    // fast path 内容缩放（content/capacity）；完整路径 1.0
    scale_y: f32,
};
@group(0) @binding(2) var<uniform> u: Uniforms;

// BT.709 线性 → BT.2020 线性（D65）。
const M709_TO_2020: mat3x3<f32> = mat3x3<f32>(
    vec3f(0.627404, 0.069097, 0.016391),
    vec3f(0.329282, 0.919541, 0.211914),
    vec3f(0.043314, 0.011361, 0.771885),
);

fn linear_to_srgb(c: f32) -> f32 {
    // 与 WebRender/GPU sRGB 传递函数一致；负值 clamp 到 0。
    let x = max(c, 0.0);
    if x <= 0.0031308 {
        return x * 12.92;
    }
    return 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

// SMPTE ST 2084 (PQ) EOTF 逆变换：线性亮度 [0,1] → PQ 信号 [0,1]。
fn linear_to_pq(c: f32) -> f32 {
    let m1 = 0.1593017578125;
    let m2 = 78.84375;
    let c1 = 0.8359375;
    let c2 = 18.8515625;
    let c3 = 18.6875;
    let lm = pow(max(c, 0.0), m1);
    return pow((c1 + c2 * lm) / (1.0 + c3 * lm), 1.0 / m2);
}

fn hash21(p: vec2f) -> f32 {
    var q = fract(p * vec2f(123.34, 456.21));
    q += dot(q, q + 45.32);
    return fract(q.x * q.y);
}

@fragment
fn fs_main(in: VSOut) -> @location(0) vec4f {
    let c = textureSample(tex, samp, vec2f(in.uv.x * u.scale_x, in.uv.y * u.scale_y));
    // 预乘 alpha：混合在源缓冲已完成，这里只处理 RGB 编码，alpha 直通。
    var rgb = c.rgb;
    if (u.mode == 0u) {
        // 硬件 sRGB 目标：直通（存储路径自动编码）。
        return vec4f(rgb, c.a);
    }
    if (u.mode == 3u) {
        // HDR PQ：BT.709 → BT.2020 色域矩阵，按峰值亮度归一化后 PQ 编码。
        let bt2020 = M709_TO_2020 * rgb;
        let normalized = clamp(bt2020, vec3f(0.0), vec3f(1.0));
        rgb = vec3f(
            linear_to_pq(normalized.r),
            linear_to_pq(normalized.g),
            linear_to_pq(normalized.b),
        );
        // PQ 信号 10bit 量化抖动。
        let n = hash21(floor(in.pos.xy) + vec2f(0.5, 0.5));
        rgb = clamp(rgb + vec3f((n - 0.5) / 1023.0), vec3f(0.0), vec3f(1.0));
        return vec4f(rgb, c.a);
    }
    // SDR 软件编码：linear→sRGB。
    rgb = vec3f(linear_to_srgb(rgb.r), linear_to_srgb(rgb.g), linear_to_srgb(rgb.b));
    if (u.mode == 2u) {
        // 10bit SDR：叠加 ±0.5/1023 蓝噪声抖动。
        let n = hash21(floor(in.pos.xy) + vec2f(0.5, 0.5));
        rgb = clamp(rgb + vec3f((n - 0.5) / 1023.0), vec3f(0.0), vec3f(1.0));
    }
    return vec4f(rgb, c.a);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_display() {
        assert!(ComposeError::InvalidSize.to_string().contains("尺寸"));
    }

    #[test]
    fn output_mode_for_format_matrix() {
        // 硬件 sRGB 格式：直通（无需 shader 编码）。
        assert_eq!(
            OutputMode::for_format(TextureFormat::Bgra8UnormSrgb, false),
            OutputMode::SrgbHardware
        );
        // 非 sRGB 8bit：软件 linear→sRGB，无抖动。
        assert_eq!(
            OutputMode::for_format(TextureFormat::Bgra8Unorm, false),
            OutputMode::SdrSoftware
        );
        // 10bit SDR：linear→sRGB + 抖动。
        let sdr10 = OutputMode::for_format(TextureFormat::Rgb10a2Unorm, false);
        assert_eq!(sdr10, OutputMode::Sdr10Bit);
        assert!(sdr10.dithers() && !sdr10.is_hdr());
        // 10bit + HDR 请求 → PQ。
        let hdr = OutputMode::for_format(TextureFormat::Rgb10a2Unorm, true);
        assert_eq!(hdr, OutputMode::HdrPq);
        assert!(hdr.is_hdr() && hdr.dithers());
        // 非 10bit 格式即使请求 HDR 也回退到 SDR 档（HDR 只在 10bit 上成立）。
        assert_eq!(
            OutputMode::for_format(TextureFormat::Bgra8Unorm, true),
            OutputMode::SdrSoftware
        );
        // 非法态不可表示：SdrSoftware 不抖动、SrgbHardware 不抖动不 HDR。
        assert!(!OutputMode::SdrSoftware.dithers());
        assert!(!OutputMode::SrgbHardware.dithers());
        assert!(!OutputMode::SrgbHardware.is_hdr());
    }

    #[test]
    fn output_uniform_bytes_are_32_and_mode_first() {
        let u = OutputUniform {
            mode: OutputMode::HdrPq.shader_mode(),
            hdr: 1,
            width: 1920.0,
            height: 1080.0,
            peak_nits: 1000.0,
            scale_x: 1.0,
            scale_y: 1.0,
            pad: 0.0,
        };
        let b = output_uniform_bytes(&u);
        assert_eq!(b.len(), 32);
        // mode 在最前 4 字节（小端）。
        assert_eq!(u32::from_le_bytes([b[0], b[1], b[2], b[3]]), 3);
        assert_eq!(f32::from_le_bytes([b[16], b[17], b[18], b[19]]), 1000.0);
        // pad 占最后 4 字节，与结构布局对齐。
        let with_pad = OutputUniform { pad: 7.0, ..u };
        let b = output_uniform_bytes(&with_pad);
        assert_eq!(f32::from_le_bytes([b[28], b[29], b[30], b[31]]), 7.0);
    }

    #[test]
    fn f16_to_f32_handles_normal_zero_subnormal_inf_nan() {
        // 1.0 = 0x3C00，0.0 = 0x0000，-0.0 = 0x8000。
        assert_eq!(f16_to_f32(0x3C00), 1.0);
        assert_eq!(f16_to_f32(0x0000), 0.0);
        assert!(f16_to_f32(0x8000).is_sign_negative() && f16_to_f32(0x8000) == 0.0);
        // 2.0 = 0x4000，0.5 = 0x3800。
        assert_eq!(f16_to_f32(0x4000), 2.0);
        assert_eq!(f16_to_f32(0x3800), 0.5);
        // 最大 normal（0x7BFF）≈ 65504。
        assert!((f16_to_f32(0x7BFF) - 65504.0).abs() < 1.0);
        // 最小 subnormal（0x0001）= 2^-24。
        assert!((f16_to_f32(0x0001) - 2.0_f32.powi(-24)).abs() < 1e-12);
        // 无穷（0x7C00）与 NaN（0x7E00）。
        assert!(f16_to_f32(0x7C00).is_infinite());
        assert!(f16_to_f32(0xFC00).is_infinite() && f16_to_f32(0xFC00).is_sign_negative());
        assert!(f16_to_f32(0x7E00).is_nan());
    }

    #[test]
    fn decode_rgba16f_to_rgba8_clamps_and_scales() {
        // 四个 half：[0.0, 0.5, 1.0, 2.0] → [0, 128, 255, 255]。
        let mut raw = Vec::new();
        for h in [0x0000u16, 0x3800, 0x3C00, 0x4000] {
            raw.extend_from_slice(&h.to_le_bytes());
        }
        assert_eq!(decode_rgba16f_to_rgba8(&raw), vec![0, 128, 255, 255]);
        // 尾部不完整（非 8 的倍数）被 chunks_exact 丢弃，不 panic。
        let mut short = raw.clone();
        short.extend_from_slice(&[0u8; 3]);
        assert_eq!(decode_rgba16f_to_rgba8(&short), vec![0, 128, 255, 255]);
        assert!(decode_rgba16f_to_rgba8(&[]).is_empty());
    }

    #[test]
    fn decode_linear_rgba16f_to_srgb8_encodes_rgb_and_raw_alpha() {
        // 线性 0.5 → sRGB ≈ 0.735 → 0.735*255 ≈ 188；alpha 不编码。
        let mut raw = Vec::new();
        for h in [0x3800u16, 0x3800, 0x3800, 0x3C00] {
            raw.extend_from_slice(&h.to_le_bytes());
        }
        let out = decode_linear_rgba16f_to_srgb8(&raw);
        let expected = (1.055f32 * 0.5f32.powf(1.0 / 2.4) - 0.055) * 255.0;
        assert!((out[0] as f32 - expected.round()).abs() <= 1.0, "{out:?}");
        assert_eq!(out[3], 255, "alpha 不经 sRGB 编码");
        // 0.0 → 0；1.0 → 255。
        let mut raw = Vec::new();
        for h in [0x0000u16, 0x3800, 0x3C00, 0x0000] {
            raw.extend_from_slice(&h.to_le_bytes());
        }
        let out = decode_linear_rgba16f_to_srgb8(&raw);
        assert_eq!(out[0], 0);
        assert_eq!(out[2], 255);
    }

    #[test]
    fn compose_error_displays_both_variants() {
        assert!(ComposeError::InvalidSize.to_string().contains("尺寸"));
        let backend = ComposeError::Backend("X 失败".to_owned());
        assert!(backend.to_string().contains("X 失败"));
        // Error trait 可转为 Box<dyn Error>。
        let boxed: Box<dyn std::error::Error> = Box::new(backend);
        assert!(boxed.to_string().contains("X 失败"));
    }

    #[test]
    fn output_mode_shader_mode_values_match_wgsl() {
        assert_eq!(OutputMode::SrgbHardware.shader_mode(), 0);
        assert_eq!(OutputMode::SdrSoftware.shader_mode(), 1);
        assert_eq!(OutputMode::Sdr10Bit.shader_mode(), 2);
        assert_eq!(OutputMode::HdrPq.shader_mode(), 3);
    }
}
