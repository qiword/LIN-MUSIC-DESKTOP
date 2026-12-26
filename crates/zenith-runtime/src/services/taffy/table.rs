//! CSS 表格到 Taffy grid 的收集与映射。

use super::*;

// 表格布局：表格根是 taffy grid 容器，单元格是 grid 子项；`thead`/`tbody`/`tr`
// 不生成布局盒（仅收集单元格时参与遍历）。使用 `GridAutoFlow::RowDense` + 显式
// 行/列轨道，并支持首行单元格的百分比列宽。

/// 列轨道意图（构造 `grid_template_columns` 的简化模型）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ColumnTrack {
    Auto,
    Length(f32),
    /// 百分比（CSS 数值 0..100）。
    Percent(f32),
    /// `minmax(<length>, auto)`（`<col>` 的 `min-width` 作为下限）。
    MinLength(f32),
    /// `minmax(0, 1fr)`：固定表格布局下均分剩余宽度的匿名列。
    Fraction,
}

impl ColumnTrack {
    fn is_auto(self) -> bool {
        matches!(self, Self::Auto)
    }

    fn to_taffy(self) -> TrackSizingFunction {
        match self {
            Self::Auto => style_helpers::auto(),
            Self::Length(px) => style_helpers::length(px),
            Self::Percent(percent) => style_helpers::percent(percent / 100.0),
            Self::MinLength(px) => {
                let min: MinTrackSizingFunction = style_helpers::length(px);
                let max: MaxTrackSizingFunction = style_helpers::auto();
                let track: TrackSizingFunction = style_helpers::minmax(min, max);
                track
            }
            Self::Fraction => {
                let min: MinTrackSizingFunction = style_helpers::length(0.0_f32);
                let max: MaxTrackSizingFunction = style_helpers::fr(1.0_f32);
                let track: TrackSizingFunction = style_helpers::minmax(min, max);
                track
            }
        }
    }
}

/// 一个参与表格 grid 的单元格。
pub(super) struct TableCellNode {
    pub(super) dom: NodeId,
    /// 行线（1 开始；对应 taffy `grid_row` 的显式行号）。
    pub(super) row: u16,
    pub(super) colspan: u16,
    pub(super) rowspan: u16,
}

/// 一行（`tr`）的尺寸约束。
pub(super) struct TableRowNode {
    /// 行指定的绝对高度（px）。
    height: Option<f32>,
    /// 行或只在本行的单元格是否指定了绝对高度。
    is_constrained: bool,
}

/// 收集表格结构后的中间结果（构建/回写共用同一遍历顺序）。
pub(super) struct TableStructure {
    pub(super) cells: Vec<TableCellNode>,
    /// 脱离表格网格的绝对定位后代（挂在表格末尾布局）。
    pub(super) oof: Vec<NodeId>,
    pub(super) rows: Vec<TableRowNode>,
    pub(super) columns: Vec<ColumnTrack>,
}

/// 与 taffy dense 自动放置一致的列游标（跳过被上一行 rowspan 占用的列）。
#[derive(Default)]
pub(super) struct ColumnCursor {
    col: u16,
    num_columns: u16,
    rowspans: Vec<u16>,
}

impl ColumnCursor {
    fn start_row(&mut self) {
        self.col = 0;
        for remaining in self.rowspans.iter_mut() {
            *remaining = remaining.saturating_sub(1);
        }
    }

    fn next_free(&mut self) -> u16 {
        while self
            .rowspans
            .get(self.col as usize)
            .is_some_and(|remaining| *remaining > 0)
        {
            self.col += 1;
        }
        self.col
    }

    fn place(&mut self, colspan: u16, rowspan: u16) {
        let end = self.col.saturating_add(colspan);
        if self.rowspans.len() < end as usize {
            self.rowspans.resize(end as usize, 0);
        }
        if let Some(slice) = self.rowspans.get_mut(self.col as usize..end as usize) {
            for remaining in slice {
                *remaining = rowspan.saturating_sub(1);
            }
        }
        self.col = end;
        self.num_columns = self.num_columns.max(end);
    }
}

/// 一个长度维度的像素值（百分比/auto 以 0 计）。
pub(super) fn dimension_px(dimension: &Dimension, viewport: (f32, f32)) -> f32 {
    dimension
        .resolve_px_with_viewport(0.0, viewport.0, viewport.1)
        .unwrap_or(0.0)
}

/// 边框实际使用的宽度：`none`/`hidden` 视为 0。
pub(super) fn used_border_width(width: f32, style: BorderStyle) -> f32 {
    if matches!(style, BorderStyle::None | BorderStyle::Hidden) {
        0.0
    } else {
        width
    }
}

/// 单元格的水平 padding + border（用于 `content-box` 列宽换算）。
pub(super) fn cell_horizontal_padding_border(style: &ComputedStyle, viewport: (f32, f32)) -> f32 {
    dimension_px(&style.padding.left, viewport)
        + dimension_px(&style.padding.right, viewport)
        + used_border_width(style.border_width.left, style.border_style.left)
        + used_border_width(style.border_width.right, style.border_style.right)
}

/// 由一个绝对/百分比维度推导列轨道意图。
pub(super) fn column_track_from_dimension(
    dimension: &Dimension,
    viewport: (f32, f32),
    extra: f32,
) -> ColumnTrack {
    match dimension {
        Dimension::Px(px) => {
            let value = *px + extra;
            if value > 0.0 {
                ColumnTrack::Length(value)
            } else {
                ColumnTrack::Auto
            }
        }
        Dimension::Percent(percent) => ColumnTrack::Percent(*percent),
        Dimension::Auto => ColumnTrack::Auto,
        other => {
            if let Some(percent) = expression_percent(other) {
                ColumnTrack::Percent(percent)
            } else if let Some(px) = expression_absolute(other, viewport) {
                let value = px + extra;
                if value > 0.0 {
                    ColumnTrack::Length(value)
                } else {
                    ColumnTrack::Auto
                }
            } else {
                ColumnTrack::Auto
            }
        }
    }
}

/// 收集 `<col>` / `colgroup` 的列宽（优先于单元格宽度）。
pub(super) fn collect_table_columns(
    context: &LayoutContext<'_>,
    node: NodeId,
    viewport: (f32, f32),
    columns: &mut Vec<ColumnTrack>,
) {
    if context.document.element(node).is_none() {
        return;
    }
    let Some(style) = context.style_of(node) else {
        return;
    };
    match style.display {
        Display::TableColumnGroup => {
            for child in ordered_children(context, node) {
                collect_table_columns(context, child, viewport, columns);
            }
        }
        Display::TableColumn => {
            let span = context
                .document
                .get_attribute(node, "span")
                .and_then(|value| value.trim().parse::<u16>().ok())
                .map(|value| value.max(1))
                .unwrap_or(1);
            let mut track = column_track_from_dimension(&style.width, viewport, 0.0);
            if let (ColumnTrack::Length(width), Dimension::Px(max)) = (track, &style.max_width)
                && *max > 0.0
                && *max < width
            {
                track = ColumnTrack::Length(*max);
            }
            if track.is_auto()
                && let Dimension::Px(min) = &style.min_width
                && *min > 0.0
            {
                track = ColumnTrack::MinLength(*min);
            }
            for _ in 0..span {
                columns.push(track);
            }
        }
        _ => {}
    }
}

/// 递归收集表格单元格（行组顺序：thead → 普通 → tfoot；支持 colspan/rowspan）。
pub(super) fn collect_table_cells(
    context: &LayoutContext<'_>,
    node: NodeId,
    border_collapse: BorderCollapse,
    viewport: (f32, f32),
    row: &mut u16,
    cursor: &mut ColumnCursor,
    structure: &mut TableStructure,
) {
    if context.document.element(node).is_none() {
        return;
    }
    let Some(style) = context.style_of(node) else {
        return;
    };
    if style.display == Display::None {
        return;
    }
    if matches!(style.position, Position::Absolute | Position::Fixed) {
        structure.oof.push(node);
        return;
    }
    match style.display {
        Display::TableRowGroup
        | Display::TableHeaderGroup
        | Display::TableFooterGroup
        | Display::Contents => {
            for child in ordered_children(context, node) {
                collect_table_cells(
                    context,
                    child,
                    border_collapse,
                    viewport,
                    row,
                    cursor,
                    structure,
                );
            }
        }
        Display::TableRow => {
            *row += 1;
            cursor.start_row();
            let height = match &style.height {
                Dimension::Px(px) => Some(*px),
                _ => None,
            };
            structure.rows.push(TableRowNode {
                height,
                is_constrained: height.is_some(),
            });
            for child in ordered_children(context, node) {
                collect_table_cells(
                    context,
                    child,
                    border_collapse,
                    viewport,
                    row,
                    cursor,
                    structure,
                );
            }
        }
        Display::TableCell => {
            let colspan = context
                .document
                .get_attribute(node, "colspan")
                .and_then(|value| value.trim().parse::<u16>().ok())
                .map(|value| value.max(1))
                .unwrap_or(1);
            let rowspan = context
                .document
                .get_attribute(node, "rowspan")
                .and_then(|value| value.trim().parse::<u16>().ok())
                .map(|value| value.clamp(1, 65534))
                .unwrap_or(1);
            let col = cursor.next_free();
            let col_needs_width = structure
                .columns
                .get(col as usize)
                .is_none_or(|track| track.is_auto());
            if *row == 1 && col_needs_width {
                let extra = if matches!(style.box_sizing, BoxSizing::ContentBox) {
                    cell_horizontal_padding_border(style, viewport)
                } else {
                    0.0
                };
                let track = match &style.width {
                    Dimension::Px(px) => {
                        let value = *px + extra;
                        if value > 0.0 {
                            ColumnTrack::Length(value)
                        } else {
                            ColumnTrack::Auto
                        }
                    }
                    // 自动布局采纳首行单元格的百分比宽度。
                    Dimension::Percent(percent) => ColumnTrack::Percent(*percent),
                    Dimension::Auto => ColumnTrack::Auto,
                    other => column_track_from_dimension(other, viewport, extra),
                };
                if let Some(slot) = structure.columns.get_mut(col as usize) {
                    if !track.is_auto() {
                        *slot = track;
                    }
                } else {
                    structure.columns.resize(col as usize, ColumnTrack::Auto);
                    structure.columns.push(track);
                }
            }
            if rowspan == 1
                && matches!(&style.height, Dimension::Px(_))
                && let Some(last) = structure.rows.last_mut()
            {
                last.is_constrained = true;
            }
            let _ = border_collapse;
            structure.cells.push(TableCellNode {
                dom: node,
                row: *row,
                colspan,
                rowspan,
            });
            cursor.place(colspan, rowspan);
        }
        _ => {
            // 表格内的非表格类型后代（如 caption）不参与表格 grid。
        }
    }
}

/// 收集表格结构（不含 taffy 节点/样式构造）。
pub(super) fn collect_table_structure(
    context: &LayoutContext<'_>,
    table_dom: NodeId,
    table_style: &ComputedStyle,
    viewport: (f32, f32),
) -> TableStructure {
    let table_children = ordered_children(context, table_dom);
    let mut columns: Vec<ColumnTrack> = Vec::new();
    for &child in &table_children {
        collect_table_columns(context, child, viewport, &mut columns);
    }
    let is_fixed = table_style.table_layout == TableLayout::Fixed
        && !matches!(table_style.width, Dimension::Auto);
    let border_collapse = table_style.border_collapse;
    let row_group_order = |dom: NodeId| -> u8 {
        match context.style_of(dom).map(|style| style.display) {
            Some(Display::TableHeaderGroup) => 0,
            Some(Display::TableFooterGroup) => 2,
            _ => 1,
        }
    };
    let mut structure = TableStructure {
        cells: Vec::new(),
        oof: Vec::new(),
        rows: Vec::new(),
        columns,
    };
    let mut row: u16 = 0;
    let mut cursor = ColumnCursor::default();
    for order in 0..3u8 {
        for &child in &table_children {
            if row_group_order(child) != order {
                continue;
            }
            collect_table_cells(
                context,
                child,
                border_collapse,
                viewport,
                &mut row,
                &mut cursor,
                &mut structure,
            );
        }
    }
    // 尾部 `<col>` 列（无单元格且为 auto）不产生额外 border-spacing。
    while structure.columns.len() > cursor.num_columns as usize
        && structure
            .columns
            .last()
            .is_some_and(|track| track.is_auto())
    {
        structure.columns.pop();
    }
    let remaining = if is_fixed {
        ColumnTrack::Fraction
    } else {
        ColumnTrack::Auto
    };
    let num_columns = cursor.num_columns.max(structure.columns.len() as u16);
    structure.columns.resize(num_columns as usize, remaining);
    if is_fixed {
        for track in &mut structure.columns {
            if track.is_auto() {
                *track = ColumnTrack::Fraction;
            }
        }
    }
    structure
}

/// 把表格根映射成 taffy grid 容器，并递归构建单元格/离格后代。
pub(super) fn build_table_node(
    context: &LayoutContext<'_>,
    tree: &mut TaffyTree<TextLeaf>,
    taffy_of: &mut HashMap<NodeId, taffy::NodeId>,
    dom_node: NodeId,
    dom_style: &ComputedStyle,
    mut style: TaffyStyle,
    viewport: (f32, f32),
) -> Option<taffy::NodeId> {
    let structure = collect_table_structure(context, dom_node, dom_style, viewport);
    style.display = TaffyDisplay::Grid;
    // dense 行流：每个单元格从最左列扫描第一个空轨道，能跳过被 rowspan 占用的列。
    style.grid_auto_flow = GridAutoFlow::RowDense;
    // grid 轨道对齐用初始值 `normal`（等同于 stretch，把剩余宽度分给 auto 轨道）；
    // 不沿用 ComputedStyle 里的 flex 初始值，否则 auto 列不吃剩余宽度。
    style.justify_content = TaffyJustifyContent::NORMAL;
    style.align_content = TaffyAlignContent::NORMAL;
    style.grid_auto_columns = Vec::new();
    style.grid_auto_rows = Vec::new();
    style.grid_template_columns = structure
        .columns
        .iter()
        .map(|track| track.to_taffy().into())
        .collect();
    // 行的 `height` 是下限：有多余表格高度时优先分给未约束行（auto 轨道）。
    let has_unconstrained_rows = structure.rows.iter().any(|row| !row.is_constrained);
    style.grid_template_rows = structure
        .rows
        .iter()
        .map(|row| {
            let min: MinTrackSizingFunction = match row.height {
                Some(height) => style_helpers::length(height),
                None => style_helpers::auto(),
            };
            let max: MaxTrackSizingFunction = if row.is_constrained && has_unconstrained_rows {
                style_helpers::max_content()
            } else {
                style_helpers::auto()
            };
            let track: TrackSizingFunction = style_helpers::minmax(min, max);
            track.into()
        })
        .collect();
    match dom_style.border_collapse {
        BorderCollapse::Separate => {
            let [spacing_x, spacing_y] = dom_style.border_spacing;
            let lp = |value: f32| -> LengthPercentage { style_helpers::length(value) };
            let padding_left = dimension_px(&dom_style.padding.left, viewport) + spacing_x;
            let padding_right = dimension_px(&dom_style.padding.right, viewport) + spacing_x;
            let padding_top = dimension_px(&dom_style.padding.top, viewport) + spacing_y;
            let padding_bottom = dimension_px(&dom_style.padding.bottom, viewport) + spacing_y;
            style.padding = TaffyRect {
                left: lp(padding_left),
                right: lp(padding_right),
                top: lp(padding_top),
                bottom: lp(padding_bottom),
            };
            style.gap = TaffySize {
                width: style_helpers::length(spacing_x),
                height: style_helpers::length(spacing_y),
            };
        }
        BorderCollapse::Collapse => {
            // 合并边框：单元格边框归零，表格 gap/边框取首单元格边框宽度。
            let (gap_x, gap_y) = structure
                .cells
                .first()
                .and_then(|cell| context.style_of(cell.dom))
                .map(|cell_style| {
                    let x = used_border_width(
                        cell_style.border_width.left,
                        cell_style.border_style.left,
                    )
                    .max(used_border_width(
                        cell_style.border_width.right,
                        cell_style.border_style.right,
                    ));
                    let y =
                        used_border_width(cell_style.border_width.top, cell_style.border_style.top)
                            .max(used_border_width(
                                cell_style.border_width.bottom,
                                cell_style.border_style.bottom,
                            ));
                    (x, y)
                })
                .unwrap_or((0.0, 0.0));
            style.gap = TaffySize {
                width: style_helpers::length(gap_x),
                height: style_helpers::length(gap_y),
            };
            let border_x: LengthPercentage = style_helpers::length(gap_x);
            let border_y: LengthPercentage = style_helpers::length(gap_y);
            style.border = TaffyRect {
                left: border_x,
                right: border_x,
                top: border_y,
                bottom: border_y,
            };
        }
    }
    let mut child_ids = Vec::with_capacity(structure.cells.len() + structure.oof.len());
    for cell in &structure.cells {
        let fallback_style: ComputedStyle;
        let cell_dom_style = match context.style_of(cell.dom) {
            Some(style) => style,
            None => {
                fallback_style = ComputedStyle::default();
                &fallback_style
            }
        };
        let cell_style = table_cell_style(cell, cell_dom_style, dom_style, viewport);
        if let Some(id) = build_element_node(
            context,
            tree,
            taffy_of,
            cell.dom,
            cell_dom_style,
            cell_style,
            viewport,
        ) {
            child_ids.push(id);
        }
    }
    for &oof in &structure.oof {
        if let Some(id) = build_node(context, tree, taffy_of, oof, false, viewport) {
            child_ids.push(id);
        }
    }
    let id = tree.new_with_children(style, &child_ids).ok()?;
    taffy_of.insert(dom_node, id);
    Some(id)
}

/// 单元格作为 grid 子项的 taffy 样式。
pub(super) fn table_cell_style(
    cell: &TableCellNode,
    cell_dom_style: &ComputedStyle,
    table_style: &ComputedStyle,
    viewport: (f32, f32),
) -> TaffyStyle {
    let mut style = map_style(cell_dom_style, viewport);
    if table_style.border_collapse == BorderCollapse::Collapse {
        let zero: LengthPercentage = style_helpers::length(0.0_f32);
        style.border = TaffyRect {
            left: zero,
            right: zero,
            top: zero,
            bottom: zero,
        };
    }
    let is_fixed = table_style.table_layout == TableLayout::Fixed
        && !matches!(table_style.width, Dimension::Auto);
    if is_fixed {
        let zero: LengthPercentageAuto = style_helpers::length(0.0_f32);
        style.min_size.width = zero;
    }
    let zero_margin: LengthPercentageAuto = style_helpers::length(0.0_f32);
    style.margin = TaffyRect {
        left: zero_margin,
        right: zero_margin,
        top: zero_margin,
        bottom: zero_margin,
    };
    let column_start: GridPlacement = style_helpers::auto();
    let column_end: GridPlacement = style_helpers::span(cell.colspan);
    style.grid_column = Line {
        start: column_start,
        end: column_end,
    };
    let row_start: GridPlacement = style_helpers::line(cell.row as i16);
    let row_end: GridPlacement = style_helpers::span(cell.rowspan);
    style.grid_row = Line {
        start: row_start,
        end: row_end,
    };
    style.size.width = TaffyDimension::auto();
    style
}
