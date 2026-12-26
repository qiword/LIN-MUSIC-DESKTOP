//! 把级联声明应用到 ComputedStyle 长手属性。

use super::*;

pub(super) fn apply_cascaded(
    style: &mut ComputedStyle,
    cascaded: &super::super::CascadedStyle,
    parent: Option<&ComputedStyle>,
) {
    if let Some(value) = cascaded.get("display") {
        style.display = parse_display(value);
    }
    if let Some(value) = cascaded.get("direction") {
        style.direction = parse_direction(value);
    }
    if let Some(value) = cascaded.get("float") {
        style.float = parse_float(value, style.direction);
    }
    if let Some(value) = cascaded.get("clear") {
        style.clear = parse_clear(value, style.direction);
    }
    if let Some(value) = cascaded.get("position") {
        style.position = parse_position(value);
    }
    if let Some(value) = cascaded.get("list-style-type") {
        style.list_style_type = parse_list_style_type(value);
    }
    if let Some(value) = cascaded.get("list-style-position") {
        style.list_style_position = parse_list_style_position(value);
    }
    if let Some(value) = cascaded.get("border-collapse") {
        style.border_collapse = parse_border_collapse(value);
    }
    if let Some(value) = cascaded.get("border-spacing") {
        style.border_spacing = parse_border_spacing(value);
    }
    if let Some(value) = cascaded.get("table-layout") {
        style.table_layout = parse_table_layout(value);
    }
    if let Some(value) = cascaded.get("color") {
        match cascaded.typed_get("color") {
            Some(TypedDeclaration::Color(Some(color))) => style.color = *color,
            // `currentColor`：保留继承来的 color。
            Some(TypedDeclaration::Color(None)) => {}
            _ => {
                if let Some(color) = parse_color(value) {
                    style.color = color;
                }
            }
        }
    }
    if let Some(value) = cascaded.get("background-color") {
        match cascaded.typed_get("background-color") {
            Some(TypedDeclaration::Color(Some(color))) => style.background_color = Some(*color),
            Some(TypedDeclaration::Color(None)) => style.background_color = Some(style.color),
            _ => {
                if let Some(color) = parse_color(value) {
                    style.background_color = Some(color);
                }
            }
        }
    }
    let dimension_value = |name: &str| -> Option<Dimension> {
        match cascaded.typed_get(name) {
            Some(TypedDeclaration::Dimension(dimension)) => Some(dimension.clone()),
            _ => cascaded.get(name).map(parse_dimension),
        }
    };
    if let Some(dimension) = dimension_value("width") {
        style.width = dimension;
    }
    if let Some(dimension) = dimension_value("height") {
        style.height = dimension;
    }
    if let Some(dimension) = dimension_value("min-width") {
        style.min_width = dimension;
    }
    if let Some(dimension) = dimension_value("min-height") {
        style.min_height = dimension;
    }
    if let Some(dimension) = dimension_value("max-width") {
        style.max_width = dimension;
    }
    if let Some(dimension) = dimension_value("max-height") {
        style.max_height = dimension;
    }
    if let Some(dimension) = dimension_value("margin-top") {
        style.margin.top = dimension;
    }
    if let Some(dimension) = dimension_value("margin-right") {
        style.margin.right = dimension;
    }
    if let Some(dimension) = dimension_value("margin-bottom") {
        style.margin.bottom = dimension;
    }
    if let Some(dimension) = dimension_value("margin-left") {
        style.margin.left = dimension;
    }
    if let Some(dimension) = dimension_value("padding-top") {
        style.padding.top = dimension;
    }
    if let Some(dimension) = dimension_value("padding-right") {
        style.padding.right = dimension;
    }
    if let Some(dimension) = dimension_value("padding-bottom") {
        style.padding.bottom = dimension;
    }
    if let Some(dimension) = dimension_value("padding-left") {
        style.padding.left = dimension;
    }
    if let Some(value) = cascaded.get("font-size") {
        match cascaded.typed_get("font-size") {
            Some(TypedDeclaration::FontSize(dimension)) => {
                apply_font_size(style, dimension.clone());
            }
            _ => style.font_size = parse_font_size(value).unwrap_or(style.font_size),
        }
    }
    if let Some(value) = cascaded.get("font-weight") {
        style.font_weight = parse_font_weight(value, style.font_weight);
    }
    if let Some(value) = cascaded.get("font-style") {
        style.font_style = parse_font_style(value);
    }
    if let Some(value) = cascaded
        .get("font-width")
        .or_else(|| cascaded.get("font-stretch"))
    {
        style.font_stretch = parse_font_stretch(value);
    }
    match cascaded.typed_get("aspect-ratio") {
        Some(TypedDeclaration::AspectRatio(ratio)) => style.aspect_ratio = *ratio,
        _ => {
            if let Some(value) = cascaded.get("aspect-ratio") {
                style.aspect_ratio = parse_aspect_ratio(value);
            }
        }
    }
    if let Some(value) = cascaded.get("letter-spacing") {
        style.letter_spacing = parse_letter_spacing(value, style.font_size);
    }
    if let Some(value) = cascaded.get("word-spacing") {
        style.word_spacing = parse_letter_spacing(value, style.font_size);
    }
    if let Some(value) = cascaded.get("font-kerning") {
        style.font_kerning = parse_font_kerning(value);
    }
    if let Some(value) = cascaded.get("font-feature-settings") {
        style.font_feature_settings = parse_font_feature_settings(value);
    }
    if let Some(value) = cascaded.get("text-overflow") {
        style.text_overflow_ellipsis = value.split_whitespace().any(|part| part == "ellipsis");
    }
    match cascaded.typed_get("text-align") {
        Some(TypedDeclaration::TextAlign(align)) => style.text_align = *align,
        _ => {
            if let Some(align) = cascaded.get("text-align").and_then(parse_text_align) {
                style.text_align = align;
            }
        }
    }
    match cascaded.typed_get("text-transform") {
        Some(TypedDeclaration::TextTransform(transform)) => style.text_transform = *transform,
        _ => {
            if let Some(transform) = cascaded
                .get("text-transform")
                .and_then(parse_text_transform)
            {
                style.text_transform = transform;
            }
        }
    }
    if let Some(value) = cascaded.get("font-variant-numeric") {
        style.font_variant_numeric = parse_font_variant_numeric(value);
    }
    if let Some(value) = cascaded.get("word-break") {
        style.word_break = parse_word_break(value);
    }
    if let Some(value) = cascaded.get("overflow-wrap") {
        style.overflow_wrap = parse_overflow_wrap(value);
    }
    if let Some(value) = cascaded.get("line-clamp") {
        style.line_clamp = parse_line_clamp(value);
    }
    let wrap_mode = cascaded.get("text-wrap-mode");
    let collapse = cascaded.get("white-space-collapse");
    if wrap_mode.is_some() || collapse.is_some() {
        style.white_space = resolve_white_space(wrap_mode, collapse);
    }
    if let Some(value) = cascaded.get("font-family")
        && let Some(families) = parse_font_family_list(value)
    {
        style.font_family = families.first().cloned();
        style.font_families = families;
    }
    if let Some(value) = cascaded.get("line-height") {
        style.line_height = parse_line_height(value);
    }
    if let Some(value) = cascaded.get("flex-direction") {
        style.flex_direction = parse_flex_direction(value);
    }
    if let Some(value) = cascaded.get("flex-wrap") {
        style.flex_wrap = parse_flex_wrap(value);
    }
    if let Some(value) = cascaded.get("justify-content") {
        style.justify_content = parse_justify_content(value);
    }
    if let Some(value) = cascaded.get("align-items") {
        style.align_items = parse_align_items(value);
    }
    if let Some(value) = cascaded.get("flex-grow").and_then(parse_f32) {
        style.flex_grow = value;
    }
    if let Some(value) = cascaded.get("flex-shrink").and_then(parse_f32) {
        style.flex_shrink = value;
    }
    if let Some(dimension) = dimension_value("row-gap") {
        style.row_gap = dimension;
    }
    if let Some(dimension) = dimension_value("column-gap") {
        style.column_gap = dimension;
    }
    let inherited_radii = parent.map(|parent| parent.border_radius.clone());
    let inherited_radii_y = parent.map(|parent| parent.border_radius_y.clone());
    let current_radii = style.border_radius.clone();
    let current_radii_y = style.border_radius_y.clone();
    let parse_radius_pair = |value: &str, index: usize| -> (Dimension, Dimension) {
        if value.trim().eq_ignore_ascii_case("inherit") {
            let x = inherited_radii
                .as_ref()
                .map(|radii| radii[index].clone())
                .unwrap_or_else(|| current_radii[index].clone());
            let y = inherited_radii_y
                .as_ref()
                .map(|radii| radii[index].clone())
                .unwrap_or_else(|| current_radii_y[index].clone());
            return (x, y);
        }
        // 长手值可以是 `10px` 或 `10px 20px`（水平 垂直）。
        let mut parts = split_whitespace_ignoring_parens(value).into_iter();
        let x = parts.next().map(parse_dimension);
        let y = parts.next().map(parse_dimension);
        match (x, y) {
            (Some(x), Some(y)) => (x.clone(), y),
            (Some(x), None) => (x.clone(), x),
            _ => (Dimension::Auto, Dimension::Auto),
        }
    };
    let radius_value = |name: &str, index: usize| -> Option<(Dimension, Dimension)> {
        match cascaded.typed_get(name) {
            Some(TypedDeclaration::CornerRadius(x, y)) => Some((x.clone(), y.clone())),
            Some(TypedDeclaration::Dimension(dimension)) => {
                Some((dimension.clone(), dimension.clone()))
            }
            _ => cascaded
                .get(name)
                .map(|value| parse_radius_pair(value, index)),
        }
    };
    for (name, index) in [
        ("border-top-left-radius", 0),
        ("border-top-right-radius", 1),
        ("border-bottom-right-radius", 2),
        ("border-bottom-left-radius", 3),
    ] {
        if let Some((x, y)) = radius_value(name, index) {
            style.border_radius[index] = x;
            style.border_radius_y[index] = y;
        }
    }
    if let Some(value) = cascaded.get("border-top-width")
        && let Some(width) = parse_border_width(value)
    {
        style.border_width.top = width;
    }
    if let Some(value) = cascaded.get("border-right-width")
        && let Some(width) = parse_border_width(value)
    {
        style.border_width.right = width;
    }
    if let Some(value) = cascaded.get("border-bottom-width")
        && let Some(width) = parse_border_width(value)
    {
        style.border_width.bottom = width;
    }
    if let Some(value) = cascaded.get("border-left-width")
        && let Some(width) = parse_border_width(value)
    {
        style.border_width.left = width;
    }
    if let Some(value) = cascaded.get("border-top-style") {
        style.border_style.top = match cascaded.typed_get("border-top-style") {
            Some(TypedDeclaration::BorderStyle(border_style)) => *border_style,
            _ => parse_border_style(value),
        };
    }
    if let Some(value) = cascaded.get("border-right-style") {
        style.border_style.right = match cascaded.typed_get("border-right-style") {
            Some(TypedDeclaration::BorderStyle(border_style)) => *border_style,
            _ => parse_border_style(value),
        };
    }
    if let Some(value) = cascaded.get("border-bottom-style") {
        style.border_style.bottom = match cascaded.typed_get("border-bottom-style") {
            Some(TypedDeclaration::BorderStyle(border_style)) => *border_style,
            _ => parse_border_style(value),
        };
    }
    if let Some(value) = cascaded.get("border-left-style") {
        style.border_style.left = match cascaded.typed_get("border-left-style") {
            Some(TypedDeclaration::BorderStyle(border_style)) => *border_style,
            _ => parse_border_style(value),
        };
    }
    if let Some(value) = cascaded.get("border-top-color") {
        style.border_color.top = match cascaded.typed_get("border-top-color") {
            Some(TypedDeclaration::Color(color)) => *color,
            _ => parse_color(value),
        };
    }
    if let Some(value) = cascaded.get("border-right-color") {
        style.border_color.right = match cascaded.typed_get("border-right-color") {
            Some(TypedDeclaration::Color(color)) => *color,
            _ => parse_color(value),
        };
    }
    if let Some(value) = cascaded.get("border-bottom-color") {
        style.border_color.bottom = match cascaded.typed_get("border-bottom-color") {
            Some(TypedDeclaration::Color(color)) => *color,
            _ => parse_color(value),
        };
    }
    if let Some(value) = cascaded.get("border-left-color") {
        style.border_color.left = match cascaded.typed_get("border-left-color") {
            Some(TypedDeclaration::Color(color)) => *color,
            _ => parse_color(value),
        };
    }
    let background_images = cascaded
        .get("background-image")
        .map(parse_background_images)
        .unwrap_or_default();
    let background_sizes = cascaded
        .get("background-size")
        .map(parse_background_size_list)
        .unwrap_or_default();
    let background_repeats = cascaded
        .get("background-repeat")
        .map(parse_background_repeat_list)
        .unwrap_or_default();
    let background_positions = parse_background_position_layers(cascaded);
    let layer_count = background_images
        .len()
        .max(background_sizes.len())
        .max(background_repeats.len())
        .max(background_positions.len());
    let mut layers = Vec::with_capacity(layer_count);
    for index in 0..layer_count {
        let source = background_images
            .get(index % background_images.len().max(1))
            .cloned()
            .unwrap_or((None, None));
        let size = background_sizes
            .get(index % background_sizes.len().max(1))
            .cloned()
            .unwrap_or(BackgroundSize::Auto);
        let repeat = background_repeats
            .get(index % background_repeats.len().max(1))
            .copied()
            .unwrap_or_default();
        let position = background_positions
            .get(index % background_positions.len().max(1))
            .copied()
            .unwrap_or((BackgroundPosition::default(), BackgroundPosition::default()));
        layers.push(BackgroundLayer {
            image: source.0,
            gradient: source.1,
            size,
            repeat,
            position,
        });
    }
    if let Some(first) = layers.first() {
        style.background_image = first.image.clone();
        style.background_gradient = first.gradient.clone();
        style.background_size = first.size.clone();
        style.background_repeat = first.repeat;
        style.background_position = first.position;
    }
    style.background_layers = layers;
    if let Some(value) = cascaded.get("clip-path") {
        style.clip_path = parse_clip_path(value);
    }
    if let Some(value) = cascaded.get("object-fit") {
        style.object_fit = parse_object_fit(value);
    }
    if let Some(value) = cascaded.get("object-position") {
        let (x, y) = parse_background_position(value);
        style.object_position = ObjectPosition { x, y };
    }
    if let Some(value) = cascaded.get("text-indent") {
        style.text_indent = parse_text_indent(value, style.font_size);
    }
    if let Some(value) = cascaded.get("box-sizing") {
        style.box_sizing = parse_box_sizing(value);
    }
    if let Some(value) = cascaded.get("filter") {
        let value = value.trim();
        style.filter = if value.is_empty() || value == "none" {
            None
        } else {
            Some(value.to_owned())
        };
    }
    if let Some(value) = cascaded.get("backdrop-filter") {
        style.backdrop_filter = parse_backdrop_filter(value);
    }
    if let Some(value) = cascaded.get("will-change") {
        style.will_change_containing_block = value.split(',').any(|item| {
            matches!(
                item.trim().to_ascii_lowercase().as_str(),
                "transform" | "filter" | "backdrop-filter" | "perspective" | "contain"
            )
        });
    }
    if let Some(value) = cascaded.get("perspective") {
        let value = value.trim();
        style.perspective_containing_block =
            !value.is_empty() && !value.eq_ignore_ascii_case("none");
    }
    if let Some(value) = cascaded.get("contain") {
        style.contain_layout = false;
        style.contain_paint = false;
        for item in value.split_whitespace() {
            match item.to_ascii_lowercase().as_str() {
                "layout" => style.contain_layout = true,
                "paint" => style.contain_paint = true,
                "strict" => {
                    style.contain_layout = true;
                    style.contain_paint = true;
                }
                "content" => {
                    style.contain_layout = true;
                    style.contain_paint = true;
                }
                _ => {}
            }
        }
    }
    if let Some(value) = cascaded.get("mix-blend-mode") {
        style.mix_blend_mode = parse_mix_blend_mode(value);
    }
    if let Some(value) = cascaded.get("outline-width")
        && let Some(width) = parse_border_width(value)
    {
        style.outline_width = width;
    }
    if let Some(value) = cascaded.get("outline-style") {
        style.outline_style = parse_border_style(value);
    }
    if let Some(value) = cascaded.get("outline-color") {
        style.outline_color = parse_color(value);
    }
    if let Some(value) = cascaded.get("outline-offset")
        && let Some(offset) = parse_px(value)
    {
        style.outline_offset = offset;
    }
    if let Some(value) = cascaded.get("box-shadow") {
        style.box_shadows = match cascaded.typed_get("box-shadow") {
            Some(TypedDeclaration::BoxShadow(list)) => list
                .iter()
                .cloned()
                .map(|shadow| shadow.into_box_shadow(style.color))
                .collect(),
            _ => parse_box_shadows(value, style.color),
        };
    }
    if let Some(value) = cascaded.get("text-shadow") {
        style.text_shadows = match cascaded.typed_get("text-shadow") {
            Some(TypedDeclaration::TextShadow(list)) => list
                .iter()
                .cloned()
                .map(|shadow| shadow.into_text_shadow(style.color))
                .collect(),
            _ => parse_text_shadows(value, style.color),
        };
    }
    if let Some(value) = cascaded.get("text-decoration-line") {
        let lines = parse_text_decoration_lines(value);
        if !lines.is_empty() {
            let decoration_style = cascaded
                .get("text-decoration-style")
                .map(parse_text_decoration_style)
                .unwrap_or_default();
            let color = match cascaded.get("text-decoration-color") {
                Some(value) => match cascaded.typed_get("text-decoration-color") {
                    Some(TypedDeclaration::Color(Some(color))) => *color,
                    Some(TypedDeclaration::Color(None)) => style.color,
                    _ => parse_color(value).unwrap_or(style.color),
                },
                None => style.color,
            };
            let thickness = cascaded
                .get("text-decoration-thickness")
                .and_then(|value| parse_decoration_length(value, style.font_size));
            let underline_offset = cascaded
                .get("text-underline-offset")
                .and_then(|value| parse_decoration_length(value, style.font_size));
            style.text_decorations.push(TextDecoration {
                lines,
                style: decoration_style,
                color,
                thickness,
                underline_offset,
            });
        }
    }
    if let Some(value) = cascaded.get("opacity").and_then(parse_f32) {
        style.opacity = value.clamp(0.0, 1.0);
    }
    if let Some(value) = cascaded.get("visibility") {
        style.visibility = parse_visibility(value);
    }
    if let Some(value) = cascaded.get("pointer-events") {
        style.pointer_events = parse_pointer_events(value);
    }
    if let Some(value) = cascaded
        .get("user-select")
        .and_then(parse_user_select)
        .or_else(|| {
            cascaded
                .get("-webkit-user-select")
                .and_then(parse_user_select)
        })
        .or_else(|| cascaded.get("-moz-user-select").and_then(parse_user_select))
    {
        style.user_select = value;
    }
    if let Some(value) = cascaded.get("cursor").and_then(parse_cursor) {
        style.cursor = value;
    }
    if let Some(value) = cascaded.get("transform") {
        style.translate = parse_translate_transform(value);
        style.transform = parse_transform(value);
    }
    if let Some(value) = cascaded.get("transform-origin") {
        style.transform_origin = parse_transform_origin(value);
    }
    if let Some(value) = cascaded.get("overflow-x") {
        style.overflow_x = parse_overflow(value);
    }
    if let Some(value) = cascaded.get("overflow-y") {
        style.overflow_y = parse_overflow(value);
    }
    if let Some(value) = cascaded.get("z-index") {
        style.z_index = parse_z_index(value);
    }
    if let Some(dimension) = dimension_value("top") {
        style.inset.top = dimension;
    }
    if let Some(dimension) = dimension_value("right") {
        style.inset.right = dimension;
    }
    if let Some(dimension) = dimension_value("bottom") {
        style.inset.bottom = dimension;
    }
    if let Some(dimension) = dimension_value("left") {
        style.inset.left = dimension;
    }
    if let Some(dimension) = dimension_value("flex-basis") {
        style.flex_basis = dimension;
    }
    if let Some(value) = cascaded.get("order").and_then(parse_i32) {
        style.order = value;
    }
    if let Some(value) = cascaded.get("align-self") {
        style.align_self = parse_optional_align_items(value);
    }
    if let Some(value) = cascaded.get("align-content") {
        style.align_content = parse_optional_justify_content(value);
    }
    if let Some(value) = cascaded.get("justify-items") {
        style.justify_items = parse_optional_align_items(value);
    }
    if let Some(value) = cascaded.get("justify-self") {
        style.justify_self = parse_optional_align_items(value);
    }
    if let Some(value) = cascaded.get("grid-template-columns") {
        style.grid_template_columns = parse_grid_track_list(value);
    }
    if let Some(value) = cascaded.get("grid-template-rows") {
        style.grid_template_rows = parse_grid_track_list(value);
    }
    if let Some(value) = cascaded.get("grid-template-areas") {
        style.grid_template_areas = parse_grid_track_list(value);
    }
    if let Some(value) = cascaded.get("grid-auto-columns") {
        style.grid_auto_columns = parse_grid_track_list(value);
    }
    if let Some(value) = cascaded.get("grid-auto-rows") {
        style.grid_auto_rows = parse_grid_track_list(value);
    }
    if let Some(value) = cascaded.get("grid-auto-flow") {
        style.grid_auto_flow = parse_grid_track_list(value);
    }
    if let Some(value) = cascaded.get("grid-column-start") {
        style.grid_column_start = parse_grid_placement_text(value);
    }
    if let Some(value) = cascaded.get("grid-column-end") {
        style.grid_column_end = parse_grid_placement_text(value);
    }
    if let Some(value) = cascaded.get("grid-row-start") {
        style.grid_row_start = parse_grid_placement_text(value);
    }
    if let Some(value) = cascaded.get("grid-row-end") {
        style.grid_row_end = parse_grid_placement_text(value);
    }
}
