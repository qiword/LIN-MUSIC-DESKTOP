//! 运行时核心：配置、内存资产与脏标记驱动的同步帧提交。

use std::fmt;

use crate::ports::{BackendError, OutputInfo, RenderBackend, Scene};

use crate::assets::MemoryAssets;
use crate::config::{ConfigError, RuntimeConfig};
use crate::surface::SurfaceSize;

/// 运行时错误。
#[derive(Debug)]
pub enum RuntimeError {
    /// 配置非法。
    Config(ConfigError),
    /// 渲染后端失败。
    Backend(BackendError),
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(error) => write!(f, "运行时配置错误：{error}"),
            Self::Backend(error) => write!(f, "渲染后端错误：{error}"),
        }
    }
}

impl std::error::Error for RuntimeError {}

impl From<ConfigError> for RuntimeError {
    fn from(error: ConfigError) -> Self {
        Self::Config(error)
    }
}

impl From<BackendError> for RuntimeError {
    fn from(error: BackendError) -> Self {
        Self::Backend(error)
    }
}

/// 自渲染 UI 运行时核心。
///
/// - 持有内存资产与启动配置；
/// - 维护视口/缩放与脏标记（`mark_dirty`，平时不产生帧）；
/// - 把 [`Scene`] 通过任意 [`RenderBackend`] 提交，并统计帧号。
pub struct Runtime {
    config: RuntimeConfig,
    assets: MemoryAssets,
    viewport: SurfaceSize,
    dirty: bool,
    frame_number: u64,
}

impl Runtime {
    /// 用配置与资产表创建运行时。
    pub fn new(config: RuntimeConfig, assets: MemoryAssets) -> Result<Self, RuntimeError> {
        config.validate()?;
        let viewport = SurfaceSize::new(config.width, config.height, config.scale_factor).ok_or(
            ConfigError::ZeroSize {
                width: config.width,
                height: config.height,
            },
        )?;
        Ok(Self {
            config,
            assets,
            viewport,
            dirty: true,
            frame_number: 0,
        })
    }

    /// 启动配置。
    pub fn config(&self) -> &RuntimeConfig {
        &self.config
    }

    /// 内存资产表。
    pub fn assets(&self) -> &MemoryAssets {
        &self.assets
    }

    /// 当前表面尺寸。
    pub fn viewport(&self) -> SurfaceSize {
        self.viewport
    }

    /// 已成功提交的帧数。
    pub fn frame_number(&self) -> u64 {
        self.frame_number
    }

    /// 当前是否有待渲染变更。
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// 标记需要重绘。
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// 消费脏标记：有待渲染变更时返回 `true` 并清除标记。
    pub fn take_dirty(&mut self) -> bool {
        let dirty = self.dirty;
        self.dirty = false;
        dirty
    }

    /// 更新视口尺寸/缩放，并标记脏。
    pub fn resize(
        &mut self,
        width: u32,
        height: u32,
        scale_factor: f64,
    ) -> Result<(), RuntimeError> {
        if !scale_factor.is_finite() || scale_factor <= 0.0 {
            return Err(ConfigError::InvalidScaleFactor(scale_factor).into());
        }
        let viewport = SurfaceSize::new(width, height, scale_factor)
            .ok_or(ConfigError::ZeroSize { width, height })?;
        self.viewport = viewport;
        self.dirty = true;
        Ok(())
    }

    /// 当前视口对应的后端输出描述。
    pub fn output_info(&self) -> OutputInfo {
        OutputInfo {
            size: [self.viewport.width, self.viewport.height],
            scale: self.viewport.scale_factor,
        }
    }

    /// 通过给定后端提交一帧 Scene。
    ///
    /// 先核对 Scene 尺寸与当前视口一致，再调用后端的 `make_current` / `compose`；
    /// 成功后帧号自增并清除脏标记。
    pub fn render_scene(
        &mut self,
        backend: &mut dyn RenderBackend,
        scene: &Scene,
    ) -> Result<u64, RuntimeError> {
        let expected = [self.viewport.width, self.viewport.height];
        if scene.size != expected {
            return Err(BackendError::SizeMismatch {
                expected,
                actual: scene.size,
            }
            .into());
        }
        backend.make_current()?;
        backend.compose(scene)?;
        self.frame_number += 1;
        self.dirty = false;
        Ok(self.frame_number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::{Color, Layer, Rect};
    use denial_backend_soft::SoftBackend;

    fn runtime() -> Runtime {
        let assets = MemoryAssets::from_static(&[("index.html", b"<html>")]);
        Runtime::new(RuntimeConfig::new("test-app", 4, 4), assets).expect("runtime")
    }

    fn backend() -> SoftBackend {
        SoftBackend::new(OutputInfo {
            size: [4, 4],
            scale: 1.0,
        })
    }

    #[test]
    fn starts_dirty_and_clears_after_render() {
        let mut runtime = runtime();
        assert!(runtime.is_dirty());
        let mut backend = backend();
        let mut scene = Scene::new(4, 4);
        scene.push(Layer::solid(
            Rect::new(0.0, 0.0, 4.0, 4.0),
            Color::rgb(0.0, 1.0, 0.0),
        ));
        let frame = runtime.render_scene(&mut backend, &scene).expect("渲染");
        assert_eq!(frame, 1);
        assert!(!runtime.is_dirty());
        let pixels = backend.read_rgba8().expect("读回");
        assert_eq!(&pixels[0..4], &[0, 255, 0, 255]);
    }

    #[test]
    fn mark_dirty_and_take_dirty() {
        let mut runtime = runtime();
        assert!(runtime.take_dirty());
        assert!(!runtime.take_dirty());
        runtime.mark_dirty();
        assert!(runtime.is_dirty());
        assert!(runtime.take_dirty());
        assert!(!runtime.is_dirty());
    }

    #[test]
    fn resize_marks_dirty_and_validates() {
        let mut runtime = runtime();
        runtime.take_dirty();
        runtime.resize(8, 6, 2.0).expect("resize");
        assert!(runtime.is_dirty());
        assert_eq!(
            runtime.viewport(),
            SurfaceSize {
                width: 8,
                height: 6,
                scale_factor: 2.0
            }
        );
        assert!(runtime.resize(0, 6, 1.0).is_err());
        assert!(matches!(
            runtime.resize(8, 6, 0.0),
            Err(RuntimeError::Config(ConfigError::InvalidScaleFactor(v))) if v == 0.0
        ));
        assert!(matches!(
            runtime.resize(8, 6, f64::NAN),
            Err(RuntimeError::Config(ConfigError::InvalidScaleFactor(v))) if v.is_nan()
        ));
    }

    #[test]
    fn rejects_scene_size_mismatch() {
        let mut runtime = runtime();
        let mut backend = backend();
        let scene = Scene::new(3, 3);
        let error = runtime.render_scene(&mut backend, &scene).unwrap_err();
        assert!(matches!(
            error,
            RuntimeError::Backend(BackendError::SizeMismatch { .. })
        ));
        assert_eq!(runtime.frame_number(), 0);
        assert!(runtime.is_dirty());
    }

    #[test]
    fn exposes_assets_and_output_info() {
        let runtime = runtime();
        assert_eq!(
            runtime
                .assets()
                .resolve("app://localhost/index.html")
                .expect("html")
                .bytes,
            b"<html>"
        );
        assert_eq!(
            runtime.output_info(),
            OutputInfo {
                size: [4, 4],
                scale: 1.0
            }
        );
    }
}
