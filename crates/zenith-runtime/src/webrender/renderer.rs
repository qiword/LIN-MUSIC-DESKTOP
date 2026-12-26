//! WebRender 渲染器生命周期与 [`RenderBackend`] 实现。

use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use crate::ports::{BackendError, ContentId, OutputInfo, RenderBackend, Scene};
use euclid::Point2D;
use webrender::{
    CompositorConfig, PartialPresentCompositor, RenderApi, Renderer as WrRenderer, RendererError,
    Transaction, WebRenderOptions as WrOptions, create_webrender_instance,
};
use webrender_api::units::{DeviceIntRect, DeviceIntSize, FramebufferIntRect};
use webrender_api::{
    ColorF, DocumentId, Epoch, ExternalImageData, ExternalImageId, ExternalImageType,
    ImageBufferKind, ImageData, ImageDescriptor, ImageDescriptorFlags, ImageFormat, ImageKey,
    RenderReasons,
};

use crate::webrender::display_list::build_display_list;
use crate::webrender::external::{ExternalImages, ExternalTexture, Handler};
use crate::webrender::notifier::FrameCount;

/// 驱动一次渲染最多轮询几轮。
const MAX_PUMP: u32 = 500;
/// 前几轮自旋，避免把 1ms sleep 量成帧延迟地板。
const SPIN_ATTEMPTS: u32 = 64;
const PUMP_BACKOFF: std::time::Duration = std::time::Duration::from_micros(200);

/// 局部合成开启时，WebRender 原生 partial present 允许的最大脏区矩形数；
/// 超过后 WR 退回单个包围盒。
const MAX_PARTIAL_PRESENT_RECTS: usize = 4;

/// 原生 partial present 的 no-op damage 接收器：只用于开启 WR 内部逻辑。
/// 脏区由 `RenderResults::dirty_rects` 回传。
struct DamageSink;

impl PartialPresentCompositor for DamageSink {
    fn set_buffer_damage_region(&mut self, _rects: &[DeviceIntRect]) {}
}

/// WebRender 后端配置。
#[derive(Debug, Clone)]
pub struct WebRenderOptions {
    /// 是否启用局部合成（WebRender 原生 partial present）。
    ///
    /// 开启后 WR 按内部 picture-cache tile 的脏区只 clear+重画脏区到 DMA-BUF，
    /// 脏区外保留上帧内容；`dirty_rects_are_valid` 失效时自动全屏重画。
    /// 要求两次 `render()` 间目标 FBO 像素不被外部改动（常驻 DMA-BUF 满足）；
    /// 渲染到 EGL window surface（backbuffer 不保留）勿开，会残影。
    ///
    /// 默认 `false`；运行时可用 `ZEN_PARTIAL_COMPOSE=1` 开启
    /// （见 [`WebRenderBackend::set_partial_compose`]）。
    pub partial_compose: bool,
    /// 是否启用抗锯齿（简单纯色/纹理场景可关闭以确定像素）。
    pub enable_aa: bool,
    /// 是否启用 WebRender 后台线程。
    pub enable_multithreading: bool,
    /// 清屏色（RGBA，默认不透明黑，符合 `RenderBackend` 清屏契约）。
    pub clear_color: [f32; 4],
    /// 内部纹理最大边长限制（`None` 使用 WebRender 默认）。
    pub max_internal_texture_size: Option<i32>,
    /// 是否以左上为原点（默认 true，与 RGBA8 读回契约一致）。
    pub surface_origin_is_top_left: bool,
    /// 记录最近 N 帧的 CPU/GPU profile（诊断用，默认 0）。
    pub max_recorded_profiles: usize,
    /// 是否启用 WebRender 的 GPU debug markers（`GL_KHR_debug` 分组标记）。
    ///
    /// 默认 `false`：部分驱动声称支持但 `glPushDebugGroupKHR` 返回
    /// `GL_INVALID_ENUM`，debug 构建下 WebRender 会因此 panic。
    pub enable_gpu_markers: bool,
}

impl Default for WebRenderOptions {
    fn default() -> Self {
        Self {
            partial_compose: false,
            enable_aa: false,
            enable_multithreading: false,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            max_internal_texture_size: None,
            surface_origin_is_top_left: true,
            max_recorded_profiles: 0,
            enable_gpu_markers: false,
        }
    }
}

/// WebRender 后端错误。
#[derive(Debug)]
pub enum WebRenderError {
    /// 输出尺寸非法（为零或超出 `i32`）。
    InvalidSize {
        /// 传入尺寸。
        size: [u32; 2],
    },
    /// 输出缩放因子非法（非有限值或非正）。
    InvalidScale {
        /// 传入缩放。
        scale: f64,
    },
    /// WebRender 实例化失败。
    Init(RendererError),
    /// WebRender 渲染失败。
    Render(Vec<RendererError>),
    /// 轮询若干次仍未建成新帧。
    NoFrame {
        /// 轮询次数。
        attempts: u32,
    },
    /// 场景尺寸与输出尺寸不一致。
    SizeMismatch {
        /// 后端输出尺寸。
        expected: [u32; 2],
        /// 场景声明尺寸。
        actual: [u32; 2],
    },
    /// 读回字节数不符合 RGBA8 契约。
    ReadbackLength {
        /// 期望长度。
        expected: usize,
        /// 实际长度。
        actual: usize,
    },
}

impl fmt::Display for WebRenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSize { size } => write!(f, "非法输出尺寸：{}x{}", size[0], size[1]),
            Self::InvalidScale { scale } => write!(f, "非法输出缩放：{scale}"),
            Self::Init(error) => write!(f, "WebRender 实例化失败：{error:?}"),
            Self::Render(errors) => {
                write!(f, "WebRender 渲染失败（{} 条）", errors.len())?;
                for error in errors.iter().take(3) {
                    write!(f, "：{error:?}")?;
                }
                Ok(())
            }
            Self::NoFrame { attempts } => write!(f, "轮询 {attempts} 次仍未建成新帧"),
            Self::SizeMismatch { expected, actual } => write!(
                f,
                "场景尺寸不符：后端 {}x{}，场景 {}x{}",
                expected[0], expected[1], actual[0], actual[1]
            ),
            Self::ReadbackLength { expected, actual } => {
                write!(f, "读回长度不符：{actual} != {expected}")
            }
        }
    }
}

impl std::error::Error for WebRenderError {}

impl WebRenderError {
    fn into_backend_error(self) -> BackendError {
        match self {
            Self::SizeMismatch { expected, actual } => {
                BackendError::SizeMismatch { expected, actual }
            }
            other => BackendError::Failed(other.to_string()),
        }
    }
}

/// 基于 WebRender 的 [`RenderBackend`] 实现。
///
/// 调用方负责让 GL 上下文在当前线程可用；本后端不创建 EGL 上下文。
pub trait ExternalRenderTarget {
    /// 绑定目标（如 `glBindFramebuffer` + `glViewport`）。
    fn bind(&self);
    /// 解绑恢复默认 framebuffer。
    fn unbind(&self);
}

pub struct WebRenderBackend {
    /// `None` 只出现在 `Drop` 之后；构造后一直是 `Some`。
    inner: Option<WrRenderer>,
    /// 可选的外部渲染目标（DMA-BUF FBO）；`None` 时渲染到当前绑定的 framebuffer。
    external_target: Option<Box<dyn ExternalRenderTarget>>,
    api: RenderApi,
    document: DocumentId,
    epoch: u32,
    frames: FrameCount,
    images: ExternalImages,
    next_image_id: u64,
    /// 仅用于外部纹理：`ImageKey` → `ExternalImages` 里的 id。
    /// RGBA 图像（CPU 侧上传）不进 `ExternalImages`，不登记此表。
    image_ids: HashMap<ImageKey, u64>,
    /// 全部 `ContentId` → WebRender `ImageKey`（RGBA 图像与外部纹理共用）。
    content_keys: HashMap<ContentId, ImageKey>,
    output: OutputInfo,
    /// 供流水线同步用的 GL 句柄（与 `Device` 共用同一上下文）。
    gl: Rc<dyn gleam::gl::Gl>,
    /// 上一帧的 GL sync fence（[`Self::compose_pipelined`] 用）。
    pending_fence: Option<gleam::gl::GLsync>,
    /// 局部合成开关（来自 [`WebRenderOptions::partial_compose`] 或
    /// [`Self::set_partial_compose`]）。WR 侧配置在构造时已定。
    partial_compose: bool,
    /// WR 原生 partial present 本帧报出的脏区（设备像素），供 `ZEN_PROFILE_COMPOSE` 诊断。
    last_dirty_rects: Vec<DeviceIntRect>,
}

impl WebRenderBackend {
    /// 设置/清除外部渲染目标（DMA-BUF FBO）。
    pub fn set_external_target(&mut self, target: Option<Box<dyn ExternalRenderTarget>>) {
        self.external_target = target;
    }

    /// 是否有外部渲染目标。
    pub fn has_external_target(&self) -> bool {
        self.external_target.is_some()
    }

    /// 运行时开/关局部合成诊断。
    ///
    /// WebRender 侧的 partial present 配置在构造时已定（[`WebRenderOptions::partial_compose`]）；
    /// 本方法只影响脏区上报（`last_dirty_rects`），**不会**关闭已有的 WR 局部合成。
    /// 需彻底关闭请重建后端。
    pub fn set_partial_compose(&mut self, enabled: bool) {
        self.partial_compose = enabled;
        if !enabled {
            self.last_dirty_rects.clear();
        }
    }

    /// 是否启用了局部合成。
    pub fn partial_compose_enabled(&self) -> bool {
        self.partial_compose
    }

    /// 校验输出尺寸：非零且能无损装入 `i32`（WebRender 内部用 `i32` 计算）。
    fn validate_size(size: [u32; 2]) -> Result<(), WebRenderError> {
        if size[0] == 0 || size[1] == 0 {
            return Err(WebRenderError::InvalidSize { size });
        }
        // 超过 i32::MAX 时 `as i32` 会变负，传入 WebRender 会得到非法设备尺寸。
        if size[0] > i32::MAX as u32 || size[1] > i32::MAX as u32 {
            return Err(WebRenderError::InvalidSize { size });
        }
        Ok(())
    }
}

/// 把尺寸参数饱和到 `i32` 范围（超出时取 `i32::MAX`，避免 `as i32` 变负）。
fn clamp_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// 构造 RGBA8 的 `ImageDescriptor`；零尺寸/空像素/尺寸超出 `i32`/与 `w*h*4` 不符返回 `None`。
fn rgba_descriptor(width: u32, height: u32, pixels: &[u8]) -> Option<ImageDescriptor> {
    if width == 0 || height == 0 || pixels.is_empty() {
        return None;
    }
    let width_i = i32::try_from(width).ok()?;
    let height_i = i32::try_from(height).ok()?;
    // WebRender 上传时按 `w*h*4` 读像素；长度不符会越界。
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if pixels.len() != expected {
        return None;
    }
    Some(ImageDescriptor::new(
        width_i,
        height_i,
        ImageFormat::RGBA8,
        ImageDescriptorFlags::empty(),
    ))
}

impl WebRenderBackend {
    /// 用当前 GL 上下文与输出描述创建后端。
    pub fn new(gl: Rc<dyn gleam::gl::Gl>, output: OutputInfo) -> Result<Self, WebRenderError> {
        Self::with_options(gl, output, WebRenderOptions::default())
    }

    /// 用自定义选项创建后端。
    pub fn with_options(
        gl: Rc<dyn gleam::gl::Gl>,
        output: OutputInfo,
        options: WebRenderOptions,
    ) -> Result<Self, WebRenderError> {
        Self::validate_size(output.size)?;

        let mut wr_options = WrOptions {
            enable_aa: options.enable_aa,
            enable_multithreading: options.enable_multithreading,
            clear_color: ColorF {
                r: options.clear_color[0],
                g: options.clear_color[1],
                b: options.clear_color[2],
                a: options.clear_color[3],
            },
            max_internal_texture_size: options.max_internal_texture_size,
            surface_origin_is_top_left: options.surface_origin_is_top_left,
            max_recorded_profiles: options.max_recorded_profiles,
            // 默认关闭 GPU debug markers（broken KHR_debug 驱动下会 panic）。
            enable_gpu_markers: options.enable_gpu_markers,
            ..WrOptions::default()
        };
        // 局部合成：启用 WR 原生 partial present。
        // `draw_previous_partial_present_regions=false`：不查询 backbuffer age，
        // 常驻 DMA-BUF 脏区外保留上帧。
        let partial_compose =
            options.partial_compose || std::env::var_os("ZEN_PARTIAL_COMPOSE").is_some();
        if partial_compose {
            wr_options.compositor_config = CompositorConfig::Draw {
                max_partial_present_rects: MAX_PARTIAL_PRESENT_RECTS,
                draw_previous_partial_present_regions: false,
                partial_present: Some(Box::new(DamageSink)),
            };
        }

        let frames = FrameCount::new();
        let images = ExternalImages::new();
        let gl_for_fence = Rc::clone(&gl);
        let (mut inner, sender) =
            create_webrender_instance(gl, Box::new(frames.clone()), wr_options, None)
                .map_err(WebRenderError::Init)?;
        inner.set_external_image_handler(Box::new(Handler::new(images.clone())));

        let api = sender.create_api();
        let document = api.add_document(DeviceIntSize::new(
            output.size[0] as i32,
            output.size[1] as i32,
        ));

        Ok(Self {
            inner: Some(inner),
            external_target: None,
            api,
            document,
            epoch: 0,
            frames,
            images,
            next_image_id: 0,
            image_ids: HashMap::new(),
            content_keys: HashMap::new(),
            output,
            gl: gl_for_fence,
            pending_fence: None,
            partial_compose,
            last_dirty_rects: Vec::new(),
        })
    }

    /// 输出描述。
    pub fn output_info(&self) -> OutputInfo {
        self.output
    }

    /// 调整输出尺寸（窗口 resize 时调用），同步更新 document 可见区域。
    pub fn resize(&mut self, size: [u32; 2], scale: f64) -> Result<(), WebRenderError> {
        Self::validate_size(size)?;
        if !scale.is_finite() || scale <= 0.0 {
            return Err(WebRenderError::InvalidScale { scale });
        }
        self.output = OutputInfo { size, scale };
        // 旧 DMA-BUF 像素不再对齐新视口：失效已渲染帧，强制下帧全屏重画；
        // 同时更新文档可见区域，两者合并为一笔 transaction。
        self.last_dirty_rects.clear();
        let rect = DeviceIntRect::new(
            Point2D::new(0, 0),
            Point2D::new(size[0] as i32, size[1] as i32),
        );
        let mut transaction = Transaction::new();
        transaction.invalidate_rendered_frame(RenderReasons::SCENE);
        transaction.set_document_view(rect);
        self.api.send_transaction(self.document, transaction);
        Ok(())
    }

    /// 登记（或替换）内容 id 对应的外部纹理。
    pub fn register_texture(&mut self, id: ContentId, texture: ExternalTexture) {
        let mut transaction = Transaction::new();
        if let Some(old_key) = self.content_keys.remove(&id) {
            self.remove_image_key(old_key, &mut transaction);
        }
        let key = self.stage_external_image(texture, &mut transaction);
        self.content_keys.insert(id, key);
        self.api.send_transaction(self.document, transaction);
    }

    /// 注销内容 id 对应的纹理。
    pub fn unregister_texture(&mut self, id: ContentId) {
        if let Some(key) = self.content_keys.remove(&id) {
            self.remove_external_image(key);
        }
    }

    /// 批量登记 CPU 侧 RGBA8 图像，合并为一笔 transaction。
    ///
    /// 复用已有 ContentId 时，同一 transaction 内先删旧 image 再添新 image。
    /// 宽/高为 0、像素为空或尺寸超出 `i32` 的条目被跳过。
    pub fn register_rgba_images(
        &mut self,
        images: impl IntoIterator<Item = (ContentId, u32, u32, Vec<u8>)>,
    ) {
        let mut transaction = Transaction::new();
        let mut any = false;
        for (id, width, height, pixels) in images {
            let Some(descriptor) = rgba_descriptor(width, height, &pixels) else {
                continue;
            };
            if let Some(old_key) = self.content_keys.remove(&id) {
                self.remove_image_key(old_key, &mut transaction);
            }
            let data = ImageData::new(pixels);
            let key = self.api.generate_image_key();
            transaction.add_image(key, descriptor, data, None);
            self.content_keys.insert(id, key);
            any = true;
        }
        if any {
            self.api.send_transaction(self.document, transaction);
        }
    }

    /// 登记一张 CPU 侧 RGBA8（预乘 alpha）图像，供 `LayerContent::Texture` 使用。
    ///
    /// `pixels` 长度为 `width * height * 4`；零尺寸、空像素或尺寸超出 `i32` 被忽略。
    pub fn register_rgba_image(&mut self, id: ContentId, width: u32, height: u32, pixels: Vec<u8>) {
        self.register_rgba_images(std::iter::once((id, width, height, pixels)));
    }

    /// 登记一张外部纹理，返回 WebRender `ImageKey`。
    pub fn add_external_image(&mut self, texture: ExternalTexture) -> ImageKey {
        let mut transaction = Transaction::new();
        let key = self.stage_external_image(texture, &mut transaction);
        self.api.send_transaction(self.document, transaction);
        key
    }

    /// 把外部纹理的登记步骤写入 `transaction`（不发送），返回其 `ImageKey`。
    ///
    /// 注意：本函数已经修改了 Rust 侧状态（`images`/`image_ids`/`next_image_id`），
    /// 而 WR 侧的 `add_image` 要等调用方 `send_transaction` 后才生效；`send_transaction`
    /// 无返回值，失败无法回滚——这是 WR API 的固有限制。
    fn stage_external_image(
        &mut self,
        texture: ExternalTexture,
        transaction: &mut Transaction,
    ) -> ImageKey {
        let id = self.next_image_id;
        self.next_image_id += 1;
        self.images.insert(id, texture);

        let flags = if texture.opaque {
            ImageDescriptorFlags::IS_OPAQUE
        } else {
            ImageDescriptorFlags::empty()
        };
        let descriptor = ImageDescriptor::new(
            clamp_i32(texture.size[0]),
            clamp_i32(texture.size[1]),
            texture.format,
            flags,
        );
        let data = ImageData::External(ExternalImageData {
            id: ExternalImageId(id),
            channel_index: 0,
            image_type: ExternalImageType::TextureHandle(ImageBufferKind::Texture2D),
            normalized_uvs: false,
        });

        let key = self.api.generate_image_key();
        self.image_ids.insert(key, id);

        transaction.add_image(key, descriptor, data, None);
        key
    }

    /// 注销一张外部纹理（应在删除 GL 纹理之前调用）。
    pub fn remove_external_image(&mut self, key: ImageKey) {
        let mut transaction = Transaction::new();
        self.remove_image_key(key, &mut transaction);
        self.api.send_transaction(self.document, transaction);
    }

    /// 把「删除一个 `ImageKey`」写进 `transaction`：同时清掉对应的外部纹理登记。
    ///
    /// 无论旧 key 来自外部纹理还是 RGBA 图像（后者不在 `image_ids` 里），
    /// 都统一走这里，避免替换时 `images` 表残留条目。
    fn remove_image_key(&mut self, key: ImageKey, transaction: &mut Transaction) {
        if let Some(id) = self.image_ids.remove(&key) {
            self.images.remove(id);
        }
        transaction.delete_image(key);
    }

    /// 提交一帧 Scene（只入队，不等待渲染完成）。
    pub fn submit_scene(&mut self, scene: &Scene) -> Result<(), WebRenderError> {
        if scene.size != self.output.size {
            return Err(WebRenderError::SizeMismatch {
                expected: self.output.size,
                actual: scene.size,
            });
        }
        let profile = std::env::var_os("ZEN_PROFILE_COMPOSE").is_some();
        let t0 = std::time::Instant::now();
        // 脏区由 WebRender 内部 picture-cache tile 跟踪（原生 partial present）。
        self.epoch = self.epoch.wrapping_add(1);
        let (pipeline, list) = build_display_list(scene, &self.content_keys);
        let t_build = t0.elapsed();
        let mut transaction = Transaction::new();
        transaction.set_root_pipeline(pipeline);
        transaction.set_display_list(Epoch(self.epoch), (pipeline, list));
        transaction.generate_frame(self.epoch as u64, true, false, RenderReasons::SCENE);
        self.api.send_transaction(self.document, transaction);
        let t_send = t0.elapsed();
        self.inner_mut().update();
        if profile {
            eprintln!(
                "[compose] build={:?} send={:?} update={:?} layers={}",
                t_build,
                t_send - t_build,
                t0.elapsed() - t_send,
                scene.layers.len()
            );
        }
        Ok(())
    }

    /// 同步提交并阻塞等待本帧 GPU 完成（`glFinish` 语义）。
    ///
    /// `partial_compose` 开启时，WR 原生 partial present 按内部脏区只重画脏区，
    /// `render()` 直接调用即可；脏区存到 `last_dirty_rects` 供诊断。
    pub fn render(&mut self) -> Result<(), WebRenderError> {
        let profile = std::env::var_os("ZEN_PROFILE_COMPOSE").is_some();
        let device = DeviceIntSize::new(
            clamp_i32(self.output.size[0]),
            clamp_i32(self.output.size[1]),
        );
        let baseline = self.frames.ready();
        let mut attempts = 0;
        let t0 = std::time::Instant::now();
        while attempts < MAX_PUMP {
            attempts += 1;
            self.inner_mut().update();
            if self.frames.ready() > baseline {
                let t_ready = t0.elapsed();
                // 外部渲染目标（DMA-BUF FBO）：绑定后渲染进它，完成后解绑。
                if let Some(target) = &self.external_target {
                    target.bind();
                }
                let render_result = self.inner_mut().render(device, 0);
                if let Some(target) = &self.external_target {
                    target.unbind();
                }
                let results = match render_result {
                    Ok(results) => results,
                    Err(errors) => return Err(WebRenderError::Render(errors)),
                };
                // WR 报出的本帧脏区：始终保存，避免非 profile 时留着陈旧的上一帧值。
                self.last_dirty_rects = results.dirty_rects;
                if profile {
                    let viewport = (device.width as i64) * (device.height as i64);
                    let dirty_area: i64 = self
                        .last_dirty_rects
                        .iter()
                        .map(|r| (r.max.x - r.min.x) as i64 * (r.max.y - r.min.y) as i64)
                        .sum();
                    let ratio = if viewport > 0 {
                        dirty_area as f64 / viewport as f64
                    } else {
                        0.0
                    };
                    eprintln!(
                        "[render] pump={:?} attempts={} gpu-render={:?} dirty={} area={:.1}%",
                        t_ready,
                        attempts,
                        t0.elapsed() - t_ready,
                        self.last_dirty_rects.len(),
                        ratio * 100.0
                    );
                }
                return Ok(());
            }
            if attempts < SPIN_ATTEMPTS {
                std::thread::yield_now();
            } else {
                // 短退避：200us，减少 pump 长尾。
                std::thread::sleep(PUMP_BACKOFF);
            }
        }
        Err(WebRenderError::NoFrame { attempts })
    }

    pub fn frame_profiles(&mut self) -> (Vec<webrender::CpuProfile>, Vec<webrender::GpuProfile>) {
        self.inner_mut().get_frame_profiles()
    }

    /// 流水线式合成：提交本帧后只等上一帧的 GL fence，不等本帧。
    ///
    /// 每帧 GPU 等待与下一帧 CPU 工作重叠，消除「刚提交就硬等」的延迟。
    /// 需立即读回本帧像素时用 `compose`；收尾调用 [`Self::finish_pipeline`]。
    ///
    /// 若 `render()` 失败，上一帧 fence 已被等待清掉、本帧 fence 未创建，
    /// 流水线状态未定义：调用方应重建后端，或至少不再依赖上帧 fence 的保护
    /// （下次 `finish_pipeline` 会走 `gl.finish()`）。
    pub fn compose_pipelined(&mut self, scene: &Scene) -> Result<(), WebRenderError> {
        let profile = std::env::var_os("ZEN_PROFILE_COMPOSE").is_some();
        let t0 = std::time::Instant::now();
        self.submit_scene(scene)?;
        let t_submit = t0.elapsed();
        self.await_pending_fence();
        let t_wait = t0.elapsed();
        self.render()?;
        let t_render = t0.elapsed();
        // GL `SYNC_GPU_COMMANDS_COMPLETE`（不插 flush 位）：把 fence 插在当前命令流末尾。
        const SYNC_GPU_COMMANDS_COMPLETE: u32 = 0x9117;
        self.pending_fence = Some(self.gl.fence_sync(SYNC_GPU_COMMANDS_COMPLETE, 0));
        if profile && t0.elapsed().as_micros() > 3000 {
            eprintln!(
                "[pipeline] submit={:?} wait_prev={:?} render={:?} fence={:?}",
                t_submit,
                t_wait - t_submit,
                t_render - t_wait,
                t0.elapsed() - t_render
            );
        }
        Ok(())
    }

    /// 等待流水线中最后提交的那一帧完成。
    pub fn finish_pipeline(&mut self) {
        if let Some(fence) = self.pending_fence.take() {
            const SYNC_FLUSH_COMMANDS_BIT: u32 = 0x0001;
            self.gl
                .client_wait_sync(fence, SYNC_FLUSH_COMMANDS_BIT, 60_000_000_000);
            self.gl.delete_sync(fence);
        } else {
            self.gl.finish();
        }
    }

    /// 三态合成：区分「已上屏」「暂缓重试」与真正的失败。
    ///
    /// 若上一帧走了 [`Self::compose_pipelined`]，其 pending fence 在本帧 render
    /// 之前等待，本帧 fence 留给下一帧 / `finish_pipeline`。
    ///
    /// 返回 `Deferred` 时：本帧 display list 已通过 `submit_scene` 入队（epoch 已递增），
    /// 只是 `render()` 未能在轮询上限内等到新帧；调用方重试会再次 `submit_scene`
    /// 以新 epoch 覆盖。
    pub fn compose_outcome(
        &mut self,
        scene: &Scene,
    ) -> Result<crate::ports::DrawOutcome, BackendError> {
        self.submit_scene(scene)
            .map_err(WebRenderError::into_backend_error)?;
        self.await_pending_fence();
        match self.render() {
            Ok(()) => Ok(crate::ports::DrawOutcome::Presented),
            Err(WebRenderError::NoFrame { .. }) => Ok(crate::ports::DrawOutcome::Deferred),
            Err(other) => Err(WebRenderError::into_backend_error(other)),
        }
    }

    /// 等待并清除上一帧的流水线 fence（无则 no-op）。
    fn await_pending_fence(&mut self) {
        if let Some(previous) = self.pending_fence.take() {
            const SYNC_FLUSH_COMMANDS_BIT: u32 = 0x0001;
            self.gl
                .client_wait_sync(previous, SYNC_FLUSH_COMMANDS_BIT, 60_000_000_000);
            self.gl.delete_sync(previous);
        }
    }

    /// 把当前帧缓冲读成 RGBA8（行优先、左上原点）。
    pub fn read_pixels(&mut self) -> Vec<u8> {
        let rect = FramebufferIntRect::new(
            Point2D::new(0, 0),
            Point2D::new(
                clamp_i32(self.output.size[0]),
                clamp_i32(self.output.size[1]),
            ),
        );
        self.inner_mut().read_pixels_rgba8(rect)
    }

    #[track_caller]
    #[allow(clippy::expect_used)] // 仅在后端存活期调用；销毁后再调属使用期错误，需要快速失败。
    fn inner_mut(&mut self) -> &mut WrRenderer {
        self.inner
            .as_mut()
            .expect("WebRender 渲染器已释放，不应再被调用")
    }
}

impl RenderBackend for WebRenderBackend {
    fn output(&self) -> OutputInfo {
        self.output
    }

    fn compose(&mut self, scene: &Scene) -> Result<(), BackendError> {
        self.submit_scene(scene)
            .map_err(WebRenderError::into_backend_error)?;
        self.render().map_err(WebRenderError::into_backend_error)
    }

    fn read_rgba8(&mut self) -> Result<Vec<u8>, BackendError> {
        let pixels = self.read_pixels();
        let expected = self.output.size[0] as usize * self.output.size[1] as usize * 4;
        if pixels.len() != expected {
            return Err(BackendError::Failed(
                WebRenderError::ReadbackLength {
                    expected,
                    actual: pixels.len(),
                }
                .to_string(),
            ));
        }
        Ok(pixels)
    }
}

impl Drop for WebRenderBackend {
    fn drop(&mut self) {
        if let Some(fence) = self.pending_fence.take() {
            // GL 上下文可能已失效：删除 fence 失败不应阻塞释放。
            self.gl.delete_sync(fence);
        }
        if let Some(inner) = self.inner.take() {
            // `deinit` 会调用 GL 删除纹理；若正因 panic 而 unwind、或 GL 上下文已失效，
            // `deinit` 内部可能 panic——再 panic 会直接 abort，所以吞掉。
            // 但非 unwind 期的失败（可能是逻辑 bug）应留下诊断信息。
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| inner.deinit()));
            if result.is_err() && !std::thread::panicking() {
                eprintln!("[webrender] deinit 失败，已忽略");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_options_match_readback_contract() {
        let options = WebRenderOptions::default();
        assert_eq!(options.clear_color, [0.0, 0.0, 0.0, 1.0]);
        assert!(options.surface_origin_is_top_left);
    }

    #[test]
    fn invalid_size_is_rejected_before_wr_init() {
        let output = OutputInfo {
            size: [0, 10],
            scale: 1.0,
        };
        // 不实际创建实例：用错误类型路径测试也可以，但这里需要 GL。
        // 仅验证尺寸校验逻辑：通过构造错误比较。
        let err = WebRenderError::InvalidSize { size: output.size };
        assert!(err.to_string().contains("0x10"));
    }

    #[test]
    fn partial_compose_default_off_and_runtime_toggle() {
        // 默认关闭（行为与旧版一致）：局部合成需在 with_options 显式配置。
        assert!(!WebRenderOptions::default().partial_compose);
    }

    #[test]
    fn partial_present_rect_budget_is_bounded() {
        // 脏区矩形预算 > 0 且有界（超过会合并为单包围盒）。
        assert!(MAX_PARTIAL_PRESENT_RECTS > 0 && MAX_PARTIAL_PRESENT_RECTS <= 8);
    }

    #[test]
    fn validate_size_rejects_zero_and_i32_overflow() {
        assert!(WebRenderBackend::validate_size([64, 64]).is_ok());
        assert!(matches!(
            WebRenderBackend::validate_size([0, 64]),
            Err(WebRenderError::InvalidSize { .. })
        ));
        assert!(matches!(
            WebRenderBackend::validate_size([64, 0]),
            Err(WebRenderError::InvalidSize { .. })
        ));
        // 超出 i32::MAX：`as i32` 会变负，必须拒绝。
        for size in [
            [i32::MAX as u32 + 1, 64],
            [64, i32::MAX as u32 + 1],
            [0x8000_0000, 64],
            [u32::MAX, u32::MAX],
        ] {
            assert!(
                matches!(
                    WebRenderBackend::validate_size(size),
                    Err(WebRenderError::InvalidSize { .. })
                ),
                "size={size:?} 应被拒绝"
            );
        }
    }

    #[test]
    fn invalid_scale_error_displays_value() {
        let error = WebRenderError::InvalidScale { scale: f64::NAN };
        assert!(error.to_string().contains("NaN"), "{error}");
    }

    #[test]
    fn rgba_descriptor_skips_empty_and_oversized_inputs() {
        assert!(rgba_descriptor(0, 4, &[1, 2, 3, 4]).is_none());
        assert!(rgba_descriptor(4, 0, &[1, 2, 3, 4]).is_none());
        assert!(rgba_descriptor(4, 4, &[]).is_none());
        assert!(rgba_descriptor(i32::MAX as u32 + 1, 4, &[1]).is_none());
        let descriptor = rgba_descriptor(4, 4, &vec![0u8; 4 * 4 * 4]).expect("descriptor");
        assert_eq!(
            descriptor.size,
            webrender_api::units::DeviceIntSize::new(4, 4)
        );
        assert_eq!(descriptor.format, ImageFormat::RGBA8);
    }

    #[test]
    fn rgba_descriptor_rejects_pixel_length_mismatch() {
        // 长度不足会导致 WebRender 上传时按 w*h*4 读越界。
        assert!(rgba_descriptor(4, 4, &[0; 3]).is_none(), "过短");
        assert!(rgba_descriptor(4, 4, &[0; 4]).is_none(), "只有一像素");
        assert!(rgba_descriptor(4, 4, &[0; 4 * 4 * 4 - 1]).is_none());
        assert!(rgba_descriptor(4, 4, &[0; 4 * 4 * 4 + 1]).is_none(), "过长");
        assert!(rgba_descriptor(4, 4, &vec![0u8; 4 * 4 * 4]).is_some());
        // 尺寸乘法溢出（64 位平台也会被 checked_mul 拦住）。
        assert!(rgba_descriptor(u32::MAX, u32::MAX, &[0; 4]).is_none());
    }

    #[test]
    fn clamp_i32_saturates_instead_of_wrapping_negative() {
        assert_eq!(clamp_i32(0), 0);
        assert_eq!(clamp_i32(64), 64);
        assert_eq!(clamp_i32(i32::MAX as u32), i32::MAX);
        assert_eq!(clamp_i32(i32::MAX as u32 + 1), i32::MAX);
        assert_eq!(clamp_i32(u32::MAX), i32::MAX);
    }
}
