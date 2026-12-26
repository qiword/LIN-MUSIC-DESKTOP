//! 文本叶子与 IFC 运行叶子的 measure。

use super::*;

/// 文本叶子 / IFC 运行叶子的 measure 回调：返回内容尺寸。
pub(super) fn measure_leaf(
    context: &LayoutContext<'_>,
    leaf: &TextLeaf,
    known: TaffySize<Option<f32>>,
    available: TaffySize<AvailableSpace>,
    viewport: (f32, f32),
) -> TaffySize<f32> {
    // 伪元素生成盒的内容尺寸为 0：内容由 display/padding/border 决定，
    // content:'' 是空字符串不应产生文本行盒（否则 ::before 会多出 line-height 高度）。
    if leaf.pseudo.is_some() {
        return TaffySize::ZERO;
    }
    if let Some(run) = &leaf.inline_run {
        if run.children.is_empty() {
            let fallback_style = ComputedStyle::default();
            let style = context.style_of(leaf.node).unwrap_or(&fallback_style);
            if let Some(kind) =
                crate::services::inline::form_control_layout_kind(context, leaf.node, style)
            {
                let available_width = match available.width {
                    AvailableSpace::Definite(width) => Some(width.max(0.0)),
                    AvailableSpace::MinContent => Some(0.0),
                    AvailableSpace::MaxContent => None,
                };
                let (width, height) = crate::services::inline::form_control_content_size(
                    context,
                    leaf.node,
                    style,
                    kind,
                    available_width,
                );
                return TaffySize {
                    width: known.width.unwrap_or(width),
                    height: known.height.unwrap_or(height),
                };
            }
            return TaffySize::ZERO;
        }
        let max_width = known.width.or(match available.width {
            AvailableSpace::Definite(width) => Some(width.max(0.0)),
            AvailableSpace::MinContent => Some(0.0),
            AvailableSpace::MaxContent => None,
        });
        let width = max_width.unwrap_or(1.0e7);
        let result = crate::services::inline::layout_inline(
            context,
            run.container,
            &run.children,
            (0.0, 0.0),
            width,
            viewport,
        );
        let measured = TaffySize {
            width: known.width.unwrap_or(result.width),
            height: known.height.unwrap_or(result.height),
        };
        // MaxContent 测量用 1e7 作为无限可用宽的哨兵；百分比宽度或占位 run 在无限基准下
        // 会被解析成哨兵量级，泄漏给 taffy 会污染 flex hypothetical/main size。
        // 检测到哨兵泄漏时按「无固有 max-content」归一为 0。
        const SENTINEL_LEAK: f32 = 1.0e6;
        if measured.width >= SENTINEL_LEAK || measured.height >= SENTINEL_LEAK {
            return TaffySize::ZERO;
        }
        return measured;
    }
    measure_text_leaf(context, leaf, known, available)
}

/// 统一的叶子 measure 入口（供 LayoutSession / layout_document_impl / 原子行内盒复用）。
pub(super) fn leaf_layout(
    context: &LayoutContext<'_>,
    inputs: LayoutInput,
    node_context: Option<&mut TextLeaf>,
    style: &TaffyStyle,
    viewport: (f32, f32),
) -> LayoutOutput {
    match node_context {
        Some(leaf) => compute_leaf_layout(
            inputs,
            style,
            |_, _| 0.0,
            |known, avail| measure_leaf(context, leaf, known, avail, viewport),
        ),
        None => compute_leaf_layout(inputs, style, |_, _| 0.0, |_, _| TaffySize::ZERO),
    }
}

/// 文本叶子的 measure 回调：按可用宽度折行，返回内容尺寸。
pub(super) fn measure_text_leaf(
    context: &LayoutContext<'_>,
    leaf: &TextLeaf,
    known: TaffySize<Option<f32>>,
    available: TaffySize<AvailableSpace>,
) -> TaffySize<f32> {
    let max_width = known.width.or(match available.width {
        AvailableSpace::Definite(width) => Some(width.max(0.0)),
        AvailableSpace::MinContent => Some(0.0),
        AvailableSpace::MaxContent => None,
    });
    let forced = max_width;
    let measured = layout_text_node(
        context,
        leaf.node,
        &leaf.text,
        Some(&leaf.parent_style),
        0.0,
        0.0,
        forced.unwrap_or(f32::MAX),
        forced,
    );
    let line_width = measured
        .text_lines
        .iter()
        .map(|line| line.width)
        .fold(0.0_f32, f32::max);
    TaffySize {
        width: known.width.unwrap_or(line_width),
        height: known.height.unwrap_or(measured.rect.height),
    }
}
