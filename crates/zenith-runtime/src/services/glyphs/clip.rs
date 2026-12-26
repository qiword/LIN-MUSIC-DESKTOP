//! 裁剪区求交、clip-path 形状解析与颜色类 filter。

use super::*;

/// 两个裁剪区求交：矩形取交；圆角半径优先取与交集矩形相同的一侧。
pub(super) fn intersect_clip(a: ClipRect, b: ClipRect) -> ClipRect {
    let a_rect = a.rect.0;
    let b_rect = b.rect.0;
    let x0 = a_rect[0].max(b_rect[0]);
    let y0 = a_rect[1].max(b_rect[1]);
    let x1 = (a_rect[0] + a_rect[2]).min(b_rect[0] + b_rect[2]);
    let y1 = (a_rect[1] + a_rect[3]).min(b_rect[1] + b_rect[3]);
    let rect = Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0));
    let corner_radii = if rect_approx_eq(a.rect, rect) {
        a.corner_radii
    } else if rect_approx_eq(b.rect, rect) {
        b.corner_radii
    } else {
        a.corner_radii
    };
    ClipRect { rect, corner_radii }
}

pub(super) fn rect_approx_eq(a: Rect, b: Rect) -> bool {
    (a.0[0] - b.0[0]).abs() < 0.01
        && (a.0[1] - b.0[1]).abs() < 0.01
        && (a.0[2] - b.0[2]).abs() < 0.01
        && (a.0[3] - b.0[3]).abs() < 0.01
}

pub(super) fn resolve_clip_length(dimension: &Dimension, basis: f32) -> f32 {
    dimension.resolve_px(basis).unwrap_or(0.0)
}

pub(super) fn resolve_circle_radius(
    radius: &ShapeRadius,
    cx: f32,
    cy: f32,
    width: f32,
    height: f32,
) -> f32 {
    let corner_distances = || {
        [
            (cx * cx + cy * cy).sqrt(),
            ((width - cx) * (width - cx) + cy * cy).sqrt(),
            (cx * cx + (height - cy) * (height - cy)).sqrt(),
            ((width - cx) * (width - cx) + (height - cy) * (height - cy)).sqrt(),
        ]
    };
    match radius {
        ShapeRadius::Length(dimension) => {
            let basis = (width * width + height * height).sqrt() / 2.0_f32.sqrt();
            resolve_clip_length(dimension, basis).max(0.0)
        }
        ShapeRadius::ClosestSide => cx.min(width - cx).min(cy).min(height - cy).max(0.0),
        ShapeRadius::FarthestSide => cx.max(width - cx).max(cy).max(height - cy).max(0.0),
        ShapeRadius::ClosestCorner => corner_distances().into_iter().fold(f32::INFINITY, f32::min),
        ShapeRadius::FarthestCorner => corner_distances().into_iter().fold(0.0_f32, f32::max),
    }
}

pub(super) fn resolve_ellipse_radius(
    radius: &ShapeRadius,
    cx: f32,
    cy: f32,
    width: f32,
    height: f32,
    horizontal: bool,
) -> f32 {
    match radius {
        ShapeRadius::Length(dimension) => {
            let basis = if horizontal { width } else { height };
            resolve_clip_length(dimension, basis).max(0.0)
        }
        ShapeRadius::ClosestSide => {
            if horizontal {
                cx.min(width - cx).max(0.0)
            } else {
                cy.min(height - cy).max(0.0)
            }
        }
        ShapeRadius::FarthestSide => {
            if horizontal {
                cx.max(width - cx).max(0.0)
            } else {
                cy.max(height - cy).max(0.0)
            }
        }
        ShapeRadius::ClosestCorner | ShapeRadius::FarthestCorner => {
            resolve_circle_radius(radius, cx, cy, width, height)
        }
    }
}

pub(super) fn resolve_clip_path(layout_box: &LayoutBox, shape: &ClipPath) -> Option<ClipRect> {
    let box_rect = layout_box.rect;
    if box_rect.width <= 0.0 || box_rect.height <= 0.0 {
        return None;
    }
    match shape {
        ClipPath::Inset {
            top,
            right,
            bottom,
            left,
            round_x,
            round_y,
        } => {
            let top = resolve_clip_length(top, box_rect.height);
            let right = resolve_clip_length(right, box_rect.width);
            let bottom = resolve_clip_length(bottom, box_rect.height);
            let left = resolve_clip_length(left, box_rect.width);
            let width = box_rect.width - left - right;
            let height = box_rect.height - top - bottom;
            if width <= 0.0 || height <= 0.0 {
                return None;
            }
            let max_radius = width.min(height) * 0.5;
            let mut radii = [0.0_f32; 4];
            for index in 0..4 {
                let rx = resolve_clip_length(&round_x[index], box_rect.width);
                let ry = resolve_clip_length(&round_y[index], box_rect.height);
                radii[index] = rx.min(ry).max(0.0).min(max_radius);
            }
            Some(ClipRect {
                rect: Rect::new(box_rect.x + left, box_rect.y + top, width, height),
                corner_radii: radii,
            })
        }
        ClipPath::Circle { center, radius } => {
            let cx = center.0.resolve(box_rect.width);
            let cy = center.1.resolve(box_rect.height);
            let radius = resolve_circle_radius(radius, cx, cy, box_rect.width, box_rect.height);
            if radius <= 0.0 || !radius.is_finite() {
                return None;
            }
            Some(ClipRect {
                rect: Rect::new(
                    box_rect.x + cx - radius,
                    box_rect.y + cy - radius,
                    radius * 2.0,
                    radius * 2.0,
                ),
                corner_radii: [radius; 4],
            })
        }
        ClipPath::Ellipse {
            center,
            radius_x,
            radius_y,
        } => {
            let cx = center.0.resolve(box_rect.width);
            let cy = center.1.resolve(box_rect.height);
            let rx =
                resolve_ellipse_radius(radius_x, cx, cy, box_rect.width, box_rect.height, true);
            let ry =
                resolve_ellipse_radius(radius_y, cx, cy, box_rect.width, box_rect.height, false);
            if rx <= 0.0 || ry <= 0.0 || !rx.is_finite() || !ry.is_finite() {
                return None;
            }
            Some(ClipRect {
                rect: Rect::new(
                    box_rect.x + cx - rx,
                    box_rect.y + cy - ry,
                    rx * 2.0,
                    ry * 2.0,
                ),
                corner_radii: [rx.min(ry); 4],
            })
        }
    }
}

/// 对元素 `filter` 应用颜色类变换到直通颜色（忽略 blur/drop-shadow）。
pub(super) fn filtered_color(color: Rgba, filter: Option<&str>) -> Rgba {
    let Some(filter) = filter else {
        return color;
    };
    let [r, g, b, a] =
        image::apply_css_color_filters_to_color([color.r, color.g, color.b, color.a], filter);
    Rgba { r, g, b, a }
}
