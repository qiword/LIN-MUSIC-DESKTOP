//! 集成测试共用工具：EGL surfaceless 离屏上下文与 PNG 输出。
#![allow(dead_code)]

use std::os::raw::c_void;
use std::rc::Rc;

use khronos_egl as egl;

const PLATFORM_SURFACELESS_MESA: egl::Enum = 0x31DD;

type Egl = egl::DynamicInstance<egl::EGL1_5>;

/// EGL surfaceless 离屏 OpenGL 上下文（无可用驱动时 [`HeadlessGl::new`] 返回 `None`）。
pub struct HeadlessGl {
    egl: Egl,
    display: egl::Display,
    context: egl::Context,
    surface: egl::Surface,
    gl: Rc<dyn gleam::gl::Gl>,
}

impl HeadlessGl {
    /// 创建一个离屏上下文并使其在当前线程 current。
    pub fn new(width: u32, height: u32) -> Option<Self> {
        // SAFETY: EGL 1.5 动态加载；失败返回 None。
        let egl = unsafe { Egl::load_required() }.ok()?;
        // SAFETY: surfaceless 平台显示，官方扩展用法。
        let display = unsafe {
            egl.get_platform_display(
                PLATFORM_SURFACELESS_MESA,
                egl::DEFAULT_DISPLAY,
                &[egl::NONE as egl::Attrib],
            )
        }
        .ok()?;
        let (major, minor) = egl.initialize(display).ok()?;
        if (major, minor) < (1, 4) {
            let _ = egl.terminate(display);
            return None;
        }
        if egl.bind_api(egl::OPENGL_API).is_err() {
            let _ = egl.terminate(display);
            return None;
        }
        let config = egl
            .choose_first_config(
                display,
                &[
                    egl::SURFACE_TYPE,
                    egl::PBUFFER_BIT,
                    egl::RENDERABLE_TYPE,
                    egl::OPENGL_BIT,
                    egl::RED_SIZE,
                    8,
                    egl::GREEN_SIZE,
                    8,
                    egl::BLUE_SIZE,
                    8,
                    egl::ALPHA_SIZE,
                    8,
                    egl::NONE,
                ],
            )
            .ok()??;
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
            .ok()?;
        let surface = egl
            .create_pbuffer_surface(
                display,
                config,
                &[
                    egl::WIDTH,
                    width as egl::Int,
                    egl::HEIGHT,
                    height as egl::Int,
                    egl::NONE,
                ],
            )
            .ok()?;
        if egl
            .make_current(display, Some(surface), Some(surface), Some(context))
            .is_err()
        {
            return None;
        }
        let load = |symbol: &str| -> *const c_void {
            egl.get_proc_address(symbol)
                .map_or(std::ptr::null(), |f| f as *const c_void)
        };
        // SAFETY: 上下文已 current，函数表加载失败会在 get_string 处探测。
        let gl: Rc<dyn gleam::gl::Gl> = unsafe { gleam::gl::GlFns::load_with(load) };
        if gl.get_string(gleam::gl::VERSION).is_empty() {
            let _ = egl.make_current(display, None, None, None);
            let _ = egl.destroy_surface(display, surface);
            let _ = egl.destroy_context(display, context);
            let _ = egl.terminate(display);
            return None;
        }
        Some(Self {
            egl,
            display,
            context,
            surface,
            gl,
        })
    }

    /// 取当前上下文的 GL 函数表。
    pub fn gl(&self) -> Rc<dyn gleam::gl::Gl> {
        Rc::clone(&self.gl)
    }
}

impl Drop for HeadlessGl {
    fn drop(&mut self) {
        let _ = self.egl.make_current(self.display, None, None, None);
        let _ = self.egl.destroy_surface(self.display, self.surface);
        let _ = self.egl.destroy_context(self.display, self.context);
        let _ = self.egl.terminate(self.display);
    }
}

/// 把 RGBA8 帧（行优先、左上原点）写成 PNG 文件，自动创建父目录。
pub fn write_png(
    path: &std::path::Path,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let file = std::fs::File::create(path).map_err(|error| error.to_string())?;
    let writer = std::io::BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
    writer
        .write_image_data(rgba)
        .map_err(|error| error.to_string())?;
    Ok(())
}
