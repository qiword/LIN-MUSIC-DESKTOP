//! 跨层数据契约（六边形 core 层）：纯值类型、动作、帧结果与宿主闭环。
//!
//! 只定义「是什么」，不实现图形/IO；不得反向引用外层。

/// 指针事件种类（宿主/入站适配器 → 运行时动作）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerKind {
    /// 指针按下。
    PointerDown,
    /// 指针抬起。
    PointerUp,
    /// 单击。
    Click,
    /// 双击。
    DoubleClick,
    /// 右键菜单。
    ContextMenu,
    /// 指针移动（悬停）。
    PointerMove,
}

impl PointerKind {
    /// 事件线名（DOM 事件类型字符串）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PointerDown => "pointerdown",
            Self::PointerUp => "pointerup",
            Self::Click => "click",
            Self::DoubleClick => "dblclick",
            Self::ContextMenu => "contextmenu",
            Self::PointerMove => "pointermove",
        }
    }

    /// 从事件名解析（未知值返回 `None`）。
    ///
    /// 保留固有方法名以兼容既有调用方（与 `std::str::FromStr` 不同，返回 `Option`）。
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(value: &str) -> Option<Self> {
        Some(match value {
            "pointerdown" => Self::PointerDown,
            "pointerup" => Self::PointerUp,
            "click" => Self::Click,
            "dblclick" => Self::DoubleClick,
            "contextmenu" => Self::ContextMenu,
            "pointermove" => Self::PointerMove,
            _ => return None,
        })
    }

    /// 是否使用 `PointerEvent` 构造（否则用 `MouseEvent`）。
    pub fn uses_pointer_event(self) -> bool {
        matches!(
            self,
            Self::PointerDown | Self::PointerUp | Self::PointerMove
        )
    }
}

/// 键盘事件种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyKind {
    /// 按键按下。
    KeyDown,
    /// 按键抬起。
    KeyUp,
}

impl KeyKind {
    /// 事件线名（`keydown` / `keyup`）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::KeyDown => "keydown",
            Self::KeyUp => "keyup",
        }
    }
}

/// 运行时动作：宿主 / 入站适配器翻译后的统一指令，由 `runtime_session::RuntimeSession::apply` 执行。
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// 推进虚拟时钟（驱动 JS 定时器 / rAF / Promise 微任务）。
    AdvanceTime {
        /// 毫秒增量。
        dt_ms: f64,
    },
    /// 在视口坐标 `(x, y)`（CSS 像素）派发指针事件。
    Pointer {
        /// CSS 像素 X。
        x: f32,
        /// CSS 像素 Y。
        y: f32,
        /// 事件种类。
        kind: PointerKind,
    },
    /// 在视口坐标 `(x, y)` 派发滚轮事件（CSS 像素 delta）。
    Wheel {
        /// CSS 像素 X。
        x: f32,
        /// CSS 像素 Y。
        y: f32,
        /// 水平滚动量。
        dx: f32,
        /// 垂直滚动量。
        dy: f32,
    },
    /// 派发键盘事件到当前焦点元素。
    Key {
        /// `KeyboardEvent.key`。
        key: String,
        /// `KeyboardEvent.code`。
        code: String,
        /// 事件种类。
        kind: KeyKind,
    },
    /// 更新 CSS 视口尺寸（逻辑像素）。
    ResizeViewport {
        /// CSS 像素宽。
        width: f32,
        /// CSS 像素高。
        height: f32,
    },
    /// 设置设备像素比（物理像素 / CSS 像素）。
    SetDevicePixelRatio {
        /// DPR。
        scale: f32,
    },
    /// 在页面上下文求值一段脚本。
    Eval {
        /// 脚本源码。
        script: String,
    },
}

/// 动作执行结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionOutcome {
    /// JS 侧返回的字符串（结果或空串）。
    pub value: String,
    /// 是否改变了布局输入（视口/DPR/文本内容），下一帧需重布局。
    pub needs_layout: bool,
    /// 是否要求重新渲染（结构/样式变更）。
    pub needs_render: bool,
}

impl ActionOutcome {
    /// 仅带返回值的动作：不强制重布局。
    ///
    /// `needs_render` 保守地置为 `true`（动作可能已通过 JS 改了 DOM/CSS，
    /// 但调用方未显式标注布局输入变化）。
    pub fn value(value: String) -> Self {
        Self {
            value,
            needs_layout: false,
            needs_render: true,
        }
    }

    /// 改变布局输入的动作（视口/DPR）。
    pub fn layout(value: String) -> Self {
        Self {
            value,
            needs_layout: true,
            needs_render: true,
        }
    }
}

/// 帧内各阶段的 CPU 耗时（微秒）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameTimings {
    /// 推进 JS 虚拟时钟。
    pub advance_us: u64,
    /// 样式 + 布局。
    pub layout_us: u64,
    /// 把布局矩形同步进 JS。
    pub rects_us: u64,
    /// 字形/图片光栅与 Scene 组装。
    pub scene_us: u64,
}

impl FrameTimings {
    /// 总耗时（微秒）。
    pub fn total_us(&self) -> u64 {
        self.advance_us + self.layout_us + self.rects_us + self.scene_us
    }
}

/// 一帧的渲染诊断指标。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameMetrics {
    /// 本帧层数。
    pub layers: usize,
    /// 本帧脏区包围盒的像素面积。
    pub dirty_area: u64,
    /// 视口像素面积。
    pub viewport_area: u64,
    /// 本帧脏区的非空矩形列表（设备像素坐标），互不重叠；空列表表示相对上一帧无变化。
    pub dirty_rects: Vec<[f32; 4]>,
}

impl FrameMetrics {
    /// 脏区面积占比（0.0–1.0）；视口面积 0 时返回 0。
    pub fn dirty_ratio(&self) -> f32 {
        if self.viewport_area == 0 {
            return 0.0;
        }
        (self.dirty_area as f32 / self.viewport_area as f32).min(1.0)
    }

    /// 是否存在脏区（相对上一帧有变化）。
    pub fn has_dirty(&self) -> bool {
        !self.dirty_rects.is_empty()
    }
}

/// 宿主闭环：JS 发起的宿主调用。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostCommand {
    /// 命令名（如 `connect` / `plugin:fs|write_text_file`）。
    pub name: String,
    /// JSON 负载文本。
    pub payload: String,
}

/// 宿主闭环：运行时投递给 JS 的事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostEvent {
    /// 事件名。
    pub name: String,
    /// JSON 负载文本（字符串）。
    pub payload_json: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_kind_round_trips_all_variants() {
        let all = [
            PointerKind::PointerDown,
            PointerKind::PointerUp,
            PointerKind::Click,
            PointerKind::DoubleClick,
            PointerKind::ContextMenu,
            PointerKind::PointerMove,
        ];
        for kind in all {
            assert_eq!(PointerKind::from_str(kind.as_str()), Some(kind));
        }
        assert_eq!(PointerKind::from_str("unknown"), None);
        assert_eq!(PointerKind::from_str(""), None);
        assert_eq!(PointerKind::from_str("CLICK"), None);
    }

    #[test]
    fn pointer_kind_uses_pointer_event_only_for_pointer_variants() {
        assert!(PointerKind::PointerDown.uses_pointer_event());
        assert!(PointerKind::PointerUp.uses_pointer_event());
        assert!(PointerKind::PointerMove.uses_pointer_event());
        assert!(!PointerKind::Click.uses_pointer_event());
        assert!(!PointerKind::DoubleClick.uses_pointer_event());
        assert!(!PointerKind::ContextMenu.uses_pointer_event());
    }

    #[test]
    fn key_kind_as_str() {
        assert_eq!(KeyKind::KeyDown.as_str(), "keydown");
        assert_eq!(KeyKind::KeyUp.as_str(), "keyup");
    }

    #[test]
    fn action_outcome_layout_and_value_flags() {
        let value = ActionOutcome::value("ok".to_owned());
        assert_eq!(value.value, "ok");
        assert!(!value.needs_layout);
        assert!(value.needs_render);

        let layout = ActionOutcome::layout(String::new());
        assert!(layout.needs_layout);
        assert!(layout.needs_render);
    }

    #[test]
    fn frame_timings_total_and_default() {
        assert_eq!(FrameTimings::default().total_us(), 0);
        let timings = FrameTimings {
            advance_us: 10,
            layout_us: 20,
            rects_us: 30,
            scene_us: 40,
        };
        assert_eq!(timings.total_us(), 100);
    }

    #[test]
    fn frame_metrics_dirty_ratio_and_has_dirty() {
        let empty = FrameMetrics::default();
        assert_eq!(empty.dirty_ratio(), 0.0);
        assert!(!empty.has_dirty());
        let metrics = FrameMetrics {
            layers: 3,
            dirty_area: 2500,
            viewport_area: 10000,
            dirty_rects: vec![[0.0, 0.0, 50.0, 50.0]],
        };
        assert!((metrics.dirty_ratio() - 0.25).abs() < 1e-6);
        assert!(metrics.has_dirty());
        // 脏区超过视口时夹紧到 1.0。
        let clamped = FrameMetrics {
            dirty_area: 20000,
            ..metrics.clone()
        };
        assert_eq!(clamped.dirty_ratio(), 1.0);
    }
}
