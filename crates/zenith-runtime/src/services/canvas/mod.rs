//! Canvas 2D 命令录制器。
//!
//! 维护 Canvas 2D 绘图状态（fillStyle/strokeStyle/lineWidth/globalAlpha/变换栈/当前路径），
//! 将调用录制成自包含的 [`CanvasCommand`] 序列，后端无需理解状态机。
//!
//! 本模块不依赖图形 API；光栅化默认使用 resvg（`raster`）。

pub mod json;
pub mod raster;
pub mod store;

pub use store::{CanvasStore, SharedCanvasStore};


pub use json::parse_commands;
pub use raster::rasterize;

use crate::domain::canvas::{
    Brush, CanvasCommand, CanvasRect, Color, FillRule, LineCap, LineJoin, LineStyle, PathCommand,
    Transform,
};

/// Canvas 2D 命令录制上下文。
#[derive(Debug, Clone)]
pub struct Canvas2D {
    commands: Vec<CanvasCommand>,
    fill_style: Brush,
    stroke_style: Brush,
    line_style: LineStyle,
    global_alpha: f32,
    transform: Transform,
    stack: Vec<(Brush, Brush, LineStyle, f32, Transform)>,
    path: Vec<PathCommand>,
    /// 当前子路径是否有未闭合段。
    path_open: bool,
}

impl Default for Canvas2D {
    fn default() -> Self {
        Self::new()
    }
}

impl Canvas2D {
    pub fn new() -> Self {
        Self {
            commands: Vec::new(),
            fill_style: Brush::Solid(Color::BLACK),
            stroke_style: Brush::Solid(Color::BLACK),
            line_style: LineStyle::default(),
            global_alpha: 1.0,
            transform: Transform::IDENTITY,
            stack: Vec::new(),
            path: Vec::new(),
            path_open: false,
        }
    }

    // ── 状态 ────────────────────────────────────────────────────────────

    pub fn set_fill_style(&mut self, brush: impl Into<Brush>) {
        self.fill_style = brush.into();
    }

    pub fn set_stroke_style(&mut self, brush: impl Into<Brush>) {
        self.stroke_style = brush.into();
    }

    pub fn set_line_width(&mut self, width: f32) {
        self.line_style.width = width;
    }

    pub fn set_line_cap(&mut self, cap: LineCap) {
        self.line_style.cap = cap;
    }

    pub fn set_line_join(&mut self, join: LineJoin) {
        self.line_style.join = join;
    }

    pub fn set_global_alpha(&mut self, alpha: f32) {
        self.global_alpha = if alpha.is_nan() {
            1.0
        } else {
            alpha.clamp(0.0, 1.0)
        };
    }

    pub fn global_alpha(&self) -> f32 {
        self.global_alpha
    }

    /// 右乘当前变换（等价于 `ctx.transform(a,b,c,d,e,f)`）。
    pub fn transform(&mut self, affine: Transform) {
        self.transform = self.transform.then(affine);
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        self.transform(Transform::translation(dx, dy));
    }

    pub fn scale(&mut self, sx: f32, sy: f32) {
        self.transform(Transform::scaling(sx, sy));
    }

    pub fn save(&mut self) {
        self.stack.push((
            self.fill_style.clone(),
            self.stroke_style.clone(),
            self.line_style,
            self.global_alpha,
            self.transform,
        ));
    }

    pub fn restore(&mut self) {
        if let Some((fill, stroke, line, alpha, transform)) = self.stack.pop() {
            self.fill_style = fill;
            self.stroke_style = stroke;
            self.line_style = line;
            self.global_alpha = alpha;
            self.transform = transform;
        }
    }

    // ── 路径 ────────────────────────────────────────────────────────────

    pub fn begin_path(&mut self) {
        self.path.clear();
        self.path_open = false;
    }

    pub fn move_to(&mut self, x: f32, y: f32) {
        self.path.push(PathCommand::MoveTo(x, y));
        self.path_open = true;
    }

    pub fn line_to(&mut self, x: f32, y: f32) {
        self.path.push(PathCommand::LineTo(x, y));
        self.path_open = true;
    }

    pub fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.path.push(PathCommand::QuadTo { cx, cy, x, y });
        self.path_open = true;
    }

    pub fn cubic_to(&mut self, c1x: f32, c1y: f32, c2x: f32, c2y: f32, x: f32, y: f32) {
        self.path.push(PathCommand::CubicTo {
            c1x,
            c1y,
            c2x,
            c2y,
            x,
            y,
        });
        self.path_open = true;
    }

    pub fn close_path(&mut self) {
        self.path.push(PathCommand::Close);
        self.path_open = false;
    }

    // ── 绘制 ────────────────────────────────────────────────────────────

    pub fn clear_rect(&mut self, x: f32, y: f32, width: f32, height: f32) {
        self.commands.push(CanvasCommand::ClearRect {
            rect: CanvasRect::new(x, y, width, height),
        });
    }

    pub fn fill_rect(&mut self, x: f32, y: f32, width: f32, height: f32) {
        self.commands.push(CanvasCommand::FillRect {
            rect: CanvasRect::new(x, y, width, height),
            brush: self.fill_style.clone(),
            transform: self.transform,
            alpha: self.global_alpha,
        });
    }

    pub fn stroke_rect(&mut self, x: f32, y: f32, width: f32, height: f32) {
        self.commands.push(CanvasCommand::StrokeRect {
            rect: CanvasRect::new(x, y, width, height),
            brush: self.stroke_style.clone(),
            line: self.line_style,
            transform: self.transform,
            alpha: self.global_alpha,
        });
    }

    pub fn fill(&mut self) {
        self.fill_with_rule(FillRule::NonZero);
    }

    pub fn fill_with_rule(&mut self, rule: FillRule) {
        if self.path.is_empty() {
            return;
        }
        self.commands.push(CanvasCommand::FillPath {
            path: self.path.clone(),
            brush: self.fill_style.clone(),
            rule,
            transform: self.transform,
            alpha: self.global_alpha,
        });
    }

    pub fn stroke(&mut self) {
        if self.path.is_empty() {
            return;
        }
        self.commands.push(CanvasCommand::StrokePath {
            path: self.path.clone(),
            brush: self.stroke_style.clone(),
            line: self.line_style,
            transform: self.transform,
            alpha: self.global_alpha,
        });
    }

    // ── 输出 ────────────────────────────────────────────────────────────

    pub fn commands(&self) -> &[CanvasCommand] {
        &self.commands
    }

    /// 取走录制的命令（清空当前序列）。
    pub fn take_commands(&mut self) -> Vec<CanvasCommand> {
        std::mem::take(&mut self.commands)
    }

    pub fn clear_commands(&mut self) {
        self.commands.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    pub fn path_open(&self) -> bool {
        self.path_open
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::panic)]
    use super::*;

    #[test]
    fn fill_rect_snapshots_style_and_transform() {
        let mut ctx = Canvas2D::new();
        ctx.set_fill_style(Color::from_u8(255, 0, 0, 255));
        ctx.set_global_alpha(0.5);
        ctx.translate(10.0, 20.0);
        ctx.fill_rect(1.0, 2.0, 3.0, 4.0);

        let commands = ctx.commands();
        assert_eq!(commands.len(), 1);
        match &commands[0] {
            CanvasCommand::FillRect {
                rect,
                brush,
                transform,
                alpha,
            } => {
                assert_eq!(*rect, CanvasRect::new(1.0, 2.0, 3.0, 4.0));
                assert_eq!(*brush, Brush::Solid(Color::from_u8(255, 0, 0, 255)));
                assert_eq!(*transform, Transform::translation(10.0, 20.0));
                assert_eq!(*alpha, 0.5);
            }
            _ => panic!("期望 FillRect"),
        }
    }

    #[test]
    fn save_restore_restores_state_but_not_commands() {
        let mut ctx = Canvas2D::new();
        ctx.set_fill_style(Color::BLUE);
        ctx.set_global_alpha(0.25);
        ctx.save();
        ctx.set_fill_style(Color::WHITE);
        ctx.set_global_alpha(1.0);
        ctx.fill_rect(0.0, 0.0, 1.0, 1.0);
        ctx.restore();
        ctx.fill_rect(0.0, 0.0, 1.0, 1.0);

        let commands = ctx.commands();
        assert_eq!(commands.len(), 2);
        match (&commands[0], &commands[1]) {
            (
                CanvasCommand::FillRect {
                    brush: first,
                    alpha: a1,
                    ..
                },
                CanvasCommand::FillRect {
                    brush: second,
                    alpha: a2,
                    ..
                },
            ) => {
                assert_eq!(*first, Brush::Solid(Color::WHITE));
                assert_eq!(*a1, 1.0);
                assert_eq!(*second, Brush::Solid(Color::BLUE));
                assert_eq!(*a2, 0.25);
            }
            _ => panic!("期望两个 FillRect"),
        }
    }

    #[test]
    fn empty_path_does_not_emit_fill() {
        let mut ctx = Canvas2D::new();
        ctx.fill();
        ctx.stroke();
        assert!(ctx.is_empty());
    }

    #[test]
    fn path_records_segments_and_fill() {
        let mut ctx = Canvas2D::new();
        ctx.begin_path();
        ctx.move_to(0.0, 0.0);
        ctx.line_to(10.0, 0.0);
        ctx.line_to(10.0, 10.0);
        ctx.close_path();
        ctx.fill();

        assert_eq!(ctx.commands().len(), 1);
        match &ctx.commands()[0] {
            CanvasCommand::FillPath { path, .. } => assert_eq!(path.len(), 4),
            _ => panic!("期望 FillPath"),
        }
    }

    #[test]
    fn take_commands_drains() {
        let mut ctx = Canvas2D::new();
        ctx.fill_rect(0.0, 0.0, 1.0, 1.0);
        assert_eq!(ctx.take_commands().len(), 1);
        assert!(ctx.is_empty());
    }
}
