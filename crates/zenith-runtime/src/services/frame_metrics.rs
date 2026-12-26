//! 帧诊断：基于相邻两帧 [`Scene`] 的差异估算脏区（仅用于诊断统计）。
//!
//! Scene 仍是整帧重建，这里只统计「相对上一帧变了哪些层」，用于 FPS/脏区占比。

use crate::ports::{Layer, Rect, Scene};

use crate::core::FrameMetrics;

/// 计算相对 `previous` 的脏区指标。
///
/// 按层索引比较 `rect` / `content` / `clip` / `blend_mode` / `transform`；
/// 变化层的旧、新位置计为脏区，层数增减同样计入。
pub fn diff_scene(previous: Option<&Scene>, current: &Scene) -> FrameMetrics {
    let viewport_area = current.size[0] as u64 * current.size[1] as u64;
    let layers = current.layers.len();
    let full_viewport = || FrameMetrics {
        layers,
        dirty_area: viewport_area,
        viewport_area,
        dirty_rects: if viewport_area > 0 {
            vec![[0.0, 0.0, current.size[0] as f32, current.size[1] as f32]]
        } else {
            Vec::new()
        },
    };
    let Some(previous) = previous else {
        // 首帧：整个视口都算脏。
        return full_viewport();
    };
    if previous.size != current.size {
        // 尺寸变化：整体重画。
        return full_viewport();
    }

    let mut dirty: Option<Rect> = None;
    let mut dirty_rects: Vec<Rect> = Vec::new();
    let mut push_dirty = |rect: Rect| {
        dirty = Some(match dirty {
            Some(acc) => union_rect(acc, rect),
            None => rect,
        });
        if !rect.is_empty() {
            dirty_rects.push(rect);
        }
    };
    let common = previous.layers.len().min(current.layers.len());
    for index in 0..common {
        let before = &previous.layers[index];
        let after = &current.layers[index];
        if layers_equal(before, after) {
            continue;
        }
        // 变化层的旧、新位置分别记为脏区（旧位置需要擦掉，新位置要重画）。
        push_dirty(before.rect);
        push_dirty(after.rect);
    }
    // 多出 / 去掉的层。
    for layer in previous.layers.iter().skip(common) {
        push_dirty(layer.rect);
    }
    for layer in current.layers.iter().skip(common) {
        push_dirty(layer.rect);
    }
    let dirty_rects = merge_dirty_rects(&dirty_rects);

    let dirty_area = dirty.map(area_of).unwrap_or(0).min(viewport_area);
    FrameMetrics {
        layers,
        dirty_area,
        viewport_area,
        dirty_rects: dirty_rects.into_iter().map(|rect| rect.0).collect(),
    }
}

/// 把重叠/相接的脏区矩形反复合并成互不重叠的矩形。
///
/// 层数少时 O(n²) 可接受。
fn merge_dirty_rects(rects: &[Rect]) -> Vec<Rect> {
    let mut merged: Vec<Rect> = Vec::with_capacity(rects.len());
    for &rect in rects {
        if rect.is_empty() {
            continue;
        }
        let mut cur = rect;
        let mut changed = true;
        while changed {
            changed = false;
            let mut index = 0;
            while index < merged.len() {
                if rects_touch(&merged[index], &cur) {
                    cur = union_rect(merged.swap_remove(index), cur);
                    changed = true;
                } else {
                    index += 1;
                }
            }
        }
        merged.push(cur);
    }
    merged
}

/// 两个矩形相交或边相接（含共享边）视为可合并。
fn rects_touch(a: &Rect, b: &Rect) -> bool {
    let a_right = a.0[0] + a.0[2];
    let a_bottom = a.0[1] + a.0[3];
    let b_right = b.0[0] + b.0[2];
    let b_bottom = b.0[1] + b.0[3];
    a.0[0] <= b_right && b.0[0] <= a_right && a.0[1] <= b_bottom && b.0[1] <= a_bottom
}

fn layers_equal(a: &Layer, b: &Layer) -> bool {
    a.rect == b.rect
        && a.content == b.content
        && a.clip == b.clip
        && a.blend_mode == b.blend_mode
        && a.transform == b.transform
}

fn union_rect(a: Rect, b: Rect) -> Rect {
    let left = a.0[0].min(b.0[0]);
    let top = a.0[1].min(b.0[1]);
    let right = (a.0[0] + a.0[2]).max(b.0[0] + b.0[2]);
    let bottom = (a.0[1] + a.0[3]).max(b.0[1] + b.0[3]);
    Rect::new(left, top, (right - left).max(0.0), (bottom - top).max(0.0))
}

fn area_of(rect: Rect) -> u64 {
    let width = rect.0[2].max(0.0);
    let height = rect.0[3].max(0.0);
    (width * height).round() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::{BlendMode, Color, LayerContent};

    fn layer_at(x: f32, y: f32, w: f32, h: f32, r: f32) -> Layer {
        Layer::solid(Rect::new(x, y, w, h), Color::rgb(r, 0.0, 0.0))
    }

    #[test]
    fn first_frame_is_fully_dirty() {
        let mut scene = Scene::new(100, 50);
        scene.push(layer_at(0.0, 0.0, 10.0, 10.0, 1.0));
        let metrics = diff_scene(None, &scene);
        assert_eq!(metrics.dirty_area, 5000);
        assert_eq!(metrics.viewport_area, 5000);
        assert!((metrics.dirty_ratio() - 1.0).abs() < 1e-6);
        assert_eq!(metrics.layers, 1);
    }

    #[test]
    fn identical_frames_have_zero_dirty_area() {
        let mut scene = Scene::new(100, 50);
        scene.push(layer_at(0.0, 0.0, 10.0, 10.0, 1.0));
        scene.push(layer_at(20.0, 20.0, 30.0, 10.0, 2.0));
        let metrics = diff_scene(Some(&scene), &scene);
        assert_eq!(metrics.dirty_area, 0, "相同两帧不应有脏区");
        assert_eq!(metrics.dirty_ratio(), 0.0);
    }

    #[test]
    fn moved_single_layer_marks_union_of_old_and_new_position() {
        let mut before = Scene::new(100, 100);
        before.push(layer_at(0.0, 0.0, 10.0, 10.0, 1.0));
        let mut after = Scene::new(100, 100);
        after.push(layer_at(50.0, 50.0, 10.0, 10.0, 1.0));
        let metrics = diff_scene(Some(&before), &after);
        // 脏区 = 旧位置 ∪ 新位置 = 60x60。
        assert_eq!(metrics.dirty_area, 60 * 60);
    }

    #[test]
    fn extra_and_removed_layers_count_as_dirty() {
        let mut before = Scene::new(100, 100);
        before.push(layer_at(0.0, 0.0, 10.0, 10.0, 1.0));
        let mut after = Scene::new(100, 100);
        after.push(layer_at(0.0, 0.0, 10.0, 10.0, 1.0));
        after.push(layer_at(0.0, 0.0, 40.0, 40.0, 1.0));
        let metrics = diff_scene(Some(&before), &after);
        assert_eq!(metrics.dirty_area, 40 * 40);

        // 反向：层被删掉。
        let metrics = diff_scene(Some(&after), &before);
        assert_eq!(metrics.dirty_area, 40 * 40);
    }

    #[test]
    fn size_change_is_fully_dirty() {
        let before = Scene::new(100, 100);
        let after = Scene::new(200, 100);
        let metrics = diff_scene(Some(&before), &after);
        assert_eq!(metrics.dirty_area, 200 * 100);
    }

    #[test]
    fn content_change_marks_layer_dirty() {
        let mut before = Scene::new(100, 100);
        before.push(Layer::solid(
            Rect::new(10.0, 10.0, 10.0, 10.0),
            Color::rgb(1.0, 0.0, 0.0),
        ));
        let mut after = Scene::new(100, 100);
        after.push(Layer::solid(
            Rect::new(10.0, 10.0, 10.0, 10.0),
            Color::rgb(0.0, 1.0, 0.0),
        ));
        let metrics = diff_scene(Some(&before), &after);
        assert_eq!(metrics.dirty_area, 10 * 10);
        // 混合模式变化同样触发。
        let mut blended = after.clone();
        blended.layers[0].blend_mode = BlendMode::Multiply;
        blended.layers[0].content = LayerContent::Solid(Color::rgb(0.0, 1.0, 0.0));
        let metrics = diff_scene(Some(&after), &blended);
        assert_eq!(metrics.dirty_area, 10 * 10);
    }

    #[test]
    fn dirty_rects_are_listed_and_merged() {
        let mut before = Scene::new(100, 100);
        before.push(layer_at(0.0, 0.0, 10.0, 10.0, 1.0));
        before.push(layer_at(50.0, 50.0, 10.0, 10.0, 1.0));
        let mut after = Scene::new(100, 100);
        // 两个不相邻层分别变化：应保留两个独立脏区矩形。
        after.push(layer_at(0.0, 0.0, 10.0, 10.0, 9.0));
        after.push(layer_at(50.0, 50.0, 10.0, 10.0, 9.0));
        let metrics = diff_scene(Some(&before), &after);
        assert_eq!(metrics.dirty_rects.len(), 2, "不相邻的脏区应保留为两个矩形");
        // `dirty_area` 是包围盒面积（两点包围盒 60x60），而 `dirty_rects` 是两个 10x10。
        assert_eq!(metrics.dirty_area, 60 * 60);

        // 相同两帧：无脏区矩形。
        let metrics = diff_scene(Some(&after), &after);
        assert!(metrics.dirty_rects.is_empty());
        assert!(!metrics.has_dirty());

        // 首帧：整幅视口一个脏区。
        let metrics = diff_scene(None, &after);
        assert_eq!(metrics.dirty_rects, vec![[0.0, 0.0, 100.0, 100.0]]);
    }
}
