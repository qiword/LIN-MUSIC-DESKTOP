//! Taffy 布局结果回写为 LayoutBox 及替换/表单固有尺寸。

use super::*;

/// 把 taffy 布局结果回写成 [`LayoutBox`]，坐标为绝对坐标。
pub(super) fn convert_box(
    context: &LayoutContext<'_>,
    tree: &TaffyTree<TextLeaf>,
    taffy_of: &HashMap<NodeId, taffy::NodeId>,
    dom_node: NodeId,
    parent_origin: (f32, f32),
    viewport: (f32, f32),
) -> Option<LayoutBox> {
    // `display: none` 的节点不进入布局树，也不递归其 DOM 子节点。
    // （taffy 节点缓存可能仍保留其旧布局，继续 convert 会把旧子盒按隐藏节点原点
    // 输出，造成「幽灵」错位残留。）
    if context
        .style_of(dom_node)
        .is_some_and(|style| style.display == Display::None)
    {
        return None;
    }
    let taffy_node = *taffy_of.get(&dom_node)?;
    let layout = tree.layout(taffy_node).ok()?;
    let origin = (
        parent_origin.0 + layout.location.x,
        parent_origin.1 + layout.location.y,
    );
    let rect = LayoutRect {
        x: origin.0,
        y: origin.1,
        width: layout.size.width,
        height: layout.size.height,
    };

    match context.document.node(dom_node).map(|node| node.kind()) {
        Some(NodeKind::Text(text)) => {
            let parent_style = nearest_element_style(context, dom_node);
            let width = layout.size.width.max(0.0);
            let mut text_box = layout_text_node(
                context,
                dom_node,
                text,
                parent_style,
                origin.0,
                origin.1,
                width,
                Some(width),
            );
            text_box.rect = rect;
            text_box.content_rect = rect;
            Some(text_box)
        }
        Some(NodeKind::Element(_)) => {
            let fallback_style: ComputedStyle;
            let style = match context.style_of(dom_node) {
                Some(style) => style,
                None => {
                    fallback_style = ComputedStyle::default();
                    &fallback_style
                }
            };
            let content_rect = LayoutRect {
                x: origin.0 + layout.padding.left,
                y: origin.1 + layout.padding.top,
                width: layout.content_box_width().max(0.0),
                height: layout.content_box_height().max(0.0),
            };
            let plan = plan_children(context, dom_node, style);
            let has_runs = plan.iter().any(|item| matches!(item, ChildPlan::Run(_)));
            let only_run = plan.len() == 1 && has_runs;
            let has_pseudo = style
                .before
                .as_deref()
                .is_some_and(|pseudo| !matches!(pseudo.display, Display::None))
                || style
                    .after
                    .as_deref()
                    .is_some_and(|pseudo| !matches!(pseudo.display, Display::None));
            // 生成内容伪元素盒：::before 在最前、::after 在最后。
            let mut pseudo_before: Option<LayoutBox> = None;
            let mut pseudo_after: Option<LayoutBox> = None;
            let mut run_leaves: Vec<taffy::NodeId> = Vec::new();
            if has_runs || has_pseudo {
                let taffy_children = tree.children(taffy_node).unwrap_or_default();
                for &pid in &taffy_children {
                    let Some(leaf) = tree.get_node_context(pid) else {
                        continue;
                    };
                    if has_runs && leaf.inline_run.is_some() {
                        run_leaves.push(pid);
                    }
                    let Some(kind) = leaf.pseudo else { continue };
                    let Ok(playout) = tree.layout(pid) else {
                        continue;
                    };
                    let prect = LayoutRect::new(
                        origin.0 + playout.location.x,
                        origin.1 + playout.location.y,
                        playout.size.width.max(0.0),
                        playout.size.height.max(0.0),
                    );
                    let pseudo_style = &leaf.parent_style;
                    let content_rect = LayoutRect::new(
                        prect.x + playout.padding.left,
                        prect.y + playout.padding.top,
                        playout.content_box_width().max(0.0),
                        playout.content_box_height().max(0.0),
                    );
                    let pbox = element_layout_box(
                        context,
                        dom_node,
                        pseudo_style,
                        prect,
                        content_rect,
                        viewport,
                        Vec::new(),
                        Vec::new(),
                    );
                    match kind {
                        PseudoKind::Before => pseudo_before = Some(pbox),
                        PseudoKind::After => pseudo_after = Some(pbox),
                    }
                }
            }
            let mut run_index = 0usize;
            let mut children = Vec::with_capacity(plan.len() + usize::from(has_pseudo) * 2);
            if let Some(before) = pseudo_before.take() {
                children.push(before);
            }
            for item in &plan {
                match item {
                    ChildPlan::Dom(child) => {
                        if let Some(child_box) =
                            convert_box(context, tree, taffy_of, *child, origin, viewport)
                        {
                            children.push(child_box);
                        }
                    }
                    ChildPlan::Run(run_children) => {
                        let leaf_id = run_leaves.get(run_index).copied();
                        run_index += 1;
                        let leaf_layout = leaf_id.and_then(|id| tree.layout(id).ok());
                        let (run_x, run_y, run_width) = match &leaf_layout {
                            Some(l) => (
                                origin.0 + l.location.x,
                                origin.1 + l.location.y,
                                l.size.width.max(0.0),
                            ),
                            None => (
                                origin.0 + layout.padding.left,
                                origin.1 + layout.padding.top,
                                layout.content_box_width().max(0.0),
                            ),
                        };
                        let inline_result = crate::services::inline::layout_inline(
                            context,
                            dom_node,
                            run_children,
                            (run_x, run_y),
                            run_width,
                            viewport,
                        );
                        if only_run {
                            // 容器只有 inline 子内容：直接作为容器子盒。
                            children.extend(inline_result.boxes);
                        } else {
                            children.push(anonymous_block_box(
                                anonymous_node_id(),
                                LayoutRect::new(run_x, run_y, run_width, inline_result.height),
                                inline_result.boxes,
                            ));
                        }
                    }
                }
            }
            if let Some(after) = pseudo_after.take() {
                children.push(after);
            }
            // 表格根：单元格/离格后代是 table taffy grid 的直属子节点；
            // 行/行组/列元素不生成布局盒。
            if matches!(style.display, Display::Table | Display::InlineTable) {
                children.clear();
                let structure = collect_table_structure(context, dom_node, style, viewport);
                for cell in &structure.cells {
                    if let Some(cell_box) =
                        convert_box(context, tree, taffy_of, cell.dom, origin, viewport)
                    {
                        children.push(cell_box);
                    }
                }
                for &oof in &structure.oof {
                    if let Some(child_box) =
                        convert_box(context, tree, taffy_of, oof, origin, viewport)
                    {
                        children.push(child_box);
                    }
                }
            }
            // `text-align`：非 flex/grid 容器内直属文本节点按内容区宽度对齐平移。
            // IFC 运行已在行内布局时处理对齐/缩进，不重复平移。
            if !has_runs
                && !matches!(
                    style.display,
                    Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
                )
            {
                let content_width = layout.content_box_width().max(0.0);
                let mut indent_pending = true;
                for child_box in &mut children {
                    let is_text = context
                        .document
                        .node(child_box.node)
                        .is_some_and(|node| matches!(node.kind(), NodeKind::Text(_)));
                    if !is_text {
                        continue;
                    }
                    if indent_pending {
                        indent_pending = false;
                        let indent = style
                            .text_indent
                            .resolve_px_with_viewport(content_width, viewport.0, viewport.1)
                            .unwrap_or(0.0);
                        if indent != 0.0
                            && let Some(line) = child_box.text_lines.first_mut()
                        {
                            line.indent_offset += indent;
                        }
                    }
                    let dx =
                        text_align_offset(style.text_align, content_width, child_box.rect.width);
                    if dx != 0.0 {
                        translate_box(child_box, dx, 0.0);
                    }
                }
            }
            // 绘制顺序由 `paint_order_tree` 统一重排（层级 + z-index/层叠上下文）。
            // `<input>` 在块/弹性盒里渲染当前值或 placeholder。
            // `content_rect` 是绝对坐标，text_lines 需相对元素盒，故先减 `rect`。
            let rel_content = LayoutRect::new(
                content_rect.x - rect.x,
                content_rect.y - rect.y,
                content_rect.width,
                content_rect.height,
            );
            let text_layout =
                crate::services::inline::input_text_lines(context, dom_node, style, rel_content);
            let mut result = element_layout_box(
                context,
                dom_node,
                style,
                rect,
                content_rect,
                viewport,
                children,
                text_layout.lines,
            );
            result.caret = text_layout.caret;
            // 垂直滚动条：在子盒尚未按 scrollTop 平移前，用子盒最大底缘算内容高度。
            let scroll_offset = context
                .document
                .scroll_offset(dom_node)
                .unwrap_or((0.0, 0.0));
            result.scrollbar = compute_scrollbar(&result, style, scroll_offset.1);
            // 滚动容器：子盒按 scrollTop/scrollLeft 平移，根节点自身位置不变。
            // 裁剪由 display list 的祖先 overflow clip 负责。
            if result.clips_overflow {
                let (left, top) = scroll_offset;
                if left != 0.0 || top != 0.0 {
                    for child in &mut result.children {
                        translate_box(child, -left, -top);
                    }
                }
            }
            // 列表项标记：`display: list-item` 时按 `list-style-type` 生成标记行。
            if style.display == Display::ListItem
                && let Some(marker_lines) = list_marker_lines(context, dom_node, style, &result)
            {
                result.text_lines.extend(marker_lines);
            }
            if style.position == Position::Fixed
                && !has_containing_block_ancestor(context, dom_node)
            {
                apply_fixed_position(&mut result, style, viewport);
            }
            // `transform: translate(...)`：仅把盒子及其子树整体平移。
            let dx = style
                .translate
                .x
                .resolve_px_with_viewport(result.rect.width, viewport.0, viewport.1)
                .unwrap_or(0.0);
            let dy = style
                .translate
                .y
                .resolve_px_with_viewport(result.rect.height, viewport.0, viewport.1)
                .unwrap_or(0.0);
            if dx != 0.0 || dy != 0.0 {
                translate_box(&mut result, dx, dy);
            }
            Some(result)
        }
        _ => None,
    }
}

/// `fixed` 定位：忽略流内位置，按视口四边偏移重新放置（含子树整体平移）。
pub(super) fn apply_fixed_position(
    layout_box: &mut LayoutBox,
    style: &ComputedStyle,
    viewport: (f32, f32),
) {
    let width = layout_box.rect.width;
    let height = layout_box.rect.height;
    let left = style
        .inset
        .left
        .resolve_px_with_viewport(viewport.0, viewport.0, viewport.1);
    let right = style
        .inset
        .right
        .resolve_px_with_viewport(viewport.0, viewport.0, viewport.1);
    let top = style
        .inset
        .top
        .resolve_px_with_viewport(viewport.1, viewport.0, viewport.1);
    let bottom = style
        .inset
        .bottom
        .resolve_px_with_viewport(viewport.1, viewport.0, viewport.1);
    let target_x = match (left, right) {
        (Some(left), _) => left,
        (None, Some(right)) => viewport.0 - right - width,
        _ => layout_box.rect.x,
    };
    let target_y = match (top, bottom) {
        (Some(top), _) => top,
        (None, Some(bottom)) => viewport.1 - bottom - height,
        _ => layout_box.rect.y,
    };
    let dx = target_x - layout_box.rect.x;
    let dy = target_y - layout_box.rect.y;
    if dx != 0.0 || dy != 0.0 {
        translate_box(layout_box, dx, dy);
    }
}

/// 父容器内容宽度（用于 inline `<svg>` / 表单控件的百分比与固有尺寸推导）。
pub(super) fn parent_content_width(
    context: &LayoutContext<'_>,
    dom_node: NodeId,
    viewport: (f32, f32),
) -> f32 {
    let Some(parent) = context.document.parent(dom_node).ok().flatten() else {
        return viewport.0.max(0.0);
    };
    let Some(style) = context.style_of(parent) else {
        return viewport.0.max(0.0);
    };
    let base = style
        .width
        .resolve_px_with_viewport(viewport.0, viewport.0, viewport.1)
        .unwrap_or(viewport.0);
    (base - cell_horizontal_padding_border(style, viewport)).max(0.0)
}

/// 表单控件（文本 input / 空 textarea）的固有宽度回退（按 UA `size` / `cols` 近似）。
pub(super) fn apply_form_control_intrinsic_size(
    context: &LayoutContext<'_>,
    dom_node: NodeId,
    style: &mut TaffyStyle,
    dom_style: &ComputedStyle,
    viewport: (f32, f32),
) {
    let Some(kind) =
        crate::services::inline::form_control_layout_kind(context, dom_node, dom_style)
    else {
        return;
    };
    if !style.size.width.is_auto() {
        return;
    }
    let (content_width, _) = crate::services::inline::form_control_content_size(
        context, dom_node, dom_style, kind, None,
    );
    let pad_border = cell_horizontal_padding_border(dom_style, viewport);
    let mut width = content_width
        + if matches!(dom_style.box_sizing, BoxSizing::BorderBox) {
            pad_border
        } else {
            0.0
        };
    let available = parent_content_width(context, dom_node, viewport);
    if available > 0.0 {
        width = width.min(available);
    }
    style.size.width = TaffyDimension::length(width.max(0.0));
}

pub(super) fn apply_svg_intrinsic_size(
    context: &LayoutContext<'_>,
    dom_node: NodeId,
    style: &mut TaffyStyle,
) {
    use crate::domain::svg::{SvgIntrinsic, SvgLength};
    let Some(element) = context.document.element(dom_node) else {
        return;
    };
    if element.tag_name() != "svg" {
        return;
    }
    let intrinsic = SvgIntrinsic::from_document(context.document, dom_node);

    let parent_style = context
        .document
        .parent(dom_node)
        .ok()
        .flatten()
        .and_then(|p| context.style_of(p));

    // 父级高度 definite 时，svg 百分比高度按父级高度解析（保留 taffy percent + viewBox 比例）。
    let parent_height_definite = parent_style
        .map(|ps| !matches!(&ps.height, Dimension::Auto))
        .unwrap_or(false);
    if parent_height_definite && matches!(intrinsic.height, SvgLength::Percent(_)) {
        if style.size.height.is_auto()
            && let SvgLength::Percent(p) = intrinsic.height
        {
            style.size.height = TaffyDimension::percent(p / 100.0);
        }
        if style.size.width.is_auto()
            && let Some(r) = intrinsic.aspect_ratio()
        {
            style.aspect_ratio = Some(r);
        }
        return;
    }

    // 父级高度 indefinite 时，svg 百分比尺寸按父级宽度解析。
    let available_width = parent_style
        .map(|ps| match &ps.width {
            Dimension::Px(px) => *px,
            _ => 0.0,
        })
        .unwrap_or(0.0);

    // 任一维度为 auto 时用统一模型推导 used 尺寸（百分比按父级宽度，viewBox 只提供比例）。
    if style.size.width.is_auto() || style.size.height.is_auto() {
        let css_width = match style.size.width.expand() {
            taffy::style::ExpandedDimension::Length(v) => Some(v),
            _ => None,
        };
        let css_height = match style.size.height.expand() {
            taffy::style::ExpandedDimension::Length(v) => Some(v),
            _ => None,
        };
        let used = crate::domain::svg::resolve_svg_used_size(
            &intrinsic,
            css_width,
            css_height,
            available_width,
            (0.0, 0.0),
        );
        if style.size.width.is_auto() {
            style.size.width = TaffyDimension::length(used.width);
        }
        if style.size.height.is_auto() {
            style.size.height = TaffyDimension::length(used.height);
        }
    }
}

/// `<img>` 的固有尺寸：宽/高为 `auto` 时按自然尺寸补齐（另一边由 aspect-ratio 推导）。
///
/// 图片尚未下载时保持 0 尺寸，并把 URL 登记到共享表由宿主解析。
pub(super) fn apply_img_intrinsic_size(
    context: &LayoutContext<'_>,
    dom_node: NodeId,
    style: &mut TaffyStyle,
) {
    let Some(element) = context.document.element(dom_node) else {
        return;
    };
    if element.tag_name() != "img" {
        return;
    }
    let width_auto = style.size.width.is_auto();
    let height_auto = style.size.height.is_auto();
    if !width_auto && !height_auto {
        return;
    }
    let Some(src) = context.document.get_attribute(dom_node, "src") else {
        return;
    };
    let src = src.trim();
    if src.is_empty() {
        return;
    }
    let Some((natural_width, natural_height)) = context.image_intrinsic_size(src) else {
        return;
    };
    if natural_width <= 0.0 || natural_height <= 0.0 {
        return;
    }
    if style.aspect_ratio.is_none() {
        style.aspect_ratio = Some(natural_width / natural_height);
    }
    if width_auto && height_auto {
        style.size.width = TaffyDimension::length(natural_width);
    }
}

pub(super) fn translate_box(layout_box: &mut LayoutBox, dx: f32, dy: f32) {
    layout_box.rect.x += dx;
    layout_box.rect.y += dy;
    layout_box.content_rect.x += dx;
    layout_box.content_rect.y += dy;
    if let Some(scrollbar) = &mut layout_box.scrollbar {
        scrollbar.track.x += dx;
        scrollbar.track.y += dy;
        scrollbar.thumb.x += dx;
        scrollbar.thumb.y += dy;
    }
    for child in &mut layout_box.children {
        translate_box(child, dx, dy);
    }
}

/// 默认垂直滚动条宽度（CSS 像素）。
const SCROLLBAR_WIDTH: f32 = 6.0;
/// 滑块最小高度（CSS 像素）。
const SCROLLBAR_MIN_THUMB: f32 = 24.0;
/// 轨道底色（低透明中性灰）。
const SCROLLBAR_TRACK_COLOR: Rgba = Rgba {
    r: 128,
    g: 128,
    b: 128,
    a: 36,
};
/// 滑块底色。
const SCROLLBAR_THUMB_COLOR: Rgba = Rgba {
    r: 128,
    g: 128,
    b: 128,
    a: 140,
};

/// 为 `overflow-y: auto | scroll` 且内容超出的滚动容器生成垂直滚动条几何。
fn compute_scrollbar(
    layout_box: &LayoutBox,
    style: &ComputedStyle,
    scroll_top: f32,
) -> Option<ScrollbarBox> {
    if !matches!(style.overflow_y, Overflow::Auto | Overflow::Scroll) {
        return None;
    }
    let viewport_height = layout_box.content_rect.height;
    if viewport_height <= 0.0 {
        return None;
    }
    // 此时子盒未按 scrollTop 平移，直接取最大底缘算内容高度。
    let content_bottom = layout_box
        .children
        .iter()
        .map(|child| child.rect.y + child.rect.height)
        .fold(layout_box.content_rect.y + viewport_height, f32::max);
    let scroll_height = content_bottom - layout_box.content_rect.y;
    let max_scroll = scroll_height - viewport_height;
    if max_scroll <= 0.5 {
        return None;
    }
    let track_x = layout_box.rect.x + layout_box.rect.width - SCROLLBAR_WIDTH;
    let track_y = layout_box.content_rect.y;
    let track_height = viewport_height;
    let thumb_height =
        (track_height * viewport_height / scroll_height).max(SCROLLBAR_MIN_THUMB.min(track_height));
    let clamped = scroll_top.clamp(0.0, max_scroll);
    let thumb_y = track_y + (clamped / max_scroll) * (track_height - thumb_height);
    Some(ScrollbarBox {
        track: LayoutRect::new(track_x, track_y, SCROLLBAR_WIDTH, track_height),
        thumb: LayoutRect::new(track_x, thumb_y, SCROLLBAR_WIDTH, thumb_height),
        track_color: SCROLLBAR_TRACK_COLOR,
        thumb_color: SCROLLBAR_THUMB_COLOR,
        radius: SCROLLBAR_WIDTH * 0.5,
        max_scroll,
    })
}
