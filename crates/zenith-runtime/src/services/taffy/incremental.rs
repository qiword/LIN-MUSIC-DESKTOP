//! 视口重映射与 dirty 节点增量同步。

use super::*;

/// 视口变化后重映射整棵 taffy 树的节点样式（保留节点身份与缓存）。
///
/// 复用 [`sync_node`] 处理节点样式、文本叶父样式、伪元素与 IFC 运行叶子；
/// 新出现的节点会补建。
pub(super) fn resync_style_for_viewport(
    context: &LayoutContext<'_>,
    tree: &mut TaffyTree<TextLeaf>,
    taffy_of: &mut HashMap<NodeId, taffy::NodeId>,
    root_dom: Option<NodeId>,
    viewport: (f32, f32),
) -> bool {
    let Some(root) = root_dom else {
        return false;
    };
    let order = context.document.preorder(root).unwrap_or_default();
    let mut changed = false;
    for dom_node in order {
        if !taffy_of.contains_key(&dom_node) {
            continue;
        }
        changed |= sync_node(context, tree, taffy_of, dom_node, viewport);
        if context
            .style_of(dom_node)
            .is_some_and(|style| establishes_inline_context(style.display))
        {
            mark_run_leaves_dirty(tree, taffy_of, dom_node);
        }
    }
    changed
}

/// `node` 作为成员（或后代）所在的 IFC 运行所属的块容器链（由内向外）。
pub(super) fn enclosing_run_containers(context: &LayoutContext<'_>, node: NodeId) -> Vec<NodeId> {
    let mut containers = Vec::new();
    let mut child = node;
    while let Some(parent) = context.document.parent(child).ok().flatten() {
        if context.document.element(parent).is_some()
            && let Some(style) = context.style_of(parent)
            && establishes_inline_context(style.display)
        {
            let plan = plan_children(context, parent, style);
            let in_run = plan.iter().any(|item| match item {
                ChildPlan::Run(children) => children.contains(&child),
                ChildPlan::Dom(_) => false,
            });
            if in_run {
                containers.push(parent);
            }
        }
        child = parent;
    }
    containers
}

/// 增量把 dirty 的 DOM 节点同步到已有 taffy 树。
///
/// 尚无 taffy 节点的递归新建；已有的则 `set_style` / `set_node_context` / `set_children`，
/// 这些调用会自动 `mark_dirty`，`compute_layout` 只重算脏子树。
/// 返回是否实际改动了树。
pub(super) fn sync_dirty_nodes(
    context: &LayoutContext<'_>,
    tree: &mut TaffyTree<TextLeaf>,
    taffy_of: &mut HashMap<NodeId, taffy::NodeId>,
    dirty: &[NodeId],
    viewport: (f32, f32),
) -> bool {
    let mut changed = false;
    // 同一父节点可能因多个子节点被重复标脏，一帧内重同步一次即可（避免 O(n²)）。
    let mut resynced_parents = std::collections::HashSet::new();
    for dom_node in dirty {
        if context.document.node(*dom_node).is_none() {
            continue;
        }
        // 已经脱离 DOM 树（被移除/被 detach）的节点：不重建。
        if context.document.parent(*dom_node).ok().flatten().is_none() {
            continue;
        }
        let run_containers = enclosing_run_containers(context, *dom_node);
        if run_containers.is_empty() {
            let had_taffy = taffy_of.contains_key(dom_node);
            changed |= sync_node(context, tree, taffy_of, *dom_node, viewport);
            // `display` 在 none ↔ 可见切换时父节点的 taffy children 列表会过期，
            // 这里显式重同步一次父节点。
            let now_display_none = context
                .style_of(*dom_node)
                .is_some_and(|style| style.display == crate::domain::style::Display::None);
            if (had_taffy != taffy_of.contains_key(dom_node) || now_display_none)
                && let Some(parent) = context.document.parent(*dom_node).ok().flatten()
                && taffy_of.contains_key(&parent)
                && !run_containers.contains(&parent)
                && resynced_parents.insert(parent)
            {
                let _ = sync_node(context, tree, taffy_of, parent, viewport);
                changed = true;
            }
            continue;
        }
        // 在某个 IFC 运行内：不自建 taffy 节点（它属于容器的 run 叶子）；
        // 同步自己（若它本身是嵌套容器）与所有祖先 run 容器，并把 run 叶子标脏。
        if taffy_of.contains_key(dom_node) {
            changed |= sync_node(context, tree, taffy_of, *dom_node, viewport);
        }
        for container in run_containers {
            changed |= sync_node(context, tree, taffy_of, container, viewport);
            mark_run_leaves_dirty(tree, taffy_of, container);
        }
    }
    changed
}

/// 同步单个 DOM 节点（及其子树）到 taffy 树。
pub(super) fn sync_node(
    context: &LayoutContext<'_>,
    tree: &mut TaffyTree<TextLeaf>,
    taffy_of: &mut HashMap<NodeId, taffy::NodeId>,
    dom_node: NodeId,
    viewport: (f32, f32),
) -> bool {
    let Some(existing) = taffy_of.get(&dom_node).copied() else {
        // 新节点（或之前被跳过）：整棵子树新建。
        return build_node(context, tree, taffy_of, dom_node, false, viewport).is_some();
    };

    match context.document.node(dom_node).map(|node| node.kind()) {
        Some(NodeKind::Text(text)) => {
            if text.trim().is_empty() {
                return false;
            }
            let Some(parent_style) = nearest_element_style(context, dom_node) else {
                return false;
            };
            // 文本内容可能变：更新 context（会 mark_dirty）；内容未变则不碰。
            let changed = tree
                .get_node_context(existing)
                .map(|leaf| leaf.text != *text || &leaf.parent_style != parent_style)
                .unwrap_or(true);
            if changed {
                let leaf = TextLeaf {
                    node: dom_node,
                    parent_style: parent_style.clone(),
                    text: text.clone(),
                    inline_run: None,
                    pseudo: None,
                };
                tree.set_node_context(existing, Some(leaf)).ok();
            }
            changed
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
            // 根元素特例：宽度 auto 取视口宽、height:100% 取视口高（与 build_node 一致）。
            if context.document.document_element() == Some(dom_node) {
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
                // display:none → taffy leaf，无子节点。
                let style_unchanged = tree
                    .style(existing)
                    .map(|old| *old == style)
                    .unwrap_or(false);
                if !style_unchanged {
                    tree.set_style(existing, style).ok();
                    if !tree
                        .children(existing)
                        .map(|c| c.is_empty())
                        .unwrap_or(true)
                    {
                        tree.set_children(existing, &[]).ok();
                    }
                }
                return !style_unchanged;
            }
            if crate::services::inline::form_control_layout_kind(context, dom_node, dom_style)
                .is_some()
            {
                let style_unchanged = tree
                    .style(existing)
                    .map(|old| *old == style)
                    .unwrap_or(false);
                if !style_unchanged {
                    tree.set_style(existing, style).ok();
                }
                let desired_context = tree.get_node_context(existing).is_some_and(|leaf| {
                    leaf.inline_run
                        .as_ref()
                        .is_some_and(|run| run.container == dom_node && run.children.is_empty())
                });
                if !desired_context {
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
                    tree.set_node_context(existing, Some(leaf)).ok();
                }
                let children_empty = tree
                    .children(existing)
                    .map(|children| children.is_empty())
                    .unwrap_or(true);
                if !children_empty {
                    tree.set_children(existing, &[]).ok();
                }
                // 输入值变化不改 CSS 样式，但表单 measure 依赖 value 长度；显式标脏重测。
                tree.mark_dirty(existing).ok();
                return !style_unchanged || !desired_context || !children_empty;
            }
            // 重新确定应有的子 taffy 节点列表（递归同步子节点 / 更新的 run 叶子）。
            let plan = plan_children(context, dom_node, dom_style);
            let existing_children = tree.children(existing).unwrap_or_default();
            let mut existing_run_leaves = Vec::new();
            let mut existing_before: Option<taffy::NodeId> = None;
            let mut existing_after: Option<taffy::NodeId> = None;
            for &id in &existing_children {
                let Some(leaf) = tree.get_node_context(id) else {
                    continue;
                };
                if leaf.inline_run.is_some() {
                    existing_run_leaves.push(id);
                }
                match leaf.pseudo {
                    Some(PseudoKind::Before) if existing_before.is_none() => {
                        existing_before = Some(id);
                    }
                    Some(PseudoKind::After) if existing_after.is_none() => {
                        existing_after = Some(id);
                    }
                    _ => {}
                }
            }
            let mut run_leaf_index = 0usize;
            let mut leaf_context_changed = false;
            let mut child_ids = Vec::with_capacity(plan.len() + 2);
            for item in plan {
                match item {
                    ChildPlan::Dom(child) => {
                        // 已有 taffy 映射的子节点不在此递归整棵子树（dirty 列表会单独处理它）；
                        // 只有尚未建 taffy 的新节点才需整棵子树新建。
                        if !taffy_of.contains_key(&child) {
                            build_node(context, tree, taffy_of, child, false, viewport);
                        }
                        if let Some(id) = taffy_of.get(&child).copied() {
                            // 只保留真正挂在当前 DOM 节点上的 taffy 子节点。
                            child_ids.push(id);
                        }
                    }
                    ChildPlan::Run(run_children) => {
                        let desired = InlineRunLeaf {
                            container: dom_node,
                            children: run_children,
                        };
                        let leaf_id = match existing_run_leaves.get(run_leaf_index).copied() {
                            Some(id) => {
                                let current = tree
                                    .get_node_context(id)
                                    .and_then(|leaf| leaf.inline_run.clone());
                                if current.as_ref() != Some(&desired) {
                                    let leaf = TextLeaf {
                                        node: dom_node,
                                        parent_style: dom_style.clone(),
                                        text: String::new(),
                                        inline_run: Some(desired),
                                        pseudo: None,
                                    };
                                    tree.set_node_context(id, Some(leaf)).ok();
                                    leaf_context_changed = true;
                                }
                                id
                            }
                            None => {
                                let created = new_inline_run_leaf(
                                    tree,
                                    dom_node,
                                    dom_style,
                                    desired.children,
                                );
                                leaf_context_changed |= created.is_some();
                                match created {
                                    Some(id) => id,
                                    None => {
                                        run_leaf_index += 1;
                                        continue;
                                    }
                                }
                            }
                        };
                        run_leaf_index += 1;
                        child_ids.push(leaf_id);
                    }
                }
            }
            // 增量同步需保留 ::before / ::after 生成盒（复用已有 taffy 节点并重映射样式，
            // 顺序与 build_node 一致：before 在首、after 在末）。
            let mut pseudo_changed = false;
            if let Some(before_style) = dom_style.before.as_deref()
                && !matches!(before_style.display, Display::None)
            {
                let id = match existing_before {
                    Some(id) => Some(id),
                    None => {
                        let created = tree
                            .new_leaf_with_context(
                                map_style(before_style, viewport),
                                TextLeaf {
                                    node: dom_node,
                                    parent_style: before_style.clone(),
                                    text: String::new(),
                                    inline_run: None,
                                    pseudo: Some(PseudoKind::Before),
                                },
                            )
                            .ok();
                        pseudo_changed |= created.is_some();
                        created
                    }
                };
                if let Some(id) = id {
                    let pseudo_taffy = map_style(before_style, viewport);
                    if tree
                        .style(id)
                        .map(|old| *old != pseudo_taffy)
                        .unwrap_or(true)
                    {
                        tree.set_style(id, pseudo_taffy).ok();
                        pseudo_changed = true;
                    }
                    tree.set_node_context(
                        id,
                        Some(TextLeaf {
                            node: dom_node,
                            parent_style: before_style.clone(),
                            text: String::new(),
                            inline_run: None,
                            pseudo: Some(PseudoKind::Before),
                        }),
                    )
                    .ok();
                    child_ids.insert(0, id);
                }
            }
            if let Some(after_style) = dom_style.after.as_deref()
                && !matches!(after_style.display, Display::None)
            {
                let id = match existing_after {
                    Some(id) => Some(id),
                    None => {
                        let created = tree
                            .new_leaf_with_context(
                                map_style(after_style, viewport),
                                TextLeaf {
                                    node: dom_node,
                                    parent_style: after_style.clone(),
                                    text: String::new(),
                                    inline_run: None,
                                    pseudo: Some(PseudoKind::After),
                                },
                            )
                            .ok();
                        pseudo_changed |= created.is_some();
                        created
                    }
                };
                if let Some(id) = id {
                    let pseudo_taffy = map_style(after_style, viewport);
                    if tree
                        .style(id)
                        .map(|old| *old != pseudo_taffy)
                        .unwrap_or(true)
                    {
                        tree.set_style(id, pseudo_taffy).ok();
                        pseudo_changed = true;
                    }
                    tree.set_node_context(
                        id,
                        Some(TextLeaf {
                            node: dom_node,
                            parent_style: after_style.clone(),
                            text: String::new(),
                            inline_run: None,
                            pseudo: Some(PseudoKind::After),
                        }),
                    )
                    .ok();
                    child_ids.push(id);
                }
            }
            let style_unchanged = tree
                .style(existing)
                .map(|old| *old == style)
                .unwrap_or(false);
            if !style_unchanged {
                tree.set_style(existing, style).ok();
            }
            let children_unchanged = existing_children.len() == child_ids.len()
                && existing_children
                    .iter()
                    .zip(&child_ids)
                    .all(|(a, b)| a == b);
            if !children_unchanged {
                tree.set_children(existing, &child_ids).ok();
            }
            !style_unchanged || !children_unchanged || leaf_context_changed || pseudo_changed
        }
        _ => false,
    }
}
