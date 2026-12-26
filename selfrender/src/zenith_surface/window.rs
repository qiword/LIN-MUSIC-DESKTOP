//! winit Wayland 窗口上的 EGL window surface 与 GL 上下文。
//!
//! winit `wl_display` → `EGL_PLATFORM_WAYLAND_KHR` → `wl_egl_window` →
//! `eglCreateWindowSurface` → WebRender 渲染到默认 framebuffer → `eglSwapBuffers`。
//!
//! 坑：必须传 winit 的 `wl_display`；必须先包 `wl_egl_window`；
//! `wl_egl_window` 必须比 EGL surface 活得久（Drop 顺序）。

#![allow(unsafe_code)]

#![allow(dead_code)]

use std::ffi::c_void;
use std::rc::Rc;

use khronos_egl as egl;
use winit::raw_window_handle::{
    HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};

type Egl = egl::DynamicInstance<egl::EGL1_5>;

const EGL_PLATFORM_WAYLAND_KHR: egl::Enum = 0x31D8;

/// 绑定到 winit Wayland 窗口的 EGL 上下文 + 窗口表面。
pub struct WindowGl {
    egl: Egl,
    display: egl::Display,
    context: egl::Context,
    surface: egl::Surface,
    /// `wl_egl_window` 包装。**必须比 EGL surface 活得久**（Rust 字段 Drop 顺序
    /// 按声明顺序，所以它声明在 `surface` 之后；真正释放顺序由 `Drop` 显式控制）。
    egl_window: wayland_egl::WlEglSurface,
    gl: Rc<dyn gleam::gl::Gl>,
    size: (u32, u32),
}

impl WindowGl {
    /// 在 winit 窗口上建 EGL window surface 与 GL 上下文（Wayland）。
    pub fn new(window: &winit::window::Window, size: (u32, u32)) -> Result<Self, String> {
        Self::new_with_transparent(window, size, false)
    }

    /// 同 [`Self::new`]，`transparent` 为真时请求带 alpha 通道的 EGL config，
    /// 让 8bit GL 直出路径的窗口 surface 也能被合成器按 alpha 混合。
    pub fn new_with_transparent(
        window: &winit::window::Window,
        size: (u32, u32),
        transparent: bool,
    ) -> Result<Self, String> {
        let egl = unsafe { Egl::load_required_from_filename("libEGL.so.1") }
            .or_else(|_| unsafe { Egl::load_required_from_filename("libEGL.so") })
            .map_err(|e| format!("加载 libEGL 失败: {e}"))?;

        let handle = window
            .window_handle()
            .map_err(|e| format!("取不到 window handle: {e}"))?;
        let RawWindowHandle::Wayland(wayland) = handle.as_raw() else {
            return Err("不是 Wayland 窗口（本程序只支持 Wayland 会话）".into());
        };
        let raw_display = window
            .display_handle()
            .map_err(|e| format!("取不到 display handle: {e}"))?
            .as_raw();
        let RawDisplayHandle::Wayland(wayland_display) = raw_display else {
            return Err("不是 Wayland 显示（本程序只支持 Wayland 会话）".into());
        };

        // 必须用 winit 自己的 wl_display，不能传 null（见模块注释）。
        let display = unsafe {
            egl.get_platform_display(
                EGL_PLATFORM_WAYLAND_KHR,
                wayland_display.display.as_ptr(),
                &[egl::ATTRIB_NONE],
            )
        }
        .map_err(|e| format!("eglGetPlatformDisplay(Wayland): {e:?}"))?;
        let (major, minor) = egl
            .initialize(display)
            .map_err(|e| format!("eglInitialize: {e:?}"))?;
        let _ = (major, minor);
        // EGL 默认 API 是 OpenGL ES；要桌面 OpenGL 3.3 core 必须先 bind OpenGL API
        // （否则 create_context 走 GLES 路径，回退成 "OpenGL ES-CM 1.1"）。
        egl.bind_api(egl::OPENGL_API)
            .map_err(|e| format!("eglBindAPI(OpenGL): {e:?}"))?;

        // `khronos-egl` 的 `choose_config` 必须给 Vec 预留容量（capacity == 0 是
        // 「只问数量」的分支，传 Vec::new() 会得到空列表）。
        let wants_opaque = [
            egl::RENDERABLE_TYPE,
            egl::OPENGL_BIT,
            egl::SURFACE_TYPE,
            egl::WINDOW_BIT,
            egl::NONE,
        ];
        let wants_alpha = [
            egl::RENDERABLE_TYPE,
            egl::OPENGL_BIT,
            egl::SURFACE_TYPE,
            egl::WINDOW_BIT,
            egl::ALPHA_SIZE,
            8,
            egl::NONE,
        ];
        let mut candidates: Vec<egl::Config> = Vec::with_capacity(64);
        if transparent {
            egl.choose_config(display, &wants_alpha, &mut candidates)
                .map_err(|e| format!("eglChooseConfig(alpha): {e:?}"))?;
            if candidates.is_empty() {
                eprintln!("[window-gl] 没有带 alpha 的 EGL config，回退不透明 config");
            }
        }
        if candidates.is_empty() {
            egl.choose_config(display, &wants_opaque, &mut candidates)
                .map_err(|e| format!("eglChooseConfig: {e:?}"))?;
        }
        if candidates.is_empty() {
            candidates = Vec::with_capacity(64);
            let fallback = [egl::SURFACE_TYPE, egl::WINDOW_BIT, egl::NONE];
            egl.choose_config(display, &fallback, &mut candidates)
                .map_err(|e| format!("eglChooseConfig(fallback): {e:?}"))?;
        }
        if candidates.is_empty() {
            return Err("没有匹配的 EGL config".into());
        }

        let (w, h) = (size.0.max(1) as i32, size.1.max(1) as i32);
        // 必须先把 wl_surface 包成 wl_egl_window（见模块注释）。
        let egl_window = unsafe {
            wayland_egl::WlEglSurface::new_from_raw(wayland.surface.as_ptr() as *mut _, w, h)
        }
        .map_err(|e| format!("wl_egl_window_create: {e:?}"))?;

        let mut chosen = None;
        let mut last_error = String::from("所有 config 都建不出 window surface");
        for config in &candidates {
            match unsafe {
                egl.create_window_surface(
                    display,
                    *config,
                    egl_window.ptr() as egl::NativeWindowType,
                    None,
                )
            } {
                Ok(surface) => {
                    chosen = Some((*config, surface));
                    break;
                }
                Err(error) => last_error = format!("eglCreateWindowSurface: {error:?}"),
            }
        }
        let (config, surface) = chosen.ok_or(last_error)?;
        // 确认选中 config 的 renderable type（打日志，便于排查选了 GLES1 config 之类问题）。
        let renderable = egl
            .get_config_attrib(display, config, egl::RENDERABLE_TYPE)
            .unwrap_or(0);
        let alpha_size = egl
            .get_config_attrib(display, config, egl::ALPHA_SIZE)
            .unwrap_or(0);
        eprintln!(
            "[window-gl] 候选 {} 个, RENDERABLE=0x{renderable:x} OPENGL_BIT={:x} ES2_BIT={:x} ES3_BIT={:x} ALPHA={alpha_size}",
            candidates.len(),
            egl::OPENGL_BIT,
            egl::OPENGL_ES2_BIT,
            egl::OPENGL_ES3_BIT,
        );

        // 上下文：OpenGL 3.3 core（WebRender 需要 GL 3.3+ / GLES3）。
        let context = egl
            .create_context(
                display,
                config,
                None,
                &[
                    egl::CONTEXT_MAJOR_VERSION,
                    3,
                    egl::CONTEXT_MINOR_VERSION,
                    3,
                    egl::CONTEXT_OPENGL_PROFILE_MASK,
                    egl::CONTEXT_OPENGL_CORE_PROFILE_BIT,
                    egl::NONE,
                ],
            )
            .or_else(|_| egl.create_context(display, config, None, &[egl::NONE]))
            .map_err(|e| format!("eglCreateContext: {e:?}"))?;

        if egl
            .make_current(display, Some(surface), Some(surface), Some(context))
            .is_err()
        {
            let _ = egl.destroy_context(display, context);
            let _ = egl.destroy_surface(display, surface);
            return Err("eglMakeCurrent 失败".into());
        }

        let load = |symbol: &str| -> *const c_void {
            egl.get_proc_address(symbol)
                .map_or(std::ptr::null(), |f| f as *const c_void)
        };
        // SAFETY: 上下文已 current，函数表加载失败会在 get_string 处探测。
        let gl: Rc<dyn gleam::gl::Gl> = unsafe { gleam::gl::GlFns::load_with(load) };
        if gl.get_string(gleam::gl::VERSION).is_empty() {
            let _ = egl.make_current(display, None, None, None);
            let _ = egl.destroy_context(display, context);
            let _ = egl.destroy_surface(display, surface);
            return Err("GL 函数表加载失败".into());
        }
        eprintln!(
            "[window-gl] vendor={:?} renderer={:?} version={:?}",
            gl.get_string(0x1F00),
            gl.get_string(0x1F01),
            gl.get_string(0x1F02)
        );

        Ok(Self {
            egl,
            display,
            context,
            surface,
            egl_window,
            gl,
            size,
        })
    }

    /// 当前上下文的 GL 函数表（给 WebRender 用）。
    pub fn gl(&self) -> Rc<dyn gleam::gl::Gl> {
        Rc::clone(&self.gl)
    }

    /// 把窗口默认 framebuffer 读回 RGBA8（仅诊断用，需要 GL 上下文 current）。
    /// 返回的是 GL 原点（左下）顺序的数据。
    pub fn read_back(&self) -> Vec<u8> {
        let (w, h) = self.size;
        self.gl.pixel_store_i(gleam::gl::PACK_ALIGNMENT, 1);
        self.gl.read_pixels(
            0,
            0,
            w as i32,
            h as i32,
            gleam::gl::RGBA,
            gleam::gl::UNSIGNED_BYTE,
        )
    }

    /// 窗口截图写 PNG（仅诊断用）：把 GL 左下原点翻转成 PNG 的上方。
    pub fn dump_png(&self, path: &std::path::Path) -> Result<(), String> {
        let (w, h) = self.size;
        let gl_pixels = self.read_back();
        let mut png_pixels = vec![0u8; gl_pixels.len()];
        let row = (w as usize).saturating_mul(4);
        for y in 0..h as usize {
            let src_start = y.saturating_mul(row);
            let src_end = src_start.saturating_add(row);
            let dst_start = (h as usize - 1 - y).saturating_mul(row);
            let dst_end = dst_start.saturating_add(row);
            if let (Some(src), Some(dst)) = (
                gl_pixels.get(src_start..src_end),
                png_pixels.get_mut(dst_start..dst_end),
            ) {
                dst.copy_from_slice(src);
            }
        }
        crate::zenith_surface::headless::write_png(path, w, h, &png_pixels)
    }

    /// 当前表面尺寸（像素）。
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// 上屏：交换前后缓冲。
    pub fn swap_buffers(&self) -> Result<(), String> {
        self.egl
            .swap_buffers(self.display, self.surface)
            .map_err(|e| format!("eglSwapBuffers: {e:?}"))
    }

    /// 设置 swap interval（垂直同步）。
    ///
    /// - `1`（默认）= 等下次 VSync（Wayland frame callback）→ 被合成器节流到屏幕
    ///   刷新率（本机 60Hz → swap 阻塞 ~16ms）；
    /// - `0` = 不等（不阻塞）→ 可以按需尽快上屏，用于测 120Hz 吞吐。
    ///
    /// 需要在 GL 上下文 current 时调用。
    pub fn set_swap_interval(&self, interval: i32) -> Result<(), String> {
        self.egl
            .swap_interval(self.display, interval)
            .map_err(|e| format!("eglSwapInterval({interval}): {e:?}"))
    }

    /// 调整表面尺寸（窗口 resize 时调用）。
    pub fn resize(&mut self, size: (u32, u32)) {
        let (w, h) = (size.0.max(1) as i32, size.1.max(1) as i32);
        self.egl_window.resize(w, h, 0, 0);
        self.size = size;
    }
}

impl Drop for WindowGl {
    fn drop(&mut self) {
        let _ = self.egl.make_current(self.display, None, None, None);
        let _ = self.egl.destroy_surface(self.display, self.surface);
        let _ = self.egl.destroy_context(self.display, self.context);
        let _ = self.egl.terminate(self.display);
        // `egl_window` 随后按字段声明顺序 drop（需要活到 surface 销毁之后）。
    }
}
