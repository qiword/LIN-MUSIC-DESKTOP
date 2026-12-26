//! 窗口交互纯函数：尺寸/边缘缩放、滚轮平滑、标题栏双击与指针目标判定。

use std::time::Instant;
use winit::event::MouseScrollDelta;
use winit::window::ResizeDirection;

pub(crate) const DEFAULT_WIDTH: u32 = 1000;
pub(crate) const DEFAULT_HEIGHT: u32 = 680;
/// 自绘无边框窗口的边缘缩放热区宽度（CSS 像素，位于可见内容边缘内侧）。
pub(crate) const RESIZE_BORDER: f32 = 6.0;
/// 标题栏 drag 区双击判定窗口（毫秒）与位置容差（CSS 像素）。
pub(crate) const TITLEBAR_DOUBLE_CLICK_MS: u64 = 500;
pub(crate) const TITLEBAR_DOUBLE_CLICK_DISTANCE: f32 = 8.0;
/// 缩放期 present 节流：两次真正提交/重放的最小间隔（毫秒）。
/// 拖动窗口边沿时 resize 事件密集，每帧 swapchain acquire 可能阻塞几十 ms；
/// 节流到 ~30fps，中间用旧 DMA-BUF 内容拉伸重放跟上窗口尺寸。
pub(crate) const RESIZE_PRESENT_MIN_INTERVAL_MS: u64 = 33;
/// 判定「仍在缩放中」的时间窗（毫秒）：距最近一次 resize 超过该值即视为停手，
/// 下一帧立即按全质量提交（不受节流限制）。
pub(crate) const RESIZE_ACTIVE_WINDOW_MS: u64 = 150;
/// 透明模式下 lx-music `.transparent` 的 `@shadow-app` 阴影留白（CSS 像素）。
/// 可见窗口边缘相对真实窗口外沿内缩 8px，边缘热区必须把这段留白算进去。
pub(crate) const TRANSPARENT_SHADOW_PADDING: f32 = 8.0;

/// LX Music 窗口尺寸档位（对应前端 `src-ui/common/config.ts` 的 `windowSizeList`，逻辑像素）。
pub(crate) const WINDOW_SIZE_LIST: [(u32, u32); 7] = [
    (828, 540),
    (920, 600),
    (1020, 660),
    (1114, 718),
    (1202, 776),
    (1385, 896),
    (1700, 1070),
];

/// 按 `windowSizeId` 取窗口逻辑尺寸；越界返回 `None`。
pub(crate) fn window_size_by_id(id: u32) -> Option<(u32, u32)> {
    WINDOW_SIZE_LIST.get(id as usize).copied()
}

/// 解析 `"WxH"` 形式的逻辑尺寸（如环境变量 `ZEN_WINDOW_SIZE`、`set_window_size:WxH`）。
pub(crate) fn parse_window_size_spec(spec: &str) -> Option<(u32, u32)> {
    let (w, h) = spec.trim().split_once('x')?;
    let w = w.trim().parse::<u32>().ok()?;
    let h = h.trim().parse::<u32>().ok()?;
    (w > 0 && h > 0).then_some((w, h))
}

pub(crate) fn parse_window_size() -> Option<(u32, u32)> {
    let spec = std::env::var("ZEN_WINDOW_SIZE").ok()?;
    parse_window_size_spec(&spec)
}

/// 指针 CSS 坐标 → 窗口边缘/角落缩放方向（`None` 不在热区内）。
///
/// 无边框窗口（`with_decorations(false)`）没有系统边框/热区，需由客户端自行
/// 判定边缘并调用 `Window::drag_resize_window`。小窗口把热区按一半尺寸封顶，
/// 避免整个窗口都变成边缘。
pub(crate) fn edge_resize_direction(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    edge_margin: f32,
) -> Option<ResizeDirection> {
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let edge_margin = edge_margin.max(0.0);
    let edge_x = (width * 0.5).min(edge_margin);
    let edge_y = (height * 0.5).min(edge_margin);
    let left = x <= edge_x;
    let right = x >= width - edge_x;
    let top = y <= edge_y;
    let bottom = y >= height - edge_y;
    match (left, right, top, bottom) {
        (true, _, true, _) => Some(ResizeDirection::NorthWest),
        (_, true, true, _) => Some(ResizeDirection::NorthEast),
        (true, _, _, true) => Some(ResizeDirection::SouthWest),
        (_, true, _, true) => Some(ResizeDirection::SouthEast),
        (true, _, _, _) => Some(ResizeDirection::West),
        (_, true, _, _) => Some(ResizeDirection::East),
        (_, _, true, _) => Some(ResizeDirection::North),
        (_, _, _, true) => Some(ResizeDirection::South),
        _ => None,
    }
}

/// 把 winit 的滚轮增量换算为运行时/DOM 语义（CSS 像素）。
///
/// winit 的 `MouseScrollDelta` 正值表示「内容向下/右移动」（即向上/左滚动），
/// 与 DOM `WheelEvent.deltaY/deltaX`（正值 = 向下/右滚动，scrollTop 增大）相反，
/// 因此需要取反；`PixelDelta` 是物理像素，还需按 `scale` 换算成 CSS 像素。
pub(crate) fn wheel_delta(delta: MouseScrollDelta, scale: f32) -> (f32, f32) {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    match delta {
        MouseScrollDelta::LineDelta(x, y) => (-x * 40.0, -y * 40.0),
        MouseScrollDelta::PixelDelta(pos) => (-(pos.x as f32) / scale, -(pos.y as f32) / scale),
    }
}

/// 滚轮平滑：每帧消耗剩余冲量的比例（指数衰减，单档 40px 约 8～10 帧≈150ms 走完）。
pub(crate) const WHEEL_SMOOTH_FACTOR: f32 = 0.6;
/// 剩余冲量小于该值时一次性走完（避免无穷逼近的尾帧）。
pub(crate) const WHEEL_SMOOTH_EPSILON: f32 = 0.5;

/// 从剩余滚轮冲量中取本帧要滚动的步长（x, y）。
pub(crate) fn take_smooth_wheel_step(pending: &mut (f32, f32)) -> (f32, f32) {
    fn step_axis(value: &mut f32) -> f32 {
        if *value == 0.0 {
            return 0.0;
        }
        if value.abs() <= WHEEL_SMOOTH_EPSILON {
            let step = *value;
            *value = 0.0;
            step
        } else {
            let step = *value * WHEEL_SMOOTH_FACTOR;
            *value -= step;
            step
        }
    }
    (step_axis(&mut pending.0), step_axis(&mut pending.1))
}

/// 指针交互归属：标题栏 drag 区优先于边缘缩放热区。
///
/// 自绘标题栏位于窗口顶部，与透明模式 14px 的边缘热区重叠。若不区分优先级，
/// 鼠标移到标题栏仍显示 resize 标识、按下触发缩放而不是拖窗口——表现为
/// 「离开边沿一段距离标识仍显示」且「拖动标题栏不灵敏」。
/// drag 区命中时强制不缩放，把移动交给宿主 `drag_window`；其余位置才允许边缘缩放。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PointerTarget {
    DragWindow,
    Resize(ResizeDirection),
    Page,
}

pub(crate) fn pointer_target(draggable: bool, resize: Option<ResizeDirection>) -> PointerTarget {
    if draggable {
        PointerTarget::DragWindow
    } else if let Some(direction) = resize {
        PointerTarget::Resize(direction)
    } else {
        PointerTarget::Page
    }
}

/// 指针目标优先级：自绘滚动条 > 标题栏 drag 区 > 边缘缩放热区 > 页面。
/// 最右侧滚动条位于 14px 边缘热区内：若不让滚动条优先，悬停会显示缩放图标，
/// 按下会触发缩放窗口而不是拖动滚动条。
pub(crate) fn pointer_target_with_scrollbar(
    scrollbar: bool,
    draggable: bool,
    resize: Option<ResizeDirection>,
) -> PointerTarget {
    if scrollbar {
        PointerTarget::Page
    } else {
        pointer_target(draggable, resize)
    }
}

/// 两次标题栏 drag 区按下是否构成双击：间隔不超过阈值且位移在容差内。
pub(crate) fn is_titlebar_double_click(
    previous: (Instant, (f32, f32)),
    now: Instant,
    position: (f32, f32),
) -> bool {
    let (previous_at, previous_position) = previous;
    if now.saturating_duration_since(previous_at).as_millis() as u64 > TITLEBAR_DOUBLE_CLICK_MS {
        return false;
    }
    let dx = position.0 - previous_position.0;
    let dy = position.1 - previous_position.1;
    dx * dx + dy * dy <= TITLEBAR_DOUBLE_CLICK_DISTANCE * TITLEBAR_DOUBLE_CLICK_DISTANCE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_window_size_spec_accepts_wxh_and_rejects_invalid() {
        assert_eq!(parse_window_size_spec("1020x660"), Some((1020, 660)));
        assert_eq!(parse_window_size_spec(" 828 x 540 "), Some((828, 540)));
        assert_eq!(parse_window_size_spec("0x660"), None);
        assert_eq!(parse_window_size_spec("1020"), None);
        assert_eq!(parse_window_size_spec("axb"), None);
    }

    #[test]
    fn window_size_by_id_matches_frontend_size_list() {
        assert_eq!(window_size_by_id(0), Some((828, 540)));
        assert_eq!(window_size_by_id(2), Some((1020, 660)));
        assert_eq!(window_size_by_id(6), Some((1700, 1070)));
        assert_eq!(window_size_by_id(7), None);
    }
}
