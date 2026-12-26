//! 布局会话：Taffy 树复用、增量布局与端口实现。

use std::cell::RefCell;
use std::rc::Rc;

use super::*;
use crate::services::image_sizes::ImageIntrinsicSizes;

/// 进程级布局耗时诊断开关：环境变量只读一次。
fn profile_layout_enabled() -> bool {
    use std::sync::LazyLock;
    static PROFILE: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("ZEN_PROFILE_LAYOUT").is_some());
    *PROFILE
}

/// 布局会话：缓存上一帧布局结果，DOM 未变时直接复用；变化后复用 `TaffyTree`
/// 做增量布局；增量条件不满足时退化为全量重建。
pub struct LayoutSession {
    style_cache: crate::services::stylo::StyleCache,
    last_revision: Option<u64>,
    last_viewport: (f32, f32),
    last_sheets: (usize, usize, usize),
    tree: Option<LayoutTree>,
    /// 上一次真正重算前的布局树（与 `tree` 成对保留，供子树级 Scene 缓存比对）。
    previous_tree: Option<LayoutTree>,
    /// 布局树重算代际：每次 `layout()` 重新计算 +1（缓存命中不变）。
    tree_generation: u64,
    /// 布局树**分配**代际：仅当 `layout()` 重建布局树（新分配 LayoutBox）时 +1；
    /// 滚动快路径原地平移不合它。文本层模板缓存按它 + 布局身份失效，避免
    /// LayoutBox 地址在分配器复用下的 stale 命中。
    tree_alloc_generation: u64,
    /// 可复用的 taffy 树（与 `taffy_of` 一起跨帧保留）。
    taffy: TaffyTree<TextLeaf>,
    /// DOM 节点 → taffy 节点的映射（与 `taffy` 同一生命周期）。
    taffy_of: HashMap<NodeId, taffy::NodeId>,
    /// 上次构建时 DOM 的节点数（变少说明有节点被删，需全量重建）。
    last_dom_len: usize,
    /// 上次构建时的根元素（变了也全量重建）。
    last_root: Option<NodeId>,
    /// 上次增量布局时消费到的 DOM revision。
    last_processed_revision: u64,
    /// 上次重算布局时的 `Document::layout_revision()`；滚动偏移变化不递增它，
    /// 据此在只发生滚动时走平移快路径。
    last_layout_revision: Option<u64>,
    /// 图片固有尺寸共享表（宿主解析后回写并递增代际触发重排）。
    image_sizes: Rc<RefCell<ImageIntrinsicSizes>>,
    /// 上次重算布局时的图片尺寸表代际。
    last_image_generation: Option<u64>,
    /// 布局树当前已应用的滚动容器偏移（NodeId → (left, top)），快路径按差值平移。
    applied_scroll_offsets: HashMap<NodeId, (f32, f32)>,
    /// 诊断：上次打印时的 style_revision。
    logged_style_revision: u64,
    /// 设备像素比：布局完成后按它把盒边缘吸附到设备像素网格。
    scale: f32,
}

impl LayoutSession {
    pub fn new() -> Self {
        Self {
            style_cache: crate::services::stylo::StyleCache::new(),
            last_revision: None,
            last_viewport: (f32::NAN, f32::NAN),
            last_sheets: (0, 0, 0),
            tree: None,
            previous_tree: None,
            tree_generation: 0,
            tree_alloc_generation: 0,
            taffy: TaffyTree::new(),
            taffy_of: HashMap::new(),
            last_dom_len: 0,
            last_root: None,
            last_processed_revision: 0,
            last_layout_revision: None,
            image_sizes: Rc::new(RefCell::new(ImageIntrinsicSizes::default())),
            last_image_generation: None,
            applied_scroll_offsets: HashMap::new(),
            logged_style_revision: 0,
            scale: 1.0,
        }
    }

    /// 图片固有尺寸共享表（与 `RuntimeSession` 共享）。
    pub fn image_intrinsic_sizes(&self) -> Rc<RefCell<ImageIntrinsicSizes>> {
        Rc::clone(&self.image_sizes)
    }

    /// 设置设备像素比：布局完成后按 scale 把盒边缘吸附到设备像素网格。
    pub fn set_scale(&mut self, scale: f32) {
        let scale = if scale > 0.0 && scale.is_finite() {
            scale
        } else {
            1.0
        };
        if (self.scale - scale).abs() > f32::EPSILON {
            self.scale = scale;
            // 取整结果依赖 scale：让下次 layout() 重新计算，不命中缓存。
            self.last_revision = None;
        }
    }

    /// 当前布局树的引用（调用方保证已成功布局）。
    #[allow(clippy::expect_used)] // 不变量：`layout` 成功后 `tree` 必为 Some。
    fn ready_tree(&self) -> &LayoutTree {
        self.tree.as_ref().expect("布局树已就绪")
    }

    /// 取当前 DOM / 视口 / 样式表对应的布局树；必要时重算。
    pub fn layout(
        &mut self,
        document: &Document,
        sheets: &[&ParsedStylesheet],
        viewport_width: f32,
        viewport_height: f32,
        text_engine: Option<&dyn TextShaper>,
        default_font: Option<FontId>,
    ) -> &LayoutTree {
        let viewport = (viewport_width, viewport_height);
        let sheets_fp = (
            sheets.iter().fold(0u64, |acc, sheet| {
                acc.wrapping_mul(31).wrapping_add(sheet.id())
            }) as usize,
            sheets.len(),
            sheets.iter().map(|sheet| sheet.rule_count()).sum(),
        );
        let same_sheets = self.last_sheets == sheets_fp && self.tree.is_some();
        let same_viewport = self.last_viewport == viewport;
        let same_context = same_viewport && same_sheets;
        let image_generation = self.image_sizes.borrow().generation();
        if self.last_revision == Some(document.revision())
            && same_context
            && self.last_image_generation == Some(image_generation)
        {
            return self.ready_tree();
        }

        let root_dom = document.document_element();

        // 纯滚动快路径：layout_revision 未变（只有 scroll offset 变了）
        // → 直接平移滚动容器子盒与滑块，不重算样式/taffy/convert。
        if same_context
            && self.tree.is_some()
            && root_dom == self.last_root
            && document.len() >= self.last_dom_len
            && self.last_layout_revision == Some(document.layout_revision())
            && self.last_image_generation == Some(image_generation)
            && self.last_revision != Some(document.revision())
        {
            self.apply_scroll_only(document);
            self.last_revision = Some(document.revision());
            self.last_processed_revision = document.revision();
            return self.ready_tree();
        }

        // 先把 taffy / 映射取出来，避免后续对 self 的借用冲突。
        let mut tree = std::mem::replace(&mut self.taffy, TaffyTree::new());
        let mut taffy_of = std::mem::take(&mut self.taffy_of);

        // 样式：走跨帧样式缓存（DOM 未改样式时 0 成本，直接借用不克隆）。
        let t_styles0 = std::time::Instant::now();
        let before_style_rev = self.logged_style_revision;
        let (styles, style_changed_nodes) = self
            .style_cache
            .styles_with_changed(document, sheets, viewport);
        // 表格布局把单元格扁平挂到 table 的 taffy grid 下；只有脏节点与表格子树相关时
        // 才回退全量重建（隐藏 table 不应让整页增量退化成全量）。
        let table_nodes: Vec<NodeId> = styles
            .iter()
            .enumerate()
            .filter_map(|(index, style)| {
                style
                    .as_ref()
                    .filter(|style| matches!(style.display, Display::Table | Display::InlineTable))
                    .map(|_| NodeId(index as u32))
            })
            .collect();
        let has_table = !table_nodes.is_empty();
        let mut dirty_nodes = document.dirty_nodes_since(self.last_processed_revision);
        // 祖先动态伪类（`:hover` 等）会让主体节点样式变化，但 Document 只标脏
        // 动态状态变化的节点；把样式实际变化的主体并入脏集合。
        for &node in style_changed_nodes {
            if document.node(node).is_some() && !dirty_nodes.contains(&node) {
                dirty_nodes.push(node);
            }
        }
        let dirty_touches_table = table_nodes.iter().any(|&table| {
            dirty_nodes
                .iter()
                .any(|&dirty| is_ancestor_or_descendant(document, dirty, table))
        });
        // 大量脏节点时逐个 sync 会退化为 O(n × deg)，单次全量 build_node 的 O(n) 更快。
        const MAX_INCREMENTAL_DIRTY: usize = 100;
        let incremental_base_ok = same_sheets
            && root_dom == self.last_root
            && document.len() >= self.last_dom_len
            && self.last_image_generation == Some(image_generation)
            && !taffy_of.is_empty();
        let incremental_ok = same_context
            && incremental_base_ok
            && (!has_table || !dirty_touches_table)
            && dirty_nodes.len() <= MAX_INCREMENTAL_DIRTY;
        let viewport_incremental_ok = !same_viewport && incremental_base_ok && !has_table;
        if profile_layout_enabled() {
            eprintln!(
                "[layout-session] styles={:?} style_rev={} rev={}",
                t_styles0.elapsed(),
                document.style_revision(),
                document.revision()
            );
            if document.style_revision() != before_style_rev {
                let dirty = document.dirty_nodes_since(self.last_processed_revision);
                for node in dirty.iter().take(12) {
                    let info = document
                        .element(*node)
                        .map(|e| {
                            format!(
                                "{:?} id={:?} class={:?} style={:?}",
                                e.tag_name(),
                                document.get_attribute(*node, "id"),
                                document.get_attribute(*node, "class"),
                                document.get_attribute(*node, "style")
                            )
                        })
                        .unwrap_or_else(|| format!("{:?}", document.node(*node).map(|n| n.kind())));
                    eprintln!("  dirty node {:?}: {info}", node.0);
                }
            }
        }
        self.logged_style_revision = document.style_revision();
        let image_sizes = Rc::clone(&self.image_sizes);
        let context = LayoutContext {
            document,
            styles,
            text_engine,
            default_font,
            image_sizes: Some(image_sizes.as_ref()),
        };

        // 视口变化时复用现有 taffy 树，按新视口重映射所有元素节点的 `set_style`，
        // 让 taffy 只重算受影响的布局。
        let viewport_changed = self.last_viewport != viewport;
        let profile = profile_layout_enabled();
        let t_sync = std::time::Instant::now();
        let changed = if viewport_incremental_ok {
            resync_style_for_viewport(&context, &mut tree, &mut taffy_of, root_dom, viewport)
        } else if incremental_ok {
            sync_dirty_nodes(&context, &mut tree, &mut taffy_of, &dirty_nodes, viewport)
        } else {
            tree = TaffyTree::new();
            taffy_of.clear();
            if let Some(root) = root_dom {
                build_node(&context, &mut tree, &mut taffy_of, root, true, viewport);
            }
            root_dom.is_some()
        };
        let _ = changed;
        if profile {
            eprintln!(
                "[layout-session] incremental={} viewport_changed={} dirty={} sync={:?}",
                incremental_ok || viewport_incremental_ok,
                viewport_changed,
                dirty_nodes.len(),
                t_sync.elapsed()
            );
        }

        let root_taffy = root_dom.and_then(|root| taffy_of.get(&root).copied());
        let layout_tree = match (root_dom, root_taffy) {
            (Some(root), Some(root_taffy)) => {
                let available = TaffySize {
                    width: AvailableSpace::Definite(viewport_width.max(0.0)),
                    height: AvailableSpace::Definite(viewport_height.max(0.0)),
                };
                let mut measure = |inputs: LayoutInput,
                                   _node_id: taffy::NodeId,
                                   node_context: Option<&mut TextLeaf>,
                                   style: &TaffyStyle|
                 -> LayoutOutput {
                    leaf_layout(&context, inputs, node_context, style, viewport)
                };
                let t_compute = std::time::Instant::now();
                if tree
                    .compute_layout_with_measure(root_taffy, available, &mut measure)
                    .is_err()
                {
                    LayoutTree {
                        viewport,
                        root: None,
                    }
                } else {
                    let t_convert = std::time::Instant::now();
                    let mut root =
                        convert_box(&context, &tree, &taffy_of, root, (0.0, 0.0), viewport);
                    if let Some(root_box) = &mut root {
                        paint_order_tree(&context, root_box);
                        round_layout_tree(root_box, self.scale);
                    }
                    if profile {
                        eprintln!(
                            "[layout-session] taffy={:?} convert={:?}",
                            t_compute.elapsed(),
                            t_convert.elapsed()
                        );
                    }
                    LayoutTree { viewport, root }
                }
            }
            _ => LayoutTree {
                viewport,
                root: None,
            },
        };

        self.taffy = tree;
        self.taffy_of = taffy_of;
        self.last_image_generation = Some(image_generation);
        self.last_revision = Some(document.revision());
        self.last_viewport = viewport;
        self.last_sheets = sheets_fp;
        self.last_dom_len = document.len();
        self.last_root = root_dom;
        self.last_processed_revision = document.revision();
        self.last_layout_revision = Some(document.layout_revision());
        self.applied_scroll_offsets.clear();
        if let Some(root) = &layout_tree.root {
            collect_scroll_offsets(root, document, &mut self.applied_scroll_offsets);
        }
        self.previous_tree = self.tree.take();
        self.tree = Some(layout_tree);
        self.tree_generation = self.tree_generation.wrapping_add(1);
        self.tree_alloc_generation = self.tree_alloc_generation.wrapping_add(1);
        self.ready_tree()
    }

    /// 只应用滚动偏移变化：平移滚动容器子盒、更新滑块几何（不重算样式与布局）。
    fn apply_scroll_only(&mut self, document: &Document) {
        let Some(tree) = self.tree.as_mut() else {
            return;
        };
        let Some(root) = tree.root.as_mut() else {
            return;
        };
        let mut changed = false;
        apply_scroll_offsets_to_box(
            root,
            document,
            &mut self.applied_scroll_offsets,
            &mut changed,
        );
        if changed {
            // 平移后的坐标重新吸附到设备像素网格（与 convert 后 round 一致）。
            round_layout_tree(root, self.scale);
            // 子树缓存按旧树坐标比对，不复用上一帧。
            self.previous_tree = None;
            self.tree_generation = self.tree_generation.wrapping_add(1);
        }
    }

    /// 与 [`Self::layout`] 相同，并成对返回「上一帧构建所用布局树」与「布局树分配代际」：
    ///
    /// - 本次真正重算 → 返回被替换的旧树；
    /// - 命中缓存 → 当前树即与上一帧相同。
    ///
    /// 布局树分配代际仅当本次 `layout()` 重建布局树（新分配 LayoutBox）时递增；
    /// 纯滚动原地平移不递增。文本层模板缓存按它 + 布局身份失效，防地址复用错命中。
    pub fn layout_with_history(
        &mut self,
        document: &Document,
        sheets: &[&ParsedStylesheet],
        viewport_width: f32,
        viewport_height: f32,
        text_engine: Option<&dyn TextShaper>,
        default_font: Option<FontId>,
    ) -> (&LayoutTree, Option<&LayoutTree>, u64) {
        let before_generation = self.tree_generation;
        let _ = self.layout(
            document,
            sheets,
            viewport_width,
            viewport_height,
            text_engine,
            default_font,
        );
        let current = self.ready_tree();
        let previous = if self.tree_generation == before_generation {
            Some(current)
        } else {
            self.previous_tree.as_ref()
        };
        (current, previous, self.tree_alloc_generation)
    }
}

impl Default for LayoutSession {
    fn default() -> Self {
        Self::new()
    }
}

/// 布局引擎端口的 taffy 实现：直接转发给 `LayoutSession`，支持跨帧增量复用。
impl crate::ports::LayoutEngine for LayoutSession {
    type Sheet = ParsedStylesheet;

    fn layout<'a>(
        &'a mut self,
        document: &Document,
        sheets: &[&Self::Sheet],
        viewport: (f32, f32),
        text: Option<&dyn TextShaper>,
        default_font: Option<FontId>,
    ) -> &'a LayoutTree {
        LayoutSession::layout(
            self,
            document,
            sheets,
            viewport.0,
            viewport.1,
            text,
            default_font,
        )
    }

    fn layout_with_previous<'a>(
        &'a mut self,
        document: &Document,
        sheets: &[&Self::Sheet],
        viewport: (f32, f32),
        text: Option<&dyn TextShaper>,
        default_font: Option<FontId>,
    ) -> (&'a LayoutTree, Option<&'a LayoutTree>, u64) {
        LayoutSession::layout_with_history(
            self,
            document,
            sheets,
            viewport.0,
            viewport.1,
            text,
            default_font,
        )
    }

    fn set_scale(&mut self, scale: f32) {
        LayoutSession::set_scale(self, scale);
    }

    fn animation_specs(&self) -> Vec<(u32, Option<crate::domain::style::AnimationSpec>)> {
        self.style_cache
            .animation_specs()
            .iter()
            .enumerate()
            .filter_map(|(index, spec)| {
                spec.as_ref().map(|spec| (index as u32, Some(spec.clone())))
            })
            .collect()
    }
}

/// 记录布局树中所有已带滚动偏移的节点（快路径比较已应用偏移）。
fn collect_scroll_offsets(
    box_node: &LayoutBox,
    document: &Document,
    out: &mut HashMap<NodeId, (f32, f32)>,
) {
    if let Some(offset) = document.scroll_offset(box_node.node) {
        out.insert(box_node.node, offset);
    }
    for child in &box_node.children {
        collect_scroll_offsets(child, document, out);
    }
}

/// 递归应用滚动偏移变化：滚动容器子盒按差值平移，滑块按新偏移重新定位。
/// `applied` 记录树上已应用的偏移（首次滚动节点不在表内时按 (0,0) 处理）。
fn apply_scroll_offsets_to_box(
    box_node: &mut LayoutBox,
    document: &Document,
    applied: &mut HashMap<NodeId, (f32, f32)>,
    changed: &mut bool,
) {
    if let Some((left, top)) = document.scroll_offset(box_node.node) {
        let old = applied.get(&box_node.node).copied().unwrap_or((0.0, 0.0));
        if old != (left, top) {
            let delta_left = left - old.0;
            let delta_top = top - old.1;
            applied.insert(box_node.node, (left, top));
            if box_node.clips_overflow && (delta_left != 0.0 || delta_top != 0.0) {
                for child in &mut box_node.children {
                    translate_box(child, -delta_left, -delta_top);
                }
            }
            if let Some(bar) = &mut box_node.scrollbar
                && bar.max_scroll > 0.0
            {
                let clamped = top.clamp(0.0, bar.max_scroll);
                bar.thumb.y = bar.track.y
                    + (clamped / bar.max_scroll) * (bar.track.height - bar.thumb.height);
            }
            *changed = true;
        }
    }
    for child in &mut box_node.children {
        apply_scroll_offsets_to_box(child, document, applied, changed);
    }
}

/// 用 taffy 计算整页布局，返回 [`LayoutTree`]。
pub fn layout_document(
    document: &Document,
    sheets: &[&ParsedStylesheet],
    viewport_width: f32,
    viewport_height: f32,
    text_engine: Option<&dyn TextShaper>,
    default_font: Option<FontId>,
) -> LayoutTree {
    layout_document_impl(
        document,
        sheets,
        viewport_width,
        viewport_height,
        text_engine,
        default_font,
        None,
    )
}

pub(super) fn layout_document_impl(
    document: &Document,
    sheets: &[&ParsedStylesheet],
    viewport_width: f32,
    viewport_height: f32,
    text_engine: Option<&dyn TextShaper>,
    default_font: Option<FontId>,
    style_cache: Option<&mut crate::services::stylo::StyleCache>,
) -> LayoutTree {
    let profile = profile_layout_enabled();
    let t0 = std::time::Instant::now();
    let viewport = (viewport_width, viewport_height);
    let owned_styles: Vec<Option<ComputedStyle>>;
    let t_styles;
    let styles: &[Option<ComputedStyle>] = if let Some(cache) = style_cache {
        // `StyleCache` 返回的样式已简化，直接借用避免整表克隆与重复 simplify。
        let cached = cache.styles(document, sheets, viewport);
        t_styles = t0.elapsed();
        cached
    } else {
        let mut computed = compute_all_styles(document, sheets, viewport);
        for style in computed.iter_mut().flatten() {
            simplify_style_dimensions(style, viewport);
        }
        t_styles = t0.elapsed();
        owned_styles = computed;
        &owned_styles
    };
    let context = LayoutContext {
        document,
        styles,
        text_engine,
        default_font,
        image_sizes: None,
    };
    let Some(root_dom) = document.document_element() else {
        return LayoutTree {
            viewport,
            root: None,
        };
    };

    let mut tree: TaffyTree<TextLeaf> = TaffyTree::new();
    let mut taffy_of: HashMap<NodeId, taffy::NodeId> = HashMap::new();
    let Some(root_taffy) = build_node(&context, &mut tree, &mut taffy_of, root_dom, true, viewport)
    else {
        return LayoutTree {
            viewport,
            root: None,
        };
    };

    let available = TaffySize {
        width: AvailableSpace::Definite(viewport_width.max(0.0)),
        height: AvailableSpace::Definite(viewport_height.max(0.0)),
    };
    let mut measure =
        |inputs: LayoutInput,
         _node_id: taffy::NodeId,
         node_context: Option<&mut TextLeaf>,
         style: &TaffyStyle|
         -> LayoutOutput { leaf_layout(&context, inputs, node_context, style, viewport) };
    let t_built = t0.elapsed();
    if tree
        .compute_layout_with_measure(root_taffy, available, &mut measure)
        .is_err()
    {
        return LayoutTree {
            viewport,
            root: None,
        };
    }
    let t_taffy = t0.elapsed();

    let mut root = convert_box(&context, &tree, &taffy_of, root_dom, (0.0, 0.0), viewport);
    if let Some(root_box) = &mut root {
        paint_order_tree(&context, root_box);
        round_layout_tree(root_box, 1.0);
    }
    if profile {
        eprintln!(
            "[layout] styles={:?} build={:?} taffy={:?} convert={:?} nodes={}",
            t_styles,
            t_built - t_styles,
            t_taffy - t_built,
            t0.elapsed() - t_taffy,
            document.len()
        );
    }
    LayoutTree { viewport, root }
}

/// 两个节点是否处于同一祖先/后代链上（含相等）。
fn is_ancestor_or_descendant(document: &Document, a: NodeId, b: NodeId) -> bool {
    let mut cur = Some(a);
    while let Some(id) = cur {
        if id == b {
            return true;
        }
        cur = document.parent(id).ok().flatten();
    }
    let mut cur = Some(b);
    while let Some(id) = cur {
        if id == a {
            return true;
        }
        cur = document.parent(id).ok().flatten();
    }
    false
}
