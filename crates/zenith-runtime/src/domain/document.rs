//! 轻量 DOM 节点树（Arena）。
//!
//! - 节点存在扁平 arena（`Vec<Node>`）中，用 [`NodeId`] 引用；
//! - 支持 Document / Element / Text / Comment 四类节点；
//! - 提供 append / insert_before / remove / 遍历 / 按 id 查找。
//!
//! 纯数据模型，不依赖样式引擎、JS 引擎或图形后端。

use std::collections::BTreeMap;
use std::fmt;

#[path = "document_html.rs"]
mod document_html;
pub use document_html::{parse_html, parse_markup, parse_xml};

/// 节点编号（Document 固定为 0）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

impl NodeId {
    fn index(self) -> usize {
        self.0 as usize
    }
}

/// 节点索引转 `u32`；arena 节点数不会超过 `u32` 范围，溢出时饱和避免静默回绕。
fn node_index(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

/// 节点种类。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    /// 文档根节点。
    Document,
    /// 元素节点。
    Element(ElementData),
    /// 文本节点。
    Text(String),
    /// 注释节点。
    Comment(String),
}

/// 元素数据：标签名（统一小写）+ 属性。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElementData {
    tag_name: String,
    attributes: BTreeMap<String, String>,
}

impl ElementData {
    /// 标签名（小写）。
    pub fn tag_name(&self) -> &str {
        &self.tag_name
    }

    /// 全部属性。
    pub fn attributes(&self) -> &BTreeMap<String, String> {
        &self.attributes
    }
}

/// 一个 DOM 节点。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    kind: NodeKind,
    parent: Option<NodeId>,
    children: Vec<NodeId>,
    /// 该节点最近一次变更的 `revision`（0 表示从未变更）。
    dirty_revision: u64,
}

impl Node {
    /// 节点种类。
    pub fn kind(&self) -> &NodeKind {
        &self.kind
    }

    /// 父节点。
    pub fn parent(&self) -> Option<NodeId> {
        self.parent
    }

    /// 子节点（按顺序）。
    pub fn children(&self) -> &[NodeId] {
        &self.children
    }
}

/// DOM 操作错误。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DomError {
    /// 引用了不存在的节点。
    NodeNotFound(NodeId),
    /// 节点不是元素。
    NotAnElement(NodeId),
    /// 插入会产生环（child 是 parent 的祖先或自身）。
    Cycle(NodeId),
    /// `insert_before` 的 reference 不是 parent 的子节点。
    InvalidReference(NodeId),
}

impl fmt::Display for DomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NodeNotFound(id) => write!(f, "节点不存在：{:?}", id),
            Self::NotAnElement(id) => write!(f, "节点不是元素：{:?}", id),
            Self::Cycle(id) => write!(f, "插入会形成环：{:?}", id),
            Self::InvalidReference(id) => write!(f, "reference 不是父节点的子节点：{:?}", id),
        }
    }
}

impl std::error::Error for DomError {}

/// 节点选择器动态状态（`:hover` / `:focus` / `:active` / `:placeholder-shown` / `:checked`）。
#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
pub struct ElementDynamicState {
    pub hover: bool,
    pub focus: bool,
    pub active: bool,
    pub placeholder_shown: bool,
    /// 表单控件的 `:checked` 状态（checkbox/radio）。
    pub checked: bool,
}

/// 单个动态状态位，供批量清除使用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElementStateBit {
    Hover,
    Focus,
    Active,
    PlaceholderShown,
    Checked,
}

impl ElementStateBit {
    fn get(self, state: &ElementDynamicState) -> bool {
        match self {
            Self::Hover => state.hover,
            Self::Focus => state.focus,
            Self::Active => state.active,
            Self::PlaceholderShown => state.placeholder_shown,
            Self::Checked => state.checked,
        }
    }

    fn clear(self, state: &mut ElementDynamicState) {
        match self {
            Self::Hover => state.hover = false,
            Self::Focus => state.focus = false,
            Self::Active => state.active = false,
            Self::PlaceholderShown => state.placeholder_shown = false,
            Self::Checked => state.checked = false,
        }
    }
}

/// 当前聚焦文本控件的选区（UTF-16 code unit，与 JS `selectionStart/End` 一致）。
///
/// `focus` 是活性端（`backward` 时为 `start`，否则为 `end`）；caret 画在 focus 处。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextSelection {
    pub node: NodeId,
    pub start: usize,
    pub end: usize,
    pub focus: usize,
}

/// 轻量 DOM 文档。
#[derive(Clone, Debug)]
pub struct Document {
    nodes: Vec<Node>,
    /// 结构/属性/文本变更版本号（每次可变操作递增）。
    revision: u64,
    /// 需要重新布局的变更版本号：除滚动偏移外的 DOM/状态/选区变更都递增。
    /// 滚动只改 `revision`，布局会话据此走“只平移滚动内容”的快路径。
    layout_revision: u64,
    /// 影响 CSS 选择器匹配的变更版本号（属性/结构变更递增；纯文本内容变更不递增）。
    style_revision: u64,
    /// 影响选择器匹配的动态状态版本号（hover/focus/active/placeholder-shown）。
    state_revision: u64,
    /// 节点动态状态；只存非默认状态，避免为整棵 DOM 预分配。
    dynamic_states: BTreeMap<NodeId, ElementDynamicState>,
    /// 当前聚焦文本 input/textarea 的选区（JS focus/selection 经 `setCaret` 同步）。
    text_selection: Option<TextSelection>,
    /// 元素的滚动偏移（JS `scrollTop/scrollLeft` 经 `setScroll` 同步）。
    scroll_offsets: BTreeMap<NodeId, (f32, f32)>,
    /// CSS 动画引擎写入的动画期样式（`属性名:值` 文本），级联时排在作者/行内
    /// 样式之后（不覆盖 `!important`）。
    animation_styles: BTreeMap<NodeId, String>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    /// 解析 HTML 文档（不嗅探 XHTML）。
    pub fn from_html(html: &str) -> Self {
        self::document_html::parse_html(html)
    }

    /// 解析 XML / XHTML 文档。
    pub fn from_xml(xml: &str) -> Self {
        self::document_html::parse_xml(xml)
    }

    /// 按内容嗅探 HTML / XHTML 后解析。
    pub fn from_markup(markup: &str) -> Self {
        self::document_html::parse_markup(markup)
    }

    /// 解析 HTML 文档（`from_html` 的旧入口）。
    pub fn parse_html(html: &str) -> Self {
        Self::from_html(html)
    }

    /// 创建只含 Document 根节点的文档。
    pub fn new() -> Self {
        Self {
            nodes: vec![Node {
                kind: NodeKind::Document,
                parent: None,
                children: Vec::new(),
                dirty_revision: 0,
            }],
            revision: 0,
            layout_revision: 0,
            style_revision: 0,
            state_revision: 0,
            dynamic_states: BTreeMap::new(),
            text_selection: None,
            scroll_offsets: BTreeMap::new(),
            animation_styles: BTreeMap::new(),
        }
    }

    /// 设置（或清除）某元素的「动画期样式」文本（CSS 动画当前帧的属性值）。
    /// 变化时递增样式/布局/总 revision 以触发级联与重绘；返回是否发生变化。
    pub fn set_animation_style(&mut self, id: NodeId, text: Option<&str>) -> bool {
        let next = text.unwrap_or("");
        if next.is_empty() {
            if self.animation_styles.remove(&id).is_some() {
                self.revision = self.revision.wrapping_add(1);
                self.layout_revision = self.layout_revision.wrapping_add(1);
                self.style_revision = self.style_revision.wrapping_add(1);
                self.mark_dirty(id);
                return true;
            }
            return false;
        }
        match self.animation_styles.get(&id) {
            Some(existing) if existing == next => false,
            _ => {
                self.animation_styles.insert(id, next.to_owned());
                self.revision = self.revision.wrapping_add(1);
                self.layout_revision = self.layout_revision.wrapping_add(1);
                self.style_revision = self.style_revision.wrapping_add(1);
                self.mark_dirty(id);
                true
            }
        }
    }

    /// 取某元素的「动画期样式」文本。
    pub fn animation_style(&self, id: NodeId) -> Option<&str> {
        self.animation_styles.get(&id).map(String::as_str)
    }

    /// 当前聚焦文本控件的选区（供布局/绘制 caret）。
    pub fn text_selection(&self) -> Option<TextSelection> {
        self.text_selection
    }

    /// 更新聚焦文本控件选区（UTF-16 下标；focus 默认取 end）；只在变化时递增布局 revision。
    pub fn set_text_selection(&mut self, node: NodeId, start: usize, end: usize) {
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        self.set_text_selection_focus(node, start, end, end);
    }

    /// 带活性端（focus）的选区更新（Shift 扩选/方向键移动 caret）。
    pub fn set_text_selection_focus(
        &mut self,
        node: NodeId,
        start: usize,
        end: usize,
        focus: usize,
    ) {
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let focus = focus.clamp(start, end);
        let next = Some(TextSelection {
            node,
            start,
            end,
            focus,
        });
        if self.text_selection != next {
            self.text_selection = next;
            self.revision = self.revision.wrapping_add(1);
            self.layout_revision = self.layout_revision.wrapping_add(1);
        }
    }

    /// 清除聚焦文本控件的选区（失焦/焦点移到非文本控件）。
    pub fn clear_text_selection(&mut self) {
        if self.text_selection.take().is_some() {
            self.revision = self.revision.wrapping_add(1);
            self.layout_revision = self.layout_revision.wrapping_add(1);
        }
    }

    /// 读取元素滚动偏移（left, top）。
    pub fn scroll_offset(&self, node: NodeId) -> Option<(f32, f32)> {
        self.scroll_offsets.get(&node).copied()
    }

    /// 更新元素滚动偏移；只在变化时递增 revision 触发重绘。
    ///
    /// 不递增 `layout_revision`：滚动不需要重新排版，只需平移滚动容器内容
    ///（布局会话的快路径），滚动条滑块也按新偏移直接更新。
    pub fn set_scroll_offset(&mut self, node: NodeId, left: f32, top: f32) {
        let next = (left.max(0.0), top.max(0.0));
        if self.scroll_offsets.get(&node).copied() != Some(next) {
            self.scroll_offsets.insert(node, next);
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// 自 `since_revision` 之后发生变更的节点（用于增量布局）。
    ///
    /// 返回 `dirty_revision > since_revision` 的节点（`dirty_revision == 0` 表示
    /// 从未变更，因此 `since_revision == 0` 不会返回它们）。成本 O(n)。
    pub fn dirty_nodes_since(&self, since_revision: u64) -> Vec<NodeId> {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.dirty_revision > since_revision)
            .map(|(index, _)| NodeId(node_index(index)))
            .collect()
    }

    /// 记录一个变更节点（把它的 `dirty_revision` 设为当前 revision）。
    fn mark_dirty(&mut self, id: NodeId) {
        let revision = self.revision;
        if let Some(node) = self.nodes.get_mut(id.index()) {
            node.dirty_revision = revision;
        }
    }

    /// 变更版本号：任何 DOM 变更（结构/属性/文本）都会递增。
    ///
    /// 调用方可据此判断布局/样式缓存是否仍有效。
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 影响选择器匹配的变更版本号（元素属性/结构变更）。
    ///
    /// 纯文本内容变更（`set_text_data` / `set_text_content`）不影响 CSS
    /// 选择器匹配（不考虑 `:empty` 等未支持的伪类），因此不递增此版本，
    /// 用于样式缓存跨帧复用。
    pub fn style_revision(&self) -> u64 {
        self.style_revision
    }

    /// 影响动态伪类状态匹配的变更版本号。
    pub fn state_revision(&self) -> u64 {
        self.state_revision
    }

    /// 需要重新布局的变更版本号（不含纯滚动偏移变化）。
    pub fn layout_revision(&self) -> u64 {
        self.layout_revision
    }

    /// 综合样式失效键：选择器匹配依赖 DOM 结构/属性与动态状态。
    pub fn style_state_revision(&self) -> u64 {
        self.style_revision ^ self.state_revision.wrapping_add(0x9e37_79b9_7f4a_7c15)
    }

    /// 读取节点动态状态。
    pub fn dynamic_state(&self, id: NodeId) -> ElementDynamicState {
        self.dynamic_states.get(&id).copied().unwrap_or_default()
    }

    /// 更新节点动态状态；实际变化时递增状态版本并标脏节点。
    pub fn update_dynamic_state<F>(&mut self, id: NodeId, update: F) -> bool
    where
        F: FnOnce(&mut ElementDynamicState),
    {
        if self.node(id).is_none() {
            return false;
        }
        let mut state = self.dynamic_state(id);
        update(&mut state);
        if state == ElementDynamicState::default() {
            let removed = self.dynamic_states.remove(&id).is_some();
            if removed {
                self.revision = self.revision.wrapping_add(1);
                self.layout_revision = self.layout_revision.wrapping_add(1);
                self.state_revision = self.state_revision.wrapping_add(1);
                self.mark_dirty(id);
            }
            return removed;
        }
        if self.dynamic_states.get(&id) == Some(&state) {
            return false;
        }
        self.dynamic_states.insert(id, state);
        self.revision = self.revision.wrapping_add(1);
        self.layout_revision = self.layout_revision.wrapping_add(1);
        self.state_revision = self.state_revision.wrapping_add(1);
        self.mark_dirty(id);
        true
    }

    /// 设置一个动态状态位。
    pub fn set_dynamic_state(
        &mut self,
        id: NodeId,
        mut update: impl FnMut(&mut ElementDynamicState),
    ) -> bool {
        self.update_dynamic_state(id, |state| update(state))
    }

    /// 清空一个状态位集合；用于 hover/focus/active 这类“同一时刻只有少量元素命中”的状态。
    pub fn clear_dynamic_state_bit(&mut self, bit: ElementStateBit) -> bool {
        let ids: Vec<NodeId> = self
            .dynamic_states
            .iter()
            .filter_map(|(id, state)| if bit.get(state) { Some(*id) } else { None })
            .collect();
        if ids.is_empty() {
            return false;
        }
        let mut changed = false;
        for &id in &ids {
            let mut state = self.dynamic_state(id);
            bit.clear(&mut state);
            if state == ElementDynamicState::default() {
                changed |= self.dynamic_states.remove(&id).is_some();
            } else {
                changed |= self.dynamic_states.insert(id, state).is_some();
            }
        }
        if changed {
            // 批量清理合并为一次版本递增，避免逐个 id 产生 N 次 revision 跳跃。
            // 与 `update_dynamic_state` 一致：增 revision/layout/state，不动 style_revision。
            self.revision = self.revision.wrapping_add(1);
            self.layout_revision = self.layout_revision.wrapping_add(1);
            self.state_revision = self.state_revision.wrapping_add(1);
            let revision = self.revision;
            for id in ids {
                if let Some(node) = self.nodes.get_mut(id.index()) {
                    node.dirty_revision = revision;
                }
            }
        }
        changed
    }

    fn touch(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.layout_revision = self.layout_revision.wrapping_add(1);
        self.style_revision = self.style_revision.wrapping_add(1);
    }

    /// Document 根节点（固定为 0）。
    pub fn document_node(&self) -> NodeId {
        NodeId(0)
    }

    /// 文档的第一个元素子节点（`<html>`）。
    pub fn document_element(&self) -> Option<NodeId> {
        self.nodes[0]
            .children
            .iter()
            .copied()
            .find(|id| matches!(self.node(*id).map(|n| &n.kind), Some(NodeKind::Element(_))))
    }

    /// 节点数量（含 Document 节点）。
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// 是否只有 Document 节点。
    pub fn is_empty(&self) -> bool {
        self.nodes.len() == 1
    }

    /// 取节点。
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id.index())
    }

    /// 取可变节点。
    pub fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes.get_mut(id.index())
    }

    /// 取元素数据。
    pub fn element(&self, id: NodeId) -> Option<&ElementData> {
        match self.node(id).map(|node| &node.kind) {
            Some(NodeKind::Element(element)) => Some(element),
            _ => None,
        }
    }

    /// 创建元素节点（标签名统一转小写）。节点初始没有父节点。
    pub fn create_element(&mut self, tag_name: &str) -> NodeId {
        let id = NodeId(node_index(self.nodes.len()));
        self.nodes.push(Node {
            kind: NodeKind::Element(ElementData {
                tag_name: tag_name.to_ascii_lowercase(),
                attributes: BTreeMap::new(),
            }),
            parent: None,
            children: Vec::new(),
            dirty_revision: 0,
        });
        id
    }

    /// 创建文本节点。
    pub fn create_text(&mut self, text: impl Into<String>) -> NodeId {
        let id = NodeId(node_index(self.nodes.len()));
        self.nodes.push(Node {
            kind: NodeKind::Text(text.into()),
            parent: None,
            children: Vec::new(),
            dirty_revision: 0,
        });
        id
    }

    /// 创建注释节点。
    pub fn create_comment(&mut self, text: impl Into<String>) -> NodeId {
        let id = NodeId(node_index(self.nodes.len()));
        self.nodes.push(Node {
            kind: NodeKind::Comment(text.into()),
            parent: None,
            children: Vec::new(),
            dirty_revision: 0,
        });
        id
    }

    /// 节点父节点。
    pub fn parent(&self, id: NodeId) -> Result<Option<NodeId>, DomError> {
        let node = self.node(id).ok_or(DomError::NodeNotFound(id))?;
        Ok(node.parent)
    }

    /// 子节点列表。
    pub fn children(&self, id: NodeId) -> Result<&[NodeId], DomError> {
        let node = self.node(id).ok_or(DomError::NodeNotFound(id))?;
        Ok(&node.children)
    }

    /// 把 `child` 追加为 `parent` 的最后一个子节点。
    ///
    /// 如果 `child` 已有父节点，会先从原父节点摘除（DOM `appendChild` 语义）。
    pub fn append_child(&mut self, parent: NodeId, child: NodeId) -> Result<(), DomError> {
        self.ensure_exists(parent)?;
        self.ensure_exists(child)?;
        if parent == child || self.is_ancestor(child, parent) {
            return Err(DomError::Cycle(child));
        }
        // 先递增 revision，再标记脏节点（使 `dirty_revision > since` 成立）。
        self.touch();
        if let Some(old_parent) = self.nodes[child.index()].parent {
            self.detach(old_parent, child);
            self.mark_dirty(old_parent);
        }
        self.nodes[child.index()].parent = Some(parent);
        self.nodes[parent.index()].children.push(child);
        self.mark_dirty(parent);
        self.mark_dirty(child);
        self.refresh_textarea_placeholder_for(parent);
        Ok(())
    }

    /// 把 `child` 插入到 `parent` 的 `reference` 之前。
    pub fn insert_before(
        &mut self,
        parent: NodeId,
        child: NodeId,
        reference: NodeId,
    ) -> Result<(), DomError> {
        self.ensure_exists(parent)?;
        self.ensure_exists(child)?;
        self.ensure_exists(reference)?;
        if parent == child || self.is_ancestor(child, parent) {
            return Err(DomError::Cycle(child));
        }
        let reference_index = self.nodes[parent.index()]
            .children
            .iter()
            .position(|id| *id == reference)
            .ok_or(DomError::InvalidReference(reference))?;
        if child == reference {
            return Ok(());
        }
        if let Some(old_parent) = self.nodes[child.index()].parent {
            self.detach(old_parent, child);
            self.touch();
            self.mark_dirty(old_parent);
        }
        // 摘除后 reference 在 parent.children 里的位置可能前移，重新定位。
        let index = self.nodes[parent.index()]
            .children
            .iter()
            .position(|id| *id == reference)
            .unwrap_or(reference_index);
        self.nodes[parent.index()].children.insert(index, child);
        self.nodes[child.index()].parent = Some(parent);
        self.touch();
        self.mark_dirty(parent);
        self.mark_dirty(child);
        self.refresh_textarea_placeholder_for(parent);
        Ok(())
    }

    /// 从 `parent` 移除 `child`。
    pub fn remove_child(&mut self, parent: NodeId, child: NodeId) -> Result<(), DomError> {
        self.ensure_exists(parent)?;
        self.ensure_exists(child)?;
        let index = self.nodes[parent.index()]
            .children
            .iter()
            .position(|id| *id == child)
            .ok_or(DomError::InvalidReference(child))?;
        self.nodes[parent.index()].children.remove(index);
        if self.nodes[child.index()].parent == Some(parent) {
            self.nodes[child.index()].parent = None;
        }
        self.touch();
        self.mark_dirty(parent);
        self.mark_dirty(child);
        self.refresh_textarea_placeholder_for(parent);
        Ok(())
    }

    /// 从当前父节点上摘除 `id`（无父节点时忽略）。
    pub fn detach_node(&mut self, id: NodeId) -> Result<(), DomError> {
        self.ensure_exists(id)?;
        if let Some(parent) = self.nodes[id.index()].parent {
            self.detach(parent, id);
            self.touch();
            self.mark_dirty(parent);
            self.mark_dirty(id);
        }
        Ok(())
    }

    fn update_placeholder_shown_for(&mut self, id: NodeId) {
        let Some(element) = self.element(id) else {
            return;
        };
        let tag = element.tag_name();
        if tag != "input" && tag != "textarea" {
            return;
        }
        let placeholder = self.get_attribute(id, "placeholder").unwrap_or("");
        let value = self.get_attribute(id, "value").unwrap_or("");
        let has_value = !value.is_empty()
            || (tag == "textarea"
                && self
                    .text_content(id)
                    .ok()
                    .is_some_and(|text| !text.is_empty()));
        let shown = !placeholder.is_empty() && !has_value;
        let _ = self.set_dynamic_state(id, |state| state.placeholder_shown = shown);
    }

    /// `textarea` 的文本子节点变化会影响 `:placeholder-shown`；其他元素无此副作用。
    fn refresh_textarea_placeholder_for(&mut self, id: NodeId) {
        let affected = self.element(id).is_some_and(|element| {
            element.tag_name() == "textarea" && element.attributes().contains_key("placeholder")
        });
        if affected {
            self.update_placeholder_shown_for(id);
        }
    }

    fn update_placeholder_shown_for_text_owner(&mut self, id: NodeId) {
        let mut current = Some(id);
        while let Some(node) = current {
            self.update_placeholder_shown_for(node);
            current = self.parent(node).ok().flatten();
        }
    }

    /// 替换文本/注释节点的数据。
    pub fn set_text_data(&mut self, id: NodeId, text: &str) -> Result<(), DomError> {
        let node = self
            .nodes
            .get_mut(id.index())
            .ok_or(DomError::NodeNotFound(id))?;
        match &mut node.kind {
            NodeKind::Text(value) | NodeKind::Comment(value) => {
                // 相同文本短路：避免无效 revision 递增与重排。（textarea 值未变）
                if *value == text {
                    return Ok(());
                }
                *value = text.to_owned();
                // 纯文本内容变更通常不影响 CSS 选择器匹配：只递增布局 revision。
                // 但 textarea 的文本内容就是表单 value，会影响 :placeholder-shown。
                self.revision = self.revision.wrapping_add(1);
                self.layout_revision = self.layout_revision.wrapping_add(1);
                self.mark_dirty(id);
                if let Some(parent) = self.parent(id).ok().flatten() {
                    self.update_placeholder_shown_for_text_owner(parent);
                }
                Ok(())
            }
            _ => Err(DomError::NotAnElement(id)),
        }
    }

    /// 设置节点文本内容：清空子节点后追加一个文本节点（空串则不留子节点）。
    ///
    /// 对 Text/Comment 节点：直接改自身数据（同 `set_text_data`，符合 DOM `textContent` 语义）。
    pub fn set_text_content(&mut self, id: NodeId, text: &str) -> Result<(), DomError> {
        self.ensure_exists(id)?;
        // Text/Comment 无子节点概念：直接替换自身数据，避免产出孤儿 Text 子节点。
        if matches!(
            self.node(id).map(|node| node.kind()),
            Some(NodeKind::Text(_) | NodeKind::Comment(_))
        ) {
            return self.set_text_data(id, text);
        }
        // 纯文本内容变更不影响 CSS 选择器匹配（只影响布局/渲染），
        // 因此本操作只递增 `revision`，不递增 `style_revision`。
        let style_revision = self.style_revision;
        // `mem::take` 拿走后整体处理，避免 `children.clone()` 分配；
        // `drain` 后用已清空但保留容量的 Vec 放回，供后续 `append_child` 复用。
        let mut old_children = std::mem::take(&mut self.nodes[id.index()].children);
        let mut removed: Vec<NodeId> = Vec::new();
        for child in old_children.drain(..) {
            if let Some(node) = self.nodes.get_mut(child.index())
                && node.parent == Some(id)
            {
                node.parent = None;
            }
            removed.push(child);
        }
        self.nodes[id.index()].children = old_children;
        if !text.is_empty() {
            let text_node = self.create_text(text);
            self.append_child(id, text_node)?;
        } else if !removed.is_empty() {
            // 清空内容（text 为空）时 `append_child` 不会调用；自己递增版本，
            // 否则布局/样式缓存无法感知这次变更（不递增 style_revision）。
            self.revision = self.revision.wrapping_add(1);
            self.layout_revision = self.layout_revision.wrapping_add(1);
            self.mark_dirty(id);
        }
        // 被摘除的旧子节点已脱离可见树，仍标记为脏，避免持有其 id 的缓存不知情。
        let dirty_at = self.revision;
        for child in removed {
            if let Some(node) = self.nodes.get_mut(child.index()) {
                node.dirty_revision = dirty_at;
            }
        }
        self.style_revision = style_revision;
        self.update_placeholder_shown_for(id);
        Ok(())
    }

    /// 解析一段 HTML 片段（`innerHTML`），返回新建的、尚未挂载的节点列表。
    ///
    /// 默认以 `body` 为上下文；需要 table/select/svg 等语义时使用
    /// [`Self::parse_fragment_in_context`]。
    pub fn parse_fragment(&mut self, html: &str) -> Vec<NodeId> {
        self.parse_fragment_in_context(None, html)
    }

    /// 以元素 `context` 为解析上下文解析片段。
    ///
    /// 仅取上下文元素的标签名/命名空间，决定词法状态与插入模式。
    pub fn parse_fragment_in_context(
        &mut self,
        context: Option<NodeId>,
        html: &str,
    ) -> Vec<NodeId> {
        let context = context.filter(|id| self.element(*id).is_some());
        let (tag, is_svg) = match context {
            Some(id) => {
                let tag = self
                    .element(id)
                    .map(|element| element.tag_name().to_owned())
                    .unwrap_or_else(|| "body".to_owned());
                (tag, self.node_is_in_svg(id))
            }
            None => ("body".to_owned(), false),
        };
        self::document_html::parse_fragment_into(self, &tag, is_svg, html)
    }

    /// 节点是否处于 SVG 命名空间（自身或祖先有 `svg`，遇 `foreignObject` 回到 HTML）。
    fn node_is_in_svg(&self, id: NodeId) -> bool {
        let mut current = Some(id);
        while let Some(node) = current {
            if let Some(element) = self.element(node) {
                let tag = element.tag_name();
                if tag.eq_ignore_ascii_case("svg") {
                    return true;
                }
                if tag.eq_ignore_ascii_case("foreignObject") {
                    return false;
                }
            }
            current = self.parent(node).ok().flatten();
        }
        false
    }

    /// 深/浅拷贝一个节点，返回游离的克隆节点。
    pub fn clone_node(&mut self, id: NodeId, deep: bool) -> Option<NodeId> {
        let (kind, children) = {
            let node = self.node(id)?;
            let kind = node.kind().clone();
            let children = if deep {
                node.children().to_vec()
            } else {
                Vec::new()
            };
            (kind, children)
        };
        match kind {
            NodeKind::Document => None,
            NodeKind::Element(element) => {
                let new_id = self.create_element(element.tag_name());
                for (name, value) in element.attributes() {
                    self.set_attribute(new_id, name, value.clone()).ok();
                }
                for child in children {
                    if let Some(cloned) = self.clone_node(child, true) {
                        self.append_child(new_id, cloned).ok();
                    }
                }
                Some(new_id)
            }
            NodeKind::Text(text) => Some(self.create_text(text)),
            NodeKind::Comment(text) => Some(self.create_comment(text)),
        }
    }

    /// 设置元素属性。
    pub fn set_attribute(
        &mut self,
        id: NodeId,
        name: &str,
        value: impl AsRef<str>,
    ) -> Result<(), DomError> {
        let node = self
            .nodes
            .get_mut(id.index())
            .ok_or(DomError::NodeNotFound(id))?;
        let NodeKind::Element(element) = &mut node.kind else {
            return Err(DomError::NotAnElement(id));
        };
        let value = value.as_ref();
        // 同值短路：值未变时不递增版本、不标脏，也不分配 String。
        if element.attributes.get(name).is_some_and(|old| old == value) {
            return Ok(());
        }
        element.attributes.insert(name.to_owned(), value.to_owned());
        self.revision = self.revision.wrapping_add(1);
        self.layout_revision = self.layout_revision.wrapping_add(1);
        self.style_revision = self.style_revision.wrapping_add(1);
        self.mark_dirty(id);
        if matches!(name, "value" | "placeholder") {
            self.update_placeholder_shown_for(id);
        }
        Ok(())
    }

    /// 解析期批量写入元素属性：一次版本递增，保留 `value`/`placeholder` 的
    /// `placeholder_shown` 副作用。调用方需保证 `id` 为已存在的元素。
    pub(crate) fn set_attributes_bulk(
        &mut self,
        id: NodeId,
        attrs: &std::collections::BTreeMap<String, String>,
    ) {
        let Some(node) = self.nodes.get_mut(id.index()) else {
            return;
        };
        let NodeKind::Element(element) = &mut node.kind else {
            return;
        };
        if attrs.is_empty() {
            return;
        }
        let placeholder_affected = attrs.keys().any(|k| k == "value" || k == "placeholder");
        for (name, value) in attrs {
            element.attributes.insert(name.clone(), value.clone());
        }
        self.revision = self.revision.wrapping_add(1);
        self.layout_revision = self.layout_revision.wrapping_add(1);
        self.style_revision = self.style_revision.wrapping_add(1);
        self.mark_dirty(id);
        if placeholder_affected {
            self.update_placeholder_shown_for(id);
        }
    }

    /// 读取元素属性。
    pub fn get_attribute(&self, id: NodeId, name: &str) -> Option<&str> {
        self.element(id)
            .and_then(|element| element.attributes.get(name))
            .map(String::as_str)
    }

    /// 是否拥有属性。
    pub fn has_attribute(&self, id: NodeId, name: &str) -> bool {
        self.get_attribute(id, name).is_some()
    }

    /// 移除元素属性。
    pub fn remove_attribute(&mut self, id: NodeId, name: &str) -> Result<bool, DomError> {
        let node = self
            .nodes
            .get_mut(id.index())
            .ok_or(DomError::NodeNotFound(id))?;
        let NodeKind::Element(element) = &mut node.kind else {
            return Err(DomError::NotAnElement(id));
        };
        let removed = element.attributes.remove(name).is_some();
        if removed {
            self.revision = self.revision.wrapping_add(1);
            self.layout_revision = self.layout_revision.wrapping_add(1);
            self.style_revision = self.style_revision.wrapping_add(1);
            self.mark_dirty(id);
            if matches!(name, "value" | "placeholder") {
                self.update_placeholder_shown_for(id);
            }
        }
        Ok(removed)
    }

    /// 元素是否包含某个 class（按空白拆分）。
    pub fn has_class(&self, id: NodeId, class_name: &str) -> bool {
        self.get_attribute(id, "class")
            .is_some_and(|classes| classes.split_whitespace().any(|c| c == class_name))
    }

    /// 节点的文本内容（元素/文档递归拼接文本节点；文本/注释返回自身内容）。
    pub fn text_content(&self, id: NodeId) -> Result<String, DomError> {
        let Some(node) = self.node(id) else {
            return Err(DomError::NodeNotFound(id));
        };
        match &node.kind {
            // DOM 规范：文本/注释节点自身返回自身内容。
            NodeKind::Text(text) | NodeKind::Comment(text) => Ok(text.clone()),
            // 元素/文档只拼接后代文本节点，不包含注释。
            NodeKind::Document | NodeKind::Element(_) => {
                let mut out = String::new();
                for child in &node.children {
                    self.collect_descendant_text(*child, &mut out);
                }
                Ok(out)
            }
        }
    }

    /// 从 `root` 开始前序遍历（含自身）。
    pub fn preorder(&self, root: NodeId) -> Result<Vec<NodeId>, DomError> {
        self.ensure_exists(root)?;
        let mut out = Vec::with_capacity(self.nodes.len());
        let mut stack = vec![root];
        while let Some(current) = stack.pop() {
            out.push(current);
            if let Some(node) = self.node(current) {
                for child in node.children.iter().rev() {
                    stack.push(*child);
                }
            }
        }
        Ok(out)
    }

    /// 序列化一个节点的 `outerHTML`（供内联 `<svg>` 光栅化用）。
    ///
    /// 与浏览器一致：属性用双引号、文本转义 `& < >`；`<svg>` 子元素（`path`/
    /// `rect`/`circle` 等）原样输出。
    pub fn serialize_outer_html(&self, id: NodeId) -> String {
        let mut out = String::new();
        self.serialize_node_html(id, &mut out);
        out
    }

    fn serialize_node_html(&self, id: NodeId, out: &mut String) {
        self.serialize_node_html_depth(id, out, 0);
    }

    /// 流式转义写入：文本转义 `& < >`；属性值转义 `& " <`（与浏览器一致）。
    fn push_escaped(out: &mut String, text: &str, is_attr: bool) {
        for ch in text.chars() {
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' if !is_attr => out.push_str("&gt;"),
                '"' if is_attr => out.push_str("&quot;"),
                _ => out.push(ch),
            }
        }
    }

    /// 序列化节点；`use_depth` 限制 `<use>` 展开深度，避免循环引用。
    fn serialize_node_html_depth(&self, id: NodeId, out: &mut String, use_depth: usize) {
        use std::fmt::Write as _;
        match self.node(id).map(|node| node.kind()) {
            Some(NodeKind::Text(text)) => {
                Self::push_escaped(out, text, false);
            }
            Some(NodeKind::Comment(text)) => {
                out.push_str("<!--");
                out.push_str(text);
                out.push_str("-->");
            }
            Some(NodeKind::Element(element)) => {
                // SVG sprite `<use href="#id">`：resvg 不会跨节点解析引用，
                // 这里把引用的 `<g>`/`<symbol>` 定义内联展开。
                if element.tag_name() == "use" && use_depth < 10 {
                    let href = element
                        .attributes()
                        .get("xlink:href")
                        .or_else(|| element.attributes().get("href"));
                    let target = href
                        .and_then(|href| href.strip_prefix('#'))
                        .and_then(|target_id| self.get_element_by_id(target_id));
                    if let Some(target) = target {
                        let x = element
                            .attributes()
                            .get("x")
                            .and_then(|v| v.parse::<f32>().ok())
                            .unwrap_or(0.0);
                        let y = element
                            .attributes()
                            .get("y")
                            .and_then(|v| v.parse::<f32>().ok())
                            .unwrap_or(0.0);
                        let use_width = element.attributes().get("width");
                        let use_height = element.attributes().get("height");
                        // 目标 `<g>`/`<symbol>` 上的表现属性（`fill="currentColor"`、
                        // `stroke`、`transform` 等）必须随展开带下去：路径子元素常只写
                        // `d` 而把填充色写在 `<g fill="currentColor">` 上，丢了就会
                        // 回退成默认黑色（深色主题下图标看起来“消失”）。
                        let target_element = self.element(target);
                        let target_tag = target_element.map(|e| e.tag_name()).unwrap_or("g");
                        let view_box = target_element.and_then(|e| e.attributes().get("viewBox"));
                        if target_tag == "symbol" {
                            // symbol 用嵌套 <svg> + viewBox 建立视口映射。
                            out.push_str("<svg");
                            if x != 0.0 || y != 0.0 {
                                write!(out, " x=\"{x}\" y=\"{y}\"").ok();
                            }
                            if let Some(w) = use_width {
                                out.push_str(" width=\"");
                                Self::push_escaped(out, w, true);
                                out.push('"');
                            }
                            if let Some(h) = use_height {
                                out.push_str(" height=\"");
                                Self::push_escaped(out, h, true);
                                out.push('"');
                            }
                            if let Some(vb) = view_box {
                                out.push_str(" viewBox=\"");
                                Self::push_escaped(out, vb, true);
                                out.push('"');
                            }
                            if let Some(target_el) = target_element {
                                for (name, value) in target_el.attributes() {
                                    if !matches!(name.as_str(), "id" | "viewBox") {
                                        out.push(' ');
                                        out.push_str(name);
                                        out.push_str("=\"");
                                        Self::push_escaped(out, value, true);
                                        out.push('"');
                                    }
                                }
                            }
                            out.push('>');
                            for child in self.children(target).unwrap_or(&[]) {
                                self.serialize_node_html_depth(
                                    *child,
                                    out,
                                    use_depth.saturating_add(1),
                                );
                            }
                            out.push_str("</svg>");
                        } else {
                            if x != 0.0 || y != 0.0 {
                                write!(out, "<g transform=\"translate({x},{y})\"><g").ok();
                            } else {
                                out.push_str("<g");
                            }
                            if let Some(target_el) = target_element {
                                for (name, value) in target_el.attributes() {
                                    if !matches!(name.as_str(), "id" | "viewBox") {
                                        out.push(' ');
                                        out.push_str(name);
                                        out.push_str("=\"");
                                        Self::push_escaped(out, value, true);
                                        out.push('"');
                                    }
                                }
                            }
                            out.push('>');
                            for child in self.children(target).unwrap_or(&[]) {
                                self.serialize_node_html_depth(
                                    *child,
                                    out,
                                    use_depth.saturating_add(1),
                                );
                            }
                            out.push_str("</g>");
                            if x != 0.0 || y != 0.0 {
                                out.push_str("</g>");
                            }
                        }
                        return;
                    }
                    // 找不到定义：输出空 use（resvg 会忽略），避免输出无法解析的引用。
                    out.push_str("<use/>");
                    return;
                }
                out.push('<');
                out.push_str(element.tag_name());
                for (name, value) in element.attributes() {
                    out.push(' ');
                    out.push_str(name);
                    out.push_str("=\"");
                    Self::push_escaped(out, value, true);
                    out.push('"');
                }
                out.push('>');
                if !is_void_tag(element.tag_name()) {
                    for child in self.children(id).unwrap_or(&[]) {
                        self.serialize_node_html_depth(*child, out, use_depth);
                    }
                    out.push_str("</");
                    out.push_str(element.tag_name());
                    out.push('>');
                }
            }
            _ => {}
        }
    }

    /// 按 `id` 属性查找元素（前序第一个命中）。
    pub fn get_element_by_id(&self, id_value: &str) -> Option<NodeId> {
        // 预分配栈容量，避免 DFS 过程中多次 realloc。
        let mut stack = Vec::with_capacity(self.nodes.len().clamp(1, 256));
        stack.push(NodeId(0));
        while let Some(current) = stack.pop() {
            if let Some(element) = self.element(current)
                && element
                    .attributes
                    .get("id")
                    .is_some_and(|id| id == id_value)
            {
                return Some(current);
            }
            if let Some(node) = self.node(current) {
                for child in node.children.iter().rev() {
                    stack.push(*child);
                }
            }
        }
        None
    }

    fn ensure_exists(&self, id: NodeId) -> Result<(), DomError> {
        if id.index() < self.nodes.len() {
            Ok(())
        } else {
            Err(DomError::NodeNotFound(id))
        }
    }

    fn detach(&mut self, parent: NodeId, child: NodeId) {
        {
            let children = &mut self.nodes[parent.index()].children;
            if let Some(index) = children.iter().position(|id| *id == child) {
                children.remove(index);
            }
        }
        self.nodes[child.index()].parent = None;
        self.refresh_textarea_placeholder_for(parent);
    }

    fn is_ancestor(&self, ancestor: NodeId, mut node: NodeId) -> bool {
        loop {
            if node == ancestor {
                return true;
            }
            match self.nodes.get(node.index()).and_then(|n| n.parent) {
                Some(parent) => node = parent,
                None => return false,
            }
        }
    }

    fn collect_descendant_text(&self, id: NodeId, out: &mut String) {
        let Some(node) = self.node(id) else {
            return;
        };
        match &node.kind {
            NodeKind::Text(text) => out.push_str(text),
            NodeKind::Comment(_) => {}
            NodeKind::Document | NodeKind::Element(_) => {
                for child in &node.children {
                    self.collect_descendant_text(*child, out);
                }
            }
        }
    }
}

/// HTML void 元素（无闭合标签）——序列化时不能写 `</tag>`。
fn is_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

/// `Node` 内存尺寸护栏：防止新增字段/变大变体把 arena 节点撑大。
///
/// 现状：`Node` = 88（`NodeKind` = 48、`ElementData` = 48）。
const _: () = assert!(core::mem::size_of::<Node>() <= 96);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_elements_text_and_attributes() {
        let mut doc = Document::new();
        let div = doc.create_element("DIV");
        doc.append_child(doc.document_node(), div)
            .expect("append root");
        doc.set_attribute(div, "id", "app").expect("id");
        doc.set_attribute(div, "class", "root active")
            .expect("class");
        let text = doc.create_text("hello");
        doc.append_child(div, text).expect("append");

        assert_eq!(doc.element(div).expect("element").tag_name(), "div");
        assert_eq!(doc.get_attribute(div, "id"), Some("app"));
        assert!(doc.has_class(div, "active"));
        assert!(!doc.has_class(div, "inactive"));
        assert_eq!(doc.text_content(div).expect("text"), "hello");
        assert_eq!(doc.get_element_by_id("app"), Some(div));
    }

    #[test]
    fn document_element_is_first_element_child() {
        let mut doc = Document::new();
        let html = doc.create_element("html");
        let body = doc.create_element("body");
        doc.append_child(doc.document_node(), html).expect("html");
        doc.append_child(html, body).expect("body");
        assert_eq!(doc.document_element(), Some(html));
        assert_eq!(doc.children(html).expect("children"), &[body]);
    }

    #[test]
    fn append_moves_node_from_old_parent() {
        let mut doc = Document::new();
        let a = doc.create_element("div");
        let b = doc.create_element("div");
        let child = doc.create_text("x");
        doc.append_child(a, child).expect("a");
        assert_eq!(doc.children(a).expect("a children"), &[child]);

        doc.append_child(b, child).expect("move");
        assert!(doc.children(a).expect("a children").is_empty());
        assert_eq!(doc.children(b).expect("b children"), &[child]);
        assert_eq!(doc.parent(child).expect("parent"), Some(b));
    }

    #[test]
    fn insert_before_places_at_reference_position() {
        let mut doc = Document::new();
        let parent = doc.create_element("div");
        let first = doc.create_text("1");
        let second = doc.create_text("2");
        let middle = doc.create_text("mid");
        doc.append_child(parent, first).expect("first");
        doc.append_child(parent, second).expect("second");
        doc.insert_before(parent, middle, second).expect("insert");
        assert_eq!(
            doc.children(parent).expect("children"),
            &[first, middle, second]
        );
        assert_eq!(doc.text_content(parent).expect("text"), "1mid2");
    }

    #[test]
    fn remove_child_detaches_node() {
        let mut doc = Document::new();
        let parent = doc.create_element("div");
        let child = doc.create_text("x");
        doc.append_child(parent, child).expect("append");
        doc.remove_child(parent, child).expect("remove");
        assert!(doc.children(parent).expect("children").is_empty());
        assert_eq!(doc.parent(child).expect("parent"), None);
    }

    #[test]
    fn rejects_cycles_and_bad_references() {
        let mut doc = Document::new();
        let parent = doc.create_element("div");
        let child = doc.create_element("span");
        doc.append_child(parent, child).expect("append");
        assert_eq!(
            doc.append_child(child, parent),
            Err(DomError::Cycle(parent))
        );
        assert_eq!(
            doc.append_child(parent, parent),
            Err(DomError::Cycle(parent))
        );
        let other = doc.create_element("p");
        let reference = doc.create_text("x");
        assert_eq!(
            doc.insert_before(parent, other, reference),
            Err(DomError::InvalidReference(NodeId(4)))
        );
    }

    #[test]
    fn preorder_visits_parent_before_children() {
        let mut doc = Document::new();
        let parent = doc.create_element("div");
        let a = doc.create_text("a");
        let b = doc.create_text("b");
        doc.append_child(parent, a).expect("a");
        doc.append_child(parent, b).expect("b");
        doc.append_child(doc.document_node(), parent).expect("root");
        let order = doc.preorder(doc.document_node()).expect("preorder");
        assert_eq!(order, vec![doc.document_node(), parent, a, b]);
    }

    #[test]
    fn attribute_errors_for_non_elements_and_missing_nodes() {
        let mut doc = Document::new();
        let text = doc.create_text("t");
        assert_eq!(
            doc.set_attribute(text, "id", "x"),
            Err(DomError::NotAnElement(text))
        );
        assert_eq!(
            doc.set_attribute(NodeId(99), "id", "x"),
            Err(DomError::NodeNotFound(NodeId(99)))
        );
        assert_eq!(
            doc.remove_attribute(text, "id"),
            Err(DomError::NotAnElement(text))
        );
    }

    #[test]
    fn empty_document_reports_empty() {
        let doc = Document::new();
        assert!(doc.is_empty());
        assert_eq!(doc.len(), 1);
        assert_eq!(doc.document_element(), None);
    }
}
