//! 10bit 渲染管线：WebRender 8bit → DMA-BUF → wgpu 10bit → surface。
//!
//! `TenBitGl::new(gl, window, w, h)` → `.external_target()`（交给 WebRender）→
//! `.present_frame()`；`.resize(w, h)` 需重新 `set_external_target`。
//! WebRender 在同一 GL 上下文渲染到 DMA-BUF FBO，wgpu 负责向 wl_surface present。

#![allow(dead_code)]

use std::rc::Rc;
use std::sync::Arc;

use winit::window::Window;
use zenith_runtime::wgpu_compose::{
    decode_linear_rgba16f_to_srgb8, ComposeError, DmaBufSlice, GbmAllocator, GlDmaBufTarget,
    WgpuCompositor, WgpuPresenter,
};

/// 10bit 渲染器（宿主侧装配：复用宿主 GL 上下文 + DMA-BUF 目标 + wgpu 10bit 呈现）。
pub struct TenBitGl {
    /// 宿主 GL 函数表（context 由宿主保持 current；此处只 clone 用于建 FBO/EGLImage）。
    gl: Rc<dyn gleam::gl::Gl>,
    gbm: GbmAllocator,
    slice: DmaBufSlice,
    target: Rc<GlDmaBufTarget>,
    compositor: WgpuCompositor,
    presenter: WgpuPresenter,
    size: (u32, u32),
    /// GBM BO / 导入纹理的实际分配容量（按 64px 向上取整）。
    /// 缩放时只要新尺寸不超出该容量，就不重建 BO/FBO/导入句柄，只改内容尺寸与视口。
    capacity: (u32, u32),
    /// 单层 Fast Path：本帧只有 WebRender 不透明单层、无 wgpu 叠加/HDR/毛玻璃时，
    /// 走 `imported→swapchain` 一步 blit，跳过 fp16 离屏那一遍。由宿主按帧设置。
    single_layer: bool,
    /// `ZEN_10BIT_DUMP` 只在首帧写一次 PNG（读回会阻塞）。
    dumped: bool,
    /// 首次 present 的时间戳，用于 `ZEN_10BIT_DUMP_DELAY_MS` 延迟截图（等异步前端 mount）。
    started_at: Option<std::time::Instant>,
    /// 当前 GBM BO 是否至少成功 present 过一帧（供缩放期 `replay_present` 安全重放）。
    presented: bool,
    /// 是否有一帧「旧尺寸内容」可被拉伸重放（最大化/还原时容量桶换了新 BO，
    /// 但旧导入帧仍在，可先按新尺寸拉伸上屏，再等新内容替换）。
    stale_replay: bool,
    /// 旧导入帧对应的**内容尺寸**（换 BO 前的 `self.size`）。
    /// `present_fast` 的 content 参数必须是「源 BO 里实际有内容的区域尺寸」——
    /// 旧内容尺寸，而不是新窗口尺寸；否则 `scale = content/capacity` 会超过 1，
    /// 采样越界（最大化时旧 1280×800 被新 1920×1032 除 → 采样露退→ 画面割裂）。
    stale_content_size: (u32, u32),
}

/// 将尺寸向上取整到 `STEP` 的倍数（至少一个 STEP），用于 GBM BO over-allocation。
/// 256（原 64）：换 BO 会分配 DMA-BUF + 建 EGLImage/FBO + `drain_sync_waiters()`
/// 强制同步（一次性地卡一下）。桶大一点，拖动缩放 90% 过程不换 BO，不卡。
const RESIZE_ALIGN: u32 = 256;
fn align_up(v: u32) -> u32 {
    v.max(1).div_ceil(RESIZE_ALIGN) * RESIZE_ALIGN
}

/// 首次读环境变量后缓存：`present_frame` 每帧调一次，避免每帧 `var_os` 扫 environ。
fn sync_gl_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("ZEN_SYNC_GL").is_some())
}

/// `ZEN_10BIT_DUMP` 的 PNG 路径（未设/空串则 `None`），只读一次。
fn dump_path_once() -> Option<&'static str> {
    static PATH: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        std::env::var("ZEN_10BIT_DUMP")
            .ok()
            .filter(|p| !p.is_empty())
    })
    .as_deref()
}

/// `ZEN_10BIT_DUMP_DELAY_MS` 的延迟（毫秒，默认 0），只读一次。
fn dump_delay_ms() -> u128 {
    static DELAY: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
    *DELAY.get_or_init(|| {
        std::env::var("ZEN_10BIT_DUMP_DELAY_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    })
}

impl TenBitGl {
    /// 创建 10bit 渲染器：复用宿主 `gl`（须已 current）+ GBM DMA-BUF + 10bit wgpu surface。
    ///
    /// 失败（无 libgbm / 无 Vulkan / 不支持 `Rgb10a2Unorm` 等）时返回 `Err`，
    /// 调用方应回退到普通 8bit GL 直出路径。
    pub fn new(
        gl: Rc<dyn gleam::gl::Gl>,
        window: Arc<Window>,
        phys_w: u32,
        phys_h: u32,
    ) -> Result<Self, String> {
        Self::new_with_transparent(gl, window, phys_w, phys_h, false)
    }

    /// 同 [`Self::new`]，`transparent` 为真时创建支持透明合成的呈现表面
    ///（透明模式优先 8bit surface + 透明 alpha 合成模式）。
    pub fn new_with_transparent(
        gl: Rc<dyn gleam::gl::Gl>,
        window: Arc<Window>,
        phys_w: u32,
        phys_h: u32,
        transparent: bool,
    ) -> Result<Self, String> {
        let w = phys_w.max(1);
        let h = phys_h.max(1);
        let cap_w = align_up(w);
        let cap_h = align_up(h);

        // GBM DMA-BUF 8bit 渲染目标（用宿主当前 EGL context 建 EGLImage）。
        // 按 64px 向上取整分配容量：缩放未超出容量时不重建 BO/FBO/导入句柄。
        let gbm = GbmAllocator::open_default()?;
        let slice = gbm.allocate(cap_w, cap_h)?;
        let target = Rc::new(GlDmaBufTarget::new(gl.clone(), &slice)?);

        // wgpu device（VULKAN_EXTERNAL_MEMORY_DMA_BUF）+ surface 呈现器。
        let compositor = WgpuCompositor::new().map_err(|e| e.to_string())?;
        let presenter = WgpuPresenter::new_with_transparent(&compositor, window, w, h, transparent)
            .map_err(|e| e.to_string())?;

        Ok(Self {
            gl,
            gbm,
            slice,
            target,
            compositor,
            presenter,
            size: (w, h),
            capacity: (cap_w, cap_h),
            single_layer: true,
            dumped: false,
            started_at: None,
            presented: false,
            stale_replay: false,
            stale_content_size: (w, h),
        })
    }

    /// WebRender 用的 GL 函数表（宿主上下文）。
    pub fn gl(&self) -> Rc<dyn gleam::gl::Gl> {
        Rc::clone(&self.gl)
    }

    /// 外部渲染目标，交给 `WebRenderBackend::set_external_target(Some(Box::new(...)))`。
    pub fn external_target(&self) -> Rc<GlDmaBufTarget> {
        Rc::clone(&self.target)
    }

    /// **在创建 WebRender 后端之前**调用：把当前 GL 的 DRAW/READ_FRAMEBUFFER
    /// 持久绑到本 DMA-BUF FBO，使 WebRender 初始化时把它记录为 `default_draw_fbo`。
    ///
    /// 这是 10bit 渲染目标生效的关键：WebRender 每帧 `reset_framebuffer` 会强制绑回
    /// `default_draw_fbo`，所以只能在 backend 构造前定下目标，不能靠每帧 bind/unbind。
    pub fn make_current(&self) {
        self.target.bind_persistent();
    }

    /// surface 是否确为真 10bit（`Rgb10a2Unorm`）。
    pub fn is_10bit(&self) -> bool {
        self.presenter.is_10bit()
    }

    /// 当前 surface 格式名。
    pub fn surface_format(&self) -> String {
        format!("{:?}", self.presenter.format())
    }

    /// 当前 DMA-BUF 尺寸。
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// 缩放期重放 present：把**当前 DMA-BUF 内容**（上一帧已渲染结果）重新
    /// 合成并提交到交换链，不跑 WebRender、不重排场景。
    ///
    /// 用途 1：拖动缩放时 swapchain acquire 阻塞 40-50ms 才是卡顿主因；节流
    /// 边界到了但内容尺寸又变了时，用旧内容按新尺寸拉伸重放，比整帧重渲
    /// 便宜得多（省 WebRender render + 全量 DL），停手后由全质量帧覆盖。
    /// 用途 2：最大化/还原这类一次性 resize，容量桶换了新 BO（新 BO 尚无内容），
    /// 旧 BO 的导入帧仍保留（见 `resize`），可先按新尺寸拉伸上屏，让窗口立刻
    /// 「变大/变小」，下一帧再用全质量新内容覆盖——把窗口尺寸变化与内容重排解耦。
    ///
    /// 前置：`imported` 缓存里有一帧内容（`stale_replay` 或 `presented`），
    /// 否则返回 Err（调用方回退正常路径）。
    pub fn replay_present(&mut self) -> Result<(), ComposeError> {
        if !self.presented && !self.stale_replay {
            return Err(ComposeError::Backend(
                "当前 DMA-BUF 尚无已提交帧，无法重放".to_owned(),
            ));
        }
        // 采样源是**旧**导入帧（旧 BO）：present_fast 的 content 参数必须是它的
        // 内容尺寸（而非新 `self.size`），否则 `scale = content/capacity` 会 >1，
        // 采样越界 → 画面割裂。缩放拖动时 capacity 未变，旧内容尺寸就是
        // 当前内容尺寸，此值也自然吻合。
        let (w, h) = self.stale_content_size;
        // 注意：不调 ensure_imported(&self.slice)——新 BO 尚无内容，导入会替换掉
        // 旧的、可拉伸的那一帧。
        self.presenter.present_fast(&self.compositor, w, h)
    }

    /// 设置本帧是否「只有 WebRender 不透明单层」（无 wgpu 叠加/HDR/毛玻璃）。
    /// 为 true 时 `present_frame` 走单层 Fast Path（一步 blit）；默认 true。
    pub fn set_single_layer(&mut self, single: bool) {
        self.single_layer = single;
    }

    /// WebRender 已渲染到 DMA-BUF 之后：同步 → 导入 → 10bit 合成 → present。
    ///
    /// 返回错误时可记录并继续下一帧（不致命）。
    /// 若设了 `ZEN_10BIT_DUMP`，会把本帧 10bit 结果解码为 8bit RGBA 写 PNG（验证用）。
    pub fn present_frame(&mut self) -> Result<(), ComposeError> {
        if self.started_at.is_none() {
            self.started_at = Some(std::time::Instant::now());
        }
        let (w, h) = self.size;
        // 先清一次残留 GL error（上一帧 GL/wgpu 操作可能遗留），避免本帧 WebRender 误报。
        self.target.clear_gl_errors();
        // 防御性重申 DMA-BUF FBO 为当前 draw framebuffer（正常已在 backend 创建前
        // 经 `make_current()` 持久绑定；若被外部代码改绑回 FBO 0，这里恢复，避免
        // WebRender 本帧渲染到窗口表面而非 DMA-BUF）。对下一帧的 WebRender render
        // 无副作用（其内部 reset_framebuffer 会再绑回记录的 default_draw_fbo）。
        self.target.bind_persistent();
        // 1) GL fence 显式同步（驱动不支持 eglDupNativeFenceFDANDROID 时返回 None）。
        // 默认异步：提交队列等待后立即返回，不阻 CPU；上一帧的收尾在下一帧
        // 的同步点（drain）里 join，与本帧 CPU 工作重叠。`ZEN_SYNC_GL=1`
        // 强制同步版（对比/规避用）。
        if sync_gl_enabled() {
            if let Some(fd) = self.target.export_sync_fd() {
                self.compositor.wait_for_gl_sync(fd)?;
            } else {
                self.target.finish();
            }
        } else if let Some(fd) = self.target.export_sync_fd() {
            self.compositor.wait_for_gl_sync_async(fd)?;
        } else {
            self.target.finish();
        }
        // 2) 导入 DMA-BUF（8bit sRGB）→ 合成 → present 到 10bit surface。
        // ensure_imported：同一块 GBM BO 复用期间不重建 VkImage/view/bind group（A）。
        self.compositor.ensure_imported(&self.slice)?;
        // 单层 Fast Path：只有 WebRender 不透明单层、非 HDR 时，一步 imported→swapchain，
        // 跳过 fp16 离屏那一遍 blit（4K 下省一整屏写入）。首帧若要 dump（读回需要
        // 中间纹理）则走完整路径，dump 完成后启用 fast path。
        // 延迟 dump：lx-music 等前端异步 boot/mount，首帧可能是加载态。
        // ZEN_10BIT_DUMP_DELAY_MS=毫秒 时，等到经过该时长再 readback（默认 0=首帧）。
        let delay_ms: u128 = dump_delay_ms();
        let elapsed = self
            .started_at
            .map(|t| t.elapsed().as_millis())
            .unwrap_or(0);
        let delay_reached = elapsed >= delay_ms;
        let dump_pending = !self.dumped && delay_reached && dump_path_once().is_some();
        let use_fast = self.single_layer && !self.presenter.output_mode().is_hdr() && !dump_pending;
        if use_fast {
            let result = self.presenter.present_fast(&self.compositor, w, h);
            if result.is_ok() {
                self.presented = true;
                self.stale_replay = false;
                self.stale_content_size = (w, h);
            }
            return result;
        }
        let ten_bit = self.compositor.compose_10bit(w, h)?;
        // 验证：可选把 10bit 结果解码写 PNG（读回会阻塞一次，仅首帧诊断用）。
        if !self.dumped {
            if let Some(path) = dump_path_once() {
                self.dumped = true;
                let raw = match self.compositor.readback_10bit(&ten_bit, w, h) {
                    Ok(raw) => raw,
                    Err(error) => {
                        eprintln!("[lx-surface] 10bit 截图读回失败：{error}");
                        Vec::new()
                    }
                };
                // 离屏缓冲现为线性 `Rgba16Float`（readback 每像素 8 字节）；
                // 诊断 PNG 做 linear→sRGB 编码，与屏幕观感一致。
                let rgba = decode_linear_rgba16f_to_srgb8(&raw);
                if let Err(error) =
                    crate::zenith_surface::headless::write_png(std::path::Path::new(&path), w, h, &rgba)
                {
                    eprintln!("[lx-surface] 10bit 截图写入失败：{error}");
                } else {
                    eprintln!("[lx-surface] 10bit 截图已写入 {path}");
                }
                // readback 的 device.poll(Wait) 可能与 GL context 交互产生残留 error，清掉。
                self.target.clear_gl_errors();
            }
        }
        let result = self.presenter.present(&self.compositor, &ten_bit);
        if result.is_ok() {
            self.presented = true;
            self.stale_replay = false;
            self.stale_content_size = (w, h);
        }
        result
    }

    /// 调整尺寸：重建 GBM DMA-BUF + 外部目标 + surface 配置。
    ///
    /// 返回 `Ok(true)` 表示真的换了新 BO / 新 `GlDmaBufTarget`（调用方需重新
    /// `make_current()` + `backend.set_external_target(...)`）；`Ok(false)` 表示只是
    /// 容量桶内改内容尺寸 + 交换链，FBO/target 未变（无需重绑，省一次外部目标
    /// 重建与 WebRender 失效）。
    pub fn resize(&mut self, phys_w: u32, phys_h: u32) -> Result<bool, String> {
        let w = phys_w.max(1);
        let h = phys_h.max(1);
        if self.size == (w, h) {
            return Ok(false);
        }
        // 新内容尺寸的 64px 容量桶。
        let cap_w = align_up(w);
        let cap_h = align_up(h);
        // 容量桶未变（新尺寸仍装得进当前 BO）→ **不重建** GBM BO / FBO / 导入句柄，
        // 只更新内容尺寸 + 交换链。这是 #3 消除拖拽缩放逐像素重建的核心。
        let mut reallocated = false;
        if (cap_w, cap_h) != self.capacity {
            let gl_fn = Rc::clone(&self.gl);
            let slice = self.gbm.allocate(cap_w, cap_h)?;
            let target = Rc::new(GlDmaBufTarget::new(gl_fn, &slice)?);
            // 记录旧导入帧的内容尺寸（换 BO 前的 self.size），供 stale 重放时
            // 作 `content/capacity` 缩放基准。
            self.stale_content_size = self.size;
            // 正确交接顺序：先 detach 旧 FBO → 删除旧 target → 绑新 FBO。
            // 若先 bind 新 FBO 再 drop 旧 target，旧 target 的 Drop 会发现自己已不是当前
            // 绑定而**直接删除当前绑定的新 FBO**，使默认 framebuffer 不完整，下一帧
            // framebuffer_texture_2d 报 GL_INVALID_OPERATION (0x500)。故必须先解绑再删。
            self.target.detach();
            // 注意：**不** invalidate_imported。旧 BO 的导入帧保留下来，供最大化/还原
            // 时在新尺寸交换链上拉伸重放一次（replay_present）；下一次完整
            // present_frame 里 ensure_imported(&self.slice) 会因 BO 身份不同而
            // 自动替换成新 BO 的导入帧。旧导入纹理持自己的 dup fd，旧 slice 释放
            // 不会让它失效。
            //
            // 但旧 BO 即将释放，仍需等异步 GL→Vulkan 同步收尾完成（drain_sync_waiters
            // 是 invalidate_imported 安全前提的实质部分）。
            self.compositor.drain_sync_waiters();
            self.slice = slice;
            self.target = target; // 此处触发旧 GlDmaBufTarget::Drop（当前已绑 FBO 0，安全删除）
            self.target.bind_persistent();
            self.capacity = (cap_w, cap_h);
            // 新 BO 尚无已渲染帧：正常完整帧不能跳过渲染直接重放，但旧导入帧可
            // 供一次「拉伸占位」重放（stale_replay）。
            self.presented = false;
            self.stale_replay = true;
            reallocated = true;
        }
        self.size = (w, h);
        // 交换链始终跟实际内容尺寸（present 目标 = 窗口大小，非容量）。
        self.presenter.resize(self.compositor.device(), w, h);
        Ok(reallocated)
    }
}
