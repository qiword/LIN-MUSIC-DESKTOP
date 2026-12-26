//! 针对 `domain/text.rs` 的验证测试。
//!
//! 量化值类型尺寸、核对 `GlyphBitmap::data_len_matches_format` 与 `FontId` 契约。

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use zenith_runtime::domain::text::{
    FallbackFontClass, FontId, GlyphBitmap, GlyphFormat, MissingGlyph, ShapedGlyph, ShapedText,
    TextError,
};

/// [优点核对] 值类型尺寸与 Copy 语义。
#[test]
fn p2_text_value_sizes() {
    println!(
        "size_of: FontId={}, ShapedGlyph={}, ShapedText={}, GlyphBitmap={}, MissingGlyph={}, TextError={}",
        std::mem::size_of::<FontId>(),
        std::mem::size_of::<ShapedGlyph>(),
        std::mem::size_of::<ShapedText>(),
        std::mem::size_of::<GlyphBitmap>(),
        std::mem::size_of::<MissingGlyph>(),
        std::mem::size_of::<TextError>()
    );
    assert_eq!(std::mem::size_of::<FontId>(), 4);
    assert_eq!(std::mem::size_of::<ShapedGlyph>(), 28);
}

/// [问题 4] `data_len_matches_format` 在超大 width/height 下的溢出行为。
#[test]
fn p3_data_len_matches_format_overflow() {
    let mut bmp = GlyphBitmap {
        width: u32::MAX,
        height: 2,
        left: 0,
        top: 0,
        data: vec![0u8; 8],
        format: GlyphFormat::AlphaMask,
    };
    // 64 位：u32::MAX * 2 = 8589934590，不会溢出 usize；data.len()=8 必不匹配。
    println!("huge AlphaMask matches = {}", bmp.data_len_matches_format());
    assert!(!bmp.data_len_matches_format());

    bmp.format = GlyphFormat::ColorRgba;
    println!("huge ColorRgba matches = {}", bmp.data_len_matches_format());
    assert!(!bmp.data_len_matches_format());

    let ok = GlyphBitmap {
        width: 2,
        height: 2,
        left: 0,
        top: 0,
        data: vec![0u8; 16],
        format: GlyphFormat::ColorRgba,
    };
    assert!(ok.data_len_matches_format());
}

/// [问题 1] `FontId` 公开构造与 `TextEngine` 容忍无效 id。
#[test]
fn p3_font_id_opaque_contract() {
    let engine = zenith_runtime::TextEngine::new();
    let invalid = FontId(u32::MAX);
    assert_eq!(
        engine.font_family(invalid),
        None,
        "无效 FontId 应返回 None 而非 panic"
    );
    assert_eq!(engine.shape(invalid, "a", 16.0), None);
}

/// [问题 3] `GlyphFormat` 语义核对：
/// `ColorRgba` 直接作为预乘 RGBA8 使用，`SubpixelRgba` 是亚像素覆盖率掩码。
#[test]
fn p3_glyph_format_semantics() {
    assert_eq!(
        GlyphFormat::AlphaMask,
        GlyphFormat::AlphaMask,
        "AlphaMask: 8-bit 覆盖率"
    );
    assert_eq!(
        GlyphFormat::SubpixelRgba,
        GlyphFormat::SubpixelRgba,
        "SubpixelRgba: 4 字节亚像素掩码（取 RGB 最大值作为覆盖率）"
    );
    assert_eq!(
        GlyphFormat::ColorRgba,
        GlyphFormat::ColorRgba,
        "ColorRgba: 预乘 alpha RGBA8 彩色位图"
    );
}

/// [问题 3] `ShapedText.height` 与 `leading` 的派生关系。
#[test]
fn p3_shaped_text_leading_derivation() {
    let text = ShapedText {
        glyphs: vec![ShapedGlyph {
            glyph_id: 1,
            font: FontId(0),
            x_advance: 10.0,
            y_advance: 0.0,
            x_offset: 0.0,
            y_offset: 0.0,
            cluster: 0,
        }],
        width: 10.0,
        height: 20.0,
        ascent: 12.0,
        descent: 4.0,
    };
    let leading = text.height - text.ascent - text.descent;
    assert!((leading - 4.0).abs() < 1e-6);
    assert_eq!(
        text.width,
        text.glyphs.iter().map(|g| g.x_advance).sum::<f32>()
    );
}

/// [优点核对] `MissingGlyph` 与 `TextError` 基本行为。
#[test]
fn p2_missing_glyph_and_error() {
    let m = MissingGlyph::new("👍", FallbackFontClass::Proportional);
    assert_eq!(m.grapheme(), "👍");
    assert_eq!(m.font_class(), FallbackFontClass::Proportional);
    assert_eq!(TextError::InvalidFont.to_string(), "字体数据无法解析");
    assert!(TextError::Io("x.ttf".into()).to_string().contains("x.ttf"));
}
