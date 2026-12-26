//! 位图资源解码与基础几何工具。
//!
//! - [`decode_bytes`]：PNG / JPEG 解码为直通 RGBA8；
//! - [`render_svg_data`]：用 `resvg` 将 SVG 渲染为预乘 RGBA8；
//! - [`fit_image`]：`cover` / `contain` / 拉伸的适配几何（含源图裁剪区）；
//! - [`resample_premultiplied`]：双线性采样并预乘 alpha；
//! - [`rounded_rect_texture`]：带抗锯齿的圆角矩形贴图。
//!
//! 其他格式（GIF / WebP 等）暂不支持。

use std::io::Cursor;
use std::path::Path;

use crate::services::stylo::{
    BackgroundPosition, BackgroundRepeat, BackgroundRepeatKeyword, BackgroundSize, BorderStyle,
    TextDecorationStyle,
};

use resvg::tiny_skia;
use resvg::usvg;

/// 解码后的图像（直通/非预乘 RGBA8，行优先）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// 从内存字节读取图片像素尺寸（PNG / JPEG / SVG）。
pub fn image_dimensions_bytes(path: &Path, data: &[u8]) -> Option<(u32, u32)> {
    match extension(path)?.as_str() {
        "png" => {
            let decoder = png::Decoder::new(Cursor::new(data));
            let reader = decoder.read_info().ok()?;
            let info = reader.info();
            Some((info.width, info.height))
        }
        "jpg" | "jpeg" => {
            image::ImageReader::with_format(Cursor::new(data), image::ImageFormat::Jpeg)
                .into_dimensions()
                .ok()
        }
        "svg" => svg_dimensions_bytes(data),
        _ => None,
    }
}

/// 资源是否为 SVG。
pub fn path_is_svg(path: &Path) -> bool {
    extension(path).as_deref() == Some("svg")
}

/// 解析 SVG 的固有尺寸（缺失时 usvg 默认 100x100）。
fn svg_dimensions_bytes(data: &[u8]) -> Option<(u32, u32)> {
    let tree = usvg::Tree::from_data(data, &usvg::Options::default()).ok()?;
    let size = tree.size();
    let width = size.width();
    let height = size.height();
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    Some((
        width.round().max(1.0) as u32,
        height.round().max(1.0) as u32,
    ))
}

/// 从内存字节解码图片（PNG / JPEG）。
pub fn decode_bytes(path: &Path, data: &[u8]) -> Option<DecodedImage> {
    match extension(path)?.as_str() {
        "png" => decode_png_bytes(data),
        "jpg" | "jpeg" => {
            let image = image::load_from_memory(data).ok()?.to_rgba8();
            Some(DecodedImage {
                width: image.width(),
                height: image.height(),
                pixels: image.into_raw(),
            })
        }
        _ => None,
    }
}

/// 把 SVG 数据渲染为指定尺寸的预乘 RGBA8 贴图（乘入 `opacity`）。
pub fn render_svg_data(data: &[u8], width: u32, height: u32, opacity: f32) -> Option<Vec<u8>> {
    if width == 0 || height == 0 {
        return None;
    }
    let options = usvg::Options::default();
    let tree = match usvg::Tree::from_data(data, &options) {
        Ok(tree) => tree,
        Err(error) => {
            if std::env::var_os("ZEN_SVG_DEBUG").is_some() {
                eprintln!("[svg-debug] usvg parse error: {error}");
            }
            return None;
        }
    };
    let size = tree.size();
    let source_width = size.width();
    let source_height = size.height();
    if source_width <= 0.0 || source_height <= 0.0 {
        return None;
    }
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    let transform = tiny_skia::Transform::from_scale(
        width as f32 / source_width,
        height as f32 / source_height,
    );
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let mut pixels = pixmap.take();
    if opacity < 1.0 {
        let opacity = opacity.clamp(0.0, 1.0);
        for channel in &mut pixels {
            *channel = (f32::from(*channel) * opacity).round() as u8;
        }
    }
    Some(pixels)
}

fn extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase())
}

fn decode_png_bytes(data: &[u8]) -> Option<DecodedImage> {
    let mut decoder = png::Decoder::new(Cursor::new(data));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let buffer_size = reader.output_buffer_size()?;
    let mut buffer = vec![0u8; buffer_size];
    let info = reader.next_frame(&mut buffer).ok()?;
    let pixel_count = info.width as usize * info.height as usize;
    let pixels = match info.color_type {
        png::ColorType::Rgba => {
            // 直接复用解码缓冲区（长度可能含行对齐/填充），避免 to_vec 拷贝。
            buffer.truncate(pixel_count * 4);
            buffer
        }
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity(pixel_count * 4);
            for pixel in buffer[..pixel_count * 3].as_chunks::<3>().0 {
                out.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity(pixel_count * 4);
            for &gray in &buffer[..pixel_count] {
                out.extend_from_slice(&[gray, gray, gray, 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity(pixel_count * 4);
            for pixel in buffer[..pixel_count * 2].as_chunks::<2>().0 {
                out.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]);
            }
            out
        }
        png::ColorType::Indexed => return None,
    };
    Some(DecodedImage {
        width: info.width,
        height: info.height,
        pixels,
    })
}

/// 图片适配方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FitMode {
    /// 拉伸填满盒子。
    Fill,
    /// 等比铺满盒子（居中裁剪）。
    Cover,
    /// 等比完整放入盒子（留空）。
    Contain,
    /// 保持原始尺寸（`object-fit: none`）。
    None,
    /// 原始尺寸过大时同 `Contain`，否则同 `None`（`object-fit: scale-down`）。
    ScaleDown,
}

/// 图片在盒内的绘制几何。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FitResult {
    /// 相对盒子左上角的偏移。
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// 源图裁剪区：`(x, y, width, height)`，单位源图像素。
    pub crop: (f32, f32, f32, f32),
}

/// 计算图片在盒子内的适配几何。
///
/// `position` 为 CSS (x, y)：百分比相对「盒尺寸 − 图尺寸」剩余空间，像素为相对盒左上缘偏移。
pub fn fit_image(
    source_width: f32,
    source_height: f32,
    box_width: f32,
    box_height: f32,
    mode: FitMode,
    position: (BackgroundPosition, BackgroundPosition),
) -> Option<FitResult> {
    if source_width <= 0.0 || source_height <= 0.0 || box_width <= 0.0 || box_height <= 0.0 {
        return None;
    }
    match mode {
        FitMode::Fill => Some(FitResult {
            x: 0.0,
            y: 0.0,
            width: box_width,
            height: box_height,
            crop: (0.0, 0.0, source_width, source_height),
        }),
        FitMode::Cover => {
            let scale = (box_width / source_width).max(box_height / source_height);
            let scaled_width = source_width * scale;
            let scaled_height = source_height * scale;
            let free_x = box_width - scaled_width;
            let free_y = box_height - scaled_height;
            let offset_x = position.0.resolve(free_x);
            let offset_y = position.1.resolve(free_y);
            let crop_width = (box_width / scale).min(source_width);
            let crop_height = (box_height / scale).min(source_height);
            let crop_x = (-offset_x / scale).clamp(0.0, (source_width - crop_width).max(0.0));
            let crop_y = (-offset_y / scale).clamp(0.0, (source_height - crop_height).max(0.0));
            Some(FitResult {
                x: 0.0,
                y: 0.0,
                width: box_width,
                height: box_height,
                crop: (crop_x, crop_y, crop_width, crop_height),
            })
        }
        FitMode::Contain => {
            let scale = (box_width / source_width).min(box_height / source_height);
            let width = source_width * scale;
            let height = source_height * scale;
            let x = position.0.resolve(box_width - width);
            let y = position.1.resolve(box_height - height);
            Some(FitResult {
                x,
                y,
                width,
                height,
                crop: (0.0, 0.0, source_width, source_height),
            })
        }
        FitMode::None => {
            let x = position.0.resolve(box_width - source_width);
            let y = position.1.resolve(box_height - source_height);
            Some(FitResult {
                x,
                y,
                width: source_width,
                height: source_height,
                crop: (0.0, 0.0, source_width, source_height),
            })
        }
        FitMode::ScaleDown => {
            let mode = if source_width <= box_width && source_height <= box_height {
                FitMode::None
            } else {
                FitMode::Contain
            };
            fit_image(
                source_width,
                source_height,
                box_width,
                box_height,
                mode,
                position,
            )
        }
    }
}

/// 背景图瓦片几何（相对盒子左上角的偏移与缩放后的单块尺寸）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackgroundTile {
    /// 第一个瓦片相对盒子左缘的偏移（可为负；百分比相对「盒尺寸 − 瓦片尺寸」）。
    pub x: f32,
    pub y: f32,
    /// 单个瓦片的绘制尺寸（像素）。
    pub width: f32,
    pub height: f32,
}

/// 按 `background-size` / `background-position` / `background-repeat: round`
/// 计算背景图单块瓦片几何。
///
/// `round` 会把瓦片尺寸调整为整数次铺满定位区；`space` 暂按 `repeat` 处理。
pub fn background_tile_geometry(
    source_width: f32,
    source_height: f32,
    box_width: f32,
    box_height: f32,
    size: &BackgroundSize,
    repeat: BackgroundRepeat,
    position: (BackgroundPosition, BackgroundPosition),
) -> Option<BackgroundTile> {
    if source_width <= 0.0
        || source_height <= 0.0
        || box_width <= 0.0
        || box_height <= 0.0
        || !source_width.is_finite()
        || !source_height.is_finite()
    {
        return None;
    }
    let (mut tile_width, mut tile_height) = match size {
        BackgroundSize::Cover => {
            let scale = (box_width / source_width).max(box_height / source_height);
            (source_width * scale, source_height * scale)
        }
        BackgroundSize::Contain => {
            let scale = (box_width / source_width).min(box_height / source_height);
            (source_width * scale, source_height * scale)
        }
        BackgroundSize::Auto => (source_width, source_height),
        BackgroundSize::Explicit { width, height } => {
            let width_px = width.resolve_px(box_width);
            let height_px = height.resolve_px(box_height);
            match (width_px, height_px) {
                (Some(width), Some(height)) => (width, height),
                (Some(width), None) => (width, width * source_height / source_width),
                (None, Some(height)) => (height * source_width / source_height, height),
                (None, None) => (source_width, source_height),
            }
        }
    };
    if repeat.horizontal == BackgroundRepeatKeyword::Round && tile_width > 0.0 {
        let count = (box_width / tile_width).round().max(1.0);
        tile_width = box_width / count;
    }
    if repeat.vertical == BackgroundRepeatKeyword::Round && tile_height > 0.0 {
        let count = (box_height / tile_height).round().max(1.0);
        tile_height = box_height / count;
    }
    if tile_width <= 0.0
        || tile_height <= 0.0
        || !tile_width.is_finite()
        || !tile_height.is_finite()
    {
        return None;
    }
    let x = position.0.resolve(box_width - tile_width);
    let y = position.1.resolve(box_height - tile_height);
    Some(BackgroundTile {
        x,
        y,
        width: tile_width,
        height: tile_height,
    })
}

/// 渐变背景的瓦片几何（渐变无固有尺寸：auto/cover/contain 按定位区尺寸）。
pub fn gradient_tile_geometry(
    box_width: f32,
    box_height: f32,
    size: &BackgroundSize,
    repeat: BackgroundRepeat,
    position: (BackgroundPosition, BackgroundPosition),
) -> Option<BackgroundTile> {
    if box_width <= 0.0 || box_height <= 0.0 {
        return None;
    }
    let (mut tile_width, mut tile_height) = match size {
        BackgroundSize::Auto | BackgroundSize::Cover | BackgroundSize::Contain => {
            (box_width, box_height)
        }
        BackgroundSize::Explicit { width, height } => (
            width.resolve_px(box_width).unwrap_or(box_width),
            height.resolve_px(box_height).unwrap_or(box_height),
        ),
    };
    if repeat.horizontal == BackgroundRepeatKeyword::Round && tile_width > 0.0 {
        let count = (box_width / tile_width).round().max(1.0);
        tile_width = box_width / count;
    }
    if repeat.vertical == BackgroundRepeatKeyword::Round && tile_height > 0.0 {
        let count = (box_height / tile_height).round().max(1.0);
        tile_height = box_height / count;
    }
    if tile_width <= 0.0
        || tile_height <= 0.0
        || !tile_width.is_finite()
        || !tile_height.is_finite()
    {
        return None;
    }
    let x = position.0.resolve(box_width - tile_width);
    let y = position.1.resolve(box_height - tile_height);
    Some(BackgroundTile {
        x,
        y,
        width: tile_width,
        height: tile_height,
    })
}

/// 按 `background-repeat` 将瓦片纹理拼成 `out_w × out_h` 的盒级贴图。
///
/// `offset_x` / `offset_y` 为第一块瓦片相对输出框左上角的偏移；未覆盖像素保持透明。
#[allow(clippy::too_many_arguments)]
pub fn tile_texture(
    tile_pixels: &[u8],
    tile_width: u32,
    tile_height: u32,
    out_width: u32,
    out_height: u32,
    offset_x: f32,
    offset_y: f32,
    repeat: BackgroundRepeat,
) -> Option<Vec<u8>> {
    if tile_width == 0 || tile_height == 0 || out_width == 0 || out_height == 0 {
        return None;
    }
    if tile_pixels.len() < (tile_width as usize * tile_height as usize * 4) {
        return None;
    }
    let origin_x = offset_x.round() as i32;
    let origin_y = offset_y.round() as i32;
    let map_axis =
        |pixel: u32, origin: i32, tile: u32, keyword: BackgroundRepeatKeyword| -> Option<u32> {
            let tile = tile as i32;
            if tile <= 0 {
                return None;
            }
            let local = pixel as i32 - origin;
            match keyword {
                BackgroundRepeatKeyword::NoRepeat => {
                    (local >= 0 && local < tile).then_some(local as u32)
                }
                BackgroundRepeatKeyword::Repeat
                | BackgroundRepeatKeyword::Round
                | BackgroundRepeatKeyword::Space => Some(local.rem_euclid(tile) as u32),
            }
        };
    let tile_stride = tile_width as usize;
    let mut out = vec![0u8; out_width as usize * out_height as usize * 4];
    for y in 0..out_height {
        let Some(source_y) = map_axis(y, origin_y, tile_height, repeat.vertical) else {
            continue;
        };
        for x in 0..out_width {
            let Some(source_x) = map_axis(x, origin_x, tile_width, repeat.horizontal) else {
                continue;
            };
            let src = (source_y as usize * tile_stride + source_x as usize) * 4;
            let dst = (y as usize * out_width as usize + x as usize) * 4;
            out[dst..dst + 4].copy_from_slice(&tile_pixels[src..src + 4]);
        }
    }
    Some(out)
}

/// 把源图裁剪区双线性采样到目标尺寸，并预乘 alpha（`opacity` 乘进 alpha）。
pub fn resample_premultiplied(
    source: &DecodedImage,
    crop: (f32, f32, f32, f32),
    dst_width: u32,
    dst_height: u32,
    opacity: f32,
) -> Vec<u8> {
    resample_premultiplied_pixels(
        source.width,
        source.height,
        &source.pixels,
        crop,
        dst_width,
        dst_height,
        opacity,
    )
}

/// 同 [`resample_premultiplied`]，但直接借用源像素切片，避免调用方为每帧复制整张图。
#[allow(clippy::too_many_arguments)]
pub fn resample_premultiplied_pixels(
    src_width: u32,
    src_height: u32,
    src_pixels: &[u8],
    crop: (f32, f32, f32, f32),
    dst_width: u32,
    dst_height: u32,
    opacity: f32,
) -> Vec<u8> {
    // 尺寸乘法全部 checked：异常大的宽高不会在 debug 下触发溢出 panic。
    let Some(out_len) = (dst_width as usize)
        .checked_mul(dst_height as usize)
        .and_then(|n| n.checked_mul(4))
    else {
        return Vec::new();
    };
    let mut out = vec![0u8; out_len];
    let Some(src_len) = (src_width as usize)
        .checked_mul(src_height as usize)
        .and_then(|n| n.checked_mul(4))
    else {
        return out;
    };
    if dst_width == 0
        || dst_height == 0
        || src_width == 0
        || src_height == 0
        || crop.2 <= 0.0
        || crop.3 <= 0.0
        // 像素缓冲不完整时安全返回零图，避免索引越界。
        || src_pixels.len() < src_len
    {
        return out;
    }
    let opacity = opacity.clamp(0.0, 1.0);
    let max_x = src_width as i32 - 1;
    let max_y = src_height as i32 - 1;
    let fetch = |x: i32, y: i32| -> [f32; 4] {
        let x = x.clamp(0, max_x) as usize;
        let y = y.clamp(0, max_y) as usize;
        let index = (y * src_width as usize + x) * 4;
        [
            f32::from(src_pixels[index]),
            f32::from(src_pixels[index + 1]),
            f32::from(src_pixels[index + 2]),
            f32::from(src_pixels[index + 3]),
        ]
    };
    for dy in 0..dst_height {
        let v = (dy as f32 + 0.5) / dst_height as f32;
        let sy = crop.1 + v * crop.3 - 0.5;
        let y0 = sy.floor() as i32;
        let fy = sy - y0 as f32;
        for dx in 0..dst_width {
            let u = (dx as f32 + 0.5) / dst_width as f32;
            let sx = crop.0 + u * crop.2 - 0.5;
            let x0 = sx.floor() as i32;
            let fx = sx - x0 as f32;
            let p00 = fetch(x0, y0);
            let p10 = fetch(x0 + 1, y0);
            let p01 = fetch(x0, y0 + 1);
            let p11 = fetch(x0 + 1, y0 + 1);
            let mut rgba = [0.0_f32; 4];
            for channel in 0..4 {
                let top = p00[channel] * (1.0 - fx) + p10[channel] * fx;
                let bottom = p01[channel] * (1.0 - fx) + p11[channel] * fx;
                rgba[channel] = (top * (1.0 - fy) + bottom * fy).round().clamp(0.0, 255.0);
            }
            let alpha = rgba[3] * opacity;
            let a = alpha.round().clamp(0.0, 255.0) as u8;
            let premultiply =
                |channel: f32| -> u8 { (channel * alpha / 255.0).round().clamp(0.0, 255.0) as u8 };
            let index = ((dy as usize * dst_width as usize) + dx as usize) * 4;
            out[index] = premultiply(rgba[0]);
            out[index + 1] = premultiply(rgba[1]);
            out[index + 2] = premultiply(rgba[2]);
            out[index + 3] = a;
        }
    }
    out
}

/// 生成预乘 RGBA8 抗锯齿圆角矩形贴图（顺序：左上、右上、右下、左下）。
/// `radii` / `radii_y` 分别为水平、垂直半径。
pub fn rounded_rect_texture(
    width: u32,
    height: u32,
    radii: [f32; 4],
    radii_y: [f32; 4],
    color: [u8; 4],
) -> Vec<u8> {
    let mut out = vec![0u8; width as usize * height as usize * 4];
    if width == 0 || height == 0 {
        return out;
    }
    let w = width as f32;
    let h = height as f32;
    let (radii, radii_y) = normalize_corner_radii(w, h, radii, radii_y);
    let alpha_scale = f32::from(color[3]) / 255.0;
    for py in 0..height {
        for px in 0..width {
            let x = px as f32 + 0.5;
            let y = py as f32 + 0.5;
            let distance = rounded_box_distance(x, y, w, h, radii, radii_y);
            let coverage = (0.5 - distance).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let alpha = coverage * alpha_scale;
            let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            if a == 0 {
                continue;
            }
            let premultiply = |channel: u8| -> u8 {
                (f32::from(channel) * alpha).round().clamp(0.0, 255.0) as u8
            };
            let index = ((py as usize * width as usize) + px as usize) * 4;
            out[index] = premultiply(color[0]);
            out[index + 1] = premultiply(color[1]);
            out[index + 2] = premultiply(color[2]);
            out[index + 3] = a;
        }
    }
    out
}

/// 渐变停止点（颜色为直通 RGBA8，位置 0..1）。
#[derive(Clone, Debug, PartialEq)]
pub struct GradientStop {
    pub color: [u8; 4],
    pub position: f32,
}

/// 解析后的渐变（仅支持 CSS 线性/径向渐变）。
#[derive(Clone, Debug, PartialEq)]
pub enum Gradient {
    Linear {
        angle_deg: f32,
        stops: Vec<GradientStop>,
    },
    Radial {
        /// 圆心（相对盒子宽高的 0..1）。
        center: (f32, f32),
        stops: Vec<GradientStop>,
    },
}

impl Gradient {
    /// 停止点列表。
    pub fn stops(&self) -> &[GradientStop] {
        match self {
            Self::Linear { stops, .. } | Self::Radial { stops, .. } => stops,
        }
    }
}

/// 解析 `background-image` 里的第一个 `linear-gradient(...)` / `radial-gradient(...)`。
pub fn parse_gradient(value: &str) -> Option<Gradient> {
    let value = value.trim();
    let (linear, inner) = match gradient_inner(value, "linear-gradient") {
        Some(inner) => (true, inner),
        None => (false, gradient_inner(value, "radial-gradient")?),
    };
    let parts = split_top_level(inner, ',');
    if parts.is_empty() {
        return None;
    }
    if linear {
        let mut angle_deg = 180.0_f32;
        let mut stop_parts: &[&str] = &parts;
        if let Some(angle) = parse_linear_direction(parts[0]) {
            angle_deg = angle;
            stop_parts = &parts[1..];
        }
        let stops = parse_gradient_stops(stop_parts)?;
        Some(Gradient::Linear { angle_deg, stops })
    } else {
        let mut center = (0.5_f32, 0.5_f32);
        let mut stop_parts: &[&str] = &parts;
        if let Some(parsed) = parse_radial_header(parts[0]) {
            center = parsed;
            stop_parts = &parts[1..];
        }
        let stops = parse_gradient_stops(stop_parts)?;
        Some(Gradient::Radial { center, stops })
    }
}

/// 取出 `<name>(` 与匹配右括号之间的内容。
fn gradient_inner<'a>(value: &'a str, name: &str) -> Option<&'a str> {
    let start = value.find(name)? + name.len();
    let after = value[start..].trim_start().strip_prefix('(')?;
    let mut depth = 1usize;
    for (index, byte) in after.bytes().enumerate() {
        match byte {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&after[..index]);
                }
            }
            _ => {}
        }
    }
    None
}

fn split_top_level(input: &str, delimiter: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (index, ch) in input.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if ch == delimiter && depth == 0 => {
                parts.push(input[start..index].trim());
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(input[start..].trim());
    parts
}

fn split_whitespace_top_level(input: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    for (index, ch) in input.char_indices() {
        match ch {
            '(' => {
                depth += 1;
                if start.is_none() {
                    start = Some(index);
                }
            }
            ')' => depth = depth.saturating_sub(1),
            c if c.is_whitespace() && depth == 0 => {
                if let Some(begin) = start.take() {
                    tokens.push(&input[begin..index]);
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(index);
                }
            }
        }
    }
    if let Some(begin) = start {
        tokens.push(&input[begin..]);
    }
    tokens
}

/// 解析线性渐变的方向部分；不是方向则返回 `None`。
fn parse_linear_direction(part: &str) -> Option<f32> {
    let part = part.trim();
    if let Some(deg) = part.strip_suffix("deg") {
        return deg.trim().parse::<f32>().ok();
    }
    if let Some(turn) = part.strip_suffix("turn") {
        return turn.trim().parse::<f32>().ok().map(|value| value * 360.0);
    }
    if let Some(rad) = part.strip_suffix("rad") {
        return rad.trim().parse::<f32>().ok().map(f32::to_degrees);
    }
    let rest = part.strip_prefix("to ")?;
    let mut tokens: Vec<&str> = rest.split_whitespace().collect();
    tokens.sort_unstable();
    match tokens.as_slice() {
        ["top"] => Some(0.0),
        ["right"] => Some(90.0),
        ["bottom"] => Some(180.0),
        ["left"] => Some(270.0),
        ["right", "top"] => Some(45.0),
        ["bottom", "right"] => Some(135.0),
        ["bottom", "left"] => Some(225.0),
        ["left", "top"] => Some(315.0),
        _ => None,
    }
}

/// 解析径向渐变的头部（形状/圆心）；若首段是颜色停靠点则返回 `None`。
fn parse_radial_header(part: &str) -> Option<(f32, f32)> {
    let part = part.trim();
    if let Some(index) = part.find(" at ") {
        return parse_radial_center(&part[index + 4..]);
    }
    if let Some(rest) = part.strip_prefix("at ") {
        return parse_radial_center(rest);
    }
    let shape_keyword = part.split_whitespace().next().unwrap_or("");
    match shape_keyword {
        "circle" | "ellipse" | "closest-side" | "closest-corner" | "farthest-side"
        | "farthest-corner" => Some((0.5, 0.5)),
        _ => None,
    }
}

fn parse_radial_center(text: &str) -> Option<(f32, f32)> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let x = parse_position_token(tokens.first()?)?;
    let y = match tokens.get(1) {
        Some(token) => parse_position_token(token)?,
        None => 0.5,
    };
    Some((x, y))
}

fn parse_position_token(token: &str) -> Option<f32> {
    match token.trim() {
        "center" => Some(0.5),
        "left" | "top" => Some(0.0),
        "right" | "bottom" => Some(1.0),
        other => {
            let percent = other.strip_suffix('%')?;
            percent
                .trim()
                .parse::<f32>()
                .ok()
                .map(|value| value / 100.0)
        }
    }
}

fn parse_gradient_stops(parts: &[&str]) -> Option<Vec<GradientStop>> {
    let mut raw: Vec<([u8; 4], Option<f32>)> = Vec::new();
    for part in parts {
        let tokens = split_whitespace_top_level(part.trim());
        let Some(color_token) = tokens.first() else {
            continue;
        };
        let color = crate::services::stylo::parse_color(color_token)?;
        let color = [color.r, color.g, color.b, color.a];
        let position = tokens.get(1).and_then(|token| parse_stop_position(token));
        raw.push((color, position));
    }
    if raw.is_empty() {
        return None;
    }
    if raw.len() == 1 {
        let color = raw[0].0;
        return Some(vec![
            GradientStop {
                color,
                position: 0.0,
            },
            GradientStop {
                color,
                position: 1.0,
            },
        ]);
    }
    let count = raw.len();
    let mut positions: Vec<f32> = raw
        .iter()
        .map(|(_, position)| position.unwrap_or(f32::NAN))
        .collect();
    if positions[0].is_nan() {
        positions[0] = 0.0;
    }
    if positions[count - 1].is_nan() {
        positions[count - 1] = 1.0;
    }
    let mut index = 0usize;
    while index < count {
        if !positions[index].is_nan() {
            index += 1;
            continue;
        }
        let start = index - 1;
        let mut end = index;
        while end < count && positions[end].is_nan() {
            end += 1;
        }
        let steps = (end - start) as f32;
        for offset in 1..(end - start) {
            positions[start + offset] =
                positions[start] + (positions[end] - positions[start]) * offset as f32 / steps;
        }
        index = end;
    }
    for index in 1..count {
        if positions[index] < positions[index - 1] {
            positions[index] = positions[index - 1];
        }
    }
    Some(
        raw.into_iter()
            .zip(positions)
            .map(|((color, _), position)| GradientStop {
                color,
                position: position.clamp(0.0, 1.0),
            })
            .collect(),
    )
}

fn parse_stop_position(token: &str) -> Option<f32> {
    let percent = token.trim().strip_suffix('%')?;
    percent
        .trim()
        .parse::<f32>()
        .ok()
        .map(|value| value / 100.0)
}

/// 按显式 `background-size` / `background-position` / `background-repeat` 生成
/// 渐变的盒级贴图（预乘 RGBA8，乘入 `opacity`，按盒子圆角裁剪）。
///
/// 每个输出像素先按瓦片几何映射到瓦片局部坐标（平铺轴回绕；`no-repeat` 轴
/// 超出范围保持透明），再在 `tile.width × tile.height` 的渐变坐标系中求色。
#[allow(clippy::too_many_arguments)]
pub fn tiled_gradient_texture(
    width: u32,
    height: u32,
    radii: [f32; 4],
    radii_y: [f32; 4],
    tile: BackgroundTile,
    repeat: BackgroundRepeat,
    gradient: &Gradient,
    opacity: f32,
) -> Vec<u8> {
    let mut out = vec![0u8; width as usize * height as usize * 4];
    if width == 0 || height == 0 || tile.width <= 0.0 || tile.height <= 0.0 {
        return out;
    }
    let stops = gradient.stops();
    if stops.is_empty() {
        return out;
    }
    let premultiplied: Vec<[f32; 4]> = stops
        .iter()
        .map(|stop| {
            let alpha = f32::from(stop.color[3]) / 255.0;
            [
                f32::from(stop.color[0]) / 255.0 * alpha,
                f32::from(stop.color[1]) / 255.0 * alpha,
                f32::from(stop.color[2]) / 255.0 * alpha,
                alpha,
            ]
        })
        .collect();
    let w = width as f32;
    let h = height as f32;
    let (radii, radii_y) = normalize_corner_radii(w, h, radii, radii_y);
    let opacity = opacity.clamp(0.0, 1.0);
    let map_axis = |position: f32, origin: f32, extent: f32, keyword| -> Option<f32> {
        if extent <= 0.0 || !extent.is_finite() {
            return None;
        }
        let local = position - origin;
        match keyword {
            BackgroundRepeatKeyword::NoRepeat => (local >= 0.0 && local < extent).then_some(local),
            BackgroundRepeatKeyword::Repeat
            | BackgroundRepeatKeyword::Round
            | BackgroundRepeatKeyword::Space => Some(local.rem_euclid(extent)),
        }
    };
    for py in 0..height {
        for px in 0..width {
            let x = px as f32 + 0.5;
            let y = py as f32 + 0.5;
            let distance = rounded_box_distance(x, y, w, h, radii, radii_y);
            let coverage = (0.5 - distance).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let Some(local_x) = map_axis(x, tile.x, tile.width, repeat.horizontal) else {
                continue;
            };
            let Some(local_y) = map_axis(y, tile.y, tile.height, repeat.vertical) else {
                continue;
            };
            let t = gradient_parameter(gradient, local_x, local_y, tile.width, tile.height);
            let color = sample_gradient_stops(stops, &premultiplied, t);
            let scale = coverage * opacity;
            let index = ((py as usize * width as usize) + px as usize) * 4;
            out[index] = (color[0] * scale * 255.0).round().clamp(0.0, 255.0) as u8;
            out[index + 1] = (color[1] * scale * 255.0).round().clamp(0.0, 255.0) as u8;
            out[index + 2] = (color[2] * scale * 255.0).round().clamp(0.0, 255.0) as u8;
            out[index + 3] = (color[3] * scale * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// 生成带圆角裁剪的渐变贴图（预乘 RGBA8，乘入 `opacity`）。
pub fn gradient_texture(
    width: u32,
    height: u32,
    radii: [f32; 4],
    radii_y: [f32; 4],
    gradient: &Gradient,
    opacity: f32,
) -> Vec<u8> {
    let mut out = vec![0u8; width as usize * height as usize * 4];
    if width == 0 || height == 0 {
        return out;
    }
    let stops = gradient.stops();
    if stops.is_empty() {
        return out;
    }
    let premultiplied: Vec<[f32; 4]> = stops
        .iter()
        .map(|stop| {
            let alpha = f32::from(stop.color[3]) / 255.0;
            [
                f32::from(stop.color[0]) / 255.0 * alpha,
                f32::from(stop.color[1]) / 255.0 * alpha,
                f32::from(stop.color[2]) / 255.0 * alpha,
                alpha,
            ]
        })
        .collect();
    let w = width as f32;
    let h = height as f32;
    let (radii, radii_y) = normalize_corner_radii(w, h, radii, radii_y);
    let opacity = opacity.clamp(0.0, 1.0);
    for py in 0..height {
        for px in 0..width {
            let x = px as f32 + 0.5;
            let y = py as f32 + 0.5;
            let distance = rounded_box_distance(x, y, w, h, radii, radii_y);
            let coverage = (0.5 - distance).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let t = gradient_parameter(gradient, x, y, w, h);
            let color = sample_gradient_stops(stops, &premultiplied, t);
            let scale = coverage * opacity;
            let index = ((py as usize * width as usize) + px as usize) * 4;
            out[index] = (color[0] * scale * 255.0).round().clamp(0.0, 255.0) as u8;
            out[index + 1] = (color[1] * scale * 255.0).round().clamp(0.0, 255.0) as u8;
            out[index + 2] = (color[2] * scale * 255.0).round().clamp(0.0, 255.0) as u8;
            out[index + 3] = (color[3] * scale * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

fn gradient_parameter(gradient: &Gradient, x: f32, y: f32, width: f32, height: f32) -> f32 {
    match gradient {
        Gradient::Linear { angle_deg, .. } => {
            let theta = angle_deg.to_radians();
            let (sin, cos) = theta.sin_cos();
            let dir_x = sin;
            let dir_y = -cos;
            let length = (width * sin.abs() + height * cos.abs()).max(1.0);
            ((x - width / 2.0) * dir_x + (y - height / 2.0) * dir_y) / length + 0.5
        }
        Gradient::Radial { center, .. } => {
            let cx = center.0 * width;
            let cy = center.1 * height;
            let radius = ((cx.max(width - cx)).powi(2) + (cy.max(height - cy)).powi(2))
                .sqrt()
                .max(1.0);
            let dx = x - cx;
            let dy = y - cy;
            (dx * dx + dy * dy).sqrt() / radius
        }
    }
}

fn sample_gradient_stops(stops: &[GradientStop], premultiplied: &[[f32; 4]], t: f32) -> [f32; 4] {
    // 调用方会先检查空 stops，但函数本身也要在 release 下安全。
    if stops.is_empty() || premultiplied.is_empty() {
        return [0.0; 4];
    }
    let t = t.clamp(0.0, 1.0);
    if t <= stops[0].position {
        return premultiplied[0];
    }
    let last = stops.len() - 1;
    if t >= stops[last].position {
        return premultiplied[last];
    }
    for index in 0..last {
        let start = &stops[index];
        let end = &stops[index + 1];
        if t >= start.position && t <= end.position {
            let span = end.position - start.position;
            let local = if span <= f32::EPSILON {
                0.0
            } else {
                (t - start.position) / span
            };
            let a = premultiplied[index];
            let b = premultiplied[index + 1];
            return [
                a[0] + (b[0] - a[0]) * local,
                a[1] + (b[1] - a[1]) * local,
                a[2] + (b[2] - a[2]) * local,
                a[3] + (b[3] - a[3]) * local,
            ];
        }
    }
    premultiplied[last]
}

/// 按 CSS 规则缩放圆角半径：若相邻圆角之和超过对应边长，则按同一比例缩小。
fn normalize_corner_radii(
    width: f32,
    height: f32,
    radii_x: [f32; 4],
    radii_y: [f32; 4],
) -> ([f32; 4], [f32; 4]) {
    let mut rx = radii_x.map(|value| value.max(0.0));
    let mut ry = radii_y.map(|value| value.max(0.0));
    let mut scale = 1.0_f32;
    let width = width.max(0.0);
    let height = height.max(0.0);
    // 上/下边：左上+右上、左下+右下；左/右边：左上+左下、右上+右下。
    for sum in [rx[0] + rx[1], rx[3] + rx[2]] {
        if sum > width && sum > 0.0 {
            scale = scale.min(width / sum);
        }
    }
    for sum in [ry[0] + ry[3], ry[1] + ry[2]] {
        if sum > height && sum > 0.0 {
            scale = scale.min(height / sum);
        }
    }
    if scale < 1.0 {
        for value in &mut rx {
            *value *= scale;
        }
        for value in &mut ry {
            *value *= scale;
        }
    }
    (rx, ry)
}

/// 通用圆角矩形有符号距离（内部为负，外部为正；顺序：左上、右上、右下、左下）。
/// `radii_x` / `radii_y` 分别对应水平、垂直半径；两者相等时退化为圆角。
fn rounded_box_distance(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radii_x: [f32; 4],
    radii_y: [f32; 4],
) -> f32 {
    let mut distance = (-x).max(x - width).max(-y).max(y - height);
    // 四个角：`corner` 枚举左上(0)、右上(1)、右下(2)、左下(3)。
    for corner in 0..4 {
        let rx = radii_x[corner];
        let ry = radii_y[corner];
        if rx <= 0.0 && ry <= 0.0 {
            continue;
        }
        // 将点坐标映射到该角的局部坐标系（原点在盒内角点，向盒内为正）。
        let (local_x, local_y) = match corner {
            0 => (x, y),
            1 => (width - x, y),
            2 => (width - x, height - y),
            _ => (x, height - y),
        };
        if local_x >= rx || local_y >= ry {
            continue;
        }
        // 椭圆边界的近似有符号距离：把椭圆归一化成单位圆后换算回像素。
        let rx = rx.max(0.001);
        let ry = ry.max(0.001);
        let normalized = ((rx - local_x) / rx).powi(2) + ((ry - local_y) / ry).powi(2);
        let ellipse_distance = (normalized.sqrt() - 1.0) * rx.min(ry);
        distance = distance.max(ellipse_distance);
    }
    distance
}

/// 生成带圆角的边框贴图（预乘 RGBA8，乘入 `opacity`）。
///
/// `widths` / `colors` / `styles` 顺序为上、右、下、左；`radii` 顺序为左上、右上、右下、左下。
#[allow(clippy::too_many_arguments)]
pub fn border_texture(
    width: u32,
    height: u32,
    radii: [f32; 4],
    radii_y: [f32; 4],
    widths: [f32; 4],
    colors: [[u8; 4]; 4],
    styles: [BorderStyle; 4],
    opacity: f32,
) -> Vec<u8> {
    let mut out = vec![0u8; width as usize * height as usize * 4];
    if width == 0 || height == 0 {
        return out;
    }
    let w = width as f32;
    let h = height as f32;
    let (radii, radii_y) = normalize_corner_radii(w, h, radii, radii_y);
    let [top, right, bottom, left] = widths.map(|value| value.max(0.0));
    let [top_color, right_color, bottom_color, left_color] = colors;
    let inner_x = left;
    let inner_y = top;
    let inner_width = w - left - right;
    let inner_height = h - top - bottom;
    let inner_radii = [
        (radii[0] - top.max(left)).max(0.0),
        (radii[1] - top.max(right)).max(0.0),
        (radii[2] - bottom.max(right)).max(0.0),
        (radii[3] - bottom.max(left)).max(0.0),
    ];
    let inner_radii_y = [
        (radii_y[0] - top.max(left)).max(0.0),
        (radii_y[1] - top.max(right)).max(0.0),
        (radii_y[2] - bottom.max(right)).max(0.0),
        (radii_y[3] - bottom.max(left)).max(0.0),
    ];
    let opacity = opacity.clamp(0.0, 1.0);
    for py in 0..height {
        for px in 0..width {
            let x = px as f32 + 0.5;
            let y = py as f32 + 0.5;
            let outer = (0.5 - rounded_box_distance(x, y, w, h, radii, radii_y)).clamp(0.0, 1.0);
            if outer <= 0.0 {
                continue;
            }
            let inner = if inner_width > 0.0 && inner_height > 0.0 {
                let distance = rounded_box_distance(
                    x - inner_x,
                    y - inner_y,
                    inner_width,
                    inner_height,
                    inner_radii,
                    inner_radii_y,
                );
                (0.5 - distance).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let coverage = (outer - inner).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            // 按像素所在区域选边（上、右、下、左），再按该边样式求覆盖度与颜色。
            // `depth` 为距该边外缘的距离（0 = 外缘），`along` 为沿边方向坐标。
            let (color, border_style, border_width, along, depth, side) = if x < left {
                (left_color, styles[3], left, y, x, 3)
            } else if x > w - right {
                (right_color, styles[1], right, y, w - x, 1)
            } else if y < top {
                (top_color, styles[0], top, x, y, 0)
            } else {
                (bottom_color, styles[2], bottom, x, h - y, 2)
            };
            let (style_coverage, styled_color) =
                styled_border_pixel(border_style, color, border_width, depth, along, side);
            let coverage = coverage * style_coverage;
            if coverage <= 0.0 {
                continue;
            }
            let color = styled_color;
            let alpha = coverage * (f32::from(color[3]) / 255.0) * opacity;
            if alpha <= 0.0 {
                continue;
            }
            let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            let premultiply = |channel: u8| -> u8 {
                (f32::from(channel) * alpha).round().clamp(0.0, 255.0) as u8
            };
            let index = ((py as usize * width as usize) + px as usize) * 4;
            out[index] = premultiply(color[0]);
            out[index + 1] = premultiply(color[1]);
            out[index + 2] = premultiply(color[2]);
            out[index + 3] = a;
        }
    }
    out
}

/// `border-style` 的虚/点线遮罩：`along` 为沿边方向的像素坐标，返回 `0.0` 或 `1.0`。
fn border_style_mask(style: BorderStyle, border_width: f32, along: f32) -> f32 {
    match style {
        BorderStyle::Dashed => {
            let width = border_width.max(1.0);
            let dash = width * 3.0;
            let period = dash * 2.0;
            if along.rem_euclid(period) < dash {
                1.0
            } else {
                0.0
            }
        }
        BorderStyle::Dotted => {
            let width = border_width.max(1.0);
            let period = width * 2.0;
            if along.rem_euclid(period) < width {
                1.0
            } else {
                0.0
            }
        }
        _ => 1.0,
    }
}

/// 边框色变亮/变暗（`groove` / `ridge` / `inset` / `outset` 的亮暗半边）。
fn border_shade(color: [u8; 4], factor: f32) -> [u8; 4] {
    let shade =
        |channel: u8| -> u8 { (f32::from(channel) * factor).round().clamp(0.0, 255.0) as u8 };
    [shade(color[0]), shade(color[1]), shade(color[2]), color[3]]
}

/// 按边样式计算该像素的覆盖度与颜色（`depth` 距边外缘，`along` 沿边方向）。
fn styled_border_pixel(
    style: BorderStyle,
    color: [u8; 4],
    border_width: f32,
    depth: f32,
    along: f32,
    side: usize,
) -> (f32, [u8; 4]) {
    let width = border_width.max(1.0);
    let half = width * 0.5;
    match style {
        BorderStyle::Dashed | BorderStyle::Dotted => {
            (border_style_mask(style, width, along), color)
        }
        BorderStyle::Double => {
            let third = width / 3.0;
            let on = depth < third || depth >= third * 2.0;
            (if on { 1.0 } else { 0.0 }, color)
        }
        BorderStyle::Groove | BorderStyle::Ridge | BorderStyle::Inset | BorderStyle::Outset => {
            // 默认光从左上来：上/左（side 0/3）为亮侧，下/右为暗侧。
            let top_left = matches!(side, 0 | 3);
            let outer_half = depth < half;
            let light = match style {
                // groove：外半暗、内半亮（上/左）；下/右翻转。
                BorderStyle::Groove => outer_half != top_left,
                // ridge：外半亮、内半暗（上/左）。
                BorderStyle::Ridge => outer_half == top_left,
                // inset：上/左整条暗，下/右整条亮。
                BorderStyle::Inset => !top_left,
                // outset：上/左整条亮，下/右整条暗。
                _ => top_left,
            };
            let shade = if light { 1.25 } else { 0.75 };
            (1.0, border_shade(color, shade))
        }
        _ => (1.0, color),
    }
}

/// 文字装饰线贴图高度（`wavy` 需容纳振幅）。
pub fn text_decoration_height(thickness: f32, style: TextDecorationStyle) -> f32 {
    let thickness = thickness.max(1.0);
    match style {
        TextDecorationStyle::Wavy => (thickness * 3.0).max(2.0),
        _ => thickness,
    }
}

/// 生成文字装饰线贴图（预乘 RGBA8，乘入 `opacity`）。
pub fn text_decoration_texture(
    width: u32,
    height: u32,
    thickness: f32,
    style: TextDecorationStyle,
    color: [u8; 4],
    opacity: f32,
) -> Vec<u8> {
    let mut out = vec![0u8; width as usize * height as usize * 4];
    if width == 0 || height == 0 {
        return out;
    }
    let thickness = thickness.max(1.0);
    let h = height as f32;
    let opacity = opacity.clamp(0.0, 1.0);
    let color_alpha = f32::from(color[3]) / 255.0 * opacity;
    if color_alpha <= 0.0 {
        return out;
    }
    let premultiply = |channel: u8, alpha: f32| -> u8 {
        (f32::from(channel) * alpha).round().clamp(0.0, 255.0) as u8
    };
    for py in 0..height {
        for px in 0..width {
            let x = px as f32 + 0.5;
            let y = py as f32 + 0.5;
            let coverage = match style {
                TextDecorationStyle::Solid => 1.0,
                TextDecorationStyle::Double => {
                    let third = h / 3.0;
                    if y <= third || y >= third * 2.0 {
                        1.0
                    } else {
                        0.0
                    }
                }
                TextDecorationStyle::Dotted => {
                    let period = (thickness * 2.0).max(2.0);
                    let radius = thickness * 0.5;
                    let center_x = (x / period).floor() * period + period * 0.5;
                    let dx = x - center_x;
                    let dy = y - h * 0.5;
                    let distance = (dx * dx + dy * dy).sqrt();
                    (radius + 0.5 - distance).clamp(0.0, 1.0)
                }
                TextDecorationStyle::Dashed => {
                    let dash = thickness * 3.0;
                    let period = dash * 2.0;
                    if x.rem_euclid(period) < dash {
                        1.0
                    } else {
                        0.0
                    }
                }
                TextDecorationStyle::Wavy => {
                    let amplitude = ((h - thickness) * 0.5).max(0.0);
                    let period = (thickness * 4.0).max(2.0);
                    let center_y = h * 0.5 + (std::f32::consts::TAU * x / period).sin() * amplitude;
                    (thickness * 0.5 + 0.5 - (y - center_y).abs()).clamp(0.0, 1.0)
                }
            };
            if coverage <= 0.0 {
                continue;
            }
            let alpha = coverage * color_alpha;
            if alpha <= 0.0 {
                continue;
            }
            let index = ((py as usize * width as usize) + px as usize) * 4;
            out[index] = premultiply(color[0], alpha);
            out[index + 1] = premultiply(color[1], alpha);
            out[index + 2] = premultiply(color[2], alpha);
            out[index + 3] = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// CSS `filter` 中可应用在图像纹理上的颜色变换。
#[derive(Clone, Copy, Debug)]
enum FilterOp {
    Brightness(f32),
    Invert(f32),
    Grayscale(f32),
    Saturate(f32),
    Sepia(f32),
    HueRotate(f32),
    Contrast(f32),
}

/// 解析并应用 CSS `filter` 中的颜色变换到预乘 RGBA8 像素。
///
/// `blur()` / `drop-shadow()` 等空间滤镜暂忽略；其他函数按声明顺序依次作用。
pub fn apply_css_color_filters(pixels: &mut [u8], filter: &str) {
    let operations = parse_filter_operations(filter);
    if operations.is_empty() || pixels.is_empty() {
        return;
    }
    // 单遍：解预乘 → 应用滤镜 → 重新预乘（alpha 不变）。
    #[allow(clippy::manual_checked_ops)]
    // alpha==0 走独立分支（直接取直通通道），除法只发生在 alpha>0。
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        let mut rgb = [0.0_f32; 3];
        if alpha == 0 {
            // 全透明像素：解预乘保持 0，滤镜仍作用到 rgb（语义与旧多遍一致）。
            rgb = [
                f32::from(pixel[0]) / 255.0,
                f32::from(pixel[1]) / 255.0,
                f32::from(pixel[2]) / 255.0,
            ];
        } else {
            for (channel, value) in rgb.iter_mut().zip(&pixel[..3]) {
                let straight = ((u32::from(*value) * 255 + alpha / 2) / alpha).min(255) as u8;
                *channel = f32::from(straight) / 255.0;
            }
        }
        for operation in &operations {
            apply_filter_operation(&mut rgb, *operation);
        }
        for (channel, value) in rgb.iter().zip(pixel[..3].iter_mut()) {
            let straight = (channel.clamp(0.0, 1.0) * 255.0).round() as u8;
            *value = if alpha == 0 {
                // 与旧 premultiply_pixels 一致：alpha=0 时预乘结果归零。
                0
            } else {
                ((u32::from(straight) * alpha + 127) / 255) as u8
            };
        }
    }
}

/// 解析 `filter` 中 `blur(...)` 的模糊半径（像素）；未声明或非法返回 `None`。
pub fn parse_filter_blur(filter: &str) -> Option<f32> {
    let mut blur: Option<f32> = None;
    crate::services::stylo::for_each_css_function(filter, |name, inner| {
        if name != "blur" {
            return;
        }
        if let Some(radius) = parse_filter_length_px(inner) {
            blur = Some(radius.max(0.0));
        }
    });
    blur.filter(|radius| *radius > 0.5)
}

/// 解析 filter 函数里的长度参数（`px` / 裸数字 / `%` 按 0 处理）。
fn parse_filter_length_px(text: &str) -> Option<f32> {
    let text = text.trim();
    if let Some(px) = text.strip_suffix("px") {
        return px.trim().parse::<f32>().ok();
    }
    text.parse::<f32>().ok()
}

/// 模糊贴图外扩的 padding（像素）。
pub fn blur_padding(blur: f32) -> u32 {
    (blur * 1.5).ceil().max(0.0) as u32
}

/// 对预乘 RGBA8 图像做高斯近似模糊（3 次盒模糊），四边补 `pad` 像素透明区。
/// `blur <= 0.5` 时返回原图拷贝。
pub fn blur_premultiplied(
    pixels: &[u8],
    width: u32,
    height: u32,
    blur: f32,
) -> Option<(Vec<u8>, u32, u32)> {
    if width == 0 || height == 0 {
        return None;
    }
    if pixels.len() < width as usize * height as usize * 4 {
        return None;
    }
    let pad = blur_padding(blur);
    let out_width = width + pad * 2;
    let out_height = height + pad * 2;
    if blur <= 0.5 {
        return Some((pixels.to_vec(), width, height));
    }
    let out_w = out_width as usize;
    let out_h = out_height as usize;
    let pad_usize = pad as usize;
    let mut out = vec![0u8; out_w * out_h * 4];
    let mut channels = [
        vec![0.0_f32; out_w * out_h],
        vec![0.0_f32; out_w * out_h],
        vec![0.0_f32; out_w * out_h],
        vec![0.0_f32; out_w * out_h],
    ];
    for y in 0..height as usize {
        for x in 0..width as usize {
            let src = (y * width as usize + x) * 4;
            let dst = (y + pad_usize) * out_w + (x + pad_usize);
            for (channel, values) in channels.iter_mut().enumerate() {
                values[dst] = f32::from(pixels[src + channel]) / 255.0;
            }
        }
    }
    for values in &mut channels {
        blur_mask(values, out_w, out_h, blur);
    }
    for (index, pixel) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        pixel[0] = (channels[0][index].clamp(0.0, 1.0) * 255.0).round() as u8;
        pixel[1] = (channels[1][index].clamp(0.0, 1.0) * 255.0).round() as u8;
        pixel[2] = (channels[2][index].clamp(0.0, 1.0) * 255.0).round() as u8;
        pixel[3] = (channels[3][index].clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    Some((out, out_width, out_height))
}

/// 对直通（非预乘）RGBA 颜色应用 CSS `filter` 中的颜色类变换，alpha 不变。
pub fn apply_css_color_filters_to_color(color: [u8; 4], filter: &str) -> [u8; 4] {
    let operations = parse_filter_operations(filter);
    if operations.is_empty() {
        return color;
    }
    let mut rgb = [
        f32::from(color[0]) / 255.0,
        f32::from(color[1]) / 255.0,
        f32::from(color[2]) / 255.0,
    ];
    for operation in &operations {
        apply_filter_operation(&mut rgb, *operation);
    }
    [
        (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        color[3],
    ]
}

fn parse_filter_operations(filter: &str) -> Vec<FilterOp> {
    let mut operations = Vec::new();
    let bytes = filter.as_bytes();
    let mut index = 0usize;
    while index < filter.len() {
        let Some(relative_open) = filter[index..].find('(') else {
            break;
        };
        let open = index + relative_open;
        let mut name_start = open;
        while name_start > index
            && (bytes[name_start - 1].is_ascii_alphanumeric() || bytes[name_start - 1] == b'-')
        {
            name_start -= 1;
        }
        let name = &filter[name_start..open];
        let start = open + 1;
        let mut depth = 1usize;
        let mut cursor = start;
        while cursor < filter.len() && depth > 0 {
            match bytes[cursor] {
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            cursor += 1;
        }
        let closed = depth == 0;
        let inner = &filter[start..if closed { cursor - 1 } else { filter.len() }];
        match name {
            "brightness" => {
                if let Some(value) = parse_filter_number(inner) {
                    operations.push(FilterOp::Brightness(value.max(0.0)));
                }
            }
            "invert" => {
                if let Some(value) = parse_filter_number(inner) {
                    operations.push(FilterOp::Invert(value.clamp(0.0, 1.0)));
                }
            }
            "grayscale" => {
                if let Some(value) = parse_filter_number(inner) {
                    operations.push(FilterOp::Grayscale(value.clamp(0.0, 1.0)));
                }
            }
            "saturate" => {
                if let Some(value) = parse_filter_number(inner) {
                    operations.push(FilterOp::Saturate(value.max(0.0)));
                }
            }
            "sepia" => {
                if let Some(value) = parse_filter_number(inner) {
                    operations.push(FilterOp::Sepia(value.clamp(0.0, 1.0)));
                }
            }
            "contrast" => {
                if let Some(value) = parse_filter_number(inner) {
                    operations.push(FilterOp::Contrast(value.max(0.0)));
                }
            }
            "hue-rotate" => {
                if let Some(value) = parse_filter_angle(inner) {
                    operations.push(FilterOp::HueRotate(value));
                }
            }
            // blur / drop-shadow / opacity 等暂不支持。
            _ => {}
        }
        index = if closed { cursor } else { filter.len() };
    }
    operations
}

fn parse_filter_number(text: &str) -> Option<f32> {
    let text = text.trim();
    if let Some(percent) = text.strip_suffix('%') {
        return percent
            .trim()
            .parse::<f32>()
            .ok()
            .map(|value| value / 100.0);
    }
    text.parse::<f32>().ok()
}

fn parse_filter_angle(text: &str) -> Option<f32> {
    let text = text.trim();
    if let Some(deg) = text.strip_suffix("deg") {
        return deg.trim().parse::<f32>().ok().map(f32::to_radians);
    }
    if let Some(rad) = text.strip_suffix("rad") {
        return rad.trim().parse::<f32>().ok();
    }
    if let Some(turn) = text.strip_suffix("turn") {
        return turn
            .trim()
            .parse::<f32>()
            .ok()
            .map(|value| value * std::f32::consts::TAU);
    }
    text.parse::<f32>().ok().map(f32::to_degrees)
}

fn apply_filter_operation(rgb: &mut [f32; 3], operation: FilterOp) {
    let [r, g, b] = *rgb;
    match operation {
        FilterOp::Brightness(factor) => {
            rgb[0] = r * factor;
            rgb[1] = g * factor;
            rgb[2] = b * factor;
        }
        FilterOp::Invert(amount) => {
            rgb[0] = r * (1.0 - amount) + (1.0 - r) * amount;
            rgb[1] = g * (1.0 - amount) + (1.0 - g) * amount;
            rgb[2] = b * (1.0 - amount) + (1.0 - b) * amount;
        }
        FilterOp::Contrast(factor) => {
            rgb[0] = (r - 0.5) * factor + 0.5;
            rgb[1] = (g - 0.5) * factor + 0.5;
            rgb[2] = (b - 0.5) * factor + 0.5;
        }
        FilterOp::Grayscale(amount) => {
            let luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            rgb[0] = r * (1.0 - amount) + luminance * amount;
            rgb[1] = g * (1.0 - amount) + luminance * amount;
            rgb[2] = b * (1.0 - amount) + luminance * amount;
        }
        FilterOp::Saturate(amount) => {
            let (lr, lg, lb) = (0.213, 0.715, 0.072);
            rgb[0] =
                (lr + amount * (1.0 - lr)) * r + lg * (1.0 - amount) * g + lb * (1.0 - amount) * b;
            rgb[1] =
                lr * (1.0 - amount) * r + (lg + amount * (1.0 - lg)) * g + lb * (1.0 - amount) * b;
            rgb[2] =
                lr * (1.0 - amount) * r + lg * (1.0 - amount) * g + (lb + amount * (1.0 - lb)) * b;
        }
        FilterOp::Sepia(amount) => {
            let sepia_r = 0.393 * r + 0.769 * g + 0.189 * b;
            let sepia_g = 0.349 * r + 0.686 * g + 0.168 * b;
            let sepia_b = 0.272 * r + 0.534 * g + 0.131 * b;
            rgb[0] = r * (1.0 - amount) + sepia_r * amount;
            rgb[1] = g * (1.0 - amount) + sepia_g * amount;
            rgb[2] = b * (1.0 - amount) + sepia_b * amount;
        }
        FilterOp::HueRotate(radians) => {
            let cos = radians.cos();
            let sin = radians.sin();
            rgb[0] = (0.213 + cos * 0.787 - sin * 0.213) * r
                + (0.715 - cos * 0.715 - sin * 0.715) * g
                + (0.072 - cos * 0.072 + sin * 0.928) * b;
            rgb[1] = (0.213 - cos * 0.213 + sin * 0.143) * r
                + (0.715 + cos * 0.285 + sin * 0.140) * g
                + (0.072 - cos * 0.072 - sin * 0.283) * b;
            rgb[2] = (0.213 - cos * 0.213 - sin * 0.787) * r
                + (0.715 - cos * 0.715 + sin * 0.715) * g
                + (0.072 + cos * 0.928 + sin * 0.072) * b;
        }
    }
}

// 仅供测试里对照旧三遍算法；生产路径已合并为单遍。
#[cfg(test)]
fn unpremultiply_pixels(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if alpha == 0 {
            continue;
        }
        for channel in &mut pixel[..3] {
            *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
        }
    }
}

#[cfg(test)]
fn premultiply_pixels(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        for channel in &mut pixel[..3] {
            *channel = ((u32::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
}

/// `filter: drop-shadow(...)` 的单个阴影参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropShadow {
    pub offset_x: f32,
    pub offset_y: f32,
    pub blur: f32,
    pub color: [u8; 4],
}

/// 解析 `filter` 中所有 `drop-shadow(...)`；颜色缺省为不透明黑。
pub fn parse_drop_shadows(filter: &str) -> Vec<DropShadow> {
    let mut out = Vec::new();
    crate::services::stylo::for_each_css_function(filter, |name, inner| {
        if name != "drop-shadow" {
            return;
        }
        if let Some(shadow) = parse_drop_shadow(inner) {
            out.push(shadow);
        }
    });
    out
}

fn parse_drop_shadow(inner: &str) -> Option<DropShadow> {
    let mut color: Option<[u8; 4]> = None;
    let mut lengths: Vec<f32> = Vec::new();
    for token in crate::services::stylo::split_whitespace_ignoring_parens(inner) {
        if let Some(rgba) = crate::services::stylo::parse_color(token) {
            color = Some([rgba.r, rgba.g, rgba.b, rgba.a]);
            continue;
        }
        let text = token.trim();
        let number = text.strip_suffix("px").unwrap_or(text).trim();
        lengths.push(number.parse::<f32>().ok()?);
    }
    if lengths.len() < 2 {
        return None;
    }
    Some(DropShadow {
        offset_x: lengths[0],
        offset_y: lengths[1],
        blur: lengths.get(2).copied().unwrap_or(0.0).max(0.0),
        color: color.unwrap_or([0, 0, 0, 255]),
    })
}

/// `drop-shadow` 贴图几何：`(origin_x, origin_y, tex_w, tex_h)`，
/// origin 为贴图左上角相对源图左上角的偏移。
pub fn drop_shadow_geometry(
    image_width: u32,
    image_height: u32,
    offset_x: f32,
    offset_y: f32,
    blur: f32,
) -> Option<(i32, i32, u32, u32)> {
    if image_width == 0 || image_height == 0 {
        return None;
    }
    let pad = (blur * 1.5).ceil().max(0.0) as i32;
    let left = offset_x.floor() as i32 - pad;
    let top = offset_y.floor() as i32 - pad;
    let right = (offset_x + image_width as f32).ceil() as i32 + pad;
    let bottom = (offset_y + image_height as f32).ceil() as i32 + pad;
    Some((
        left,
        top,
        (right - left).max(1) as u32,
        (bottom - top).max(1) as u32,
    ))
}

/// 把预乘 RGBA8 图像的 alpha 轮廓按 `offset` 位移、`blur` 模糊并染成 `color`（预乘 RGBA8）。
#[allow(clippy::too_many_arguments)]
pub fn drop_shadow_texture(
    pixels: &[u8],
    image_width: u32,
    image_height: u32,
    offset_x: f32,
    offset_y: f32,
    blur: f32,
    color: [u8; 4],
    opacity: f32,
) -> Option<Vec<u8>> {
    let (origin_x, origin_y, tex_w, tex_h) =
        drop_shadow_geometry(image_width, image_height, offset_x, offset_y, blur)?;
    if color[3] == 0 || opacity <= 0.0 {
        return None;
    }
    let tex_w_usize = tex_w as usize;
    let tex_h_usize = tex_h as usize;
    let mut mask = vec![0.0_f32; tex_w_usize * tex_h_usize];
    let shift_x = offset_x.round() as i32 - origin_x;
    let shift_y = offset_y.round() as i32 - origin_y;
    for y in 0..image_height as i32 {
        let ty = y + shift_y;
        if ty < 0 || ty >= tex_h as i32 {
            continue;
        }
        for x in 0..image_width as i32 {
            let tx = x + shift_x;
            if tx < 0 || tx >= tex_w as i32 {
                continue;
            }
            let index = ((y as u32 * image_width + x as u32) * 4 + 3) as usize;
            let alpha = pixels.get(index).copied().unwrap_or(0);
            mask[ty as usize * tex_w_usize + tx as usize] = f32::from(alpha) / 255.0;
        }
    }
    blur_mask(&mut mask, tex_w_usize, tex_h_usize, blur);
    let color_alpha = f32::from(color[3]) / 255.0 * opacity.clamp(0.0, 1.0);
    let mut out = vec![0u8; tex_w_usize * tex_h_usize * 4];
    for (index, &coverage) in mask.iter().enumerate() {
        let alpha = coverage * color_alpha;
        if alpha <= 0.0 {
            continue;
        }
        let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        let premultiply =
            |channel: u8| -> u8 { (f32::from(channel) * alpha).round().clamp(0.0, 255.0) as u8 };
        let offset = index * 4;
        out[offset] = premultiply(color[0]);
        out[offset + 1] = premultiply(color[1]);
        out[offset + 2] = premultiply(color[2]);
        out[offset + 3] = a;
    }
    Some(out)
}

/// 外阴影贴图几何：`(origin_x, origin_y, texture_width, texture_height)`，
/// origin 为贴图左上角相对元素边框盒左上角的偏移。
pub fn shadow_geometry(
    width: f32,
    height: f32,
    offset_x: f32,
    offset_y: f32,
    blur: f32,
    spread: f32,
) -> Option<(i32, i32, u32, u32)> {
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let shadow_width = width + spread * 2.0;
    let shadow_height = height + spread * 2.0;
    if shadow_width <= 0.0 || shadow_height <= 0.0 {
        return None;
    }
    let left = offset_x - spread;
    let top = offset_y - spread;
    let pad = (blur * 1.5).ceil().max(0.0);
    let origin_x = (left - pad).floor() as i32;
    let origin_y = (top - pad).floor() as i32;
    let right = (left + shadow_width + pad).ceil() as i32;
    let bottom = (top + shadow_height + pad).ceil() as i32;
    let texture_width = (right - origin_x).max(1) as u32;
    let texture_height = (bottom - origin_y).max(1) as u32;
    Some((origin_x, origin_y, texture_width, texture_height))
}

/// 生成外阴影贴图（预乘 RGBA8，乘入 `opacity`）。
/// `blur` 用 3 次可分离盒模糊近似。
#[allow(clippy::too_many_arguments)]
pub fn shadow_texture(
    width: f32,
    height: f32,
    radii: [f32; 4],
    radii_y: [f32; 4],
    offset_x: f32,
    offset_y: f32,
    blur: f32,
    spread: f32,
    color: [u8; 4],
    opacity: f32,
) -> Option<(i32, i32, u32, u32, Vec<u8>)> {
    let (origin_x, origin_y, tex_w, tex_h) =
        shadow_geometry(width, height, offset_x, offset_y, blur, spread)?;
    if color[3] == 0 || opacity <= 0.0 {
        return None;
    }
    let shadow_width = width + spread * 2.0;
    let shadow_height = height + spread * 2.0;
    let shadow_radii_x = radii.map(|value| (value + spread).max(0.0));
    let shadow_radii_y = radii_y.map(|value| (value + spread).max(0.0));
    let (shadow_radii_x, shadow_radii_y) =
        normalize_corner_radii(shadow_width, shadow_height, shadow_radii_x, shadow_radii_y);
    // CSS 规范：外层 box-shadow 只在边框盒外绘制（内部镂空）。
    let (element_radii_x, element_radii_y) = normalize_corner_radii(width, height, radii, radii_y);
    let left = offset_x - spread;
    let top = offset_y - spread;
    let tex_w_usize = tex_w as usize;
    let tex_h_usize = tex_h as usize;
    let mut mask = vec![0.0_f32; tex_w_usize * tex_h_usize];
    for py in 0..tex_h_usize {
        let global_y = origin_y as f32 + py as f32 + 0.5;
        for px in 0..tex_w_usize {
            let global_x = origin_x as f32 + px as f32 + 0.5;
            let distance = rounded_box_distance(
                global_x - left,
                global_y - top,
                shadow_width,
                shadow_height,
                shadow_radii_x,
                shadow_radii_y,
            );
            let coverage = (0.5 - distance).clamp(0.0, 1.0);
            mask[py * tex_w_usize + px] = coverage;
        }
    }
    if blur > 0.5 {
        blur_mask(&mut mask, tex_w_usize, tex_h_usize, blur);
    }
    let color_alpha = f32::from(color[3]) / 255.0 * opacity.clamp(0.0, 1.0);
    let mut pixels = vec![0u8; tex_w_usize * tex_h_usize * 4];
    for (index, &masked) in mask.iter().enumerate() {
        let local_x = (index % tex_w_usize) as f32 + 0.5;
        let local_y = (index / tex_w_usize) as f32 + 0.5;
        let global_x = origin_x as f32 + local_x;
        let global_y = origin_y as f32 + local_y;
        let inside_element = rounded_box_distance(
            global_x,
            global_y,
            width,
            height,
            element_radii_x,
            element_radii_y,
        ) <= 0.0;
        let coverage = if inside_element { 0.0 } else { masked };
        let alpha = coverage * color_alpha;
        if alpha <= 0.0 {
            continue;
        }
        let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        let premultiply =
            |channel: u8| -> u8 { (f32::from(channel) * alpha).round().clamp(0.0, 255.0) as u8 };
        let offset = index * 4;
        pixels[offset] = premultiply(color[0]);
        pixels[offset + 1] = premultiply(color[1]);
        pixels[offset + 2] = premultiply(color[2]);
        pixels[offset + 3] = a;
    }
    Some((origin_x, origin_y, tex_w, tex_h, pixels))
}

/// 生成内阴影贴图（贴图尺寸 = 元素盒尺寸，预乘 RGBA8）。
/// 阴影为元素圆角盒内、内矩形（收缩 `spread` 再偏移）之外的区域；`blur` 后按圆角裁剪。
#[allow(clippy::too_many_arguments)]
pub fn inset_shadow_texture(
    width: f32,
    height: f32,
    radii: [f32; 4],
    radii_y: [f32; 4],
    offset_x: f32,
    offset_y: f32,
    blur: f32,
    spread: f32,
    color: [u8; 4],
    opacity: f32,
) -> Option<Vec<u8>> {
    if width <= 0.0 || height <= 0.0 || color[3] == 0 || opacity <= 0.0 {
        return None;
    }
    let tex_w = width.round().max(1.0) as usize;
    let tex_h = height.round().max(1.0) as usize;
    let (radii, radii_y) = normalize_corner_radii(width, height, radii, radii_y);
    let inner_left = spread + offset_x;
    let inner_top = spread + offset_y;
    let inner_width = width - spread * 2.0;
    let inner_height = height - spread * 2.0;
    let inner_radii = radii.map(|value| (value - spread).max(0.0));
    let inner_radii_y = radii_y.map(|value| (value - spread).max(0.0));
    let mut mask = vec![0.0_f32; tex_w * tex_h];
    for py in 0..tex_h {
        let y = py as f32 + 0.5;
        for px in 0..tex_w {
            let x = px as f32 + 0.5;
            // 内矩形外（distance > 0）为阴影；内矩形为空时整块都在阴影里。
            let distance = if inner_width > 0.0 && inner_height > 0.0 {
                rounded_box_distance(
                    x - inner_left,
                    y - inner_top,
                    inner_width,
                    inner_height,
                    inner_radii,
                    inner_radii_y,
                )
            } else {
                0.5
            };
            mask[py * tex_w + px] = (0.5 + distance).clamp(0.0, 1.0);
        }
    }
    blur_mask(&mut mask, tex_w, tex_h, blur);
    let color_alpha = f32::from(color[3]) / 255.0 * opacity.clamp(0.0, 1.0);
    let mut pixels = vec![0u8; tex_w * tex_h * 4];
    for py in 0..tex_h {
        let y = py as f32 + 0.5;
        for px in 0..tex_w {
            let x = px as f32 + 0.5;
            // 裁剪到元素圆角盒内。
            let outer =
                (0.5 - rounded_box_distance(x, y, width, height, radii, radii_y)).clamp(0.0, 1.0);
            let coverage = mask[py * tex_w + px] * outer;
            let alpha = coverage * color_alpha;
            if alpha <= 0.0 {
                continue;
            }
            let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            let premultiply = |channel: u8| -> u8 {
                (f32::from(channel) * alpha).round().clamp(0.0, 255.0) as u8
            };
            let offset = (py * tex_w + px) * 4;
            pixels[offset] = premultiply(color[0]);
            pixels[offset + 1] = premultiply(color[1]);
            pixels[offset + 2] = premultiply(color[2]);
            pixels[offset + 3] = a;
        }
    }
    Some(pixels)
}

/// 对浮点掩码做 3 次可分离盒模糊近似高斯（`blur` 为 CSS 模糊半径）。
pub fn blur_mask(mask: &mut [f32], width: usize, height: usize, blur: f32) {
    if blur <= 0.5 || width == 0 || height == 0 {
        return;
    }
    let radius = ((blur * 0.5).round() as usize).max(1);
    for _ in 0..3 {
        box_blur_horizontal(mask, width, height, radius);
        box_blur_vertical(mask, width, height, radius);
    }
}

fn box_blur_horizontal(mask: &mut [f32], width: usize, height: usize, radius: usize) {
    if width == 0 || height == 0 || radius == 0 {
        return;
    }
    let mut line = vec![0.0_f32; width];
    let mut output = vec![0.0_f32; width];
    for y in 0..height {
        let row = &mut mask[y * width..(y + 1) * width];
        line.copy_from_slice(row);
        box_blur_line(&line, &mut output, radius);
        row.copy_from_slice(&output);
    }
}

fn box_blur_vertical(mask: &mut [f32], width: usize, height: usize, radius: usize) {
    if width == 0 || height == 0 || radius == 0 {
        return;
    }
    let mut line = vec![0.0_f32; height];
    let mut output = vec![0.0_f32; height];
    for x in 0..width {
        for y in 0..height {
            line[y] = mask[y * width + x];
        }
        box_blur_line(&line, &mut output, radius);
        for y in 0..height {
            mask[y * width + x] = output[y];
        }
    }
}

/// 一维滑动窗口盒模糊（超出边界按 0 处理）。
fn box_blur_line(input: &[f32], output: &mut [f32], radius: usize) {
    let count = input.len();
    if count == 0 || radius == 0 {
        output.copy_from_slice(input);
        return;
    }
    let window = radius as f32 * 2.0 + 1.0;
    let mut sum = 0.0_f32;
    for &value in input.iter().take(radius.min(count - 1) + 1) {
        sum += value;
    }
    for x in 0..count {
        output[x] = sum / window;
        if x >= radius {
            sum -= input[x - radius];
        }
        let add_index = x + radius + 1;
        if add_index < count {
            sum += input[add_index];
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::panic)]
    #![allow(clippy::erasing_op)]
    use super::*;

    fn centered_position() -> (BackgroundPosition, BackgroundPosition) {
        (
            BackgroundPosition::Percent(50.0),
            BackgroundPosition::Percent(50.0),
        )
    }

    #[test]
    fn rounded_rect_has_antialiased_corners_and_opaque_center() {
        let texture = rounded_rect_texture(20, 20, [5.0; 4], [5.0; 4], [255, 0, 0, 255]);
        assert_eq!(texture.len(), 20 * 20 * 4);
        let pixel = |x: usize, y: usize| -> [u8; 4] {
            let index = (y * 20 + x) * 4;
            [
                texture[index],
                texture[index + 1],
                texture[index + 2],
                texture[index + 3],
            ]
        };
        assert_eq!(pixel(10, 10), [255, 0, 0, 255], "中心应完全不透明");
        assert!(
            pixel(0, 0)[3] < 64,
            "圆角处应透明/低不透明度：{:?}",
            pixel(0, 0)
        );
        assert_eq!(pixel(0, 10)[3], 255, "左边中点应不透明");
        assert_eq!(pixel(10, 0)[3], 255, "上边中点应不透明");
        // 预乘：红色通道不超过 alpha。
        for chunk in texture.chunks_exact(4) {
            assert!(chunk[0] <= chunk[3], "预乘红色不应超过 alpha");
        }
    }

    #[test]
    fn rounded_rect_texture_supports_elliptical_corners() {
        // 20×10 盒：水平半径 10、垂直半径 5（椭圆角）。
        let ellipse = rounded_rect_texture(20, 10, [10.0; 4], [5.0; 4], [255, 0, 0, 255]);
        let alpha = |texture: &[u8], x: usize, y: usize| -> u8 { texture[(y * 20 + x) * 4 + 3] };
        // 中心不透明。
        assert_eq!(alpha(&ellipse, 10, 5), 255);
        // (7, 0)：在椭圆角内（部分覆盖），圆形半径 5 则完全在圆角外、不透明 255。
        let elliptical = alpha(&ellipse, 7, 0);
        assert!(elliptical < 255, "椭圆角处应部分透明: {elliptical}");
        let circle = rounded_rect_texture(20, 10, [5.0; 4], [5.0; 4], [255, 0, 0, 255]);
        assert_eq!(alpha(&circle, 7, 0), 255, "圆角半径 5 时该点应完全不透明");
        // (1, 0) 在椭圆外 → 透明。
        assert!(alpha(&ellipse, 1, 0) < 64);
        // (10, 0) 顶边中点：处于两椭圆弧交界，仍基本不透明。
        assert!(alpha(&ellipse, 10, 0) > 240);

        // 相邻圆角半径之和超过边长时按同一比例缩小（宽 20 两个角各 15 → 缩至 10，垂直同比例）。
        let (rx, ry) = normalize_corner_radii(20.0, 10.0, [15.0; 4], [5.0; 4]);
        assert!((rx[0] - 10.0).abs() < 1e-4, "rx={}", rx[0]);
        assert!((ry[0] - 10.0 / 3.0).abs() < 1e-4, "ry={}", ry[0]);
    }

    #[test]
    fn renders_svg_to_premultiplied_rgba() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#ff0000"/></svg>"##;
        let pixels = render_svg_data(svg, 10, 10, 1.0).expect("render svg");
        assert_eq!(pixels.len(), 10 * 10 * 4);
        assert_eq!(&pixels[0..4], &[255, 0, 0, 255]);
        let half = render_svg_data(svg, 10, 10, 0.5).expect("render svg half");
        assert!(half[3] >= 127 && half[3] <= 128, "alpha = {}", half[3]);
    }

    #[test]
    fn parses_linear_gradient_with_angle_and_stops() {
        let gradient =
            parse_gradient("linear-gradient(135deg, #ff0000 0%, rgba(0, 0, 255, 0.5) 100%)")
                .expect("gradient");
        match &gradient {
            Gradient::Linear { angle_deg, stops } => {
                assert!((angle_deg - 135.0).abs() < 0.01);
                assert_eq!(stops.len(), 2);
                assert_eq!(stops[0].color, [255, 0, 0, 255]);
                assert_eq!(stops[1].color, [0, 0, 255, 128]);
                assert!((stops[0].position - 0.0).abs() < 0.01);
                assert!((stops[1].position - 1.0).abs() < 0.01);
            }
            _ => panic!("应为线性渐变"),
        }
        // `color-mix()` 颜色现在也能解析（预乘 alpha 插值，sRGB）。
        let mixed = parse_gradient(
            "linear-gradient(135deg, color-mix(in srgb, red 60%, blue) 0%, blue 100%)",
        )
        .expect("color-mix 渐变应可解析");
        match &mixed {
            Gradient::Linear { stops, .. } => {
                assert_eq!(stops[0].color, [153, 0, 102, 255]);
            }
            _ => panic!("应为线性渐变"),
        }
    }

    #[test]
    fn parses_radial_gradient_center_and_distributes_stops() {
        let gradient =
            parse_gradient("radial-gradient(circle at 30% 40%, #ffffff 0%, #000000 100%)")
                .expect("gradient");
        match &gradient {
            Gradient::Radial { center, stops } => {
                assert!((center.0 - 0.3).abs() < 0.01);
                assert!((center.1 - 0.4).abs() < 0.01);
                assert_eq!(stops.len(), 2);
            }
            _ => panic!("应为径向渐变"),
        }
        let three = parse_gradient("linear-gradient(#ff0000, #00ff00, #0000ff)").expect("three");
        let stops = three.stops();
        assert_eq!(stops.len(), 3);
        assert!((stops[1].position - 0.5).abs() < 0.01);
    }

    #[test]
    fn gradient_texture_interpolates_and_premultiplies() {
        let gradient = parse_gradient("linear-gradient(90deg, #ff0000 0%, #0000ff 100%)").unwrap();
        let pixels = gradient_texture(8, 2, [0.0; 4], [0.0; 4], &gradient, 1.0);
        let left = &pixels[0..4];
        let right_index = 7 * 4;
        let right = &pixels[right_index..right_index + 4];
        assert!(left[0] > 220 && left[2] < 40, "left={left:?}");
        assert!(right[2] > 220 && right[0] < 40, "right={right:?}");
        // 透明渐变：预乘后 rgb 不超过 alpha。
        let fade =
            parse_gradient("linear-gradient(90deg, rgba(255, 0, 0, 1) 0%, transparent 100%)")
                .unwrap();
        let pixels = gradient_texture(8, 1, [0.0; 4], [0.0; 4], &fade, 1.0);
        let mid = &pixels[4 * 4..4 * 4 + 4];
        assert!(mid[0] <= mid[3], "预乘约束: {mid:?}");
        assert!(mid[3] < 220, "中点 alpha 应已下降: {mid:?}");
        // 圆角裁剪：四角透明。
        let rounded = gradient_texture(20, 20, [10.0; 4], [10.0; 4], &gradient, 1.0);
        assert!(rounded[3] < 64, "圆角应透明: {}", rounded[3]);
        assert_eq!(rounded[(10 * 20 + 10) * 4 + 3], 255);
    }

    #[test]
    fn border_texture_draws_ring_and_keeps_center_transparent() {
        let red = [255, 0, 0, 255];
        let texture = border_texture(
            10,
            10,
            [0.0; 4],
            [0.0; 4],
            [1.0; 4],
            [red; 4],
            [BorderStyle::Solid; 4],
            1.0,
        );
        let pixel = |x: usize, y: usize| -> [u8; 4] {
            let index = (y * 10 + x) * 4;
            [
                texture[index],
                texture[index + 1],
                texture[index + 2],
                texture[index + 3],
            ]
        };
        assert_eq!(pixel(0, 0), [255, 0, 0, 255], "左上角应在边框环内");
        assert_eq!(pixel(9, 9), [255, 0, 0, 255], "右下角应在边框环内");
        assert_eq!(pixel(5, 5), [0, 0, 0, 0], "中心应透明");
        // 不同边颜色。
        let texture = border_texture(
            10,
            10,
            [0.0; 4],
            [0.0; 4],
            [1.0; 4],
            [
                [255, 0, 0, 255],
                [0, 255, 0, 255],
                [0, 0, 255, 255],
                [255, 255, 0, 255],
            ],
            [BorderStyle::Solid; 4],
            1.0,
        );
        let index = (0 * 10 + 5) * 4;
        assert_eq!(&texture[index..index + 4], &[255, 0, 0, 255], "上边应为红");
        let index = (5 * 10 + 9) * 4;
        assert_eq!(&texture[index..index + 4], &[0, 255, 0, 255], "右边应为绿");
        let index = (9 * 10 + 5) * 4;
        assert_eq!(&texture[index..index + 4], &[0, 0, 255, 255], "下边应为蓝");
        let index = (5 * 10 + 0) * 4;
        assert_eq!(
            &texture[index..index + 4],
            &[255, 255, 0, 255],
            "左边应为黄"
        );
    }

    #[test]
    fn parses_filter_drop_shadows_and_renders_silhouette() {
        let shadows = parse_drop_shadows(
            "blur(8px) drop-shadow(0 12px 18px rgba(0, 0, 0, 0.5)) drop-shadow(2px 4px red)",
        );
        assert_eq!(shadows.len(), 2);
        assert_eq!(
            (shadows[0].offset_x, shadows[0].offset_y, shadows[0].blur),
            (0.0, 12.0, 18.0)
        );
        assert_eq!(shadows[0].color, [0, 0, 0, 128]);
        assert_eq!(
            (shadows[1].offset_x, shadows[1].offset_y, shadows[1].blur),
            (2.0, 4.0, 0.0)
        );
        assert_eq!(shadows[1].color, [255, 0, 0, 255]);
        assert!(parse_drop_shadows("blur(4px) brightness(0)").is_empty());

        // 4x4 不透明图像：offset (2, 0)、无模糊 → 贴图 4x4，原点在 (2, 0)。
        let image = [255u8, 0, 0, 255].repeat(4 * 4);
        let (origin_x, origin_y, tex_w, tex_h) =
            drop_shadow_geometry(4, 4, 2.0, 0.0, 0.0).expect("geometry");
        assert_eq!((origin_x, origin_y, tex_w, tex_h), (2, 0, 4, 4));
        let texture = drop_shadow_texture(&image, 4, 4, 2.0, 0.0, 0.0, [0, 0, 0, 255], 1.0)
            .expect("drop shadow texture");
        assert_eq!(texture.len(), 4 * 4 * 4);
        assert_eq!(&texture[0..4], &[0, 0, 0, 255], "轮廓内应为不透明黑色");
    }

    #[test]
    fn inset_shadow_texture_draws_ring_and_clips_corners() {
        let texture = inset_shadow_texture(
            20.0,
            20.0,
            [0.0; 4],
            [0.0; 4],
            0.0,
            0.0,
            0.0,
            4.0,
            [0, 0, 0, 255],
            1.0,
        )
        .expect("inset shadow");
        assert_eq!(texture.len(), 20 * 20 * 4);
        let alpha = |x: usize, y: usize| texture[(y * 20 + x) * 4 + 3];
        assert_eq!(alpha(1, 10), 255, "边缘环应在阴影内");
        assert_eq!(alpha(10, 10), 0, "中心应透明");

        // 大圆角：四角被裁剪掉。
        let rounded = inset_shadow_texture(
            20.0,
            20.0,
            [10.0; 4],
            [10.0; 4],
            0.0,
            0.0,
            0.0,
            4.0,
            [0, 0, 0, 255],
            1.0,
        )
        .expect("rounded inset shadow");
        let r_alpha = |x: usize, y: usize| rounded[(y * 20 + x) * 4 + 3];
        assert_eq!(r_alpha(0, 0), 0, "圆角外应被裁掉");
        assert!(r_alpha(10, 1) > 0, "上下中段仍在环内");
    }

    #[test]
    fn dashed_border_texture_leaves_gaps_along_edges() {
        let red = [255, 0, 0, 255];
        let texture = border_texture(
            24,
            4,
            [0.0; 4],
            [0.0; 4],
            [2.0; 4],
            [red; 4],
            [BorderStyle::Dashed; 4],
            1.0,
        );
        let pixel = |x: usize, y: usize| -> [u8; 4] {
            let index = (y * 24 + x) * 4;
            [
                texture[index],
                texture[index + 1],
                texture[index + 2],
                texture[index + 3],
            ]
        };
        // 上边（y=0）：width=2 → dash=6 / period=12。
        assert_eq!(pixel(3, 0), red, "dash 段应不透明");
        assert_eq!(pixel(8, 0), [0, 0, 0, 0], "gap 段应透明");
        assert_eq!(pixel(14, 0), red, "第二个 dash 段");
        assert_eq!(pixel(20, 0), [0, 0, 0, 0], "第二个 gap 段");
    }

    #[test]
    fn double_border_texture_draws_two_bands_with_gap() {
        let red = [255, 0, 0, 255];
        // 6px 宽 double：两条各 2px 实线，中间 2px 透明。
        let texture = border_texture(
            30,
            30,
            [0.0; 4],
            [0.0; 4],
            [6.0; 4],
            [red; 4],
            [BorderStyle::Double; 4],
            1.0,
        );
        let alpha = |x: usize, y: usize| -> u8 { texture[(y * 30 + x) * 4 + 3] };
        // 上边（x=15）：y=0/1 外线不透明，y=2/3 中间透明，y=4/5 内线不透明。
        assert_eq!(alpha(15, 0), 255, "外线应不透明");
        assert_eq!(alpha(15, 1), 255, "外线应不透明");
        assert_eq!(alpha(15, 2), 0, "中间应透明");
        assert_eq!(alpha(15, 3), 0, "中间应透明");
        assert_eq!(alpha(15, 4), 255, "内线应不透明");
        assert_eq!(alpha(15, 5), 255, "内线应不透明");
    }

    #[test]
    fn groove_and_inset_borders_shade_halves() {
        let gray = [128, 128, 128, 255];
        let groove = border_texture(
            10,
            10,
            [0.0; 4],
            [0.0; 4],
            [4.0; 4],
            [gray; 4],
            [BorderStyle::Groove; 4],
            1.0,
        );
        let pixel = |texture: &[u8], x: usize, y: usize| -> [u8; 4] {
            let index = (y * 10 + x) * 4;
            [
                texture[index],
                texture[index + 1],
                texture[index + 2],
                texture[index + 3],
            ]
        };
        // 上边：外半暗（0.75×128=96），内半亮（1.25×128=160）。
        assert_eq!(pixel(&groove, 5, 0)[0], 96, "groove 上边外半应暗");
        assert_eq!(pixel(&groove, 5, 3)[0], 160, "groove 上边内半应亮");
        // 下边：外半亮，内半暗。
        assert_eq!(pixel(&groove, 5, 9)[0], 160, "groove 下边外半应亮");
        assert_eq!(pixel(&groove, 5, 6)[0], 96, "groove 下边内半应暗");

        let inset = border_texture(
            10,
            10,
            [0.0; 4],
            [0.0; 4],
            [4.0; 4],
            [gray; 4],
            [BorderStyle::Inset; 4],
            1.0,
        );
        // inset：上/左整条暗，下/右整条亮。
        assert_eq!(pixel(&inset, 5, 0)[0], 96, "inset 上边应暗");
        assert_eq!(pixel(&inset, 5, 9)[0], 160, "inset 下边应亮");
        assert_eq!(pixel(&inset, 0, 5)[0], 96, "inset 左边应暗");
        assert_eq!(pixel(&inset, 9, 5)[0], 160, "inset 右边应亮");
    }

    #[test]
    fn css_color_filters_transform_pixels() {
        // brightness(0) invert(1) → 纯白（预乘后 rgb == alpha）。
        let mut pixels = vec![100, 50, 25, 128];
        apply_css_color_filters(&mut pixels, "brightness(0) invert(1)");
        assert_eq!(pixels, vec![128, 128, 128, 128]);

        // invert(1) → 反转不透明红。
        let mut pixels = vec![255, 0, 0, 255];
        apply_css_color_filters(&mut pixels, "invert(1)");
        assert_eq!(pixels, vec![0, 255, 255, 255]);

        // 忽略不支持的 blur，仍应用后面的 invert。
        let mut pixels = vec![255, 0, 0, 255];
        apply_css_color_filters(&mut pixels, "blur(5px) invert(1)");
        assert_eq!(pixels, vec![0, 255, 255, 255]);

        // grayscale(100%) 三通道相等。
        let mut pixels = vec![255, 0, 0, 255];
        apply_css_color_filters(&mut pixels, "grayscale(1)");
        assert!(pixels[0] == pixels[1] && pixels[1] == pixels[2]);
    }

    #[test]
    fn single_pass_color_filter_matches_three_pass_legacy() {
        // 按旧三遍算法（独立解预乘/滤镜/预乘循环）复算，验证单遍合并逐字节等价。
        fn legacy(pixels: &mut [u8], filter: &str) {
            let operations = parse_filter_operations(filter);
            if operations.is_empty() || pixels.is_empty() {
                return;
            }
            unpremultiply_pixels(pixels);
            for pixel in pixels.chunks_exact_mut(4) {
                let mut rgb = [
                    f32::from(pixel[0]) / 255.0,
                    f32::from(pixel[1]) / 255.0,
                    f32::from(pixel[2]) / 255.0,
                ];
                for operation in &operations {
                    apply_filter_operation(&mut rgb, *operation);
                }
                pixel[0] = (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8;
                pixel[1] = (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8;
                pixel[2] = (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8;
            }
            premultiply_pixels(pixels);
        }
        // 覆盖各种 alpha（0、半透明、不透明）和颜色组合。
        let mut original = Vec::new();
        for alpha in [0u8, 1, 64, 127, 128, 200, 255] {
            for (r, g, b) in [(255u8, 0, 0), (0, 255, 0), (12, 34, 56), (200, 100, 50)] {
                let premultiplied =
                    |c: u8| -> u8 { ((u32::from(c) * u32::from(alpha) + 127) / 255) as u8 };
                original.extend_from_slice(&[
                    premultiplied(r),
                    premultiplied(g),
                    premultiplied(b),
                    alpha,
                ]);
            }
        }
        for filter in [
            "brightness(1.2)",
            "invert(1)",
            "grayscale(1)",
            "saturate(1.5)",
            "contrast(1.5)",
            "hue-rotate(90deg)",
            "sepia(0.5)",
            "brightness(0.8) invert(0.5) saturate(1.2)",
        ] {
            let mut new = original.clone();
            let mut old = original.clone();
            apply_css_color_filters(&mut new, filter);
            legacy(&mut old, filter);
            assert_eq!(new, old, "filter={filter}: 单遍与三遍不一致");
        }
    }

    #[test]
    fn color_filters_handle_translucent_and_fully_transparent_pixels() {
        // 全透明像素：滤镜后预乘结果归零。
        let mut pixels = vec![10, 20, 30, 0, 40, 50, 60, 128];
        apply_css_color_filters(&mut pixels, "brightness(2)");
        assert_eq!(&pixels[..4], &[0, 0, 0, 0]);
        // 半透明（alpha=128）：解预乘 → 亮度×2 → 重新预乘。
        // 原色 (40,50,60,128) 直通色 ≈ (80,100,120)，亮度×2 ≈ (160,200,240)，
        // 预乘回 alpha=128：≈ (80,100,120)。
        assert_eq!(pixels[7], 128, "alpha 不变");
        assert_eq!(
            &pixels[4..8],
            &[80, 100, 120, 128],
            "半透明像素解预乘再预乘应回到原值量级"
        );
        // 组合滤镜应与逐个应用近似一致（中间舍入允许 ±1 误差）。
        let mut a = vec![100, 50, 25, 200];
        let mut b = vec![100, 50, 25, 200];
        apply_css_color_filters(&mut a, "brightness(1.2) invert(1) saturate(1.5)");
        apply_css_color_filters(&mut b, "brightness(1.2)");
        apply_css_color_filters(&mut b, "invert(1)");
        apply_css_color_filters(&mut b, "saturate(1.5)");
        for (left, right) in a.iter().zip(&b) {
            assert!(
                (*left as i32 - *right as i32).abs() <= 1,
                "组合滤镜 a={a:?} b={b:?}"
            );
        }
    }

    #[test]
    fn shadow_texture_blurs_and_premultiplies() {
        // 无模糊：外层阴影只在边框盒外绘制（内部镂空）。
        let (origin_x, origin_y, tex_w, tex_h, pixels) = shadow_texture(
            20.0,
            20.0,
            [0.0; 4],
            [0.0; 4],
            4.0,
            4.0,
            0.0,
            0.0,
            [0, 0, 0, 128],
            1.0,
        )
        .expect("shadow");
        // 阴影矩形 [4,24]，贴图只覆盖该矩形。
        assert_eq!((origin_x, origin_y, tex_w, tex_h), (4, 4, 20, 20));
        // 局部 (8,8) → 全局 (12,12) 在元素内部：须裁掉。
        let inside = ((8 * 20) + 8) * 4;
        assert_eq!(pixels[inside + 3], 0, "元素内部的阴影须镂空");
        // 局部 (18,18) → 全局 (22,22) 在元素外：阴影可见。
        let outside = ((18 * 20) + 18) * 4;
        assert_eq!(pixels[outside + 3], 128);

        // 偏移 + 扩展：origin 向左上移动，纹理变大。
        let (origin_x, origin_y, tex_w, tex_h) =
            shadow_geometry(20.0, 20.0, 4.0, 4.0, 0.0, 5.0).expect("geometry");
        // 扩展后矩形 [-5,25] 平移 (4,4) 得 [-1,29]，origin (-1,-1) 尺寸 30x30。
        assert_eq!((origin_x, origin_y), (-1, -1));
        assert_eq!((tex_w, tex_h), (30, 30));

        // 模糊：模糊过渡只在元素外可见，元素内部仍被裁为空。
        let (_, _, tex_w, _, pixels) = shadow_texture(
            20.0,
            20.0,
            [0.0; 4],
            [0.0; 4],
            0.0,
            0.0,
            8.0,
            0.0,
            [0, 0, 0, 255],
            1.0,
        )
        .expect("blurred shadow");
        // 模糊 pad = ceil(8*1.5) = 12，元素中心在贴图 (22,22)，属元素内 → 裁掉。
        let mid_alpha = pixels[(22 * tex_w as usize + 22) * 4 + 3];
        assert_eq!(mid_alpha, 0, "元素内部须裁掉阴影");
        // 元素左边缘在贴图 x=12；其外侧 4px（贴图 x=8）应有渐变半透明。
        let edge_alpha = pixels[(22 * tex_w as usize + 8) * 4 + 3];
        assert!(
            edge_alpha > 0 && edge_alpha < 255,
            "edge alpha = {edge_alpha}"
        );
    }

    #[test]
    fn fit_cover_crops_source_to_box_aspect() {
        let fit = fit_image(
            400.0,
            200.0,
            100.0,
            100.0,
            FitMode::Cover,
            centered_position(),
        )
        .unwrap();
        assert_eq!(
            (fit.x, fit.y, fit.width, fit.height),
            (0.0, 0.0, 100.0, 100.0)
        );
        let (crop_x, crop_y, crop_width, crop_height) = fit.crop;
        assert!((crop_width - crop_height).abs() < 0.01, "裁剪区应变成方形");
        assert!((crop_y).abs() < 0.01);
        assert!((crop_x - 100.0).abs() < 0.01, "应水平居中裁剪");
    }

    #[test]
    fn fit_contain_centers_image_in_box() {
        let fit = fit_image(
            400.0,
            200.0,
            100.0,
            100.0,
            FitMode::Contain,
            centered_position(),
        )
        .unwrap();
        assert!((fit.width - 100.0).abs() < 0.01);
        assert!((fit.height - 50.0).abs() < 0.01);
        assert!((fit.x).abs() < 0.01);
        assert!((fit.y - 25.0).abs() < 0.01);
    }

    #[test]
    fn resample_premultiplies_and_applies_opacity() {
        let source = DecodedImage {
            width: 1,
            height: 1,
            pixels: vec![255, 128, 0, 128],
        };
        let pixels = resample_premultiplied(&source, (0.0, 0.0, 1.0, 1.0), 1, 1, 0.5);
        assert_eq!(pixels.len(), 4);
        // 原始 alpha 128，再乘 opacity 0.5 → 64。
        assert!((pixels[3] as i32 - 64).abs() <= 1, "alpha = {}", pixels[3]);
        assert!(pixels[0] <= pixels[3]);
        assert!(pixels[1] <= pixels[3]);
    }

    #[test]
    fn text_decoration_textures_cover_expected_pixels() {
        let red = [255, 0, 0, 255];
        let alpha = |texture: &[u8], width: usize, x: usize, y: usize| -> u8 {
            texture[(y * width + x) * 4 + 3]
        };

        // solid：整块不透明。
        let solid = text_decoration_texture(4, 2, 2.0, TextDecorationStyle::Solid, red, 1.0);
        assert!(solid.chunks_exact(4).all(|pixel| pixel == red));

        // double：上/下各一条，中间透明。
        let double = text_decoration_texture(2, 6, 6.0, TextDecorationStyle::Double, red, 1.0);
        assert_eq!(alpha(&double, 2, 0, 0), 255);
        assert_eq!(alpha(&double, 2, 0, 3), 0, "中间应透明");
        assert_eq!(alpha(&double, 2, 0, 5), 255);

        // dashed：dash = 3×线厚，period = 2×dash。
        let dashed = text_decoration_texture(12, 1, 1.0, TextDecorationStyle::Dashed, red, 1.0);
        assert_eq!(alpha(&dashed, 12, 1, 0), 255);
        assert_eq!(alpha(&dashed, 12, 4, 0), 0);
        assert_eq!(alpha(&dashed, 12, 7, 0), 255);

        // dotted：圆点周期 2×线厚（边缘抗锯齿，中心列接近不透明）。
        let dotted = text_decoration_texture(12, 2, 2.0, TextDecorationStyle::Dotted, red, 1.0);
        assert!(alpha(&dotted, 12, 1, 0) > 150);
        assert_eq!(alpha(&dotted, 12, 4, 0), 0);
        assert!(alpha(&dotted, 12, 5, 0) > 150);

        // wavy：高度为 3×线厚，且确实有像素被覆盖。
        assert_eq!(text_decoration_height(2.0, TextDecorationStyle::Wavy), 6.0);
        let wavy = text_decoration_texture(16, 6, 2.0, TextDecorationStyle::Wavy, red, 1.0);
        assert!(wavy.chunks_exact(4).any(|pixel| pixel[3] > 0));
    }

    #[test]
    fn filter_blur_parses_radius_and_blurs_with_padding() {
        assert_eq!(parse_filter_blur("blur(4px)"), Some(4.0));
        assert_eq!(
            parse_filter_blur("brightness(2) blur(3.5px) saturate(1.2)"),
            Some(3.5)
        );
        assert_eq!(parse_filter_blur("blur(0px)"), None);
        assert_eq!(parse_filter_blur("brightness(2)"), None);

        // 2×1 不透明红 → 模糊后四周扩 pad。
        let pixels = vec![255, 0, 0, 255, 255, 0, 0, 255];
        let pad = blur_padding(2.0);
        assert_eq!(pad, 3);
        let (blurred, width, height) = blur_premultiplied(&pixels, 2, 1, 2.0).expect("blur");
        assert_eq!((width, height), (2 + pad * 2, 1 + pad * 2));
        assert_eq!(blurred.len(), width as usize * height as usize * 4);
        let alpha_at = |x: u32, y: u32| -> u8 { blurred[((y * width + x) * 4 + 3) as usize] };
        let center = alpha_at(width / 2, height / 2);
        let corner = alpha_at(0, 0);
        assert!(center > corner, "center={center} corner={corner}");
        // 源图左侧紧邻的扩展列（距图像 1px）应有扩散。
        let outside = alpha_at(pad - 1, height / 2);
        assert!(outside > 0, "模糊应向外扩散");
        assert!(outside < center, "outside={outside} center={center}");

        // blur <= 0.5 时原样返回。
        let (same, w, h) = blur_premultiplied(&pixels, 2, 1, 0.0).expect("no blur");
        assert_eq!((w, h), (2, 1));
        assert_eq!(same, pixels);
    }

    #[test]
    fn color_filter_transforms_single_rgba_color() {
        assert_eq!(
            apply_css_color_filters_to_color([255, 0, 0, 255], "invert(1)"),
            [0, 255, 255, 255]
        );
        // 保留 alpha，只变换 RGB。
        assert_eq!(
            apply_css_color_filters_to_color([255, 0, 0, 128], "brightness(0.5)"),
            [128, 0, 0, 128]
        );
        // blur / drop-shadow 不影响颜色。
        assert_eq!(
            apply_css_color_filters_to_color([10, 20, 30, 200], "blur(4px)"),
            [10, 20, 30, 200]
        );
        let gray = apply_css_color_filters_to_color([255, 0, 0, 255], "grayscale(1)");
        assert!(gray[0] == gray[1] && gray[1] == gray[2], "gray={gray:?}");
    }

    #[test]
    fn object_fit_none_and_scale_down_respect_natural_size() {
        // 200×100 源图放入 100×100 盒：none 保持原尺寸居中。
        let none = fit_image(
            200.0,
            100.0,
            100.0,
            100.0,
            FitMode::None,
            centered_position(),
        )
        .unwrap();
        assert_eq!((none.x, none.y), (-50.0, 0.0));
        assert_eq!((none.width, none.height), (200.0, 100.0));

        // scale-down：源图比盒子大 → 同 contain。
        let down = fit_image(
            200.0,
            100.0,
            100.0,
            100.0,
            FitMode::ScaleDown,
            centered_position(),
        )
        .unwrap();
        let contain = fit_image(
            200.0,
            100.0,
            100.0,
            100.0,
            FitMode::Contain,
            centered_position(),
        )
        .unwrap();
        assert_eq!(down, contain);

        // scale-down：源图比盒子小 → 同 none（原始尺寸居中）。
        let small = fit_image(
            20.0,
            10.0,
            100.0,
            100.0,
            FitMode::ScaleDown,
            centered_position(),
        )
        .unwrap();
        assert_eq!((small.width, small.height), (20.0, 10.0));
        assert_eq!((small.x, small.y), (40.0, 45.0));
    }

    #[test]
    fn fit_position_offsets_cover_and_contain() {
        // 400×200 放入 100×100：contain → 100×50。
        let default_pos = Default::default();
        let left_top =
            fit_image(400.0, 200.0, 100.0, 100.0, FitMode::Contain, default_pos).unwrap();
        assert_eq!((left_top.x, left_top.y), (0.0, 0.0));
        let centered = fit_image(
            400.0,
            200.0,
            100.0,
            100.0,
            FitMode::Contain,
            centered_position(),
        )
        .unwrap();
        assert_eq!((centered.x, centered.y), (0.0, 25.0));
        let bottom_right = fit_image(
            400.0,
            200.0,
            100.0,
            100.0,
            FitMode::Contain,
            (
                BackgroundPosition::Percent(100.0),
                BackgroundPosition::Percent(100.0),
            ),
        )
        .unwrap();
        assert_eq!((bottom_right.x, bottom_right.y), (0.0, 50.0));
        let px = fit_image(
            400.0,
            200.0,
            100.0,
            100.0,
            FitMode::Contain,
            (BackgroundPosition::Px(10.0), BackgroundPosition::Px(5.0)),
        )
        .unwrap();
        assert_eq!((px.x, px.y), (10.0, 5.0));

        // cover：400×200 放大到 200×100，水平可裁剪 200。
        let cover_left =
            fit_image(400.0, 200.0, 100.0, 100.0, FitMode::Cover, default_pos).unwrap();
        assert_eq!(cover_left.crop, (0.0, 0.0, 200.0, 200.0));
        let cover_right = fit_image(
            400.0,
            200.0,
            100.0,
            100.0,
            FitMode::Cover,
            (
                BackgroundPosition::Percent(100.0),
                BackgroundPosition::Percent(50.0),
            ),
        )
        .unwrap();
        assert_eq!(cover_right.crop, (200.0, 0.0, 200.0, 200.0));
        let cover_center = fit_image(
            400.0,
            200.0,
            100.0,
            100.0,
            FitMode::Cover,
            centered_position(),
        )
        .unwrap();
        assert_eq!(cover_center.crop, (100.0, 0.0, 200.0, 200.0));
    }

    #[test]
    fn background_tile_geometry_auto_explicit_cover_and_round() {
        use crate::services::stylo::{BackgroundRepeatKeyword, Dimension};

        let repeat = BackgroundRepeat::default();
        let center = (
            BackgroundPosition::Percent(50.0),
            BackgroundPosition::Percent(50.0),
        );
        // auto auto = 固有尺寸；居中偏移为 (盒 - 图) 的一半。
        let tile = background_tile_geometry(
            20.0,
            10.0,
            100.0,
            50.0,
            &BackgroundSize::Auto,
            repeat,
            center,
        )
        .unwrap();
        assert_eq!((tile.width, tile.height), (20.0, 10.0));
        assert_eq!((tile.x, tile.y), (40.0, 20.0));

        // 显式宽度 + auto 高度：按固有宽高比补齐。
        let tile = background_tile_geometry(
            20.0,
            10.0,
            100.0,
            100.0,
            &BackgroundSize::Explicit {
                width: Dimension::Px(40.0),
                height: Dimension::Auto,
            },
            repeat,
            (BackgroundPosition::Px(5.0), BackgroundPosition::Px(6.0)),
        )
        .unwrap();
        assert_eq!((tile.width, tile.height), (40.0, 20.0));
        assert_eq!((tile.x, tile.y), (5.0, 6.0));

        // 百分比相对盒宽高。
        let tile = background_tile_geometry(
            20.0,
            10.0,
            80.0,
            60.0,
            &BackgroundSize::Explicit {
                width: Dimension::Percent(200.0),
                height: Dimension::Percent(50.0),
            },
            repeat,
            center,
        )
        .unwrap();
        assert_eq!((tile.width, tile.height), (160.0, 30.0));
        assert_eq!((tile.x, tile.y), (-40.0, 15.0));

        // cover / contain。
        let cover = background_tile_geometry(
            20.0,
            10.0,
            100.0,
            100.0,
            &BackgroundSize::Cover,
            repeat,
            center,
        )
        .unwrap();
        assert_eq!((cover.width, cover.height), (200.0, 100.0));
        assert_eq!((cover.x, cover.y), (-50.0, 0.0));
        let contain = background_tile_geometry(
            20.0,
            10.0,
            100.0,
            100.0,
            &BackgroundSize::Contain,
            repeat,
            center,
        )
        .unwrap();
        assert_eq!((contain.width, contain.height), (100.0, 50.0));
        assert_eq!((contain.x, contain.y), (0.0, 25.0));

        // round：30px 瓦片铺 100px → 取整 3 块，每块 100/3。
        let round = BackgroundRepeat {
            horizontal: BackgroundRepeatKeyword::Round,
            vertical: BackgroundRepeatKeyword::NoRepeat,
        };
        let tile = background_tile_geometry(
            30.0,
            30.0,
            100.0,
            50.0,
            &BackgroundSize::Auto,
            round,
            Default::default(),
        )
        .unwrap();
        assert!(
            (tile.width - 100.0 / 3.0).abs() < 0.001,
            "width={}",
            tile.width
        );
        assert_eq!(tile.height, 30.0);
    }

    #[test]
    fn tile_texture_repeats_and_handles_no_repeat_offsets() {
        // 2x2 瓦片：每像素用不等的红色通道区分。
        let mut tile = Vec::new();
        for channel in [10u8, 20, 30, 40] {
            tile.extend_from_slice(&[channel, 0, 0, 255]);
        }
        let pixel = |out: &[u8], width: u32, x: u32, y: u32| -> [u8; 4] {
            let index = ((y * width + x) * 4) as usize;
            [out[index], out[index + 1], out[index + 2], out[index + 3]]
        };
        let repeat_both = BackgroundRepeat::default();
        let tiled = tile_texture(&tile, 2, 2, 4, 4, 0.0, 0.0, repeat_both).unwrap();
        assert_eq!(pixel(&tiled, 4, 0, 0), [10, 0, 0, 255]);
        assert_eq!(pixel(&tiled, 4, 1, 0), [20, 0, 0, 255]);
        assert_eq!(pixel(&tiled, 4, 2, 0), [10, 0, 0, 255]);
        assert_eq!(pixel(&tiled, 4, 0, 1), [30, 0, 0, 255]);
        assert_eq!(pixel(&tiled, 4, 3, 3), [40, 0, 0, 255]);

        // 偏移整格：第一块瓦片原点落在 (1,1)，负方向回绕。
        let shifted = tile_texture(&tile, 2, 2, 4, 4, 1.0, 1.0, repeat_both).unwrap();
        assert_eq!(pixel(&shifted, 4, 0, 0), [40, 0, 0, 255]);
        assert_eq!(pixel(&shifted, 4, 1, 1), [10, 0, 0, 255]);

        // no-repeat 两轴：只在偏移后的瓦片区域有像素，其他透明。
        let no_repeat = BackgroundRepeat::no_repeat();
        let single = tile_texture(&tile, 2, 2, 4, 4, 1.0, 1.0, no_repeat).unwrap();
        assert_eq!(pixel(&single, 4, 0, 0), [0, 0, 0, 0]);
        assert_eq!(pixel(&single, 4, 1, 1), [10, 0, 0, 255]);
        assert_eq!(pixel(&single, 4, 2, 2), [40, 0, 0, 255]);
        assert_eq!(pixel(&single, 4, 3, 3), [0, 0, 0, 0]);

        // repeat-x + no-repeat-y：横向重复、纵向仅在瓦片覆盖行内绘制。
        let repeat_x = BackgroundRepeat {
            horizontal: BackgroundRepeatKeyword::Repeat,
            vertical: BackgroundRepeatKeyword::NoRepeat,
        };
        let band = tile_texture(&tile, 2, 2, 4, 4, 0.0, 0.0, repeat_x).unwrap();
        assert_eq!(pixel(&band, 4, 3, 1), [40, 0, 0, 255]);
        assert_eq!(pixel(&band, 4, 2, 2), [0, 0, 0, 0]);
    }

    #[test]
    fn gradient_tile_geometry_uses_box_and_explicit_size() {
        use crate::services::stylo::Dimension;

        let repeat = BackgroundRepeat::default();
        let center = (
            BackgroundPosition::Percent(50.0),
            BackgroundPosition::Percent(50.0),
        );
        // 渐变无固有尺寸：auto/cover/contain 都铺满定位区。
        for size in [
            BackgroundSize::Auto,
            BackgroundSize::Cover,
            BackgroundSize::Contain,
        ] {
            let tile = gradient_tile_geometry(100.0, 50.0, &size, repeat, center).unwrap();
            assert_eq!((tile.width, tile.height), (100.0, 50.0), "{size:?}");
            assert_eq!((tile.x, tile.y), (0.0, 0.0));
        }

        // 显式百分比：200% 100%，center 偏移落到负半宽。
        let explicit = gradient_tile_geometry(
            100.0,
            50.0,
            &BackgroundSize::Explicit {
                width: Dimension::Percent(200.0),
                height: Dimension::Percent(100.0),
            },
            repeat,
            center,
        )
        .unwrap();
        assert_eq!((explicit.width, explicit.height), (200.0, 50.0));
        assert_eq!((explicit.x, explicit.y), (-50.0, 0.0));

        // 像素位置直接作偏移；缺失轴（auto）取盒子对应轴。
        let px = gradient_tile_geometry(
            50.0,
            50.0,
            &BackgroundSize::Explicit {
                width: Dimension::Px(20.0),
                height: Dimension::Auto,
            },
            BackgroundRepeat::no_repeat(),
            (BackgroundPosition::Px(10.0), BackgroundPosition::Px(5.0)),
        )
        .unwrap();
        assert_eq!((px.width, px.height), (20.0, 50.0));
        assert_eq!((px.x, px.y), (10.0, 5.0));

        // round：30px 宽瓦片铺 100px -> 取整 3 块，每块 100/3。
        let round = BackgroundRepeat {
            horizontal: BackgroundRepeatKeyword::Round,
            vertical: BackgroundRepeatKeyword::NoRepeat,
        };
        let tile = gradient_tile_geometry(
            100.0,
            50.0,
            &BackgroundSize::Explicit {
                width: Dimension::Px(30.0),
                height: Dimension::Px(50.0),
            },
            round,
            Default::default(),
        )
        .unwrap();
        assert!(
            (tile.width - 100.0 / 3.0).abs() < 0.001,
            "width={}",
            tile.width
        );
        assert_eq!(tile.height, 50.0);
    }

    #[test]
    fn tiled_gradient_repeats_and_no_repeat_clips_to_tile() {
        // 硬切渐变：左半红、右半蓝（2px 瓦片即 1px 红 1px 蓝）。
        let gradient = parse_gradient(
            "linear-gradient(90deg, #ff0000 0%, #ff0000 50%, #0000ff 50%, #0000ff 100%)",
        )
        .expect("gradient");
        let red = [255, 0, 0, 255];
        let blue = [0, 0, 255, 255];
        let transparent = [0, 0, 0, 0];
        let rgba = |pixels: &[u8], x: usize| -> [u8; 4] {
            let index = x * 4;
            [
                pixels[index],
                pixels[index + 1],
                pixels[index + 2],
                pixels[index + 3],
            ]
        };
        let tile = BackgroundTile {
            x: 0.0,
            y: 0.0,
            width: 2.0,
            height: 1.0,
        };
        let repeated = tiled_gradient_texture(
            4,
            1,
            [0.0; 4],
            [0.0; 4],
            tile,
            BackgroundRepeat::default(),
            &gradient,
            1.0,
        );
        assert_eq!(rgba(&repeated, 0), red);
        assert_eq!(rgba(&repeated, 1), blue);
        assert_eq!(rgba(&repeated, 2), red);
        assert_eq!(rgba(&repeated, 3), blue);

        // no-repeat + 像素偏移 1：只有 [1, 3) 区间有瓦片，其余透明。
        let single = tiled_gradient_texture(
            4,
            1,
            [0.0; 4],
            [0.0; 4],
            BackgroundTile {
                x: 1.0,
                y: 0.0,
                width: 2.0,
                height: 1.0,
            },
            BackgroundRepeat::no_repeat(),
            &gradient,
            1.0,
        );
        assert_eq!(rgba(&single, 0), transparent);
        assert_eq!(rgba(&single, 1), red);
        assert_eq!(rgba(&single, 2), blue);
        assert_eq!(rgba(&single, 3), transparent);
    }

    /// 编码一张小 PNG（RGBA8）供解码/尺寸测试复用。
    fn encode_png(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("png header");
            writer.write_image_data(pixels).expect("png data");
        }
        out
    }

    #[test]
    fn png_dimensions_and_rgba_decode_agree() {
        let pixels = vec![255, 0, 0, 128, 0, 255, 0, 64, 0, 0, 255, 255, 1, 2, 3, 4];
        let bytes = encode_png(2, 2, &pixels);
        assert_eq!(
            image_dimensions_bytes(Path::new("a.png"), &bytes),
            Some((2, 2))
        );
        let decoded = decode_bytes(Path::new("a.png"), &bytes).expect("decode");
        assert_eq!((decoded.width, decoded.height), (2, 2));
        assert_eq!(decoded.pixels, pixels, "RGBA 分支应原样返回解码像素");
        assert_eq!(decoded.pixels.len(), 2 * 2 * 4);
    }

    #[test]
    fn png_dimensions_does_not_decode_full_image() {
        // 尺寸读取只依赖头部信息：截到 IDAT 块头（不包含压缩像素数据）仍能拿到尺寸。
        let bytes = encode_png(64, 64, &vec![128u8; 64 * 64 * 4]);
        let idat = bytes
            .windows(4)
            .position(|window| window == b"IDAT")
            .expect("IDAT chunk");
        // 截到 IDAT type+length，不含后面的 deflate 数据与 CRC。
        let header_only = &bytes[..idat + 4];
        assert_eq!(
            image_dimensions_bytes(Path::new("a.png"), header_only),
            Some((64, 64))
        );
        // 完整解码则需要像素数据。
        assert!(decode_bytes(Path::new("a.png"), header_only).is_none());
    }

    #[test]
    fn jpeg_dimensions_match_full_decode() {
        // 用 8x8 纯色 JPEG：尺寸读取与解码结果一致。
        let mut rgb = Vec::with_capacity(8 * 8 * 3);
        for _ in 0..8 * 8 {
            rgb.extend_from_slice(&[200, 100, 50]);
        }
        let mut bytes = Vec::new();
        {
            let image = image::RgbImage::from_raw(8, 8, rgb).expect("rgb8");
            image
                .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
                .expect("encode jpeg");
        }
        assert_eq!(
            image_dimensions_bytes(Path::new("a.jpg"), &bytes),
            Some((8, 8))
        );
        let decoded = decode_bytes(Path::new("a.jpg"), &bytes).expect("decode jpeg");
        assert_eq!((decoded.width, decoded.height), (8, 8));
        assert_eq!(decoded.pixels.len(), 8 * 8 * 4);
    }

    #[test]
    fn unknown_extension_and_empty_gradient_are_safe() {
        assert_eq!(image_dimensions_bytes(Path::new("a.webp"), &[0; 4]), None);
        assert_eq!(decode_bytes(Path::new("a.webp"), &[0; 4]), None);
        // 空 stops 的渐变不应 panic。
        let gradient = Gradient::Linear {
            angle_deg: 90.0,
            stops: Vec::new(),
        };
        let texture = gradient_texture(4, 4, [0.0; 4], [0.0; 4], &gradient, 1.0);
        assert_eq!(texture.len(), 4 * 4 * 4);
        assert!(texture.iter().all(|&v| v == 0));
        let tiled = tiled_gradient_texture(
            4,
            4,
            [0.0; 4],
            [0.0; 4],
            BackgroundTile {
                x: 0.0,
                y: 0.0,
                width: 2.0,
                height: 2.0,
            },
            BackgroundRepeat::default(),
            &gradient,
            1.0,
        );
        assert!(tiled.iter().all(|&v| v == 0));
    }

    #[test]
    fn sample_gradient_stops_handles_empty_and_single_stop() {
        // 空 stops 不 panic，返回透明黑。
        assert_eq!(sample_gradient_stops(&[], &[], 0.5), [0.0; 4]);
        let stop = GradientStop {
            color: [255, 0, 0, 255],
            position: 0.0,
        };
        let single = sample_gradient_stops(&[stop], &[[1.0, 0.0, 0.0, 1.0]], 0.3);
        assert_eq!(single, [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn short_pixel_buffers_do_not_panic() {
        // 像素缓冲小于 width*height*4 时：重采样返回零图，模糊返回 None。
        let source = DecodedImage {
            width: 4,
            height: 4,
            pixels: vec![255; 4 * 4 * 4 - 1],
        };
        let out = resample_premultiplied(&source, (0.0, 0.0, 4.0, 4.0), 2, 2, 1.0);
        assert_eq!(out.len(), 2 * 2 * 4);
        assert!(out.iter().all(|&v| v == 0));
        assert!(blur_premultiplied(&source.pixels, 4, 4, 2.0).is_none());
        // 正常长度的缓冲仍正常工作。
        let full = DecodedImage {
            width: 4,
            height: 4,
            pixels: vec![255; 4 * 4 * 4],
        };
        assert!(blur_premultiplied(&full.pixels, 4, 4, 2.0).is_some());
        assert!(
            resample_premultiplied(&full, (0.0, 0.0, 4.0, 4.0), 2, 2, 1.0)
                .iter()
                .any(|&v| v > 0)
        );
    }

    #[test]
    fn empty_filter_is_a_no_op_and_non_empty_filter_changes_pixels() {
        let original = vec![10u8, 20, 30, 255, 40, 50, 60, 255];
        let mut copy = original.clone();
        apply_css_color_filters(&mut copy, "");
        assert_eq!(copy, original, "空 filter 应幂等");
        let mut filtered = original.clone();
        apply_css_color_filters(&mut filtered, "invert(1)");
        assert_ne!(filtered, original, "invert(1) 应改变像素");
    }
}
