//! 子像素量化、字形覆盖度、模糊与图像颜色化栅格工具。

use super::*;

/// 把字形笔位的设备像素 X 量化到 1/`SUBPIXEL_VARIANTS_X` 网格。
///
/// 返回 `(整数档位原点, 子像素档位)`；档位同时作为字形缓存键的一部分。
pub(super) fn quantize_subpixel_x(device_x: f32) -> (f32, u8) {
    if !device_x.is_finite() {
        return (0.0, 0);
    }
    let n = SUBPIXEL_VARIANTS_X as f32;
    let scaled = (device_x * n).round();
    let units = scaled as i64;
    let grid = SUBPIXEL_VARIANTS_X as i64;
    let integer = units.div_euclid(grid);
    let variant = (units - integer * grid) as u8;
    (integer as f32, variant)
}

pub(super) fn glyph_coverage(bitmap: &GlyphBitmap, x: u32, y: u32) -> f32 {
    match bitmap.format {
        GlyphFormat::AlphaMask => {
            let index = (y * bitmap.width + x) as usize;
            f32::from(bitmap.data.get(index).copied().unwrap_or(0)) / 255.0
        }
        GlyphFormat::SubpixelRgba => {
            let index = ((y * bitmap.width + x) * 4) as usize;
            let max = bitmap
                .data
                .get(index..index + 3)
                .map(|pixel| pixel[0].max(pixel[1]).max(pixel[2]))
                .unwrap_or(0);
            f32::from(max) / 255.0
        }
        GlyphFormat::ColorRgba => {
            let index = ((y * bitmap.width + x) * 4 + 3) as usize;
            f32::from(bitmap.data.get(index).copied().unwrap_or(0)) / 255.0
        }
    }
}

/// 把字形位图掩码按 `blur` 模糊并染成 `color`（预乘 RGBA8），返回扩展后的图像与左/上偏移。
pub(super) fn blur_glyph_bitmap(
    bitmap: &GlyphBitmap,
    color: Rgba,
    blur: f32,
) -> (GlyphImage, i32, i32) {
    let pad = (blur * 1.5).ceil().max(0.0) as u32;
    let width = bitmap.width + pad * 2;
    let height = bitmap.height + pad * 2;
    let mut mask = vec![0.0_f32; (width * height) as usize];
    for y in 0..bitmap.height {
        for x in 0..bitmap.width {
            mask[((y + pad) * width + (x + pad)) as usize] = glyph_coverage(bitmap, x, y);
        }
    }
    image::blur_mask(&mut mask, width as usize, height as usize, blur);
    let mut pixels = Vec::with_capacity(mask.len() * 4);
    for &coverage in &mask {
        let alpha_f = coverage.clamp(0.0, 1.0) * f32::from(color.a) / 255.0;
        let a = (alpha_f * 255.0).round().clamp(0.0, 255.0) as u8;
        let channel = |value: u8| (f32::from(value) * alpha_f).round().clamp(0.0, 255.0) as u8;
        pixels.extend_from_slice(&[channel(color.r), channel(color.g), channel(color.b), a]);
    }
    (
        GlyphImage {
            width,
            height,
            pixels,
        },
        bitmap.left - pad as i32,
        bitmap.top + pad as i32,
    )
}

pub(super) fn fit_mode(size: &BackgroundSize) -> FitMode {
    match size {
        BackgroundSize::Cover => FitMode::Cover,
        BackgroundSize::Contain => FitMode::Contain,
        BackgroundSize::Auto | BackgroundSize::Explicit { .. } => FitMode::Fill,
    }
}

/// `object-fit` → （`FitMode`，默认 `object-position` 居中）。
pub(super) fn object_fit_mode(
    fit: ObjectFit,
    position: (BackgroundPosition, BackgroundPosition),
) -> (FitMode, (BackgroundPosition, BackgroundPosition)) {
    match fit {
        ObjectFit::Fill => (FitMode::Fill, position),
        ObjectFit::Contain => (FitMode::Contain, position),
        ObjectFit::Cover => (FitMode::Cover, position),
        ObjectFit::None => (FitMode::None, position),
        ObjectFit::ScaleDown => (FitMode::ScaleDown, position),
    }
}

/// 把字形掩码按文字颜色合成为预乘 RGBA8 图像。
pub(super) fn colorize_bitmap(bitmap: &GlyphBitmap, color: Rgba) -> GlyphImage {
    let pixels = match bitmap.format {
        GlyphFormat::ColorRgba => bitmap.data.clone(),
        GlyphFormat::AlphaMask => {
            let mut out = Vec::with_capacity(bitmap.data.len() * 4);
            for &coverage in &bitmap.data {
                let alpha = (coverage as u32 * color.a as u32 + 127) / 255;
                let r = (color.r as u32 * alpha + 127) / 255;
                let g = (color.g as u32 * alpha + 127) / 255;
                let b = (color.b as u32 * alpha + 127) / 255;
                out.extend_from_slice(&[r as u8, g as u8, b as u8, alpha as u8]);
            }
            out
        }
        GlyphFormat::SubpixelRgba => {
            let mut out = Vec::with_capacity(bitmap.data.len());
            for pixel in bitmap.data.as_chunks::<4>().0 {
                let coverage = pixel[0].max(pixel[1]).max(pixel[2]);
                let alpha = (coverage as u32 * color.a as u32 + 127) / 255;
                let r = (color.r as u32 * alpha + 127) / 255;
                let g = (color.g as u32 * alpha + 127) / 255;
                let b = (color.b as u32 * alpha + 127) / 255;
                out.extend_from_slice(&[r as u8, g as u8, b as u8, alpha as u8]);
            }
            out
        }
    };
    GlyphImage {
        width: bitmap.width,
        height: bitmap.height,
        pixels,
    }
}
