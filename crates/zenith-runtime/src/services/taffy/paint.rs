//! 绘制顺序重排、列表标记与像素取整。

use super::*;

/// 一个被提升到外层绘制上下文的盒（层叠上下文根，或需冒泡的定位盒）。
pub(super) struct LiftedPaintBox {
    /// `z-index`（0 表示定位提升 / 层叠上下文 z=0）。
    z: i32,
    layout_box: LayoutBox,
}

/// 在布局树内按 CSS 2.1 Appendix E 重排绘制顺序：
///
/// - 同级按 `node_to_paint_order` 稳定排序（文档流 0、定位 2）；
/// - `z-index != 0` 的层叠上下文提升到最近的层叠上下文根，按 z 排序；
/// - 定位盒提升到最近的「绘制层根」（定位 / 裁剪 / 原子绘制效果 / 层叠上下文根）。
pub(super) fn paint_order_tree(context: &LayoutContext<'_>, root: &mut LayoutBox) {
    let _ = paint_order_subtree(context, root, true, false);
}

pub(super) fn paint_order_subtree(
    context: &LayoutContext<'_>,
    node: &mut LayoutBox,
    is_root: bool,
    is_flex_or_grid_item: bool,
) -> Vec<LiftedPaintBox> {
    let style = context.style_of(node.node);
    let node_is_sc_root =
        is_root || style.is_some_and(|s| is_stacking_context_root(s, is_flex_or_grid_item));
    let node_is_layer_root = node_is_sc_root || style.is_none_or(is_paint_layer_root);
    let is_flex_or_grid_container = style.is_some_and(|s| {
        matches!(
            s.display,
            Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
        )
    });

    let children = std::mem::take(&mut node.children);
    let mut keyed: Vec<((i32, i32), LayoutBox)> = Vec::with_capacity(children.len());
    let mut pending: Vec<LiftedPaintBox> = Vec::new();
    let node_id = node.node;

    for mut child in children {
        // 伪元素生成盒与宿主盒 node 相同，不能按宿主的 position/z-index 当定位盒提升。
        if child.node == node_id {
            keyed.push(((0, 0), child));
            continue;
        }
        let child_style = context.style_of(child.node);
        let child_is_sc_root =
            child_style.is_some_and(|s| is_stacking_context_root(s, is_flex_or_grid_container));
        let child_z = child_style.and_then(|s| s.z_index).unwrap_or(0);
        let child_positioned = child_style.is_some_and(|s| !matches!(s.position, Position::Static));
        let paint_order = node_to_paint_order(child_style, is_flex_or_grid_container);

        let child_lifted =
            paint_order_subtree(context, &mut child, false, is_flex_or_grid_container);

        if child_is_sc_root && child_z != 0 {
            pending.push(LiftedPaintBox {
                z: child_z,
                layout_box: child,
            });
        } else if !node_is_layer_root && child_positioned {
            pending.push(LiftedPaintBox {
                z: 0,
                layout_box: child,
            });
        } else {
            keyed.push((paint_order, child));
        }

        // 层根吸收子树提升上来的 z==0 定位盒；z!=0 的继续向上冒泡。
        for entry in child_lifted {
            if node_is_layer_root && entry.z == 0 {
                keyed.push(((2, paint_order.1), entry.layout_box));
            } else {
                pending.push(entry);
            }
        }
    }

    keyed.sort_by_key(|(key, _)| *key);

    if node_is_sc_root {
        // 层叠上下文根：负 z 子层叠上下文在前、正 z 在后，各按 z 稳定排序。
        pending.sort_by_key(|entry| entry.z);
        let split = pending.partition_point(|entry| entry.z < 0);
        let mut out_children: Vec<LayoutBox> = Vec::with_capacity(keyed.len() + pending.len());
        let mut pending_iter = pending.into_iter();
        for entry in pending_iter.by_ref().take(split) {
            out_children.push(entry.layout_box);
        }
        out_children.extend(keyed.into_iter().map(|(_, b)| b));
        out_children.extend(pending_iter.map(|entry| entry.layout_box));
        node.children = out_children;
        Vec::new()
    } else {
        node.children = keyed.into_iter().map(|(_, b)| b).collect();
        pending
    }
}

/// 列表项序号（同父元素下、前面的 `display: list-item` 兄弟数 + `<ol start="N">` 起始编号）。
pub(super) fn list_item_index(context: &LayoutContext<'_>, dom_node: NodeId) -> usize {
    let Some(parent) = context.document.parent(dom_node).ok().flatten() else {
        return 0;
    };
    let siblings = context.document.children(parent).unwrap_or(&[]);
    let mut index = 0usize;
    for &sib in siblings {
        if sib == dom_node {
            break;
        }
        if context
            .style_of(sib)
            .is_some_and(|s| s.display == Display::ListItem)
        {
            index += 1;
        }
    }
    if context
        .document
        .element(parent)
        .is_some_and(|e| e.tag_name() == "ol")
        && let Some(start) = context
            .document
            .get_attribute(parent, "start")
            .and_then(|v| v.trim().parse::<i64>().ok())
        && start > 0
    {
        index = index.saturating_add(start as usize).saturating_sub(1);
    }
    index
}

/// 为 `display: list-item` 生成标记文本行（相对 `result` 定位好）。
///
/// `list-style-position: outside` 时标记在边框盒外左侧（符号类留 8px 间距）；
/// `inside` 时为近似（画在内容区左上，我们的 IFC 未把标记并入首行宽度）。
pub(super) fn list_marker_lines(
    context: &LayoutContext<'_>,
    dom_node: NodeId,
    style: &ComputedStyle,
    result: &LayoutBox,
) -> Option<Vec<TextLine>> {
    let index = list_item_index(context, dom_node);
    let (text, is_bullet) = crate::services::layout::list_marker_text(style, index)?;
    let marker_text = if is_bullet && style.list_style_position == ListStylePosition::Inside {
        format!("{text} ")
    } else {
        text
    };
    let text_box = layout_text_node(
        context,
        dom_node,
        &marker_text,
        Some(style),
        0.0,
        0.0,
        4096.0,
        None,
    );
    let mut lines = text_box.text_lines;
    if lines.is_empty() {
        return None;
    }
    let marker_width = lines.first().map(|l| l.width).unwrap_or(0.0);
    let content_top = result.content_rect.y - result.rect.y;
    match style.list_style_position {
        ListStylePosition::Outside => {
            // 标记在边框盒外左侧，右缘贴边框盒左沿；符号类留 8px 间距。
            let x_padding = if is_bullet { 8.0 } else { 0.0 };
            let indent = -(x_padding + marker_width);
            for line in &mut lines {
                line.top_offset = content_top;
                line.align_offset = 0.0;
                line.indent_offset = indent;
            }
        }
        ListStylePosition::Inside => {
            let indent = (result.content_rect.x - result.rect.x).max(0.0);
            for line in &mut lines {
                line.top_offset = content_top;
                line.align_offset = 0.0;
                line.indent_offset = indent;
            }
        }
    }
    Some(lines)
}

/// 把整棵布局树盒几何吸附到设备像素网格（相邻盒共享同一取整边，避免放大后出现缝隙）。
/// 坐标仍是 CSS 像素。
pub(super) fn round_layout_tree(layout_box: &mut LayoutBox, scale: f32) {
    if !(scale > 0.0 && scale.is_finite()) {
        return;
    }
    round_layout_box(layout_box, scale);
}

pub(super) fn round_layout_box(layout_box: &mut LayoutBox, scale: f32) {
    let snap = |v: f32| (v * scale).round() / scale;
    // 边框盒：左右/上下外边缘分别取整（累积设备像素坐标 → 相邻盒共享同一边）。
    let (x0, y0) = (snap(layout_box.rect.x), snap(layout_box.rect.y));
    let (x1, y1) = (
        snap(layout_box.rect.x + layout_box.rect.width),
        snap(layout_box.rect.y + layout_box.rect.height),
    );
    layout_box.rect.x = x0;
    layout_box.rect.y = y0;
    layout_box.rect.width = (x1 - x0).max(0.0);
    layout_box.rect.height = (y1 - y0).max(0.0);
    // 内容盒边缘同样取整（等价于 padding 按设备像素取整）。
    let (cx0, cy0) = (
        snap(layout_box.content_rect.x),
        snap(layout_box.content_rect.y),
    );
    let (cx1, cy1) = (
        snap(layout_box.content_rect.x + layout_box.content_rect.width),
        snap(layout_box.content_rect.y + layout_box.content_rect.height),
    );
    layout_box.content_rect.x = cx0;
    layout_box.content_rect.y = cy0;
    layout_box.content_rect.width = (cx1 - cx0).max(0.0);
    layout_box.content_rect.height = (cy1 - cy0).max(0.0);
    // 边框宽度：非零时至少占 1 设备像素。
    for side in &mut layout_box.border {
        side.width = if side.width > 0.0 {
            (side.width * scale).round().max(1.0) / scale
        } else {
            0.0
        };
    }
    for child in &mut layout_box.children {
        round_layout_box(child, scale);
    }
}
