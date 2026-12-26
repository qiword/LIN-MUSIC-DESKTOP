//! 视口适配：把窗口尺寸与缩放变化翻译成 [`crate::core::Action`]。

use crate::core::Action;

/// 窗口内容区（CSS 像素）尺寸变化。
#[inline]
pub const fn resize_viewport(width: f32, height: f32) -> Action {
    Action::ResizeViewport { width, height }
}

/// 设备像素比变化。
#[inline]
pub const fn device_pixel_ratio(scale: f32) -> Action {
    Action::SetDevicePixelRatio { scale }
}
