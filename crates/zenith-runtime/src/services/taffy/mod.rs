//! Taffy 布局接入（Flexbox / Grid / Block + 绝对定位）。
//!
//! 把 [`crate::services::dom::Document`] 与 [`crate::services::stylo::ComputedStyle`]
//! 映射成 [`taffy::Style`]，用 `TaffyTree` 计算布局，再回写为 [`LayoutTree`] / [`LayoutBox`]。
//!
//! 文本叶子通过 taffy measure 回调按可用宽度折行，排版复用 `layout::layout_text_node`。
//!
//! 说明：
//!
//! - `position: sticky` 暂按绝对定位处理；
//! - `position: fixed` 先按 absolute 计算，再按视口四边偏移定位；
//! - 按 CSS `order` 稳定排序子节点；
//! - 纯空白文本节点被跳过。

mod convert;
mod incremental;
mod layout_session;
mod map;
mod measure;
mod paint;
mod table;
mod tree;

use std::collections::HashMap;
use std::str::FromStr;

use taffy::prelude::{
    AlignContent as TaffyAlignContent, AlignItems as TaffyAlignItems, AlignSelf, AvailableSpace,
    BoxSizing as TaffyBoxSizing, Dimension as TaffyDimension, Display as TaffyDisplay,
    FlexDirection as TaffyFlexDirection, FlexWrap as TaffyFlexWrap, GridAutoFlow, GridPlacement,
    GridTemplateComponent, JustifyContent as TaffyJustifyContent, LengthPercentage,
    LengthPercentageAuto, Line, Position as TaffyPosition, Rect as TaffyRect, Size as TaffySize,
    Style as TaffyStyle, TaffyTree,
};
use taffy::style::{
    Clear as TaffyClear, Contain as TaffyContain, Direction as TaffyDirection, Float as TaffyFloat,
    GridTemplateArea, GridTemplateAreas, MaxTrackSizingFunction, MinTrackSizingFunction,
    TrackSizingFunction,
};
use taffy::style_helpers;
use taffy::{GridAutoTracks, GridTemplateTracks, LayoutInput, LayoutOutput, compute_leaf_layout};

use crate::domain::style::{Clear, Direction, Float};
use crate::ports::TextShaper;
use crate::services::dom::{Document, NodeId, NodeKind};
use crate::services::layout::{
    BorderSide, LayoutBox, LayoutContext, LayoutRect, LayoutTree, ScrollbarBox, TextLine,
    compute_all_styles, element_layout_box, is_paint_layer_root, is_stacking_context_root,
    layout_text_node, node_to_paint_order, text_align_offset,
};
use crate::services::stylo::{
    AlignItems, BackgroundRepeat, BackgroundSize, BlendMode, BorderCollapse, BorderStyle,
    BoxSizing, ComputedStyle, Dimension, Display, FlexDirection, FlexWrap, JustifyContent,
    ListStylePosition, ObjectFit, ObjectPosition, Overflow, ParsedStylesheet, Position, Rgba,
    TableLayout, TransformOrigin, simplify_style_dimensions,
};
use crate::services::text::FontId;

/// 行内格式化上下文（IFC）运行叶子的上下文：覆盖容器中一组连续的 inline 级子节点。
#[derive(Clone, PartialEq)]
struct InlineRunLeaf {
    /// IFC 所属的块容器元素。
    container: NodeId,
    /// 该运行覆盖的 DOM 子节点（有序）。
    children: Vec<NodeId>,
}

/// 生成内容伪元素类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PseudoKind {
    Before,
    After,
}

/// 文本叶子在 taffy 节点上下文中的信息（measure 回调与回写共用）。
///
/// `inline_run` 为 `Some` 时该叶子是 IFC 运行的测量叶子（`text`/`parent_style` 不使用）。
/// `pseudo` 为 `Some` 时该叶子是 `::before`/`::after` 生成盒：`node` 指向宿主元素，
/// `parent_style` 存伪元素自身的计算样式（custom_properties 已清空）。
#[derive(Clone)]
struct TextLeaf {
    node: NodeId,
    parent_style: ComputedStyle,
    text: String,
    inline_run: Option<InlineRunLeaf>,
    pseudo: Option<PseudoKind>,
}

use convert::*;
use incremental::*;
use map::*;
use measure::*;
use paint::*;
use table::*;
use tree::*;

pub use layout_session::{LayoutSession, layout_document};

/// 对单个 DOM 元素子树做一次独立 taffy 布局并回写成 `LayoutBox`（原点在 0,0）。
///
/// 供行内格式化上下文的原子行内盒（`inline-block` / `inline-flex` / `inline-grid` /
/// 替换元素）测量与放置使用：内部复用与整页相同的 taffy 管线（含嵌套 IFC）。
pub(crate) fn layout_subtree_box(
    context: &LayoutContext<'_>,
    node: NodeId,
    viewport: (f32, f32),
    available_width: f32,
) -> Option<LayoutBox> {
    let mut tree: TaffyTree<TextLeaf> = TaffyTree::new();
    let mut taffy_of: HashMap<NodeId, taffy::NodeId> = HashMap::new();
    let root_id = build_node(context, &mut tree, &mut taffy_of, node, false, viewport)?;
    let available_width = available_width.max(0.0);
    let root_width_auto = tree
        .style(root_id)
        .map(|style| style.size.width.is_auto())
        .unwrap_or(false);
    let mut measure =
        |inputs: LayoutInput,
         _node_id: taffy::NodeId,
         node_context: Option<&mut TextLeaf>,
         style: &TaffyStyle|
         -> LayoutOutput { leaf_layout(context, inputs, node_context, style, viewport) };
    let mut laid_out = false;
    if root_width_auto {
        // CSS 原子行内盒 width:auto 是 shrink-to-fit：min(max-content, max(min-content, available))。
        // taffy 根节点不解析 fit-content，先用 MaxContent 测最大内容宽。
        let max_available = TaffySize {
            width: AvailableSpace::MaxContent,
            height: AvailableSpace::MaxContent,
        };
        tree.compute_layout_with_measure(root_id, max_available, &mut measure)
            .ok()?;
        let intrinsic = tree.layout(root_id).ok()?.size.width;
        if intrinsic.is_finite() && intrinsic > 0.0 && intrinsic <= available_width {
            laid_out = true;
        }
    }
    if !laid_out {
        let available = TaffySize {
            width: AvailableSpace::Definite(available_width),
            height: AvailableSpace::MaxContent,
        };
        tree.compute_layout_with_measure(root_id, available, &mut measure)
            .ok()?;
    }
    convert_box(context, &tree, &taffy_of, node, (0.0, 0.0), viewport)
}

/// 按 CSS `order` 稳定排序后的子节点（文本/注释按 0）。
pub(crate) fn ordered_children(context: &LayoutContext<'_>, node: NodeId) -> Vec<NodeId> {
    let element = context.document.element(node);
    // 内联 `<svg>` 的子节点（path/rect/g）不参与 CSS 布局：它们由光栅化整树绘制。
    if element.is_some_and(|element| element.tag_name() == "svg") {
        return Vec::new();
    }
    let mut children = context
        .document
        .children(node)
        .map(|children| children.to_vec())
        .unwrap_or_default();
    // `<select>` 只摆选中的 `<option>`（没有就第一个）。
    if element.is_some_and(|element| element.tag_name() == "select") {
        let options: Vec<NodeId> = children
            .iter()
            .copied()
            .filter(|child| {
                context
                    .document
                    .element(*child)
                    .is_some_and(|element| element.tag_name() == "option")
            })
            .collect();
        if let Some(selected) = options
            .iter()
            .copied()
            .find(|option| {
                context
                    .document
                    .get_attribute(*option, "selected")
                    .is_some()
            })
            .or_else(|| options.first().copied())
        {
            children = vec![selected];
        }
    }
    // CSS `order` 全为 0（绝大多数容器）时保持 DOM 顺序，跳过排序与逐项样式查询。
    if children.iter().any(|child| {
        context
            .style_of(*child)
            .is_some_and(|style| style.order != 0)
    }) {
        children.sort_by_key(|child| {
            context
                .style_of(*child)
                .map(|style| style.order)
                .unwrap_or(0)
        });
    }
    children
}

fn nearest_element_style<'a>(
    context: &'a LayoutContext<'_>,
    node: NodeId,
) -> Option<&'a ComputedStyle> {
    let mut current = context.document.parent(node).ok().flatten();
    while let Some(id) = current {
        if context.document.element(id).is_some() {
            return context.style_of(id);
        }
        current = context.document.parent(id).ok().flatten();
    }
    None
}

#[cfg(test)]
mod incremental_removal_tests;
#[cfg(test)]
mod incremental_tests;
#[cfg(test)]
mod resize_tests;
#[cfg(test)]
mod tests;
