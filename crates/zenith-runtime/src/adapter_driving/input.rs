//! 指针与键盘事件适配：把宿主输入翻译成 [`crate::core::Action`]。
//!
//! 坐标使用 CSS 像素；`pointer` 接受事件类型字符串（如 `"pointerdown"`、`"click"`）。

use crate::core::{Action, KeyKind, PointerKind};

/// 按事件类型构造指针动作（未知类型返回 `None`）。
#[inline]
pub fn pointer(x: f32, y: f32, kind: &str) -> Option<Action> {
    PointerKind::from_str(kind).map(|kind| Action::Pointer { x, y, kind })
}

/// 指针按下。
#[inline]
pub const fn pointer_down(x: f32, y: f32) -> Action {
    Action::Pointer {
        x,
        y,
        kind: PointerKind::PointerDown,
    }
}

/// 指针抬起。
#[inline]
pub const fn pointer_up(x: f32, y: f32) -> Action {
    Action::Pointer {
        x,
        y,
        kind: PointerKind::PointerUp,
    }
}

/// 指针单击。
#[inline]
pub const fn click(x: f32, y: f32) -> Action {
    Action::Pointer {
        x,
        y,
        kind: PointerKind::Click,
    }
}

/// 键盘按下。
#[inline]
pub fn key_down(key: &str, code: &str) -> Action {
    Action::Key {
        key: key.to_owned(),
        code: code.to_owned(),
        kind: KeyKind::KeyDown,
    }
}

/// 键盘抬起。
#[inline]
pub fn key_up(key: &str, code: &str) -> Action {
    Action::Key {
        key: key.to_owned(),
        code: code.to_owned(),
        kind: KeyKind::KeyUp,
    }
}
