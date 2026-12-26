//! ComputedStyle 默认值、初始标签显示与端口颜色转换。

use super::*;

impl Rgba {
    /// 转换为渲染端口使用的预乘 `Color`（依赖 `crate::ports`，故留在 services）。
    pub fn to_premultiplied(self) -> PremulColor {
        let a = f32::from(self.a) / 255.0;
        PremulColor::premultiplied([
            f32::from(self.r) / 255.0 * a,
            f32::from(self.g) / 255.0 * a,
            f32::from(self.b) / 255.0 * a,
            a,
        ])
    }
}

impl From<BlendMode> for crate::ports::BlendMode {
    fn from(mode: BlendMode) -> Self {
        match mode {
            BlendMode::Normal => Self::Normal,
            BlendMode::Multiply => Self::Multiply,
            BlendMode::Screen => Self::Screen,
            BlendMode::Overlay => Self::Overlay,
            BlendMode::Darken => Self::Darken,
            BlendMode::Lighten => Self::Lighten,
            BlendMode::ColorDodge => Self::ColorDodge,
            BlendMode::ColorBurn => Self::ColorBurn,
            BlendMode::HardLight => Self::HardLight,
            BlendMode::SoftLight => Self::SoftLight,
            BlendMode::Difference => Self::Difference,
            BlendMode::Exclusion => Self::Exclusion,
            BlendMode::Hue => Self::Hue,
            BlendMode::Saturation => Self::Saturation,
            BlendMode::Color => Self::Color,
            BlendMode::Luminosity => Self::Luminosity,
            BlendMode::PlusLighter => Self::PlusLighter,
        }
    }
}

impl Default for ComputedStyle {
    fn default() -> Self {
        Self {
            display: Display::Inline,
            position: Position::Static,
            direction: Direction::Ltr,
            float: Float::None,
            clear: Clear::None,
            color: Rgba::BLACK,
            background_color: None,
            width: Dimension::Auto,
            height: Dimension::Auto,
            min_width: Dimension::Auto,
            min_height: Dimension::Auto,
            max_width: Dimension::Auto,
            max_height: Dimension::Auto,
            margin: Sides::all(Dimension::Px(0.0)),
            padding: Sides::all(Dimension::Px(0.0)),
            font_size: 16.0,
            root_font_size: 16.0,
            font_weight: 400.0,
            font_style: FontStyle::Normal,
            font_stretch: 100.0,
            aspect_ratio: None,
            font_size_pending: None,
            letter_spacing: 0.0,
            word_spacing: 0.0,
            font_kerning: FontKerning::Auto,
            font_feature_settings: Vec::new(),
            white_space: WhiteSpace::Normal,
            text_align: TextAlign::Start,
            text_transform: TextTransform::None,
            font_variant_numeric: FontVariantNumeric::default(),
            word_break: WordBreak::Normal,
            overflow_wrap: OverflowWrap::Normal,
            text_overflow_ellipsis: false,
            line_clamp: None,
            font_family: None,
            font_families: Vec::new(),
            line_height: LineHeight::Normal,
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::NoWrap,
            justify_content: JustifyContent::FlexStart,
            align_items: AlignItems::Stretch,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            row_gap: Dimension::Px(0.0),
            column_gap: Dimension::Px(0.0),
            border_radius: [
                Dimension::Px(0.0),
                Dimension::Px(0.0),
                Dimension::Px(0.0),
                Dimension::Px(0.0),
            ],
            border_radius_y: [
                Dimension::Px(0.0),
                Dimension::Px(0.0),
                Dimension::Px(0.0),
                Dimension::Px(0.0),
            ],
            border_width: Sides::all(3.0),
            border_style: Sides::all(BorderStyle::None),
            border_color: Sides::all(None),
            opacity: 1.0,
            visibility: Visibility::Visible,
            pointer_events: PointerEvents::Auto,
            user_select: UserSelect::Text,
            cursor: CursorKind::Auto,
            app_region: AppRegion::None,
            translate: Translate::default(),
            transform: Transform::default(),
            transform_origin: TransformOrigin::default(),
            background_image: None,
            background_gradient: None,
            background_size: BackgroundSize::Auto,
            background_repeat: BackgroundRepeat::default(),
            background_position: (BackgroundPosition::default(), BackgroundPosition::default()),
            background_layers: Vec::new(),
            clip_path: None,
            object_fit: ObjectFit::Fill,
            object_position: ObjectPosition::default(),
            text_indent: Dimension::Px(0.0),
            box_sizing: BoxSizing::ContentBox,
            filter: None,
            backdrop_filter: None,
            will_change_containing_block: false,
            perspective_containing_block: false,
            contain_layout: false,
            contain_paint: false,
            mix_blend_mode: BlendMode::Normal,
            outline_width: 0.0,
            outline_style: BorderStyle::None,
            outline_color: None,
            outline_offset: 0.0,
            box_shadows: Vec::new(),
            text_shadows: Vec::new(),
            text_decorations: Vec::new(),
            overflow_x: Overflow::Visible,
            overflow_y: Overflow::Visible,
            z_index: None,
            inset: Sides::all(Dimension::Auto),
            flex_basis: Dimension::Auto,
            order: 0,
            list_style_type: ListStyleType::Disc,
            list_style_position: ListStylePosition::Outside,
            border_collapse: BorderCollapse::Separate,
            border_spacing: [0.0, 0.0],
            table_layout: TableLayout::Auto,
            align_self: None,
            align_content: None,
            justify_items: None,
            justify_self: None,
            grid_template_columns: None,
            grid_template_rows: None,
            grid_template_areas: None,
            grid_auto_columns: None,
            grid_auto_rows: None,
            grid_auto_flow: None,
            grid_column_start: None,
            grid_column_end: None,
            grid_row_start: None,
            grid_row_end: None,
            custom_properties: BTreeMap::new(),
            before: None,
            after: None,
            placeholder: None,
        }
    }
}

impl ComputedStyle {
    /// CSS 初始值。
    pub fn initial() -> Self {
        Self::default()
    }

    /// HTML 标签默认 `overflow`（UA 样式最小子集）。
    pub fn initial_overflow_for_tag(tag: &str) -> (Overflow, Overflow) {
        match tag {
            "svg" => (Overflow::Hidden, Overflow::Hidden),
            _ => (Overflow::Visible, Overflow::Visible),
        }
    }

    /// HTML 标签默认 `text-align`（`button` 居中）。
    pub fn initial_text_align_for_tag(tag: &str) -> TextAlign {
        match tag.to_ascii_lowercase().as_str() {
            "button" => TextAlign::Center,
            _ => TextAlign::Start,
        }
    }

    /// HTML 标签默认 `display`（UA 样式最小子集）。
    pub fn initial_display_for_tag(tag: &str) -> Display {
        match tag {
            "div" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "section"
            | "header" | "footer" | "main" | "article" | "nav" | "aside" | "body" | "html"
            | "form" | "fieldset" | "blockquote" | "pre" | "hr" | "figure" | "figcaption"
            | "dl" | "dt" | "dd" => Display::Block,
            "li" => Display::ListItem,
            // 表格及其内部显示类型。
            "table" => Display::Table,
            "thead" => Display::TableHeaderGroup,
            "tbody" => Display::TableRowGroup,
            "tfoot" => Display::TableFooterGroup,
            "tr" => Display::TableRow,
            "th" | "td" => Display::TableCell,
            "col" => Display::TableColumn,
            "colgroup" => Display::TableColumnGroup,
            "caption" => Display::TableCaption,
            "button" | "input" | "select" | "textarea" => Display::InlineBlock,
            "span" | "a" | "img" | "strong" | "em" | "b" | "i" | "u" | "label" | "small"
            | "code" => Display::Inline,
            "head" | "meta" | "link" | "style" | "script" | "title" => Display::None,
            _ => Display::Inline,
        }
    }
}
