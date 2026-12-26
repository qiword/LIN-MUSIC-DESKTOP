//! DOM → Taffy 树构建与子节点规划。

use super::*;

/// 块容器子节点规划条目。
pub(super) enum ChildPlan {
    /// 按原规则递归布局的 DOM 子节点（块级元素，或 flex/grid 等非块容器的子节点）。
    Dom(NodeId),
    /// 连续的 inline 级子节点组成的一个 inline formatting context 运行。
    Run(Vec<NodeId>),
}

/// 块容器（建立 IFC 的容器）：普通块、列表项、inline-block 与 table-cell。
pub(super) fn establishes_inline_context(display: Display) -> bool {
    matches!(
        display,
        Display::Block | Display::ListItem | Display::InlineBlock | Display::TableCell
    )
}

/// 元素相对父容器是否为行内级（与兄弟一起参与父容器的 IFC）。
pub(super) fn is_inline_level(context: &LayoutContext<'_>, node: NodeId) -> bool {
    match context.document.node(node).map(|node| node.kind()) {
        Some(NodeKind::Text(_)) => true,
        Some(NodeKind::Element(_)) => matches!(
            context
                .style_of(node)
                .map(|style| style.display)
                .unwrap_or(Display::Inline),
            Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
        ),
        _ => false,
    }
}

pub(super) fn is_whitespace_text(context: &LayoutContext<'_>, node: NodeId) -> bool {
    match context.document.node(node).map(|node| node.kind()) {
        Some(NodeKind::Text(text)) => text.trim().is_empty(),
        _ => false,
    }
}

/// `display: inline` 元素子树里是否含有块级子内容（有则退化为普通递归布局，
/// 避免其块子内容被丢弃）。
pub(super) fn inline_subtree_has_block(context: &LayoutContext<'_>, node: NodeId) -> bool {
    for child in ordered_children(context, node) {
        if let Some(NodeKind::Element(_)) = context.document.node(child).map(|node| node.kind()) {
            let Some(style) = context.style_of(child) else {
                continue;
            };
            if style.display == Display::None {
                continue;
            }
            if !matches!(
                style.display,
                Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
            ) {
                return true;
            }
            // 原子行内盒（inline-block / 替换）的内部布局不参与本 IFC。
            if style.display != Display::Inline {
                continue;
            }
            let tag = context
                .document
                .element(child)
                .map(|element| element.tag_name())
                .unwrap_or("");
            if matches!(
                tag,
                "img"
                    | "svg"
                    | "canvas"
                    | "video"
                    | "audio"
                    | "iframe"
                    | "input"
                    | "select"
                    | "textarea"
            ) {
                continue;
            }
            if inline_subtree_has_block(context, child) {
                return true;
            }
        }
    }
    false
}

/// 规划块容器的子节点：
///
/// - 块容器把连续的行内级子节点归为一个 `Run`，其余块级节点按 `Dom` 递归布局；
/// - 跳过 `display: none` 元素；
/// - flex / grid 等非 IFC 容器的子节点全部为 `Dom`。
pub(super) fn plan_children(
    context: &LayoutContext<'_>,
    parent: NodeId,
    style: &ComputedStyle,
) -> Vec<ChildPlan> {
    if !establishes_inline_context(style.display) {
        let plain = context
            .document
            .element(parent)
            .is_some_and(|element| !matches!(element.tag_name(), "svg" | "select"));
        if plain {
            let children = context.document.children(parent).unwrap_or(&[]);
            if !children.iter().any(|child| {
                context
                    .style_of(*child)
                    .is_some_and(|style| style.order != 0)
            }) {
                return children.iter().copied().map(ChildPlan::Dom).collect();
            }
        }
        return ordered_children(context, parent)
            .into_iter()
            .map(ChildPlan::Dom)
            .collect();
    }
    let children = ordered_children(context, parent);
    let mut plan = Vec::new();
    let mut run: Vec<NodeId> = Vec::new();
    let flush = |run: &mut Vec<NodeId>, plan: &mut Vec<ChildPlan>| {
        // CSS 空白折叠：块容器边界处的纯空白文本消失。
        let leading = run
            .iter()
            .position(|node| !is_whitespace_text(context, *node))
            .unwrap_or(run.len());
        run.drain(..leading);
        while run
            .last()
            .is_some_and(|node| is_whitespace_text(context, *node))
        {
            run.pop();
        }
        if !run.is_empty() {
            plan.push(ChildPlan::Run(std::mem::take(run)));
        }
    };
    for child in children {
        match context.document.node(child).map(|node| node.kind()) {
            Some(NodeKind::Text(_)) => run.push(child),
            Some(NodeKind::Element(_)) => {
                let display = context
                    .style_of(child)
                    .map(|style| style.display)
                    .unwrap_or(Display::Inline);
                if display == Display::None {
                    continue;
                }
                if is_inline_level(context, child)
                    && !(context
                        .style_of(child)
                        .is_some_and(|style| style.display == Display::Inline)
                        && inline_subtree_has_block(context, child))
                {
                    run.push(child);
                } else {
                    flush(&mut run, &mut plan);
                    plan.push(ChildPlan::Dom(child));
                }
            }
            _ => {}
        }
    }
    flush(&mut run, &mut plan);
    plan
}

pub(super) fn new_inline_run_leaf(
    tree: &mut TaffyTree<TextLeaf>,
    container: NodeId,
    container_style: &ComputedStyle,
    children: Vec<NodeId>,
) -> Option<taffy::NodeId> {
    let mut style = TaffyStyle::DEFAULT;
    style.display = TaffyDisplay::Block;
    let leaf = TextLeaf {
        node: container,
        parent_style: container_style.clone(),
        text: String::new(),
        inline_run: Some(InlineRunLeaf {
            container,
            children,
        }),
        pseudo: None,
    };
    tree.new_leaf_with_context(style, leaf).ok()
}

/// 把一个块容器下所有 IFC 运行叶子标脏（DOM 内容/视口变化时重测）。
pub(super) fn mark_run_leaves_dirty(
    tree: &mut TaffyTree<TextLeaf>,
    taffy_of: &HashMap<NodeId, taffy::NodeId>,
    container: NodeId,
) {
    let Some(&container_taffy) = taffy_of.get(&container) else {
        return;
    };
    let children = tree.children(container_taffy).unwrap_or_default();
    for child in children {
        let is_run = tree
            .get_node_context(child)
            .is_some_and(|leaf| leaf.inline_run.is_some());
        if is_run {
            tree.mark_dirty(child).ok();
        }
    }
}

/// 合成盒（匿名块盒）使用的唯一节点 id（超出 DOM 节点 id 范围，查找安全返回 None）。
pub(super) fn anonymous_node_id() -> NodeId {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    NodeId(0x8000_0000 | (SERIAL.fetch_add(1, Ordering::Relaxed) & 0x0FFF_FFFF))
}

/// 匿名块盒（把混合容器中的一个 inline run 包装成块级条目）。
pub(super) fn anonymous_block_box(
    node: NodeId,
    rect: LayoutRect,
    children: Vec<LayoutBox>,
) -> LayoutBox {
    LayoutBox {
        node,
        position: crate::domain::style::Position::Static,
        rect,
        content_rect: rect,
        background: None,
        opacity: 1.0,
        visible: true,
        // 合成盒本身不是 DOM 命中目标（子文本/元素盒保留各自命中标记）。
        pointer_events: crate::domain::style::PointerEvents::None,
        cursor: crate::domain::style::CursorKind::Default,
        caret: None,
        scrollbar: None,
        clips_overflow: false,
        background_image: None,
        background_gradient: None,
        background_size: BackgroundSize::Auto,
        background_repeat: BackgroundRepeat::default(),
        background_position: Default::default(),
        background_layers: Vec::new(),
        clip_path: None,
        object_fit: ObjectFit::Fill,
        object_position: ObjectPosition::default(),
        border_radius: [0.0; 4],
        border_radius_y: [0.0; 4],
        border: [BorderSide::NONE; 4],
        image: None,
        svg: None,
        color: Rgba::BLACK,
        filter: None,
        backdrop_filter: None,
        mix_blend_mode: BlendMode::Normal,
        transform: None,
        transform_origin: TransformOrigin::default(),
        outline: None,
        box_shadows: Vec::new(),
        text: None,
        text_lines: Vec::new(),
        children,
    }
}

/// 递归构建 DOM → taffy 节点树；注释节点与纯空白文本节点返回 `None`。
pub(super) fn build_node(
    context: &LayoutContext<'_>,
    tree: &mut TaffyTree<TextLeaf>,
    taffy_of: &mut HashMap<NodeId, taffy::NodeId>,
    dom_node: NodeId,
    is_root: bool,
    viewport: (f32, f32),
) -> Option<taffy::NodeId> {
    match context.document.node(dom_node).map(|node| node.kind()) {
        Some(NodeKind::Text(text)) => {
            if text.trim().is_empty() {
                return None;
            }
            let parent_style = nearest_element_style(context, dom_node)?;
            let mut style = TaffyStyle::DEFAULT;
            style.display = TaffyDisplay::Block;
            let leaf = TextLeaf {
                node: dom_node,
                parent_style: parent_style.clone(),
                text: text.clone(),
                inline_run: None,
                pseudo: None,
            };
            let id = tree.new_leaf_with_context(style, leaf).ok()?;
            taffy_of.insert(dom_node, id);
            Some(id)
        }
        Some(NodeKind::Element(_)) => {
            let fallback_style: ComputedStyle;
            let dom_style = match context.style_of(dom_node) {
                Some(style) => style,
                None => {
                    fallback_style = ComputedStyle::default();
                    &fallback_style
                }
            };
            let mut style = map_style(dom_style, viewport);
            apply_svg_intrinsic_size(context, dom_node, &mut style);
            apply_img_intrinsic_size(context, dom_node, &mut style);
            apply_form_control_intrinsic_size(context, dom_node, &mut style, dom_style, viewport);
            if is_root {
                // 根元素宽度取视口宽（`html` 默认 width:100%）。
                if matches!(&dom_style.width, Dimension::Auto) {
                    style.size.width = TaffyDimension::length(viewport.0.max(0.0));
                }
                if let Dimension::Percent(percent) = &dom_style.height
                    && (*percent - 100.0).abs() < 0.01
                {
                    style.size.height = TaffyDimension::length(viewport.1.max(0.0));
                }
            }
            if dom_style.display == Display::None {
                let id = tree.new_leaf(style).ok()?;
                taffy_of.insert(dom_node, id);
                return Some(id);
            }
            if crate::services::inline::form_control_layout_kind(context, dom_node, dom_style)
                .is_some()
            {
                let leaf = TextLeaf {
                    node: dom_node,
                    parent_style: dom_style.clone(),
                    text: String::new(),
                    inline_run: Some(InlineRunLeaf {
                        container: dom_node,
                        children: Vec::new(),
                    }),
                    pseudo: None,
                };
                let id = tree.new_leaf_with_context(style, leaf).ok()?;
                taffy_of.insert(dom_node, id);
                return Some(id);
            }
            // 表格根：用 taffy grid 承载单元格。
            if matches!(dom_style.display, Display::Table | Display::InlineTable) {
                return build_table_node(
                    context, tree, taffy_of, dom_node, dom_style, style, viewport,
                );
            }
            build_element_node(
                context, tree, taffy_of, dom_node, dom_style, style, viewport,
            )
        }
        _ => None,
    }
}

/// 按给定顶层 taffy 样式构建一个元素节点（含 IFC / 伪元素子盒）。
///
/// 表格单元格也复用此入口：`style` 可被表格布局改写（grid 定位/清零 margin/width）。
pub(super) fn build_element_node(
    context: &LayoutContext<'_>,
    tree: &mut TaffyTree<TextLeaf>,
    taffy_of: &mut HashMap<NodeId, taffy::NodeId>,
    dom_node: NodeId,
    dom_style: &ComputedStyle,
    style: TaffyStyle,
    viewport: (f32, f32),
) -> Option<taffy::NodeId> {
    let plan = plan_children(context, dom_node, dom_style);
    let mut child_ids = Vec::new();
    // ::before 生成盒：作为第一个子节点参与布局。
    if let Some(before_style) = dom_style.before.as_deref()
        && !matches!(before_style.display, Display::None)
    {
        let pseudo_taffy = map_style(before_style, viewport);
        let leaf = TextLeaf {
            node: dom_node,
            parent_style: before_style.clone(),
            text: String::new(),
            inline_run: None,
            pseudo: Some(PseudoKind::Before),
        };
        if let Ok(id) = tree.new_leaf_with_context(pseudo_taffy, leaf) {
            child_ids.push(id);
        }
    }
    for item in plan {
        match item {
            ChildPlan::Dom(child) => {
                if let Some(id) = build_node(context, tree, taffy_of, child, false, viewport) {
                    child_ids.push(id);
                }
            }
            ChildPlan::Run(run_children) => {
                if let Some(id) = new_inline_run_leaf(tree, dom_node, dom_style, run_children) {
                    child_ids.push(id);
                }
            }
        }
    }
    // ::after 生成盒：作为最后一个子节点参与布局。
    if let Some(after_style) = dom_style.after.as_deref()
        && !matches!(after_style.display, Display::None)
    {
        let pseudo_taffy = map_style(after_style, viewport);
        let leaf = TextLeaf {
            node: dom_node,
            parent_style: after_style.clone(),
            text: String::new(),
            inline_run: None,
            pseudo: Some(PseudoKind::After),
        };
        if let Ok(id) = tree.new_leaf_with_context(pseudo_taffy, leaf) {
            child_ids.push(id);
        }
    }
    let id = tree.new_with_children(style, &child_ids).ok()?;
    taffy_of.insert(dom_node, id);
    Some(id)
}
