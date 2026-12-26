//! 入站适配器层：把外部事件与请求翻译成 [`crate::core::Action`]。
//!
//! 宿主（winit 窗口、Web/测试脚本）只提供原始事件，本层转换为运行时统一的动作；
//! 不依赖出站适配器 [`crate::adapter_driven`]。
//!
//! - [`input`]：指针/键盘事件 → `Action`；
//! - [`viewport`]：窗口尺寸/缩放变化 → `Action`。

pub mod input;
pub mod viewport;

pub use input::{key_down, key_up, pointer};
pub use viewport::{device_pixel_ratio, resize_viewport};
