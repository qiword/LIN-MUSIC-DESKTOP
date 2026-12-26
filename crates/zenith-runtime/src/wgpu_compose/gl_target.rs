//! 第 1 步：让 WebRender 渲染到 DMA-BUF（EGLImage → GL 纹理 → FBO）。
//!
//! 数据流：
//! ```text
//! GBM BO (DMA-BUF fd) → eglCreateImageKHR(EGL_LINUX_DMA_BUF_EXT)
//!   → glEGLImageTargetTexture2DOES → GL 纹理 → FBO 颜色附件
//!   → WebRender render() 渲染到该 FBO
//!   → glFenceSync → eglDupNativeFenceFDANDROID → sync_file fd（第 2 步用）
//! ```
//!
//! 只在 GL 上下文 current 时使用；`bind()` 前当前 context 必须与创建时一致。

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::os::fd::{FromRawFd, OwnedFd};
use std::rc::Rc;

use khronos_egl as egl;

use crate::wgpu_compose::dmabuf::DmaBufSlice;

// EGL_LINUX_DMA_BUF_EXT 扩展常量。
const EGL_LINUX_DMA_BUF_EXT: egl::Enum = 0x3270;
const EGL_LINUX_DRM_FOURCC_EXT: egl::Attrib = 0x3271;
const EGL_DMA_BUF_PLANE0_FD_EXT: egl::Attrib = 0x3272;
const EGL_DMA_BUF_PLANE0_OFFSET_EXT: egl::Attrib = 0x3273;
const EGL_DMA_BUF_PLANE0_PITCH_EXT: egl::Attrib = 0x3274;
const EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT: egl::Attrib = 0x3443;
const EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT: egl::Attrib = 0x3444;
const EGL_IMAGE_PRESERVED_KHR: egl::Attrib = 0x30D2;

// GL fence 常量
const SYNC_GPU_COMMANDS_COMPLETE: u32 = 0x84F7;

/// 排空 GL 错误队列。
///
/// 正常驱动每次 `get_error` 消费一个错误位；限定上界防异常驱动
/// 永远返回非 `NO_ERROR` 导致死循环。
fn drain_gl_errors(gl: &dyn gleam::gl::Gl) {
    for _ in 0..64 {
        if gl.get_error() == gleam::gl::NO_ERROR {
            return;
        }
    }
    // 超过上界仍未排空：异常驱动，留下诊断。
    eprintln!("[gl_target] GL 错误队列超过 64 个，未排空");
}

/// eglDupNativeFenceFDANDROID 函数指针类型（raw 指针保证 FFI 安全）。
type DupNativeFenceFn = unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32;

/// WebRender 的 DMA-BUF 渲染目标。
///
/// `egl` 持有 libEGL 的 dlopen 句柄；每个 target 各自加载（dlopen 引用计数
/// 保证多次 dlopen/dlclose 安全）。
pub struct GlDmaBufTarget {
    egl: egl::DynamicInstance<egl::EGL1_5>,
    display: egl::Display,
    image: egl::Image,
    texture: u32,
    fbo: u32,
    /// 绑定 FBO 前的 draw framebuffer（用于 unbind 恢复）。
    previous_fbo: std::cell::Cell<u32>,
    gl: Rc<dyn gleam::gl::Gl>,
    width: u32,
    height: u32,
    dup_fence: Option<DupNativeFenceFn>,
}

impl GlDmaBufTarget {
    /// 用当前 GL context 的 EGLDisplay 与一张 GBM DMA-BUF 创建 FBO 目标。
    pub fn new(gl: Rc<dyn gleam::gl::Gl>, slice: &DmaBufSlice) -> Result<Self, String> {
        let egl = unsafe { egl::DynamicInstance::<egl::EGL1_5>::load_required() }
            .map_err(|e| format!("加载 libEGL 失败：{e:?}"))?;
        let display = egl
            .get_current_display()
            .ok_or_else(|| "当前线程没有 EGLDisplay".to_owned())?;
        // DMA-BUF import 用 EGL_NO_CONTEXT。
        let context = unsafe { egl::Context::from_ptr(egl::NO_CONTEXT) };

        let fd = slice
            .dup_fd()
            .map_err(|e| format!("dup dmabuf fd 失败：{e}"))?;
        let fd_raw = std::os::fd::IntoRawFd::into_raw_fd(fd);
        let modifier = slice.modifier();
        let (mod_lo, mod_hi) = (
            (modifier & 0xFFFF_FFFF) as egl::Attrib,
            (modifier >> 32) as egl::Attrib,
        );

        let attribs = [
            EGL_LINUX_DRM_FOURCC_EXT,
            slice.fourcc() as egl::Attrib,
            egl::WIDTH as egl::Attrib,
            slice.width() as egl::Attrib,
            egl::HEIGHT as egl::Attrib,
            slice.height() as egl::Attrib,
            EGL_DMA_BUF_PLANE0_FD_EXT,
            fd_raw as egl::Attrib,
            EGL_DMA_BUF_PLANE0_OFFSET_EXT,
            slice.offset() as egl::Attrib,
            EGL_DMA_BUF_PLANE0_PITCH_EXT,
            slice.stride() as egl::Attrib,
            EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT,
            mod_lo,
            EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT,
            mod_hi,
            EGL_IMAGE_PRESERVED_KHR,
            egl::TRUE as egl::Attrib,
            egl::ATTRIB_NONE,
        ];
        // 先加载 glEGLImageTargetTexture2DOES（失败时 image/texture 都未创建，无泄漏）。
        // gleam 桌面 GL 的 egl_image_target_texture2d_oes 是 panic stub，
        // 因此直接从驱动加载。
        let egl_image_target: unsafe extern "system" fn(u32, *const c_void) = unsafe {
            egl.get_proc_address("glEGLImageTargetTexture2DOES")
                .map(|f| std::mem::transmute::<extern "system" fn(), _>(f))
                .ok_or_else(|| {
                    "驱动不支持 glEGLImageTargetTexture2DOES（GL_OES_EGL_image）".to_owned()
                })?
        };

        let image = egl
            .create_image(
                display,
                context,
                EGL_LINUX_DMA_BUF_EXT,
                unsafe { egl::ClientBuffer::from_ptr(std::ptr::null_mut()) },
                &attribs,
            )
            .map_err(|e| format!("eglCreateImageKHR(DMA-BUF) 失败：{e:?}"))?;

        // GL 纹理 + EGLImage 绑定。驱动异常返回空 Vec 时用 `first()` 安全报错。
        let Some(texture) = gl.gen_textures(1).into_iter().next() else {
            let _ = egl.destroy_image(display, image);
            return Err("glGenTextures 返回空".to_owned());
        };
        gl.bind_texture(gleam::gl::TEXTURE_2D, texture);
        // WebRender 的 reset_state/begin_frame 可能在 error 队列留下陈旧错误，
        // 绑定前排空；绑定后仍非 NO_ERROR 才是真实失败。
        drain_gl_errors(gl.as_ref());
        unsafe {
            egl_image_target(gleam::gl::TEXTURE_2D, image.as_ptr() as *const c_void);
        }
        let bind_err = gl.get_error();
        gl.bind_texture(gleam::gl::TEXTURE_2D, 0);
        if bind_err != gleam::gl::NO_ERROR {
            gl.delete_textures(&[texture]);
            let _ = egl.destroy_image(display, image);
            return Err(format!(
                "glEGLImageTargetTexture2DOES 绑定 DMA-BUF 纹理失败：GL error=0x{bind_err:x}"
            ));
        }

        // FBO + 颜色附件
        let Some(fbo) = gl.gen_framebuffers(1).into_iter().next() else {
            gl.delete_textures(&[texture]);
            let _ = egl.destroy_image(display, image);
            return Err("glGenFramebuffers 返回空".to_owned());
        };
        drain_gl_errors(gl.as_ref());
        gl.bind_framebuffer(gleam::gl::FRAMEBUFFER, fbo);
        gl.framebuffer_texture_2d(
            gleam::gl::FRAMEBUFFER,
            gleam::gl::COLOR_ATTACHMENT0,
            gleam::gl::TEXTURE_2D,
            texture,
            0,
        );
        let err = gl.get_error();
        // 保持绑定本 FBO：让 WebRender 的 begin_frame 记录它为 default_draw_fbo；
        // resize 时新 target 先保持绑定，旧 target Drop 才安全。
        gl.bind_framebuffer(gleam::gl::DRAW_FRAMEBUFFER, fbo);
        gl.bind_framebuffer(gleam::gl::READ_FRAMEBUFFER, fbo);
        if err != gleam::gl::NO_ERROR {
            gl.bind_framebuffer(gleam::gl::FRAMEBUFFER, 0);
            gl.delete_framebuffers(&[fbo]);
            gl.delete_textures(&[texture]);
            let _ = egl.destroy_image(display, image);
            return Err(format!("DMA-BUF FBO 附件设置失败：GL error=0x{err:x}"));
        }
        // 清空残留 GL error，避免被 WebRender 的 `ErrorReactingGl` 误归咎。
        drain_gl_errors(gl.as_ref());

        // 可选：eglDupNativeFenceFDANDROID（显式同步用）。
        // 函数指针签名由 EGL 扩展规范保证，transmute 无法在类型系统校验。
        let dup_fence = unsafe {
            egl.get_proc_address("eglDupNativeFenceFDANDROID")
                .map(|f| std::mem::transmute::<extern "system" fn(), DupNativeFenceFn>(f))
        };

        Ok(Self {
            egl,
            display,
            image,
            texture,
            fbo,
            previous_fbo: std::cell::Cell::new(0),
            gl,
            width: slice.width(),
            height: slice.height(),
            dup_fence,
        })
    }

    /// 持久绑定：把 DRAW/READ_FRAMEBUFFER 绑到本 DMA-BUF FBO 并保持，在创建
    /// WebRender 后端之前调用。
    ///
    /// WebRender 每帧 `begin_frame` 重新读取当前 `DRAW_FRAMEBUFFER_BINDING` 作为
    /// `default_draw_fbo`，`reset_state` 再把渲染绑回它；只要此 FBO 保持为当前
    /// draw framebuffer，WebRender 每帧都会渲染到这里。
    pub fn bind_persistent(&self) {
        self.gl
            .bind_framebuffer(gleam::gl::DRAW_FRAMEBUFFER, self.fbo);
        self.gl
            .bind_framebuffer(gleam::gl::READ_FRAMEBUFFER, self.fbo);
        self.gl
            .viewport(0, 0, self.width as i32, self.height as i32);
        // 清掉残留 GL error，避免 WebRender 的 `ErrorReactingGl` 误报。
        drain_gl_errors(self.gl.as_ref());
    }

    /// 若当前 DRAW/READ_FRAMEBUFFER 仍绑本 FBO，先解绑到 0（resize 交接时用）。
    pub fn detach(&self) {
        let mut cur_draw = [0i32];
        let mut cur_read = [0i32];
        unsafe {
            self.gl
                .get_integer_v(gleam::gl::DRAW_FRAMEBUFFER_BINDING, &mut cur_draw);
            self.gl
                .get_integer_v(gleam::gl::READ_FRAMEBUFFER_BINDING, &mut cur_read);
        }
        if cur_draw[0] as u32 == self.fbo {
            self.gl.bind_framebuffer(gleam::gl::DRAW_FRAMEBUFFER, 0);
        }
        if cur_read[0] as u32 == self.fbo {
            self.gl.bind_framebuffer(gleam::gl::READ_FRAMEBUFFER, 0);
        }
        drain_gl_errors(self.gl.as_ref());
    }

    /// 绑定 FBO 供 WebRender 渲染（临时切换用；10bit 主路径用 [`Self::bind_persistent`]）。
    pub fn bind(&self) {
        let mut prev = [0i32];
        unsafe {
            self.gl
                .get_integer_v(gleam::gl::DRAW_FRAMEBUFFER_BINDING, &mut prev);
        }
        self.previous_fbo.set(prev[0] as u32);
        self.gl
            .bind_framebuffer(gleam::gl::DRAW_FRAMEBUFFER, self.fbo);
        self.gl
            .viewport(0, 0, self.width as i32, self.height as i32);
    }

    /// 恢复之前的 FBO。
    pub fn unbind(&self) {
        self.gl
            .bind_framebuffer(gleam::gl::DRAW_FRAMEBUFFER, self.previous_fbo.get());
        // 清空目标切换期间残留的 GL error，避免下一次 GL 调用被 `ErrorReactingGl` 误报。
        drain_gl_errors(self.gl.as_ref());
    }

    /// 渲染完成后导出同步 fd（第 2 步用）。
    /// 返回 `None` 表示驱动不支持 eglDupNativeFenceFDANDROID，调用方回退 glFinish。
    pub fn export_sync_fd(&self) -> Option<OwnedFd> {
        let sync = self.gl.fence_sync(SYNC_GPU_COMMANDS_COMPLETE, 0);
        if sync.is_null() {
            return None;
        }
        let fd = self.dup_fence.and_then(|dup| {
            let fd_raw = unsafe { dup(self.display.as_ptr() as *mut c_void, sync as *mut c_void) };
            if fd_raw >= 0 {
                Some(unsafe { OwnedFd::from_raw_fd(fd_raw) })
            } else {
                None
            }
        });
        // 统一 delete 一次，避免 dup_fence 分支 double-delete。
        self.gl.delete_sync(sync);
        fd
    }

    /// 回退同步：阻塞直到 GL 渲染完成（驱动不支持显式 fd 时）。
    pub fn finish(&self) {
        self.gl.finish();
    }

    /// 清空当前 GL error 队列，避免残留 error 被下一帧 WebRender 的
    /// `ErrorReactingGl` 误报。
    pub fn clear_gl_errors(&self) {
        drain_gl_errors(self.gl.as_ref());
    }

    /// 当前 DMA-BUF 尺寸。
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

impl crate::webrender::ExternalRenderTarget for GlDmaBufTarget {
    fn bind(&self) {
        GlDmaBufTarget::bind(self);
    }
    fn unbind(&self) {
        GlDmaBufTarget::unbind(self);
    }
}

/// `Rc<GlDmaBufTarget>` 也实现 [`ExternalRenderTarget`]：调用方可同时把 `Rc`
/// 交给 `WebRenderBackend::set_external_target` 并保留一份用于 `export_sync_fd`。
impl crate::webrender::ExternalRenderTarget for std::rc::Rc<GlDmaBufTarget> {
    fn bind(&self) {
        GlDmaBufTarget::bind(self);
    }
    fn unbind(&self) {
        GlDmaBufTarget::unbind(self);
    }
}

impl Drop for GlDmaBufTarget {
    fn drop(&mut self) {
        // 必须在 GL 上下文仍存活时 drop：drop 里的 `delete_framebuffers`/`delete_textures`
        // 是对 GL 的调用。
        // 删除前若当前 DRAW/READ_FRAMEBUFFER 仍绑本 FBO，先解绑到 0，避免悬空绑定。
        let mut cur_draw = [0i32];
        let mut cur_read = [0i32];
        unsafe {
            self.gl
                .get_integer_v(gleam::gl::DRAW_FRAMEBUFFER_BINDING, &mut cur_draw);
            self.gl
                .get_integer_v(gleam::gl::READ_FRAMEBUFFER_BINDING, &mut cur_read);
        }
        if cur_draw[0] as u32 == self.fbo {
            self.gl.bind_framebuffer(gleam::gl::DRAW_FRAMEBUFFER, 0);
        }
        if cur_read[0] as u32 == self.fbo {
            self.gl.bind_framebuffer(gleam::gl::READ_FRAMEBUFFER, 0);
        }
        self.gl.delete_framebuffers(&[self.fbo]);
        self.gl.delete_textures(&[self.texture]);
        let _ = self.egl.destroy_image(self.display, self.image);
        drain_gl_errors(self.gl.as_ref());
    }
}
