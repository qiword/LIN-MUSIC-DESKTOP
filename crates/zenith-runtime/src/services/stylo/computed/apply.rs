//! 样式级联应用入口与 var() 替换。

use super::*;

/// 计算一个元素的计算样式。
///
/// `parent` 用于继承 `color` 与 `font-size`；没有父元素时传 `None`。
pub fn compute_style(
    document: &Document,
    node: NodeId,
    sheets: &[&ParsedStylesheet],
    parent: Option<&ComputedStyle>,
) -> ComputedStyle {
    let cascaded = cascade_style(document, node, sheets, super::super::DEFAULT_STYLE_VIEWPORT);
    compute_style_from_cascade(document, node, &cascaded, parent)
}

/// 由一个元素已级联完成的声明计算 [`ComputedStyle`]（供样式缓存复用）。
///
/// 与 [`compute_style`] 的差别只在于级联结果由调用方传入（例如来自预编译的
/// 扁平规则表），其余（继承默认值、`var()` 替换、长手解析）完全一致。
pub fn compute_style_from_cascade(
    document: &Document,
    node: NodeId,
    cascaded: &super::super::CascadedStyle,
    parent: Option<&ComputedStyle>,
) -> ComputedStyle {
    let tag = document
        .element(node)
        .map(|element| element.tag_name())
        .unwrap_or("");
    let mut style = ComputedStyle::initial();
    style.display = ComputedStyle::initial_display_for_tag(tag);
    (style.overflow_x, style.overflow_y) = ComputedStyle::initial_overflow_for_tag(tag);
    style.user_select = UserSelect::auto_used(parent.map(|parent| parent.user_select));
    if let Some(parent) = parent {
        style.color = parent.color;
        style.direction = parent.direction;
        style.font_size = parent.font_size;
        style.font_weight = parent.font_weight;
        style.font_style = parent.font_style;
        style.font_stretch = parent.font_stretch;
        style.letter_spacing = parent.letter_spacing;
        style.word_spacing = parent.word_spacing;
        style.font_kerning = parent.font_kerning;
        style.font_feature_settings = parent.font_feature_settings.clone();
        style.white_space = parent.white_space;
        style.text_align = parent.text_align;
        style.text_transform = parent.text_transform;
        style.font_variant_numeric = parent.font_variant_numeric;
        style.word_break = parent.word_break;
        style.overflow_wrap = parent.overflow_wrap;
        style.font_family = parent.font_family.clone();
        style.font_families = parent.font_families.clone();
        style.line_height = parent.line_height;
        style.visibility = parent.visibility;
        style.pointer_events = parent.pointer_events;
        style.cursor = parent.cursor;
        style.app_region = parent.app_region;
        style.text_indent = parent.text_indent.clone();
        style.text_decorations = parent.text_decorations.clone();
        style.list_style_type = parent.list_style_type;
        style.list_style_position = parent.list_style_position;
        style.border_collapse = parent.border_collapse;
        style.border_spacing = parent.border_spacing;
    }
    // 表现属性提示（HTML 旧式属性）位于作者样式表之前。
    super::super::presentational_hints::apply_presentational_hints(document, node, tag, &mut style);
    // UA 样式表最小子集：`button { text-align: center }`。
    if tag.eq_ignore_ascii_case("button") {
        style.text_align = ComputedStyle::initial_text_align_for_tag(tag);
    }
    // UA 样式表：文本控件/按钮类光标（`tag_name` 统一小写）。
    match tag {
        "textarea" => style.cursor = CursorKind::Text,
        "label" | "button" | "select" => style.cursor = CursorKind::Default,
        "a" if document.get_attribute(node, "href").is_some() => {
            style.cursor = CursorKind::Pointer;
        }
        "input" => {
            let input_type = document
                .get_attribute(node, "type")
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            style.cursor = match input_type.as_str() {
                "radio" | "checkbox" | "reset" | "button" | "submit" | "file" | "range"
                | "color" => CursorKind::Default,
                _ => CursorKind::Text,
            };
        }
        _ => {}
    }
    // 自定义属性：继承父元素，再被自身声明覆盖。
    let mut custom_properties = parent
        .map(|parent| parent.custom_properties.clone())
        .unwrap_or_default();
    for (name, value) in cascaded.iter() {
        if name.starts_with("--") {
            custom_properties.insert(name.to_owned(), value.to_owned());
        }
    }
    // 普通声明先做 `var()` 文本替换，再交 `apply_cascaded` 解析。
    let mut substituted = BTreeMap::new();
    let mut substituted_typed: BTreeMap<String, TypedDeclaration> = BTreeMap::new();
    for (name, value) in cascaded.iter() {
        if name.starts_with("--") {
            continue;
        }
        let resolved = substitute_var(value, &custom_properties, 0);
        if resolved.trim().eq_ignore_ascii_case("inherit") && !is_border_radius_longhand(name) {
            // 非继承属性（如 border-radius）由 apply_cascaded 从 parent 复制。
            continue;
        }
        if value.contains("var(") {
            // 含 var() 的声明 Stylo 不展开简写，替换后重新解析。
            if let Some(longhands) = expand_substituted_declaration(name, &resolved) {
                for (longhand, longhand_value) in longhands {
                    substituted.insert(longhand, longhand_value);
                }
                continue;
            }
        }
        if let Some(typed) = cascaded.typed_get(name) {
            substituted_typed.insert(name.to_owned(), typed.clone());
        }
        substituted.insert(name.to_owned(), resolved);
    }
    if let Some(region) = custom_properties
        .get(super::super::APP_REGION_CUSTOM_PROPERTY)
        .and_then(|value| parse_app_region(value))
    {
        style.app_region = region;
    }
    style.custom_properties = custom_properties;
    // `rem` / `em` 需按根字号 / 当前字号折算成 px（`Dimension` 不含这两个单位）。
    let parent_font_size = parent.map(|parent| parent.font_size).unwrap_or(16.0);
    let inherited_root_font_size = parent.map(|parent| parent.root_font_size).unwrap_or(16.0);
    // 提示可能已改 `style.font_size`（`<font size>`），作者 CSS 的 font-size 稍后覆盖。
    let mut own_font_size = style.font_size;
    let mut font_size_override: Option<String> = None;
    if let Some(value) = substituted.get("font-size") {
        if value.contains("rem") || value.contains("em") {
            let resolved =
                resolve_font_relative_units(value, inherited_root_font_size, parent_font_size);
            if resolved != *value {
                font_size_override = Some(resolved.clone());
            }
            if let Some(px) = parse_font_size(&resolved) {
                own_font_size = px;
            }
        } else if let Some(px) = parse_font_size(value) {
            own_font_size = px;
        }
    }
    if let Some(resolved) = font_size_override {
        substituted.insert("font-size".to_owned(), resolved);
    }
    match substituted_typed.get("font-size") {
        Some(TypedDeclaration::FontSize(Dimension::Px(px))) => own_font_size = *px,
        Some(TypedDeclaration::FontSize(Dimension::Percent(percent))) => {
            own_font_size = parent_font_size * percent / 100.0;
        }
        _ => {}
    }
    let root_font_size = if tag == "html" {
        own_font_size
    } else {
        inherited_root_font_size
    };
    style.root_font_size = root_font_size;
    for (name, value) in substituted.iter_mut() {
        if name == "font-size" {
            continue;
        }
        if value.contains("rem") || value.contains("em") {
            let resolved = resolve_font_relative_units(value, root_font_size, own_font_size);
            if resolved != *value {
                *value = resolved;
            }
        }
    }
    apply_cascaded(
        &mut style,
        &super::super::CascadedStyle::from_parts(substituted, substituted_typed),
        parent,
    );
    // CSS UI 4：可编辑元素的 user-select used value 恒为 `contain`。
    let editable = matches!(tag, "input" | "textarea")
        || document
            .get_attribute(node, "contenteditable")
            .is_some_and(|value| !value.trim().eq_ignore_ascii_case("false"));
    if editable {
        style.user_select = UserSelect::Contain;
    }
    // display blockify：inline/inline-block → block，适用于绝对/固定定位、
    // flex/grid 子项与浮动元素。
    if matches!(style.display, Display::Inline | Display::InlineBlock) {
        let absolutely_positioned = matches!(style.position, Position::Absolute | Position::Fixed);
        let flex_or_grid_item = parent.is_some_and(|p| {
            matches!(
                p.display,
                Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
            )
        });
        if absolutely_positioned || flex_or_grid_item || style.float != Float::None {
            style.display = Display::Block;
        }
    }
    // 伪元素：content 非 none/normal 才生成盒；继承自身元素样式但清空 custom_properties。
    let content_generates = |pseudo: &super::super::CascadedStyle| -> bool {
        match pseudo.get("content") {
            None => false,
            Some(v) => {
                let v = v.trim();
                !v.is_empty()
                    && !v.eq_ignore_ascii_case("none")
                    && !v.eq_ignore_ascii_case("normal")
            }
        }
    };
    if let Some(before_cascaded) = cascaded.before.as_deref()
        && content_generates(before_cascaded)
    {
        let mut pseudo_style =
            compute_style_from_cascade(document, node, before_cascaded, Some(&style));
        pseudo_style.custom_properties.clear();
        pseudo_style.before = None;
        pseudo_style.after = None;
        // 伪元素默认 display:inline；content 生成的盒由布局层处理。
        style.before = Some(Box::new(pseudo_style));
    }
    if let Some(after_cascaded) = cascaded.after.as_deref()
        && content_generates(after_cascaded)
    {
        let mut pseudo_style =
            compute_style_from_cascade(document, node, after_cascaded, Some(&style));
        pseudo_style.custom_properties.clear();
        pseudo_style.before = None;
        pseudo_style.after = None;
        style.after = Some(Box::new(pseudo_style));
    }
    if let Some(placeholder_cascaded) = cascaded.placeholder.as_deref()
        && matches!(tag, "input" | "textarea")
    {
        let mut pseudo_style =
            compute_style_from_cascade(document, node, placeholder_cascaded, Some(&style));
        if !placeholder_cascaded.contains("color") {
            pseudo_style.color = Rgba {
                r: 120,
                g: 120,
                b: 120,
                a: 255,
            };
        }
        pseudo_style.custom_properties.clear();
        pseudo_style.before = None;
        pseudo_style.after = None;
        pseudo_style.placeholder = None;
        style.placeholder = Some(Box::new(pseudo_style));
    }
    style
}

/// 将 `var()` 替换后的单条声明重新交给 Stylo 解析，展开简写为长手属性。
pub(super) fn expand_substituted_declaration(
    name: &str,
    value: &str,
) -> Option<BTreeMap<String, String>> {
    let text = format!("{name}: {value}");
    let parsed = super::super::parse_inline_style(&text);
    let mut expanded = BTreeMap::new();
    for (declaration, _importance) in parsed.block().declaration_importance_iter() {
        let longhand = declaration.id().name().into_owned();
        let mut serialized = String::new();
        if declaration.to_css(&mut serialized).is_ok() {
            expanded.insert(longhand, serialized);
        }
    }
    if expanded.is_empty() {
        None
    } else {
        Some(expanded)
    }
}

/// 展开 `var(--name, fallback)` 引用（支持嵌套与循环保护）。
pub(super) fn substitute_var(
    value: &str,
    properties: &BTreeMap<String, String>,
    depth: usize,
) -> String {
    const MAX_DEPTH: usize = 16;
    if depth > MAX_DEPTH || !value.contains("var(") {
        return value.to_owned();
    }
    let mut out = String::with_capacity(value.len());
    let mut index = 0;
    while index < value.len() {
        if value[index..].starts_with("var(") {
            let start = index + 4;
            let bytes = value.as_bytes();
            let mut paren_depth = 1usize;
            let mut cursor = start;
            while cursor < value.len() && paren_depth > 0 {
                match bytes[cursor] {
                    b'(' => paren_depth += 1,
                    b')' => paren_depth -= 1,
                    _ => {}
                }
                cursor += 1;
            }
            let closed = paren_depth == 0;
            let end = if closed { cursor - 1 } else { value.len() };
            let inner = &value[start..end];
            let (name, fallback) = split_var_arguments(inner);
            let replacement = match properties.get(name.trim()) {
                Some(found) => substitute_var(found, properties, depth + 1),
                None => match fallback {
                    Some(fallback) => substitute_var(fallback.trim(), properties, depth + 1),
                    None => String::new(),
                },
            };
            out.push_str(replacement.trim());
            index = if closed { cursor } else { value.len() };
        } else {
            let Some(character) = value[index..].chars().next() else {
                break;
            };
            out.push(character);
            index += character.len_utf8();
        }
    }
    out
}

/// 在顶层逗号处拆开 `var()` 的参数：`name` 与可选 `fallback`。
pub(super) fn split_var_arguments(inner: &str) -> (&str, Option<&str>) {
    let bytes = inner.as_bytes();
    let mut paren_depth = 0usize;
    for (index, byte) in bytes.iter().enumerate() {
        match byte {
            b'(' => paren_depth += 1,
            b')' => paren_depth = paren_depth.saturating_sub(1),
            b',' if paren_depth == 0 => return (&inner[..index], Some(&inner[index + 1..])),
            _ => {}
        }
    }
    (inner, None)
}

pub(super) fn is_border_radius_longhand(name: &str) -> bool {
    matches!(
        name,
        "border-top-left-radius"
            | "border-top-right-radius"
            | "border-bottom-right-radius"
            | "border-bottom-left-radius"
    )
}
