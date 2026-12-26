//! 文本整形与字形光栅化（`fontdb` + `rustybuzz` + `swash`）。
//!
//! - [`TextEngine`]：字体库（加载字体、按家族查询）；
//! - [`TextEngine::shape`]：用 `rustybuzz` 整形，产出带像素单位的字形序列与行度量；
//! - [`TextEngine::rasterize_glyph`]：用 `swash` 把字形光栅化为 8-bit alpha 掩码或彩色位图。
//!
//! 布局层用 [`ShapedText`] 的真实宽度，渲染层把 [`GlyphBitmap`] 上传为纹理。

use std::cell::RefCell;
use std::path::Path;
use std::sync::Arc;

use fontdb::{Database, Family, ID, Query, Source as FontSource};
use rustybuzz::{Face as RustybuzzFace, UnicodeBuffer};
use swash::FontRef;
use swash::scale::image::Content;
use swash::scale::{Render, ScaleContext, Source as SwashSource, StrikeWith};
use swash::zeno::{Format, Vector};

use crate::domain::style::{FontFeatureSetting, FontKerning, FontStyle, FontVariantNumeric};

mod features;

// 文本纯值定义在 `crate::domain::text`，这里保留兼容 re-export。
pub use crate::domain::text::{
    FallbackFontClass, FontId, GlyphBitmap, GlyphFormat, MissingGlyph, ShapedGlyph, ShapedText,
    TextError,
};

/// 字体是否覆盖该字符（空白字符总是接受）。
fn char_covered(face: &RustybuzzFace<'_>, character: char) -> bool {
    character.is_whitespace() || face.glyph_index(character).is_some()
}

/// 整形缓存键：`(font, text, font_size, 样式选项)`。
///
/// `font_size` 已包含 DPR（调用方传设备像素字号）；scale 变化时 key 自然不同。
#[derive(Clone, Debug)]
struct ShapeKey {
    font: FontId,
    text: String,
    font_size_bits: u32,
    letter_spacing_bits: u32,
    word_spacing_bits: u32,
    variant: [bool; 8],
    kerning: u8,
    features: Vec<([u8; 4], u32)>,
    /// 该元素的用户回退字体链（CSS `font-family` 列表里的后续字体）。
    fallbacks: Vec<FontId>,
}

/// 已整形文本的缓存条目。
struct ShapeCacheEntry {
    key: ShapeKey,
    shaped: Option<ShapedText>,
    /// 最近一次被命中的帧代际号（LRU 淘汰用）。
    last_used: u64,
}

/// 整形缓存的借用查询键：不构造拥有所有权的 [`ShapeKey`]（零分配命中路径）。
///
/// 先按哈希找桶，再逐字段比对；命中路径不分配 `text` / `features`。
struct ShapeQuery<'a> {
    font: FontId,
    text: &'a str,
    font_size_bits: u32,
    letter_spacing_bits: u32,
    word_spacing_bits: u32,
    variant: [bool; 8],
    kerning: u8,
    extra_features: &'a [FontFeatureSetting],
    fallbacks: &'a [FontId],
}

fn variant_bits(variant: FontVariantNumeric) -> [bool; 8] {
    [
        variant.lining_nums,
        variant.oldstyle_nums,
        variant.proportional_nums,
        variant.tabular_nums,
        variant.diagonal_fractions,
        variant.stacked_fractions,
        variant.slashed_zero,
        variant.ordinal,
    ]
}

fn kerning_bits(kerning: FontKerning) -> u8 {
    match kerning {
        FontKerning::Auto => 0,
        FontKerning::Normal => 1,
        FontKerning::None => 2,
    }
}

/// 与 [`ShapeKey`]/[`ShapeQuery`] 共用的分桶哈希。
///
/// 两边按同一顺序调用同一组 `write_*`，保证相同整形选项得到相同哈希。
#[allow(clippy::too_many_arguments)]
fn hash_shape_fields(
    font: FontId,
    text: &str,
    font_size_bits: u32,
    letter_spacing_bits: u32,
    word_spacing_bits: u32,
    variant: &[bool; 8],
    kerning: u8,
    fallback_count: usize,
    fallbacks: &mut dyn Iterator<Item = FontId>,
    feature_count: usize,
    features: &mut dyn Iterator<Item = ([u8; 4], u32)>,
) -> u64 {
    use std::hash::Hasher as _;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hasher.write_u32(font.0);
    hasher.write_usize(text.len());
    hasher.write(text.as_bytes());
    hasher.write_u32(font_size_bits);
    hasher.write_u32(letter_spacing_bits);
    hasher.write_u32(word_spacing_bits);
    for &bit in variant {
        hasher.write_u8(u8::from(bit));
    }
    hasher.write_u8(kerning);
    hasher.write_usize(fallback_count);
    for fallback in fallbacks {
        hasher.write_u32(fallback.0);
    }
    hasher.write_usize(feature_count);
    for (tag, value) in features {
        hasher.write(&tag);
        hasher.write_u32(value);
    }
    hasher.finish()
}

impl ShapeQuery<'_> {
    fn hash(&self) -> u64 {
        let mut fallbacks = self.fallbacks.iter().copied();
        let mut features = self
            .extra_features
            .iter()
            .map(|setting| (setting.tag, setting.value));
        hash_shape_fields(
            self.font,
            self.text,
            self.font_size_bits,
            self.letter_spacing_bits,
            self.word_spacing_bits,
            &self.variant,
            self.kerning,
            self.fallbacks.len(),
            &mut fallbacks,
            self.extra_features.len(),
            &mut features,
        )
    }
}

impl ShapeKey {
    fn hash(&self) -> u64 {
        let mut fallbacks = self.fallbacks.iter().copied();
        let mut features = self.features.iter().copied();
        hash_shape_fields(
            self.font,
            &self.text,
            self.font_size_bits,
            self.letter_spacing_bits,
            self.word_spacing_bits,
            &self.variant,
            self.kerning,
            self.fallbacks.len(),
            &mut fallbacks,
            self.features.len(),
            &mut features,
        )
    }

    /// 与借用查询键逐字段比较（不分配）。
    fn matches(&self, query: &ShapeQuery<'_>) -> bool {
        self.font == query.font
            && self.text == query.text
            && self.font_size_bits == query.font_size_bits
            && self.letter_spacing_bits == query.letter_spacing_bits
            && self.word_spacing_bits == query.word_spacing_bits
            && self.variant == query.variant
            && self.kerning == query.kerning
            && self.fallbacks.as_slice() == query.fallbacks
            && self.features.len() == query.extra_features.len()
            && self
                .features
                .iter()
                .zip(query.extra_features)
                .all(|((tag, value), setting)| *tag == setting.tag && *value == setting.value)
    }
}

/// 整形缓存上限（条数），超限时按帧代际做 LRU 淘汰。
const SHAPE_CACHE_LIMIT: usize = 4096;

/// 整形缓存：哈希分桶 + 借用键比对，命中路径零分配。
struct ShapeCache {
    /// 哈希桶：`hash → 同哈希的条目（极少数碰撞时线性比对）`。
    buckets: std::collections::HashMap<u64, Vec<ShapeCacheEntry>>,
    /// 每帧递增；命中时写入，用于 LRU 判断。
    generation: u64,
    /// 条目总数（诊断/上限判断）。
    len: usize,
}

impl ShapeCache {
    fn new() -> Self {
        Self {
            buckets: std::collections::HashMap::new(),
            generation: 1,
            len: 0,
        }
    }

    fn get(&mut self, query: &ShapeQuery<'_>) -> Option<&Option<ShapedText>> {
        let hash = query.hash();
        let generation = self.generation;
        let bucket = self.buckets.get_mut(&hash)?;
        let entry = bucket.iter_mut().find(|entry| entry.key.matches(query))?;
        entry.last_used = generation;
        Some(&entry.shaped)
    }

    fn insert(&mut self, key: ShapeKey, shaped: Option<ShapedText>) {
        if self.len >= SHAPE_CACHE_LIMIT {
            self.sweep();
        }
        let hash = key.hash();
        self.buckets.entry(hash).or_default().push(ShapeCacheEntry {
            key,
            shaped,
            last_used: self.generation,
        });
        self.len += 1;
    }

    /// 丢弃最近两帧都没被命中的条目（保留“刚用过的”工作集）。
    fn sweep(&mut self) {
        let generation = self.generation;
        self.buckets.retain(|_, bucket| {
            bucket.retain(|entry| generation.saturating_sub(entry.last_used) <= 1);
            !bucket.is_empty()
        });
        self.len = self.buckets.values().map(Vec::len).sum();
    }

    /// 推进帧代际（`begin_frame`）。
    fn begin_frame(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.generation = 1;
        }
    }

    fn clear(&mut self) {
        self.buckets.clear();
        self.len = 0;
    }

    fn len(&self) -> usize {
        self.len
    }
}

/// 字体数据库 + 字形缩放上下文。
pub struct TextEngine {
    database: Database,
    scale_context: ScaleContext,
    fallback_fonts: Vec<FontId>,
    /// `FontId.0`(u32) → 登记 face（`fontdb::ID` + 可选变量字重）的内部映射。
    faces: std::cell::RefCell<Vec<InternedFace>>,
    /// 变量字体 `wght` 轴范围缓存：`fontdb::ID → Option<(min, max)>`。
    wght_axes: RefCell<std::collections::HashMap<ID, Option<(u16, u16)>>>,
    /// 当前设备像素比（影响字形 advance 的物理像素值）。
    scale: f32,
    /// 整形结果缓存：布局/绘制反复对同一段文字（相同 font/size/样式）整形。
    shape_cache: RefCell<ShapeCache>,
    /// 按需回退发现缓存：`char → 覆盖它的已加载字体`。
    fallback_char_cache: RefCell<std::collections::HashMap<char, Option<FontId>>>,
    /// 未取走的缺失字形记录（`take_missing_glyphs` 后清空）。
    missing_glyphs: RefCell<Vec<MissingGlyph>>,
}

/// 一个已登记的字体 face。
///
/// `weight` 仅对带 `wght` 轴的变量字体有意义：同一 `fontdb::ID` 在不同请求字重下
/// 登记为不同 `FontId`，使整形（rustybuzz `set_variations`）与光栅化（swash
/// `variations`）都能拿到目标字重，缓存键也自然按字重分开。
#[derive(Clone, Copy)]
struct InternedFace {
    id: ID,
    weight: Option<u16>,
}

/// 变量字体字重轴的 OpenType tag。
const WGHT_TAG: swash::Tag = swash::Tag::from_be_bytes(*b"wght");

/// 单批缺失字形上报上限。
const MAX_REPORTED_MISSING_GLYPHS: usize = 256;

impl Default for TextEngine {
    fn default() -> Self {
        Self::new()
    }
}

/// `shape_run` 的整形结果：字形、宽度与 ascent/descent/height 度量。
type ShapedRunOutput = (Vec<ShapedGlyph>, f32, (f32, f32, f32));

impl TextEngine {
    /// 把 `fontdb::ID` 登记为不透明 [`FontId`]（同一 `ID` + 同字重返回同一 `FontId`）。
    fn intern(&self, id: ID) -> FontId {
        self.intern_with_weight(id, None)
    }

    /// 登记 face，并可选帯上变量字体 `wght` 轴的目标字重。
    fn intern_with_weight(&self, id: ID, weight: Option<u16>) -> FontId {
        let mut faces = self.faces.borrow_mut();
        if let Some(index) = faces
            .iter()
            .position(|existing| existing.id == id && existing.weight == weight)
        {
            return FontId(index as u32);
        }
        faces.push(InternedFace { id, weight });
        FontId((faces.len() - 1) as u32)
    }

    fn resolve_face(&self, font: FontId) -> Option<InternedFace> {
        self.faces.borrow().get(font.0 as usize).copied()
    }

    /// 把 [`FontId`] 还原为 `fontdb::ID`。
    fn resolve_id(&self, font: FontId) -> Option<ID> {
        self.resolve_face(font).map(|face| face.id)
    }

    /// 该 `FontId` 的变量字重（静态字体/未指定为 `None`）。
    fn resolve_weight(&self, font: FontId) -> Option<u16> {
        self.resolve_face(font).and_then(|face| face.weight)
    }

    /// 变量字体 `wght` 轴的 `(min, max)`；静态字体或无该轴返回 `None`（缓存结果）。
    fn wght_axis_range(&self, id: ID) -> Option<(u16, u16)> {
        if let Some(cached) = self.wght_axes.borrow().get(&id) {
            return *cached;
        }
        let range = self
            .database
            .with_face_data(id, |data, index| {
                let font_ref = FontRef::from_index(data, index as usize)?;
                let axis = font_ref.variations().find(|axis| axis.tag() == WGHT_TAG)?;
                let min = axis.min_value().round();
                let max = axis.max_value().round();
                (min <= max).then_some((min as u16, max as u16))
            })
            .flatten();
        self.wght_axes.borrow_mut().insert(id, range);
        range
    }

    /// 创建空字体库（不加载系统字体；可显式 `load_system_fonts`）。
    pub fn new() -> Self {
        Self {
            database: Database::new(),
            scale_context: ScaleContext::new(),
            fallback_fonts: Vec::new(),
            faces: std::cell::RefCell::new(Vec::new()),
            wght_axes: RefCell::new(std::collections::HashMap::new()),
            scale: 1.0,
            shape_cache: RefCell::new(ShapeCache::new()),
            fallback_char_cache: RefCell::new(std::collections::HashMap::new()),
            missing_glyphs: RefCell::new(Vec::new()),
        }
    }

    /// 加载系统字体目录（取决于 `fontdb` 特性），并按常见字符集挑选回退字体。
    pub fn load_system_fonts(&mut self) {
        self.database.load_system_fonts();
        self.fallback_char_cache.borrow_mut().clear();
        self.wght_axes.borrow_mut().clear();
        const PREFERRED_FALLBACKS: &[&str] = &[
            "Noto Sans SC",
            "Noto Sans CJK SC",
            "Source Han Sans SC",
            "Source Han Sans CN",
            "WenQuanYi Zen Hei",
            "WenQuanYi Micro Hei",
            "Noto Color Emoji",
            "Noto Sans Symbols2",
            "Noto Sans Symbols",
            "DejaVu Sans",
        ];
        let mut fallback_fonts = Vec::new();
        for family in PREFERRED_FALLBACKS {
            if let Some(font) = self.query_font(family)
                && !fallback_fonts.contains(&font)
            {
                fallback_fonts.push(font);
            }
        }
        self.fallback_fonts = fallback_fonts;
    }

    /// 覆盖缺少 glyph 时使用的回退字体顺序。
    pub fn set_fallback_fonts(&mut self, fonts: Vec<FontId>) {
        self.fallback_fonts = fonts;
    }

    /// 当前回退字体列表。
    pub fn fallback_fonts(&self) -> &[FontId] {
        &self.fallback_fonts
    }

    /// 取走自上次调用以来发现、未被任何字体覆盖的字符簇（缺失字形上报）。
    ///
    /// 附带 [`FallbackFontClass`]（主字体的等宽/比例类别），单批上限 [`MAX_REPORTED_MISSING_GLYPHS`]。
    pub fn take_missing_glyphs(&self) -> Vec<MissingGlyph> {
        let mut pending = self.missing_glyphs.borrow_mut();
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for glyph in pending.drain(..) {
            if out.len() >= MAX_REPORTED_MISSING_GLYPHS {
                break;
            }
            if seen.insert(glyph.clone()) {
                out.push(glyph);
            }
        }
        out
    }

    fn report_missing_glyph(&self, grapheme: impl Into<String>, primary: FontId) {
        let glyph = MissingGlyph::new(grapheme, self.fallback_class(primary));
        let mut pending = self.missing_glyphs.borrow_mut();
        if pending.len() < MAX_REPORTED_MISSING_GLYPHS && !pending.contains(&glyph) {
            pending.push(glyph);
        }
    }

    /// 主字体的回退类（是否等宽），缺字上报时告知需补充哪类回退字体。
    fn fallback_class(&self, font: FontId) -> FallbackFontClass {
        let monospaced = self
            .resolve_id(font)
            .and_then(|id| self.database.face(id))
            .map(|face| face.monospaced)
            .unwrap_or(false);
        if monospaced {
            FallbackFontClass::Monospace
        } else {
            FallbackFontClass::Proportional
        }
    }

    /// 在已加载字体库里按字符扫描覆盖它的回退 face（按需回退发现，结果缓存）。
    ///
    /// 当 `fallback_fonts` 未覆盖某个字符时使用：按数据库顺序取第一个覆盖 face；
    /// 变量字体回退取字重 400。
    fn fallback_for_char(&self, character: char) -> Option<FontId> {
        if let Some(cached) = self.fallback_char_cache.borrow().get(&character).copied() {
            return cached;
        }
        let mut found: Option<ID> = None;
        for face in self.database.faces() {
            let covered = self
                .database
                .with_face_data(face.id, |data, index| {
                    RustybuzzFace::from_slice(data, index)
                        .map(|face| char_covered(&face, character))
                        .unwrap_or(false)
                })
                .unwrap_or(false);
            if covered {
                found = Some(face.id);
                break;
            }
        }
        let result = found.map(|id| {
            let weight = self
                .wght_axis_range(id)
                .map(|(min, max)| 400u16.clamp(min, max));
            self.intern_with_weight(id, weight)
        });
        self.fallback_char_cache
            .borrow_mut()
            .insert(character, result);
        result
    }

    /// 直接从字体数据加载，返回第一个 face。
    pub fn load_font_data(&mut self, data: Vec<u8>) -> Option<FontId> {
        let source = FontSource::Binary(Arc::new(data));
        let ids = self.database.load_font_source(source);
        self.fallback_char_cache.borrow_mut().clear();
        ids.first().copied().map(|id| self.intern(id))
    }

    /// 从字体文件加载，返回第一个 face。
    pub fn load_font_file(&mut self, path: impl AsRef<Path>) -> Result<FontId, TextError> {
        let data =
            std::fs::read(path.as_ref()).map_err(|error| TextError::Io(error.to_string()))?;
        self.load_font_data(data).ok_or(TextError::InvalidFont)
    }

    /// 字体家族名查询；支持 `sans-serif` / `serif` / `monospace` / `cursive` / `fantasy` 通用家族。
    pub fn query_font(&self, family: &str) -> Option<FontId> {
        self.query_font_weight(family, 400.0)
    }

    /// 按家族名 + `font-weight` 选择最接近字重的字体面。
    pub fn query_font_weight(&self, family: &str, weight: f32) -> Option<FontId> {
        self.query_font_with_style(family, weight, FontStyle::Normal, 100.0)
    }

    /// 按家族名 + 字重 + `font-style` + `font-width`（百分比 100=normal）选择最接近的字体面。
    pub fn query_font_with_style(
        &self,
        family: &str,
        weight: f32,
        style: FontStyle,
        stretch: f32,
    ) -> Option<FontId> {
        let family = family.trim();
        let generic = if family.eq_ignore_ascii_case("serif") {
            Some(Family::Serif)
        } else if family.eq_ignore_ascii_case("sans-serif") {
            Some(Family::SansSerif)
        } else if family.eq_ignore_ascii_case("monospace") {
            Some(Family::Monospace)
        } else if family.eq_ignore_ascii_case("cursive") {
            Some(Family::Cursive)
        } else if family.eq_ignore_ascii_case("fantasy") {
            Some(Family::Fantasy)
        } else {
            None
        };
        let families = match generic {
            Some(generic) => [generic],
            None => [Family::Name(family)],
        };
        let requested_weight = weight.round().clamp(1.0, 1000.0) as u16;
        let weight = fontdb::Weight(requested_weight);
        let style = match style {
            FontStyle::Normal => fontdb::Style::Normal,
            FontStyle::Italic => fontdb::Style::Italic,
            FontStyle::Oblique => fontdb::Style::Oblique,
        };
        let id = self.database.query(&Query {
            families: &families,
            weight,
            style,
            stretch: stretch_to_fontdb(stretch),
        })?;
        // 变量字体：把请求字重钳到 `wght` 轴范围后作为 variation 登记；静态字体为 None。
        let variation_weight = self
            .wght_axis_range(id)
            .map(|(min, max)| requested_weight.clamp(min, max));
        Some(self.intern_with_weight(id, variation_weight))
    }

    /// 取第一个已加载的字体（测试/兜底用）。
    pub fn first_font(&self) -> Option<FontId> {
        self.database
            .faces()
            .next()
            .map(|face| self.intern(face.id))
    }

    /// 已加载字体数量。
    pub fn font_count(&self) -> usize {
        self.database.faces().count()
    }

    /// 字体的首选家族名。
    pub fn font_family(&self, font: FontId) -> Option<String> {
        let id = self.resolve_id(font)?;
        self.database
            .face(id)
            .and_then(|face| face.families.first().map(|(name, _)| name.clone()))
    }

    /// 对一段文字整形（单行，不折行）。主字体缺字时按 `fallback_fonts` 逐字回退。
    ///
    /// 每个字形记录实际使用的字体（[`ShapedGlyph::font`]）；字体数据无法解析时返回 `None`。
    pub fn shape(&self, font: FontId, text: &str, font_size: f32) -> Option<ShapedText> {
        self.shape_with_variant(font, text, font_size, FontVariantNumeric::default())
    }

    /// 同 [`Self::shape`]，但开启 `font-variant-numeric` 对应的 OpenType 数字特性。
    pub fn shape_with_variant(
        &self,
        font: FontId,
        text: &str,
        font_size: f32,
        variant: FontVariantNumeric,
    ) -> Option<ShapedText> {
        // 走 `shape_styled` 以共用整形缓存。
        self.shape_styled(
            font,
            text,
            font_size,
            0.0,
            0.0,
            variant,
            FontKerning::Auto,
            &[],
        )
    }

    #[allow(dead_code)]
    #[allow(clippy::too_many_arguments)]
    fn shape_with_features(
        &self,
        font: FontId,
        fallbacks: &[FontId],
        text: &str,
        font_size: f32,
        features: &[rustybuzz::Feature],
    ) -> Option<ShapedText> {
        if text.is_empty() {
            let (glyphs, width, (ascent, descent, height)) =
                self.shape_run(font, text, font_size, 0, features)?;
            return Some(ShapedText {
                glyphs,
                width,
                height,
                ascent,
                descent,
            });
        }

        let primary_covers_all = self.with_face(font, |face| {
            text.chars().all(|character| char_covered(face, character))
        })?;

        if primary_covers_all {
            let (glyphs, width, (ascent, descent, height)) =
                self.shape_run(font, text, font_size, 0, features)?;
            return Some(ShapedText {
                glyphs,
                width,
                height,
                ascent,
                descent,
            });
        }
        let runs = self.choose_runs(font, fallbacks, text);

        let mut glyphs = Vec::new();
        let mut width = 0.0_f32;
        let mut ascent = 0.0_f32;
        let mut descent = 0.0_f32;
        let mut height = 0.0_f32;
        for (run_font, run_text, cluster_offset) in runs {
            if run_text.is_empty() {
                continue;
            }
            let (run_glyphs, run_width, metrics) =
                self.shape_run(run_font, run_text, font_size, cluster_offset, features)?;
            glyphs.extend(run_glyphs);
            width += run_width;
            ascent = ascent.max(metrics.0);
            descent = descent.max(metrics.1);
            height = height.max(metrics.2);
        }
        Some(ShapedText {
            glyphs,
            width,
            height,
            ascent,
            descent,
        })
    }

    /// 整形并逐字附加 `letter-spacing`（像素，可为负）。
    ///
    /// 与浏览器一致，末字符也会计入字距，故整行宽度增加 `字形数 * letter_spacing`。
    pub fn shape_spaced(
        &self,
        font: FontId,
        text: &str,
        font_size: f32,
        letter_spacing: f32,
    ) -> Option<ShapedText> {
        self.shape_spaced_with_variant(
            font,
            text,
            font_size,
            letter_spacing,
            FontVariantNumeric::default(),
        )
    }

    /// 同 [`Self::shape_spaced`]，但开启 `font-variant-numeric` 对应的 OpenType 数字特性。
    pub fn shape_spaced_with_variant(
        &self,
        font: FontId,
        text: &str,
        font_size: f32,
        letter_spacing: f32,
        variant: FontVariantNumeric,
    ) -> Option<ShapedText> {
        self.shape_styled(
            font,
            text,
            font_size,
            letter_spacing,
            0.0,
            variant,
            FontKerning::Auto,
            &[],
        )
    }

    /// 完整文本整形：支持 `letter-spacing`、`word-spacing`、数字变体、`font-kerning`
    /// 与低层 `font-feature-settings`。
    ///
    /// 结果按 `(font, text, font_size, 样式选项)` 缓存（O(1) 哈希查找，不重跑 rustybuzz）。
    #[allow(clippy::too_many_arguments)]
    pub fn shape_styled(
        &self,
        font: FontId,
        text: &str,
        font_size: f32,
        letter_spacing: f32,
        word_spacing: f32,
        variant: FontVariantNumeric,
        kerning: FontKerning,
        extra_features: &[FontFeatureSetting],
    ) -> Option<ShapedText> {
        self.shape_styled_with_fallbacks(
            font,
            &[],
            text,
            font_size,
            letter_spacing,
            word_spacing,
            variant,
            kerning,
            extra_features,
        )
    }

    /// 同 [`Self::shape_styled`]，但给定该元素的用户回退字体链。
    ///
    /// 主字体缺字时先按 `fallbacks` 顺序逐字符回退，再轮到引擎全局回退与按需字体发现。
    #[allow(clippy::too_many_arguments)]
    pub fn shape_styled_with_fallbacks(
        &self,
        font: FontId,
        fallbacks: &[FontId],
        text: &str,
        font_size: f32,
        letter_spacing: f32,
        word_spacing: f32,
        variant: FontVariantNumeric,
        kerning: FontKerning,
        extra_features: &[FontFeatureSetting],
    ) -> Option<ShapedText> {
        let query = ShapeQuery {
            font,
            text,
            font_size_bits: font_size.to_bits(),
            letter_spacing_bits: letter_spacing.to_bits(),
            word_spacing_bits: word_spacing.to_bits(),
            variant: variant_bits(variant),
            kerning: kerning_bits(kerning),
            extra_features,
            fallbacks,
        };
        if let Some(cached) = self.shape_cache.borrow_mut().get(&query) {
            return cached.clone();
        }
        let shaped = self.shape_styled_uncached(
            font,
            fallbacks,
            text,
            font_size,
            letter_spacing,
            word_spacing,
            variant,
            kerning,
            extra_features,
        );
        let key = ShapeKey::new(
            font,
            fallbacks,
            text,
            font_size,
            letter_spacing,
            word_spacing,
            variant,
            kerning,
            extra_features,
        );
        self.shape_cache.borrow_mut().insert(key, shaped.clone());
        shaped
    }

    /// 不走缓存的完整整形（[`Self::shape_styled`] 的冷路径）。
    #[allow(clippy::too_many_arguments)]
    fn shape_styled_uncached(
        &self,
        font: FontId,
        fallbacks: &[FontId],
        text: &str,
        font_size: f32,
        letter_spacing: f32,
        word_spacing: f32,
        variant: FontVariantNumeric,
        kerning: FontKerning,
        extra_features: &[FontFeatureSetting],
    ) -> Option<ShapedText> {
        let features = shaping_features(variant, kerning, extra_features);
        let mut shaped = self.shape_with_features(font, fallbacks, text, font_size, &features)?;
        if (letter_spacing != 0.0 || word_spacing != 0.0) && !shaped.glyphs.is_empty() {
            let mut added = 0.0_f32;
            for glyph in &mut shaped.glyphs {
                if letter_spacing != 0.0 {
                    glyph.x_advance += letter_spacing;
                    added += letter_spacing;
                }
                if word_spacing != 0.0 && glyph_is_word_separator(text, glyph.cluster) {
                    glyph.x_advance += word_spacing;
                    added += word_spacing;
                }
            }
            shaped.width = (shaped.width + added).max(0.0);
        }
        Some(shaped)
    }

    /// 设置设备像素比；变化时清空整形缓存（字形 advance 以物理像素计）。
    pub fn set_scale(&mut self, scale: f32) {
        if scale.is_finite() && scale > 0.0 && (self.scale - scale).abs() > f32::EPSILON {
            self.scale = scale;
            self.shape_cache.borrow_mut().clear();
        }
    }

    /// 当前设备像素比。
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// 标记一帧开始：推进缓存代际（用于 LRU 淘汰）。
    pub fn begin_frame(&mut self) {
        self.shape_cache.borrow_mut().begin_frame();
    }

    /// 已缓存的整形结果条数（诊断/测试用）。
    pub fn shape_cache_len(&self) -> usize {
        self.shape_cache.borrow().len()
    }

    /// 清空整形缓存（字体库/target 变化后调用；测试用）。
    pub fn clear_shape_cache(&self) {
        self.shape_cache.borrow_mut().clear();
    }

    fn with_face<T>(&self, font: FontId, f: impl FnOnce(&RustybuzzFace<'_>) -> T) -> Option<T> {
        let id = self.resolve_id(font)?;
        self.database
            .with_face_data(id, |data, index| {
                RustybuzzFace::from_slice(data, index).map(|face| f(&face))
            })
            .flatten()
    }

    /// 逐字符选择覆盖字体，并按相同字体切分成 runs。
    fn choose_runs<'a>(
        &self,
        primary: FontId,
        user_fallbacks: &[FontId],
        text: &'a str,
    ) -> Vec<(FontId, &'a str, u32)> {
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let mut chosen: Vec<Option<FontId>> = vec![None; chars.len()];
        self.cover_into(primary, &chars, &mut chosen);
        // 用户回退链（CSS `font-family` 后续字体）优先于引擎全局回退。
        for &candidate in user_fallbacks {
            if candidate != primary {
                self.cover_into(candidate, &chars, &mut chosen);
            }
        }
        for &candidate in &self.fallback_fonts {
            if chosen.iter().all(|slot| slot.is_some()) {
                break;
            }
            self.cover_into(candidate, &chars, &mut chosen);
        }
        for (index, &(_, character)) in chars.iter().enumerate() {
            if chosen[index].is_some() {
                continue;
            }
            match self.fallback_for_char(character) {
                Some(candidate) => chosen[index] = Some(candidate),
                None => {
                    chosen[index] = Some(primary);
                    self.report_missing_glyph(character.to_string(), primary);
                }
            }
        }
        let mut runs = Vec::new();
        let mut start = 0usize;
        while start < chars.len() {
            let run_font = chosen[start].unwrap_or(primary);
            let mut end = start + 1;
            while end < chars.len() && chosen[end] == Some(run_font) {
                end += 1;
            }
            let byte_start = chars[start].0;
            let byte_end = if end < chars.len() {
                chars[end].0
            } else {
                text.len()
            };
            runs.push((run_font, &text[byte_start..byte_end], byte_start as u32));
            start = end;
        }
        runs
    }

    fn cover_into(&self, font: FontId, chars: &[(usize, char)], chosen: &mut [Option<FontId>]) {
        let _ = self.with_face(font, |face| {
            for (index, (_, character)) in chars.iter().enumerate() {
                if chosen[index].is_none() && char_covered(face, *character) {
                    chosen[index] = Some(font);
                }
            }
        });
    }

    /// 用单个字体对一段文字整形，返回（字形，宽度，ascent/descent/height 度量）。
    fn shape_run(
        &self,
        font: FontId,
        text: &str,
        font_size: f32,
        cluster_offset: u32,
        features: &[rustybuzz::Feature],
    ) -> Option<ShapedRunOutput> {
        let id = self.resolve_id(font)?;
        let weight = self.resolve_weight(font);
        self.database
            .with_face_data(id, |data, index| {
                let mut face = RustybuzzFace::from_slice(data, index)?;
                if let Some(weight) = weight {
                    face.set_variations(&[rustybuzz::Variation {
                        tag: rustybuzz::ttf_parser::Tag::from_bytes(&WGHT_TAG.to_be_bytes()),
                        value: f32::from(weight),
                    }]);
                }
                let units_per_em = face.units_per_em();
                if units_per_em <= 0 {
                    return None;
                }
                let scale = font_size / units_per_em as f32;

                let mut buffer = UnicodeBuffer::new();
                buffer.push_str(text);
                let glyph_buffer = rustybuzz::shape(&face, features, buffer);

                let mut glyphs = Vec::with_capacity(glyph_buffer.len());
                let mut width = 0.0_f32;
                for (info, position) in glyph_buffer
                    .glyph_infos()
                    .iter()
                    .zip(glyph_buffer.glyph_positions())
                {
                    let x_advance = position.x_advance as f32 * scale;
                    width += x_advance;
                    glyphs.push(ShapedGlyph {
                        glyph_id: info.glyph_id as u16,
                        font,
                        x_advance,
                        y_advance: position.y_advance as f32 * scale,
                        x_offset: position.x_offset as f32 * scale,
                        y_offset: position.y_offset as f32 * scale,
                        cluster: info.cluster + cluster_offset,
                    });
                }

                let (ascent, descent, height) = FontRef::from_index(data, index as usize)
                    .map(|font_ref| {
                        let metrics = font_ref.metrics(&[]).scale(font_size);
                        let ascent = metrics.ascent.max(0.0);
                        let descent = metrics.descent.abs();
                        let leading = metrics.leading.max(0.0);
                        (ascent, descent, ascent + descent + leading)
                    })
                    .unwrap_or((font_size * 0.8, font_size * 0.2, font_size * 1.2));

                Some((glyphs, width, (ascent, descent, height)))
            })
            .flatten()
    }

    /// 光栅化单个字形。
    ///
    /// 返回 `None` 表示字体无法解析或字形为空（例如纯空白）。
    pub fn rasterize_glyph(
        &mut self,
        font: FontId,
        glyph_id: u16,
        font_size: f32,
    ) -> Option<GlyphBitmap> {
        self.rasterize_glyph_at(font, glyph_id, font_size, 0.0, 0.0)
    }

    /// 光栅化单个字形，可应用**设备像素**单位的子像素偏移。
    ///
    /// - hinting 开启（小字号笔画对齐像素网格）；
    /// - 来源顺序：ColorOutline → ColorBitmap → Bitmap → Outline；
    /// - 非彩色输出固定 `Format::Alpha`。
    ///
    /// `font_size` 与 `subpixel_*` 均以设备像素计（子像素按 1/4 步进量化）。
    pub fn rasterize_glyph_at(
        &mut self,
        font: FontId,
        glyph_id: u16,
        font_size: f32,
        subpixel_x: f32,
        subpixel_y: f32,
    ) -> Option<GlyphBitmap> {
        let id = self.resolve_id(font)?;
        let weight = self.resolve_weight(font);
        let database = &self.database;
        let scale_context = &mut self.scale_context;
        database
            .with_face_data(id, |data, index| {
                let font_ref = FontRef::from_index(data, index as usize)?;
                let mut builder = scale_context.builder(font_ref).size(font_size).hint(true);
                if let Some(weight) = weight {
                    builder = builder.variations([(WGHT_TAG, f32::from(weight))]);
                }
                let mut scaler = builder.build();
                let sources = [
                    SwashSource::ColorOutline(0),
                    SwashSource::ColorBitmap(StrikeWith::BestFit),
                    SwashSource::Bitmap(StrikeWith::ExactSize),
                    SwashSource::Outline,
                ];
                let mut render = Render::new(&sources);
                render
                    .format(Format::Alpha)
                    .offset(Vector::new(subpixel_x, subpixel_y));
                let image = render.render(&mut scaler, glyph_id)?;
                let format = match image.content {
                    Content::Mask => GlyphFormat::AlphaMask,
                    Content::SubpixelMask => GlyphFormat::SubpixelRgba,
                    Content::Color => GlyphFormat::ColorRgba,
                };
                Some(GlyphBitmap {
                    width: image.placement.width,
                    height: image.placement.height,
                    left: image.placement.left,
                    top: image.placement.top,
                    data: image.data,
                    format,
                })
            })
            .flatten()
    }
}

impl ShapeKey {
    #[allow(clippy::too_many_arguments)]
    fn new(
        font: FontId,
        fallbacks: &[FontId],
        text: &str,
        font_size: f32,
        letter_spacing: f32,
        word_spacing: f32,
        variant: FontVariantNumeric,
        kerning: FontKerning,
        extra_features: &[FontFeatureSetting],
    ) -> Self {
        Self {
            font,
            text: text.to_owned(),
            font_size_bits: font_size.to_bits(),
            letter_spacing_bits: letter_spacing.to_bits(),
            word_spacing_bits: word_spacing.to_bits(),
            variant: variant_bits(variant),
            kerning: kerning_bits(kerning),
            features: extra_features
                .iter()
                .map(|setting| (setting.tag, setting.value))
                .collect(),
            fallbacks: fallbacks.to_vec(),
        }
    }
}

fn feature_from_pair((bytes, value): ([u8; 4], u32)) -> rustybuzz::Feature {
    let tag = rustybuzz::ttf_parser::Tag::from_bytes(&bytes);
    rustybuzz::Feature::new(tag, value, ..)
}

/// 仅测试使用：把数字变体展开成会传给 rustybuzz 的 feature 列表。
#[cfg(test)]
fn variant_features(numeric: FontVariantNumeric) -> Vec<rustybuzz::Feature> {
    features::numeric_features(numeric)
        .into_iter()
        .map(feature_from_pair)
        .collect()
}

fn push_feature(result: &mut Vec<rustybuzz::Feature>, tag: [u8; 4], value: u32) {
    if let Some(existing) = result
        .iter_mut()
        .find(|feature| feature.tag.to_bytes() == tag)
    {
        existing.value = value;
    } else {
        result.push(feature_from_pair((tag, value)));
    }
}

/// 合并高/低层字体特性：`font-feature-settings` 与显式 kerning 覆盖变体/kerning，
/// 同名 tag last-wins；直接写入最终 `Vec<Feature>`，避免中间 pairs 分配。
fn shaping_features(
    numeric: FontVariantNumeric,
    kerning: FontKerning,
    extra: &[FontFeatureSetting],
) -> Vec<rustybuzz::Feature> {
    let mut result = Vec::new();
    if let Some((tag, value)) = features::kerning_pair(kerning) {
        push_feature(&mut result, tag, value);
    }
    for (tag, value) in features::numeric_pairs(numeric) {
        push_feature(&mut result, tag, value);
    }
    for setting in extra {
        push_feature(&mut result, setting.tag, setting.value);
    }
    result
}

fn glyph_is_word_separator(text: &str, cluster: u32) -> bool {
    let Some(rest) = text.get(cluster as usize..) else {
        return false;
    };
    matches!(
        rest.chars().next(),
        Some(' ' | '\t' | '\n' | '\r' | '\u{000C}')
    )
}

/// 把 `font-width` 百分比映射到 `ttf-parser`/`fontdb` 的 9 档宽度。
fn stretch_to_fontdb(percent: f32) -> fontdb::Stretch {
    const TABLE: [(f32, fontdb::Stretch); 9] = [
        (50.0, fontdb::Stretch::UltraCondensed),
        (62.5, fontdb::Stretch::ExtraCondensed),
        (75.0, fontdb::Stretch::Condensed),
        (87.5, fontdb::Stretch::SemiCondensed),
        (100.0, fontdb::Stretch::Normal),
        (112.5, fontdb::Stretch::SemiExpanded),
        (125.0, fontdb::Stretch::Expanded),
        (150.0, fontdb::Stretch::ExtraExpanded),
        (200.0, fontdb::Stretch::UltraExpanded),
    ];
    TABLE
        .iter()
        .min_by(|a, b| (a.0 - percent).abs().total_cmp(&(b.0 - percent).abs()))
        .map(|&(_, stretch)| stretch)
        .unwrap_or(fontdb::Stretch::Normal)
}

/// 文本引擎作为六边形整形端口（[`crate::ports::TextShaper`]）的实现：
/// 布局 / 布局引擎只依赖该 trait，不依赖具体字体引擎。
impl crate::ports::TextShaper for TextEngine {
    fn query_font_with_style(
        &self,
        family: &str,
        weight: f32,
        style: FontStyle,
        stretch: f32,
    ) -> Option<FontId> {
        TextEngine::query_font_with_style(self, family, weight, style, stretch)
    }

    #[allow(clippy::too_many_arguments)]
    fn shape_styled(
        &self,
        font: FontId,
        text: &str,
        font_size: f32,
        letter_spacing: f32,
        word_spacing: f32,
        variant: FontVariantNumeric,
        kerning: FontKerning,
        extra_features: &[FontFeatureSetting],
    ) -> Option<ShapedText> {
        TextEngine::shape_styled(
            self,
            font,
            text,
            font_size,
            letter_spacing,
            word_spacing,
            variant,
            kerning,
            extra_features,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn shape_styled_with_fallbacks(
        &self,
        font: FontId,
        fallbacks: &[FontId],
        text: &str,
        font_size: f32,
        letter_spacing: f32,
        word_spacing: f32,
        variant: FontVariantNumeric,
        kerning: FontKerning,
        extra_features: &[FontFeatureSetting],
    ) -> Option<ShapedText> {
        TextEngine::shape_styled_with_fallbacks(
            self,
            font,
            fallbacks,
            text,
            font_size,
            letter_spacing,
            word_spacing,
            variant,
            kerning,
            extra_features,
        )
    }
}

/// 文本引擎作为六边形字体端口（[`crate::ports::FontProvider`]）的实现：
/// 内层通过该 trait 做整形，不直接依赖 `fontdb`/`swash`。
impl crate::ports::FontProvider for TextEngine {
    type FontId = FontId;

    fn first_font(&self) -> Option<Self::FontId> {
        TextEngine::first_font(self)
    }

    fn query_font(&self, family: &str) -> Option<Self::FontId> {
        TextEngine::query_font(self, family)
    }

    fn shape(
        &self,
        font: Self::FontId,
        text: &str,
        font_size: f32,
    ) -> Option<crate::ports::ShapedRun> {
        TextEngine::shape(self, font, text, font_size).map(|shaped| crate::ports::ShapedRun {
            width: shaped.width,
            height: shaped.height,
            glyph_count: shaped.glyphs.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_font_path() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/JetBrainsMono-Regular.ttf")
    }

    fn engine_with_test_font() -> (TextEngine, FontId) {
        let mut engine = TextEngine::new();
        let font = engine
            .load_font_file(test_font_path())
            .expect("加载测试字体");
        (engine, font)
    }

    #[test]
    fn loads_font_and_queries_family() {
        let (engine, font) = engine_with_test_font();
        assert_eq!(engine.font_count(), 1);
        let family = engine.font_family(font).expect("family");
        assert!(
            family.to_ascii_lowercase().contains("jetbrains"),
            "unexpected family {family}"
        );
        assert_eq!(engine.query_font(&family), Some(font));
        assert_eq!(engine.first_font(), Some(font));
    }

    #[test]
    fn letter_spacing_adds_to_glyph_advances_and_width() {
        let (engine, font) = engine_with_test_font();
        let plain = engine.shape(font, "abc", 16.0).expect("shape");
        let spaced = engine
            .shape_spaced(font, "abc", 16.0, 2.0)
            .expect("shape spaced");
        assert_eq!(spaced.glyphs.len(), plain.glyphs.len());
        assert!((spaced.width - (plain.width + 6.0)).abs() < 0.001);
        for (before, after) in plain.glyphs.iter().zip(&spaced.glyphs) {
            assert!((after.x_advance - before.x_advance - 2.0).abs() < 0.001);
        }
        // 0 字距等价于原 shape。
        let same = engine.shape_spaced(font, "abc", 16.0, 0.0).expect("same");
        assert_eq!(same, plain);
    }

    #[test]
    fn shapes_text_with_advances() {
        let (engine, font) = engine_with_test_font();
        let shaped = engine.shape(font, "abc", 16.0).expect("shape");
        assert_eq!(shaped.glyphs.len(), 3);
        assert!(shaped.width > 0.0);
        assert!(shaped.ascent > 0.0);
        assert!(shaped.height > shaped.ascent);
        let advance_sum: f32 = shaped.glyphs.iter().map(|glyph| glyph.x_advance).sum();
        assert!((advance_sum - shaped.width).abs() < 0.001);
        // 等宽字体三个字形 advance 应相等。
        let first = shaped.glyphs[0].x_advance;
        for glyph in &shaped.glyphs {
            assert!((glyph.x_advance - first).abs() < 0.01);
        }
    }

    #[test]
    fn shapes_empty_and_spaces() {
        let (engine, font) = engine_with_test_font();
        let empty = engine.shape(font, "", 16.0).expect("shape empty");
        assert!(empty.glyphs.is_empty());
        assert_eq!(empty.width, 0.0);

        let spaced = engine.shape(font, "a b", 16.0).expect("shape spaced");
        assert_eq!(spaced.glyphs.len(), 3);
    }

    #[test]
    fn shape_styled_applies_word_spacing_and_features() {
        let (engine, font) = engine_with_test_font();
        let base = engine
            .shape_styled(
                font,
                "a b",
                16.0,
                0.0,
                0.0,
                FontVariantNumeric::default(),
                FontKerning::Auto,
                &[],
            )
            .expect("base");
        let spaced = engine
            .shape_styled(
                font,
                "a b",
                16.0,
                0.0,
                10.0,
                FontVariantNumeric::default(),
                FontKerning::Auto,
                &[],
            )
            .expect("spaced");
        assert!(
            (spaced.width - (base.width + 10.0)).abs() < 0.001,
            "base={} spaced={}",
            base.width,
            spaced.width
        );
        let both = engine
            .shape_styled(
                font,
                "a b",
                16.0,
                2.0,
                5.0,
                FontVariantNumeric::default(),
                FontKerning::Auto,
                &[],
            )
            .expect("both");
        assert!(
            (both.width - (base.width + 2.0 * 3.0 + 5.0)).abs() < 0.01,
            "both={} base={}",
            both.width,
            base.width
        );

        let mut numeric = FontVariantNumeric::default();
        numeric.tabular_nums = true;
        let via_variant = engine
            .shape_styled(font, "123", 16.0, 0.0, 0.0, numeric, FontKerning::Auto, &[])
            .expect("variant");
        let via_feature = engine
            .shape_styled(
                font,
                "123",
                16.0,
                0.0,
                0.0,
                FontVariantNumeric::default(),
                FontKerning::Auto,
                &[FontFeatureSetting {
                    tag: *b"tnum",
                    value: 1,
                }],
            )
            .expect("feature");
        assert_eq!(via_variant.glyphs.len(), via_feature.glyphs.len());
        assert!((via_variant.width - via_feature.width).abs() < 0.001);

        let no_kern = engine
            .shape_styled(
                font,
                "AV",
                16.0,
                0.0,
                0.0,
                FontVariantNumeric::default(),
                FontKerning::None,
                &[],
            )
            .expect("no kern");
        assert_eq!(no_kern.glyphs.len(), 2);
    }

    #[test]
    fn larger_font_size_scales_width() {
        let (engine, font) = engine_with_test_font();
        let small = engine.shape(font, "hello", 16.0).expect("small");
        let large = engine.shape(font, "hello", 32.0).expect("large");
        assert!((large.width / small.width - 2.0).abs() < 0.01);
    }

    #[test]
    fn rasterizes_glyph_to_alpha_mask() {
        let (mut engine, font) = engine_with_test_font();
        let shaped = engine.shape(font, "A", 16.0).expect("shape");
        let glyph_id = shaped.glyphs[0].glyph_id;
        let bitmap = engine
            .rasterize_glyph(font, glyph_id, 16.0)
            .expect("rasterize");
        assert!(bitmap.width > 0);
        assert!(bitmap.height > 0);
        assert!(bitmap.data_len_matches_format());
        assert!(
            bitmap.data.iter().any(|&value| value != 0),
            "字形位图不应全为 0"
        );
    }

    #[test]
    fn rasterize_size_grows_with_font_size() {
        let (mut engine, font) = engine_with_test_font();
        let shaped = engine.shape(font, "M", 16.0).expect("shape");
        let glyph_id = shaped.glyphs[0].glyph_id;
        let small = engine
            .rasterize_glyph(font, glyph_id, 16.0)
            .expect("small glyph");
        let large = engine
            .rasterize_glyph(font, glyph_id, 32.0)
            .expect("large glyph");
        assert!(large.width >= small.width);
        assert!(large.height >= small.height);
    }

    #[test]
    fn subpixel_offset_changes_rasterized_glyph() {
        let (mut engine, font) = engine_with_test_font();
        let shaped = engine.shape(font, "M", 32.0).expect("shape");
        let glyph_id = shaped.glyphs[0].glyph_id;
        let render = |engine: &mut TextEngine, x: f32| {
            engine
                .rasterize_glyph_at(font, glyph_id, 32.0, x, 0.0)
                .expect("rasterize")
        };
        let a = render(&mut engine, 0.0);
        let b = render(&mut engine, 0.25);
        let c = render(&mut engine, 0.5);
        let d = render(&mut engine, 1.0);
        eprintln!(
            "a: left={} top={} {}x{} | b: left={} top={} {}x{} | c: left={} top={} {}x{} | d: left={} top={} {}x{}",
            a.left,
            a.top,
            a.width,
            a.height,
            b.left,
            b.top,
            b.width,
            b.height,
            c.left,
            c.top,
            c.width,
            c.height,
            d.left,
            d.top,
            d.width,
            d.height,
        );
        let signature = |bitmap: &GlyphBitmap| {
            (
                bitmap.left,
                bitmap.top,
                bitmap.width,
                bitmap.height,
                bitmap.data.clone(),
            )
        };
        assert_ne!(signature(&a), signature(&b), "0.25 偏移应产生不同位图/放置");
        assert_ne!(signature(&a), signature(&c), "0.5 偏移应产生不同位图/放置");
        assert_ne!(
            signature(&a),
            signature(&d),
            "1.0 偏移与 0 偏移应不同（对齐到下一个像素）"
        );
        assert!(b.width > 0 && b.height > 0);
        assert!(c.width > 0 && c.height > 0);
        assert!(d.width > 0 && d.height > 0);
    }

    #[test]
    fn color_emoji_uses_color_bitmap_source() {
        let mut engine = TextEngine::new();
        engine.load_system_fonts();
        let Some(emoji_font) = engine
            .query_font("Noto Color Emoji")
            .or_else(|| engine.query_font("Noto Color Emoji Regular"))
        else {
            eprintln!("SKIP：系统未找到 Noto Color Emoji");
            return;
        };
        let shaped = engine.shape(emoji_font, "😀", 24.0).expect("shape emoji");
        let glyph_id = shaped.glyphs[0].glyph_id;
        let bitmap = engine
            .rasterize_glyph(emoji_font, glyph_id, 24.0)
            .expect("rasterize color emoji");
        assert!(bitmap.width > 0 && bitmap.height > 0);
        assert_eq!(
            bitmap.format,
            GlyphFormat::ColorRgba,
            "彩色 emoji 应走 ColorOutline/ColorBitmap 源并产出 RGBA"
        );
        assert_eq!(
            bitmap.data.len(),
            (bitmap.width * bitmap.height * 4) as usize,
            "RGBA 位图长度应匹配"
        );
        assert!(
            bitmap.data.iter().any(|&value| value != 0),
            "彩色 emoji 位图不应全 0"
        );
    }

    #[test]
    fn space_glyph_has_no_bitmap() {
        let (mut engine, font) = engine_with_test_font();
        let shaped = engine.shape(font, " ", 16.0).expect("shape space");
        let glyph_id = shaped.glyphs[0].glyph_id;
        let bitmap = engine.rasterize_glyph(font, glyph_id, 16.0);
        match bitmap {
            None => {}
            Some(bitmap) => {
                assert_eq!(bitmap.width, 0);
                assert_eq!(bitmap.height, 0);
            }
        }
    }

    #[test]
    fn variable_font_weight_axis_changes_shaping_and_rasterization() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/fonts/roboto_flex/RobotoFlex.ttf");
        if !path.exists() {
            eprintln!("SKIP：缺少 RobotoFlex.ttf 测试字体");
            return;
        }
        let mut engine = TextEngine::new();
        let face = engine.load_font_file(&path).expect("加载 RobotoFlex");
        let family = engine.font_family(face).expect("family");
        let regular = engine
            .query_font_with_style(&family, 400.0, FontStyle::Normal, 100.0)
            .expect("regular");
        let bold = engine
            .query_font_with_style(&family, 700.0, FontStyle::Normal, 100.0)
            .expect("bold");
        assert_ne!(
            regular, bold,
            "变量字体不同请求字重应得到不同 FontId（携带 variation）"
        );
        assert_eq!(
            engine.resolve_id(regular),
            engine.resolve_id(bold),
            "不同字重仍指向同一 fontdb face"
        );
        assert_eq!(engine.resolve_weight(regular), Some(400));
        assert_eq!(engine.resolve_weight(bold), Some(700));

        let shaped_regular = engine.shape(regular, "A", 32.0).expect("shape regular");
        let shaped_bold = engine.shape(bold, "A", 32.0).expect("shape bold");
        eprintln!(
            "RobotoFlex wght=400 width={} advance={:?} | wght=700 width={} advance={:?}",
            shaped_regular.width,
            shaped_regular
                .glyphs
                .iter()
                .map(|g| g.x_advance)
                .collect::<Vec<_>>(),
            shaped_bold.width,
            shaped_bold
                .glyphs
                .iter()
                .map(|g| g.x_advance)
                .collect::<Vec<_>>(),
        );
        assert!(
            shaped_bold.width != shaped_regular.width
                || shaped_bold.glyphs != shaped_regular.glyphs,
            "字重 variation 应影响整形（宽度或字形）"
        );
        let glyph_id = shaped_regular.glyphs[0].glyph_id;
        let bitmap_regular = engine
            .rasterize_glyph(regular, glyph_id, 32.0)
            .expect("raster regular");
        let bitmap_bold = engine
            .rasterize_glyph(bold, glyph_id, 32.0)
            .expect("raster bold");
        assert_ne!(
            bitmap_regular.data, bitmap_bold.data,
            "字重 variation 应改变光栅化位图像素"
        );
    }

    #[test]
    fn user_fallback_chain_precedes_global_fallbacks() {
        let mut engine = TextEngine::new();
        engine.load_system_fonts();
        let cjk_candidates = engine.fallback_fonts().to_vec();
        if cjk_candidates.is_empty() {
            eprintln!("SKIP：系统无回退字体");
            return;
        }
        let primary = engine.load_font_file(test_font_path()).expect("primary");
        // 选一个确实覆盖“轻”的回退字体作为用户链（而不是仅 PREFERRED_FALLBACKS 中存在）。
        let user_cjk = cjk_candidates.into_iter().find(|font| {
            engine
                .shape(*font, "轻", 16.0)
                .map(|shaped| {
                    shaped
                        .glyphs
                        .iter()
                        .any(|glyph| glyph.font == *font && glyph.glyph_id != 0)
                })
                .unwrap_or(false)
        });
        let Some(user_cjk) = user_cjk else {
            eprintln!("SKIP：无覆盖 CJK 的回退字体");
            return;
        };
        engine.set_fallback_fonts(Vec::new());
        let _ = engine.take_missing_glyphs();
        let shaped = engine
            .shape_styled_with_fallbacks(
                primary,
                &[user_cjk],
                "轻",
                18.0,
                0.0,
                0.0,
                FontVariantNumeric::default(),
                FontKerning::Auto,
                &[],
            )
            .expect("shape with user fallback");
        assert!(
            shaped.glyphs.iter().any(|glyph| glyph.font == user_cjk),
            "应优先使用用户回退链中的 CJK 字体"
        );
        assert!(
            engine.take_missing_glyphs().is_empty(),
            "用户回退链覆盖了 CJK，不应报缺字"
        );
    }

    #[test]
    fn reports_missing_glyphs_with_fallback_class() {
        let (engine, font) = engine_with_test_font();
        let _ = engine.shape(font, "中", 16.0).expect("shape missing");
        let missing = engine.take_missing_glyphs();
        assert_eq!(missing.len(), 1, "未覆盖字符应被报告");
        assert_eq!(missing[0].grapheme(), "中");
        assert_eq!(
            missing[0].font_class(),
            FallbackFontClass::Monospace,
            "等宽主字体缺字应报 Monospace 类回退需求"
        );
        assert!(
            engine.take_missing_glyphs().is_empty(),
            "take 后应清空 pending 队列"
        );
        // 同一缺字重复整形（不同字号）不应重复上报。
        let _ = engine.shape(font, "中", 16.0);
        let _ = engine.shape(font, "中", 18.0);
        let missing = engine.take_missing_glyphs();
        assert_eq!(missing.len(), 1, "重复缺字应去重");
        assert_eq!(missing[0].grapheme(), "中");
    }

    #[test]
    fn discovers_fallback_face_on_demand_when_list_is_empty() {
        let mut engine = TextEngine::new();
        engine.load_system_fonts();
        if engine.font_count() <= 1 || engine.fallback_fonts().is_empty() {
            eprintln!("SKIP：系统字体/回退字体不足");
            return;
        }
        let primary = engine.load_font_file(test_font_path()).expect("primary");
        engine.set_fallback_fonts(Vec::new());
        let shaped = engine.shape(primary, "轻点屏幕", 18.0).expect("shape CJK");
        assert!(
            shaped.glyphs.iter().any(|glyph| glyph.font != primary),
            "空回退列表时应按需扫描系统字体覆盖 CJK"
        );
        assert!(
            engine.take_missing_glyphs().is_empty(),
            "系统字体应能覆盖 CJK，不应报缺字"
        );
    }

    #[test]
    fn falls_back_to_system_font_for_missing_glyphs() {
        let mut engine = TextEngine::new();
        engine.load_system_fonts();
        if engine.fallback_fonts().is_empty() {
            eprintln!("SKIP：系统未找到回退字体（CJK）");
            return;
        }
        let primary = engine.load_font_file(test_font_path()).expect("主字体");
        let shaped = engine.shape(primary, "轻点屏幕", 18.0).expect("shape");
        assert!(!shaped.glyphs.is_empty());
        assert!(
            shaped.glyphs.iter().any(|glyph| glyph.font != primary),
            "CJK 缺字应回退到系统字体"
        );
        assert!(shaped.width > 0.0);
        let latin = engine.shape(primary, "abc", 18.0).expect("latin");
        assert!(latin.glyphs.iter().all(|glyph| glyph.font == primary));
    }

    #[test]
    fn variant_features_map_to_opentype_tags() {
        let mut numeric = FontVariantNumeric::default();
        numeric.tabular_nums = true;
        numeric.slashed_zero = true;
        let features = variant_features(numeric);
        let tags: Vec<[u8; 4]> = features
            .iter()
            .map(|feature| feature.tag.to_bytes())
            .collect();
        assert_eq!(tags, vec![*b"tnum", *b"zero"]);
        assert!(features.iter().all(|feature| feature.value == 1));
        assert!(variant_features(FontVariantNumeric::default()).is_empty());

        let mut all = FontVariantNumeric::default();
        all.lining_nums = true;
        all.oldstyle_nums = true;
        all.proportional_nums = true;
        all.diagonal_fractions = true;
        all.stacked_fractions = true;
        all.ordinal = true;
        let tags: Vec<[u8; 4]> = variant_features(all)
            .iter()
            .map(|feature| feature.tag.to_bytes())
            .collect();
        assert_eq!(
            tags,
            vec![*b"lnum", *b"onum", *b"pnum", *b"frac", *b"afrc", *b"ordn"]
        );

        // 开启特性后整形仍成功（数字逐字产出字形）。
        let (engine, font) = engine_with_test_font();
        let shaped = engine
            .shape_with_variant(font, "123", 16.0, numeric)
            .expect("shape with variant");
        assert_eq!(shaped.glyphs.len(), 3);
        assert!(shaped.width > 0.0);
        let spaced = engine
            .shape_spaced_with_variant(font, "12", 16.0, 2.0, numeric)
            .expect("shape spaced with variant");
        assert_eq!(spaced.glyphs.len(), 2);
    }

    #[test]
    fn query_font_weight_selects_matching_face_weights() {
        let fonts_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        let mut engine = TextEngine::new();
        let regular = engine
            .load_font_file(fonts_dir.join("JetBrainsMono-Regular.ttf"))
            .expect("regular");
        let medium = engine
            .load_font_file(fonts_dir.join("JetBrainsMono-Medium.ttf"))
            .expect("medium");
        let bold = engine
            .load_font_file(fonts_dir.join("JetBrainsMono-Bold.ttf"))
            .expect("bold");
        assert_eq!(
            engine.query_font_weight("JetBrains Mono", 400.0),
            Some(regular)
        );
        assert_eq!(
            engine.query_font_weight("JetBrains Mono", 500.0),
            Some(medium)
        );
        assert_eq!(
            engine.query_font_weight("JetBrains Mono", 600.0),
            Some(bold)
        );
        assert_eq!(
            engine.query_font_weight("JetBrains Mono", 700.0),
            Some(bold)
        );
        assert_eq!(
            engine.query_font_weight("JetBrains Mono", 100.0),
            Some(regular)
        );
        assert_eq!(engine.query_font_weight("No Such Family", 400.0), None);
    }

    #[test]
    fn font_style_and_stretch_map_to_fontdb_query() {
        assert_eq!(stretch_to_fontdb(50.0), fontdb::Stretch::UltraCondensed);
        assert_eq!(stretch_to_fontdb(87.5), fontdb::Stretch::SemiCondensed);
        assert_eq!(stretch_to_fontdb(100.0), fontdb::Stretch::Normal);
        assert_eq!(stretch_to_fontdb(112.5), fontdb::Stretch::SemiExpanded);
        assert_eq!(stretch_to_fontdb(140.0), fontdb::Stretch::ExtraExpanded);
        assert_eq!(stretch_to_fontdb(200.0), fontdb::Stretch::UltraExpanded);

        let (engine, font) = engine_with_test_font();
        assert_eq!(
            engine.query_font_with_style("JetBrains Mono", 400.0, FontStyle::Normal, 100.0),
            Some(font)
        );
        // 字体库只有常规面时，italic/oblique 与 condensed 仍回退到已加载的字面。
        assert_eq!(
            engine.query_font_with_style("JetBrains Mono", 400.0, FontStyle::Italic, 75.0),
            Some(font)
        );
        assert_eq!(
            engine.query_font_with_style("No Such Family", 400.0, FontStyle::Italic, 100.0),
            None
        );
    }

    /// 整形缓存：同一输入重复 `shape_styled` 命中缓存（结果几何一致、缓存条数不增）；
    /// 不同输入（不同字体/字号/样式/scale）不误命中。
    #[test]
    fn shape_styled_reuses_cached_result_and_invalidates_on_scale_change() {
        let (mut engine, font) = engine_with_test_font();
        engine.begin_frame();
        let first = engine.shape(font, "hello", 16.0).expect("shape");
        assert_eq!(engine.shape_cache_len(), 1, "首次整形应写入缓存");
        let len_after_first = engine.shape_cache_len();

        // 同输入重整形：命中缓存（形状完全一致，缓存不增）。
        engine.begin_frame();
        let second = engine.shape(font, "hello", 16.0).expect("shape again");
        assert_eq!(first, second, "缓存命中结果应与首次一致");
        assert_eq!(
            engine.shape_cache_len(),
            len_after_first,
            "命中不应增加缓存条数"
        );

        // 不同字号/不同文本：分别入缓存。
        let _ = engine.shape(font, "hello", 24.0).expect("24px");
        let _ = engine.shape(font, "world", 16.0).expect("world");
        assert!(engine.shape_cache_len() > len_after_first);

        // scale 变化：清空整形缓存，下次重新整形（advance 以物理像素计）。
        engine.set_scale(2.0);
        assert_eq!(engine.shape_cache_len(), 0, "scale 变化后应清空整形缓存");
        let after_scale = engine.shape(font, "hello", 16.0).expect("after scale");
        assert_eq!(engine.shape_cache_len(), 1);
        // 几何应与首次相同（整形只依赖 font/size，不依赖 scale）。
        assert_eq!(first, after_scale);
    }

    #[test]
    fn shaping_features_merges_priority_without_losing_first_order() {
        let setting = |tag: &[u8; 4], value: u32| FontFeatureSetting { tag: *tag, value };
        let features = shaping_features(
            FontVariantNumeric {
                tabular_nums: true,
                ..FontVariantNumeric::default()
            },
            FontKerning::Normal,
            &[
                setting(b"tnum", 0),
                setting(b"kern", 0),
                setting(b"smcp", 1),
                setting(b"smcp", 0),
            ],
        );
        let pairs: Vec<([u8; 4], u32)> = features
            .iter()
            .map(|feature| (feature.tag.to_bytes(), feature.value))
            .collect();
        assert_eq!(
            pairs,
            vec![(*b"kern", 0), (*b"tnum", 0), (*b"smcp", 0)],
            "同名特性应 last-wins，且保持首次出现顺序"
        );
    }

    #[test]
    fn query_font_generic_families_are_case_insensitive() {
        let (engine, _font) = engine_with_test_font();
        for generic in ["serif", "sans-serif", "monospace", "cursive", "fantasy"] {
            let lower = engine.query_font_with_style(generic, 400.0, FontStyle::Normal, 100.0);
            let upper = engine.query_font_with_style(
                &generic.to_ascii_uppercase(),
                400.0,
                FontStyle::Normal,
                100.0,
            );
            assert_eq!(
                lower, upper,
                "generic family should be case-insensitive: {generic}"
            );
        }
        assert_eq!(
            engine.query_font_with_style("  MONOSPACE  ", 400.0, FontStyle::Normal, 100.0),
            engine.query_font_with_style("monospace", 400.0, FontStyle::Normal, 100.0),
            "trim 后仍应识别通用家族"
        );
    }

    #[test]
    fn shape_with_features_primary_run_matches_shape() {
        let (engine, font) = engine_with_test_font();
        let expected = engine.shape(font, "abc 123", 16.0).expect("shape");
        let actual = engine
            .shape_with_features(font, &[], "abc 123", 16.0, &[])
            .expect("shape_with_features");
        assert_eq!(actual, expected);
    }
}
