//! ComputedStyle → Taffy Style 与样式转换工具。

use super::*;

pub(super) fn establishes_containing_block(style: &ComputedStyle) -> bool {
    !style.transform.is_identity()
        || style.filter.is_some()
        || style.backdrop_filter.is_some()
        || style.will_change_containing_block
        || style.perspective_containing_block
        || style.contain_layout
        || style.contain_paint
}

pub(super) fn has_containing_block_ancestor(context: &LayoutContext<'_>, node: NodeId) -> bool {
    let mut current = context.document.parent(node).ok().flatten();
    while let Some(id) = current {
        if let Some(style) = context.style_of(id)
            && establishes_containing_block(style)
        {
            return true;
        }
        current = context.document.parent(id).ok().flatten();
    }
    false
}

/// `ComputedStyle` → taffy `Style`（`viewport` 用于解析 `vw` / `vh`）。
pub(super) fn map_style(style: &ComputedStyle, viewport: (f32, f32)) -> TaffyStyle {
    let mut out = TaffyStyle::DEFAULT;
    out.display = match style.display {
        Display::None => TaffyDisplay::None,
        Display::Flex | Display::InlineFlex => TaffyDisplay::Flex,
        Display::Grid | Display::InlineGrid => TaffyDisplay::Grid,
        _ => TaffyDisplay::Block,
    };
    out.direction = match style.direction {
        Direction::Ltr => TaffyDirection::Ltr,
        Direction::Rtl => TaffyDirection::Rtl,
    };
    out.contain = {
        let mut contain = TaffyContain::NONE;
        if style.contain_layout {
            contain |= TaffyContain::LAYOUT;
        }
        if style.contain_paint {
            contain |= TaffyContain::PAINT;
        }
        contain
    };
    out.position = match style.position {
        Position::Static if establishes_containing_block(style) => TaffyPosition::Relative,
        Position::Static => TaffyPosition::Static,
        Position::Relative => TaffyPosition::Relative,
        Position::Absolute | Position::Fixed | Position::Sticky => TaffyPosition::Absolute,
    };
    out.float = match style.float {
        Float::None => TaffyFloat::None,
        Float::Left => TaffyFloat::Left,
        Float::Right => TaffyFloat::Right,
    };
    out.clear = match style.clear {
        Clear::None => TaffyClear::None,
        Clear::Left => TaffyClear::Left,
        Clear::Right => TaffyClear::Right,
        Clear::Both => TaffyClear::Both,
    };
    out.inset = TaffyRect {
        left: to_taffy_lpa(&style.inset.left, viewport),
        right: to_taffy_lpa(&style.inset.right, viewport),
        top: to_taffy_lpa(&style.inset.top, viewport),
        bottom: to_taffy_lpa(&style.inset.bottom, viewport),
    };
    let (width, width_min_bound, width_max_bound) =
        to_taffy_size_with_bounds(&style.width, viewport);
    let (height, height_min_bound, height_max_bound) =
        to_taffy_size_with_bounds(&style.height, viewport);
    out.size = TaffySize { width, height };
    out.box_sizing = match style.box_sizing {
        BoxSizing::BorderBox => TaffyBoxSizing::BorderBox,
        BoxSizing::ContentBox => TaffyBoxSizing::ContentBox,
    };
    out.aspect_ratio = style.aspect_ratio.filter(|ratio| *ratio > 0.0);
    let mut min_size = TaffySize {
        width: to_taffy_lpa(&style.min_width, viewport),
        height: to_taffy_lpa(&style.min_height, viewport),
    };
    let mut max_size = TaffySize {
        width: to_taffy_lpa(&style.max_width, viewport),
        height: to_taffy_lpa(&style.max_height, viewport),
    };
    if matches!(&style.min_width, Dimension::Auto)
        && let Some(bound) = width_min_bound
    {
        min_size.width = bound;
    }
    if matches!(&style.min_height, Dimension::Auto)
        && let Some(bound) = height_min_bound
    {
        min_size.height = bound;
    }
    if matches!(&style.max_width, Dimension::Auto)
        && let Some(bound) = width_max_bound
    {
        max_size.width = bound;
    }
    if matches!(&style.max_height, Dimension::Auto)
        && let Some(bound) = height_max_bound
    {
        max_size.height = bound;
    }
    out.min_size = min_size;
    out.max_size = max_size;
    out.margin = TaffyRect {
        left: to_taffy_lpa(&style.margin.left, viewport),
        right: to_taffy_lpa(&style.margin.right, viewport),
        top: to_taffy_lpa(&style.margin.top, viewport),
        bottom: to_taffy_lpa(&style.margin.bottom, viewport),
    };
    out.padding = TaffyRect {
        left: to_taffy_lp(&style.padding.left, viewport),
        right: to_taffy_lp(&style.padding.right, viewport),
        top: to_taffy_lp(&style.padding.top, viewport),
        bottom: to_taffy_lp(&style.padding.bottom, viewport),
    };
    out.overflow = taffy::Point {
        x: to_taffy_overflow(style.overflow_x),
        y: to_taffy_overflow(style.overflow_y),
    };
    out.gap = TaffySize {
        width: to_taffy_lp(&style.column_gap, viewport),
        height: to_taffy_lp(&style.row_gap, viewport),
    };
    out.flex_direction = match style.flex_direction {
        FlexDirection::Row => TaffyFlexDirection::Row,
        FlexDirection::RowReverse => TaffyFlexDirection::RowReverse,
        FlexDirection::Column => TaffyFlexDirection::Column,
        FlexDirection::ColumnReverse => TaffyFlexDirection::ColumnReverse,
    };
    out.flex_wrap = match style.flex_wrap {
        FlexWrap::NoWrap => TaffyFlexWrap::NoWrap,
        FlexWrap::Wrap => TaffyFlexWrap::Wrap,
        FlexWrap::WrapReverse => TaffyFlexWrap::WrapReverse,
    };
    out.flex_basis = to_taffy_dimension(&style.flex_basis, viewport);
    out.flex_grow = style.flex_grow.max(0.0);
    out.flex_shrink = style.flex_shrink.max(0.0);
    out.justify_content = to_taffy_justify_content(style.justify_content);
    out.align_items = to_taffy_align_items(style.align_items);
    out.align_self = style.align_self.map(to_taffy_align_self);
    out.align_content = match style.align_content {
        Some(value) => to_taffy_align_content(value),
        None => TaffyAlignContent::NORMAL,
    };
    out.justify_items = match style.justify_items {
        Some(value) => to_taffy_align_items(value),
        None => TaffyAlignItems::NORMAL,
    };
    out.justify_self = style.justify_self.map(to_taffy_align_self);

    // Grid 容器 / 子项：语法解析交给 taffy 的 `FromStr`（启用 `parse` feature）。
    if let Some(value) = &style.grid_template_columns
        && let Ok(tracks) =
            GridTemplateTracks::<String, GridTemplateComponent<String>>::from_str(value)
    {
        out.grid_template_columns = tracks.tracks;
        out.grid_template_column_names = tracks.line_names;
    }
    if let Some(value) = &style.grid_template_rows
        && let Ok(tracks) =
            GridTemplateTracks::<String, GridTemplateComponent<String>>::from_str(value)
    {
        out.grid_template_rows = tracks.tracks;
        out.grid_template_row_names = tracks.line_names;
    }
    if let Some(value) = &style.grid_template_areas {
        out.grid_template_areas = parse_grid_template_areas(value);
    }
    if let Some(value) = &style.grid_auto_columns
        && let Ok(tracks) = GridAutoTracks::from_str(value)
    {
        out.grid_auto_columns = tracks.0;
    }
    if let Some(value) = &style.grid_auto_rows
        && let Ok(tracks) = GridAutoTracks::from_str(value)
    {
        out.grid_auto_rows = tracks.0;
    }
    if let Some(value) = &style.grid_auto_flow
        && let Ok(flow) = GridAutoFlow::from_str(value)
    {
        out.grid_auto_flow = flow;
    }
    out.grid_column = Line {
        start: parse_grid_placement(style.grid_column_start.as_deref()),
        end: parse_grid_placement(style.grid_column_end.as_deref()),
    };
    out.grid_row = Line {
        start: parse_grid_placement(style.grid_row_start.as_deref()),
        end: parse_grid_placement(style.grid_row_end.as_deref()),
    };
    out
}

/// 表达式里纯百分比分量的值（0..100）；表达式含绝对长度时返回 `None`。
pub(super) fn expression_percent(dimension: &Dimension) -> Option<f32> {
    match dimension {
        Dimension::Percent(percent) => Some(*percent),
        Dimension::Calc {
            px,
            percent,
            vw,
            vh,
        } if *px == 0.0 && *vw == 0.0 && *vh == 0.0 => Some(*percent),
        Dimension::Min(values) | Dimension::Max(values) => {
            let is_max = matches!(dimension, Dimension::Max(_));
            let mut result: Option<f32> = None;
            for value in values {
                let percent = expression_percent(value)?;
                result = Some(match result {
                    None => percent,
                    Some(current) => {
                        if is_max {
                            current.max(percent)
                        } else {
                            current.min(percent)
                        }
                    }
                });
            }
            result
        }
        Dimension::Clamp {
            min,
            preferred,
            max,
        } => {
            let min = expression_percent(min)?;
            let preferred = expression_percent(preferred)?;
            let max = expression_percent(max)?;
            Some(preferred.max(min).min(max))
        }
        _ => None,
    }
}

/// 表达式不含百分比时的绝对像素值（基准取 0，vw/vh 已按视口折叠）。
pub(super) fn expression_absolute(dimension: &Dimension, viewport: (f32, f32)) -> Option<f32> {
    if dimension.has_percent() {
        return None;
    }
    dimension.resolve_px_with_viewport(0.0, viewport.0, viewport.1)
}

/// width / height 的 `min()/max()/clamp()` 混合百分比与绝对长度时，
/// 拆成 taffy 的 size 与 min/max 约束（如 `min(100%, 460px)` → width:100%; max-width:460px）。
pub(super) fn to_taffy_size_with_bounds(
    dimension: &Dimension,
    viewport: (f32, f32),
) -> (
    TaffyDimension,
    Option<LengthPercentageAuto>,
    Option<LengthPercentageAuto>,
) {
    match dimension {
        Dimension::Min(values) => {
            let mut percent: Option<f32> = None;
            let mut absolute: Option<f32> = None;
            for value in values {
                if let Some(value_percent) = expression_percent(value) {
                    percent =
                        Some(percent.map_or(value_percent, |current| current.min(value_percent)));
                } else if let Some(px) = expression_absolute(value, viewport) {
                    absolute = Some(absolute.map_or(px, |current| current.min(px)));
                }
            }
            match (percent, absolute) {
                (Some(percent), Some(px)) => (
                    TaffyDimension::percent(percent / 100.0),
                    None,
                    Some(LengthPercentageAuto::length(px)),
                ),
                (Some(percent), None) => (TaffyDimension::percent(percent / 100.0), None, None),
                (None, Some(px)) => (TaffyDimension::length(px), None, None),
                (None, None) => (to_taffy_dimension(dimension, viewport), None, None),
            }
        }
        Dimension::Max(values) => {
            let mut percent: Option<f32> = None;
            let mut absolute: Option<f32> = None;
            for value in values {
                if let Some(value_percent) = expression_percent(value) {
                    percent =
                        Some(percent.map_or(value_percent, |current| current.max(value_percent)));
                } else if let Some(px) = expression_absolute(value, viewport) {
                    absolute = Some(absolute.map_or(px, |current| current.max(px)));
                }
            }
            match (percent, absolute) {
                (Some(percent), Some(px)) => (
                    TaffyDimension::percent(percent / 100.0),
                    Some(LengthPercentageAuto::length(px)),
                    None,
                ),
                (Some(percent), None) => (TaffyDimension::percent(percent / 100.0), None, None),
                (None, Some(px)) => (TaffyDimension::length(px), None, None),
                (None, None) => (to_taffy_dimension(dimension, viewport), None, None),
            }
        }
        Dimension::Clamp {
            min,
            preferred,
            max,
        } => (
            to_taffy_dimension(preferred, viewport),
            expression_absolute(min, viewport).map(LengthPercentageAuto::length),
            expression_absolute(max, viewport).map(LengthPercentageAuto::length),
        ),
        _ => (to_taffy_dimension(dimension, viewport), None, None),
    }
}

pub(super) fn to_taffy_dimension(dimension: &Dimension, viewport: (f32, f32)) -> TaffyDimension {
    match dimension {
        Dimension::Auto => TaffyDimension::auto(),
        Dimension::Px(px) => TaffyDimension::length(*px),
        Dimension::Percent(percent) => TaffyDimension::percent(percent / 100.0),
        Dimension::Vw(value) => TaffyDimension::length(viewport.0 * value / 100.0),
        Dimension::Vh(value) => TaffyDimension::length(viewport.1 * value / 100.0),
        Dimension::Calc {
            px,
            percent,
            vw,
            vh,
        } => {
            if *percent != 0.0 {
                TaffyDimension::percent(percent / 100.0)
            } else {
                TaffyDimension::length(*px + viewport.0 * *vw / 100.0 + viewport.1 * *vh / 100.0)
            }
        }
        Dimension::Min(_) | Dimension::Max(_) | Dimension::Clamp { .. } => {
            if let Some(percent) = expression_percent(dimension) {
                TaffyDimension::percent(percent / 100.0)
            } else if let Some(px) = expression_absolute(dimension, viewport) {
                TaffyDimension::length(px)
            } else {
                TaffyDimension::auto()
            }
        }
    }
}

pub(super) fn to_taffy_lp(dimension: &Dimension, viewport: (f32, f32)) -> LengthPercentage {
    match dimension {
        Dimension::Px(px) => LengthPercentage::length(*px),
        Dimension::Percent(percent) => LengthPercentage::percent(percent / 100.0),
        Dimension::Vw(value) => LengthPercentage::length(viewport.0 * value / 100.0),
        Dimension::Vh(value) => LengthPercentage::length(viewport.1 * value / 100.0),
        Dimension::Calc {
            px,
            percent,
            vw,
            vh,
        } => {
            if *percent != 0.0 {
                LengthPercentage::percent(percent / 100.0)
            } else {
                LengthPercentage::length(*px + viewport.0 * *vw / 100.0 + viewport.1 * *vh / 100.0)
            }
        }
        Dimension::Min(_) | Dimension::Max(_) | Dimension::Clamp { .. } => {
            if let Some(percent) = expression_percent(dimension) {
                LengthPercentage::percent(percent / 100.0)
            } else if let Some(px) = expression_absolute(dimension, viewport) {
                LengthPercentage::length(px)
            } else {
                LengthPercentage::length(0.0)
            }
        }
        Dimension::Auto => LengthPercentage::length(0.0),
    }
}

pub(super) fn to_taffy_lpa(dimension: &Dimension, viewport: (f32, f32)) -> LengthPercentageAuto {
    match dimension {
        Dimension::Auto => LengthPercentageAuto::auto(),
        Dimension::Px(px) => LengthPercentageAuto::length(*px),
        Dimension::Percent(percent) => LengthPercentageAuto::percent(percent / 100.0),
        Dimension::Vw(value) => LengthPercentageAuto::length(viewport.0 * value / 100.0),
        Dimension::Vh(value) => LengthPercentageAuto::length(viewport.1 * value / 100.0),
        Dimension::Calc {
            px,
            percent,
            vw,
            vh,
        } => {
            if *percent != 0.0 {
                LengthPercentageAuto::percent(percent / 100.0)
            } else {
                LengthPercentageAuto::length(
                    *px + viewport.0 * *vw / 100.0 + viewport.1 * *vh / 100.0,
                )
            }
        }
        Dimension::Min(_) | Dimension::Max(_) | Dimension::Clamp { .. } => {
            if let Some(percent) = expression_percent(dimension) {
                LengthPercentageAuto::percent(percent / 100.0)
            } else if let Some(px) = expression_absolute(dimension, viewport) {
                LengthPercentageAuto::length(px)
            } else {
                LengthPercentageAuto::auto()
            }
        }
    }
}

pub(super) fn to_taffy_overflow(overflow: Overflow) -> taffy::Overflow {
    match overflow {
        Overflow::Visible => taffy::Overflow::Visible,
        Overflow::Hidden | Overflow::Auto => taffy::Overflow::Hidden,
        Overflow::Scroll => taffy::Overflow::Scroll,
        Overflow::Clip => taffy::Overflow::Clip,
    }
}

pub(super) fn to_taffy_align_items(value: AlignItems) -> TaffyAlignItems {
    match value {
        AlignItems::FlexStart => TaffyAlignItems::FLEX_START,
        AlignItems::FlexEnd => TaffyAlignItems::FLEX_END,
        AlignItems::Center => TaffyAlignItems::CENTER,
        AlignItems::Stretch => TaffyAlignItems::STRETCH,
        AlignItems::Baseline => TaffyAlignItems::BASELINE,
        AlignItems::Start => TaffyAlignItems::START,
        AlignItems::End => TaffyAlignItems::END,
    }
}

pub(super) fn to_taffy_align_self(value: AlignItems) -> AlignSelf {
    to_taffy_align_items(value)
}

pub(super) fn to_taffy_justify_content(value: JustifyContent) -> TaffyJustifyContent {
    match value {
        JustifyContent::FlexStart => TaffyJustifyContent::FLEX_START,
        JustifyContent::FlexEnd => TaffyJustifyContent::FLEX_END,
        JustifyContent::Center => TaffyJustifyContent::CENTER,
        JustifyContent::SpaceBetween => TaffyJustifyContent::SPACE_BETWEEN,
        JustifyContent::SpaceAround => TaffyJustifyContent::SPACE_AROUND,
        JustifyContent::SpaceEvenly => TaffyJustifyContent::SPACE_EVENLY,
        JustifyContent::Start => TaffyJustifyContent::START,
        JustifyContent::End => TaffyJustifyContent::END,
        JustifyContent::Stretch => TaffyJustifyContent::STRETCH,
    }
}

pub(super) fn to_taffy_align_content(value: JustifyContent) -> TaffyAlignContent {
    match value {
        JustifyContent::FlexStart => TaffyAlignContent::FLEX_START,
        JustifyContent::FlexEnd => TaffyAlignContent::FLEX_END,
        JustifyContent::Center => TaffyAlignContent::CENTER,
        JustifyContent::SpaceBetween => TaffyAlignContent::SPACE_BETWEEN,
        JustifyContent::SpaceAround => TaffyAlignContent::SPACE_AROUND,
        JustifyContent::SpaceEvenly => TaffyAlignContent::SPACE_EVENLY,
        JustifyContent::Start => TaffyAlignContent::START,
        JustifyContent::End => TaffyAlignContent::END,
        JustifyContent::Stretch => TaffyAlignContent::STRETCH,
    }
}

pub(super) fn parse_grid_template_areas(value: &str) -> Option<GridTemplateAreas<String>> {
    let value = value.trim();
    if value.is_empty() || value == "none" {
        return None;
    }
    let mut rows = Vec::new();
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.peek().copied() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if ch != '"' && ch != '\'' {
            return None;
        }
        chars.next();
        let mut row = String::new();
        let mut closed = false;
        while let Some(next) = chars.next() {
            if next == ch {
                if chars.peek() == Some(&ch) {
                    row.push(ch);
                    chars.next();
                } else {
                    closed = true;
                    break;
                }
            } else {
                row.push(next);
            }
        }
        if !closed {
            return None;
        }
        rows.push(row);
    }
    if rows.is_empty() {
        return None;
    }
    let cells: Vec<Vec<&str>> = rows
        .iter()
        .map(|row| row.split_whitespace().collect())
        .collect();
    let column_count = cells.iter().map(|row| row.len()).max().unwrap_or(0);
    if column_count == 0 {
        return None;
    }
    let mut bounds: HashMap<&str, (usize, usize, usize, usize)> = HashMap::new();
    for (row_index, row) in cells.iter().enumerate() {
        for (column_index, cell) in row.iter().enumerate() {
            if cell.starts_with('.') && cell.chars().all(|c| c == '.') {
                continue;
            }
            let entry =
                bounds
                    .entry(*cell)
                    .or_insert((row_index, row_index, column_index, column_index));
            entry.0 = entry.0.min(row_index);
            entry.1 = entry.1.max(row_index);
            entry.2 = entry.2.min(column_index);
            entry.3 = entry.3.max(column_index);
        }
    }
    if bounds.is_empty() {
        return None;
    }
    let mut names: Vec<&str> = bounds.keys().copied().collect();
    names.sort_unstable();
    let areas = names
        .into_iter()
        .filter_map(|name| {
            let &(row_start, row_end, column_start, column_end) = bounds.get(name)?;
            Some(GridTemplateArea {
                name: name.to_owned(),
                row_start: (row_start + 1) as u16,
                row_end: (row_end + 2) as u16,
                column_start: (column_start + 1) as u16,
                column_end: (column_end + 2) as u16,
            })
        })
        .collect();
    Some(GridTemplateAreas {
        areas,
        row_count: rows.len() as u16,
        column_count: column_count as u16,
    })
}

pub(super) fn parse_grid_placement(value: Option<&str>) -> GridPlacement {
    match value {
        Some(text) => GridPlacement::from_str(text).unwrap_or_default(),
        None => GridPlacement::default(),
    }
}
