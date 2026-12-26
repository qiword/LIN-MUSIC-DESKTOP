//! 文本纯值：字体句柄、整形结果与字形位图。
//!
//! `FontId` 是不透明的自有 id（`u32`），由 `services::text::TextEngine` 内部映射到
//! 字体引擎的字体。

/// 文本处理错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextError {
    /// 读取字体文件失败。
    Io(String),
    /// 字体数据无法解析。
    InvalidFont,
}

impl std::fmt::Display for TextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(what) => write!(f, "读取字体文件失败：{what}"),
            Self::InvalidFont => write!(f, "字体数据无法解析"),
        }
    }
}

impl std::error::Error for TextError {}

/// 字体句柄（由 `services::text::TextEngine` 分配）。
///
/// 字段为 `pub` 便于直接作为映射键；外部可构造任意 id，`TextEngine` 对无效 id 返回 `None`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontId(pub u32);

/// 整形后的单个字形（advance/offset 已换算为像素）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapedGlyph {
    /// 字形编号。
    pub glyph_id: u16,
    /// 实际提供该字形的字体（主字体缺字时来自回退字体）。
    pub font: FontId,
    /// 水平前进量（像素）。
    pub x_advance: f32,
    /// 垂直前进量（像素）。
    pub y_advance: f32,
    /// 水平偏移（像素）。
    pub x_offset: f32,
    /// 垂直偏移（像素）。
    pub y_offset: f32,
    /// 原字符串中的 cluster 起始下标（字节）。
    pub cluster: u32,
}

/// 整形结果。
#[derive(Clone, Debug, PartialEq)]
pub struct ShapedText {
    /// 字形序列。
    pub glyphs: Vec<ShapedGlyph>,
    /// 总宽度（所有 `x_advance` 之和，像素）。
    pub width: f32,
    /// 行高（ascent + descent + leading，像素）；`leading = height - ascent - descent`。
    pub height: f32,
    /// 基线上方高度（像素，正）。
    pub ascent: f32,
    /// 基线下方高度（像素，正）。
    pub descent: f32,
}

/// 字形位图像素格式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlyphFormat {
    /// 8-bit alpha 掩码（`width * height` 字节）。
    AlphaMask,
    /// 32-bit RGBA 亚像素覆盖率掩码（`width * height * 4` 字节；取 RGB 最大值作为覆盖率）。
    SubpixelRgba,
    /// 32-bit 预乘 alpha RGBA8 彩色位图（`width * height * 4` 字节）。
    ColorRgba,
}

/// 光栅化后的字形位图。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlyphBitmap {
    /// 位图宽（像素）。
    pub width: u32,
    /// 位图高（像素）。
    pub height: u32,
    /// 相对笔位原点的水平偏移。
    pub left: i32,
    /// 相对笔位原点的垂直偏移（向下为正）。
    pub top: i32,
    /// 像素数据。
    pub data: Vec<u8>,
    /// 像素格式。
    pub format: GlyphFormat,
}

impl GlyphBitmap {
    /// 字节数是否符合格式（用于自检/测试）；尺寸乘积溢出时返回 `false`。
    pub fn data_len_matches_format(&self) -> bool {
        let Some(pixels) = (self.width as usize).checked_mul(self.height as usize) else {
            return false;
        };
        let expected = match self.format {
            GlyphFormat::AlphaMask => Some(pixels),
            GlyphFormat::SubpixelRgba | GlyphFormat::ColorRgba => pixels.checked_mul(4),
        };
        expected == Some(self.data.len())
    }
}

/// 报告缺失字形时附带：调用方据此决定补充哪类间距的回退字体。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FallbackFontClass {
    /// 比例间距回退字体。
    Proportional,
    /// 等宽回退字体。
    Monospace,
}

/// 未被任何可用字体覆盖的字符簇。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MissingGlyph {
    grapheme: String,
    font_class: FallbackFontClass,
}

impl MissingGlyph {
    /// 构造一条缺失字形记录。
    pub fn new(grapheme: impl Into<String>, font_class: FallbackFontClass) -> Self {
        Self {
            grapheme: grapheme.into(),
            font_class,
        }
    }

    /// 未被覆盖的字符簇。
    pub fn grapheme(&self) -> &str {
        &self.grapheme
    }

    /// 需要补充的回退字体间距类。
    pub fn font_class(&self) -> FallbackFontClass {
        self.font_class
    }
}
