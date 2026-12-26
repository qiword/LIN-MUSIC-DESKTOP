//! 布局树 → 带纹理层的 `Scene`：字形、图片、圆角与装饰贴图。
//!
//! 把布局层 [`TextLine`] 的字形序列用 `swash` 光栅化为预乘 RGBA8 位图，并以
//! [`LayerContent::Texture`] 的形式发射到 [`Scene`]。同时处理背景图 / `<img>` 与圆角/阴影/装饰。
//! 字形按 (`font`, `glyph_id`, `font_size`, `color`, ...) 缓存，后续帧复用同一 [`ContentId`]。

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use clru::CLruCache;

use crate::ports::{
    Alpha, BlendMode, ClipRect, Color, ContentId, Filtering, Layer, LayerContent, LayerTransform,
    Rect, Scene,
};

use crate::assets::MemoryAssets;
use crate::domain::document::NodeId;
use crate::ports::AssetStore;
use crate::services::image::{self, FitMode};
use crate::services::layout::{LayoutBox, LayoutTree, Outline, TextLine};
use crate::services::stylo::{
    BackgroundPosition, BackgroundRepeat, BackgroundSize, ClipPath, Dimension, ObjectFit, Rgba,
    ShapeRadius,
};
use crate::services::text::{FontId, GlyphBitmap, GlyphFormat, TextEngine};

/// 缓存键数值量化：与 `{:.2}` / `{:.3}` 精度等价，用 `f32` 位模式避免浮点十进制格式化。
///
/// `-0.0` 与 `0.0` 位模式不同，与旧格式化输出一致。
#[inline(always)]
pub(super) fn key_q2(v: f32) -> u32 {
    (v * 100.0).round().to_bits()
}
#[inline(always)]
pub(super) fn key_q3(v: f32) -> u32 {
    (v * 1000.0).round().to_bits()
}

/// 缓存键拼接缓冲：命中时零分配，仅插入缓存时克隆为 owned String。
///
/// 线程局部；正常路径复用预留容量，嵌套调用时退回独立缓冲避免 `RefCell` 二次借用 panic。
pub(super) fn with_key_buf<R>(f: impl FnOnce(&mut String) -> R) -> R {
    thread_local! {
        static KEY_BUF: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    }
    KEY_BUF.with(|buf| {
        let mut borrowed = buf.try_borrow_mut();
        match borrowed.as_mut() {
            Ok(buf) => {
                buf.clear();
                if buf.capacity() < 256 {
                    buf.reserve(256);
                }
                f(buf)
            }
            Err(_) => f(&mut String::with_capacity(256)),
        }
    })
}

/// 诊断开关：进程启动时读取一次，避免热路径每次查环境变量（裸 `var_os` 约 60ns/次）。
pub(super) mod debug_flags {
    use std::sync::LazyLock;

    pub(super) static CACHE_DEBUG: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("ZEN_CACHE_DEBUG").is_some());
    pub(super) static SCENE_PROBE: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("ZEN_SCENE_PROBE").is_some());
    pub(super) static SVG_DEBUG: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("ZEN_SVG_DEBUG").is_some());
}

/// 向 `String` 追加格式化键；`String` 的 `fmt::Write` 不会失败。
#[inline(always)]
pub(super) fn write_key(out: &mut String, args: std::fmt::Arguments<'_>) {
    use std::fmt::Write as _;
    if out.write_fmt(args).is_err() {
        // `String` 的 `fmt::Write` 无失败路径。
    }
}

macro_rules! key_write {
    ($out:expr, $($arg:tt)*) => {
        $crate::services::glyphs::write_key($out, format_args!($($arg)*))
    };
}

mod border;
mod cache;
mod clip;

pub use cache::CacheStats;
mod image_layer;
mod raster;
mod scene;
mod svg;
#[cfg(test)]
mod tests;
mod text_layers;
mod texture;
mod video;

/// 一路视频的最新帧与稳定纹理槽。
#[derive(Debug)]
struct VideoFrameState {
    /// 最新帧源尺寸（像素）。
    src_width: u32,
    src_height: u32,
    /// 最新帧像素（预乘 RGBA8，`src_width * src_height * 4`）。
    pixels: Vec<u8>,
    /// 稳定纹理槽；首次入 Scene 时创建。
    slot: Option<VideoSlot>,
    /// 最近一次收到帧/被取用的时间，用于超出上限时淘汰最旧条目。
    last_used: std::time::Instant,
}

/// 视频纹理槽：稳定 `ContentId` 与上次光栅化参数（供后续帧复用同一纹理）。
#[derive(Clone, Debug)]
struct VideoSlot {
    content: ContentId,
    tex_width: u32,
    tex_height: u32,
    /// 上次光栅化使用的源裁剪、透明度与滤镜；变化时需重采样。
    crop: (f32, f32, f32, f32),
    opacity: f32,
    filter: Option<String>,
}

/// 视频帧注册结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoFrameUpdate {
    /// 无有效像素（宽高为 0 / 像素不足），忽略。
    Ignored,
    /// 已登记但还没有稳定纹理槽：需要重建 Scene 才能首次出图。
    NeedsScene,
    /// 已把新帧重采样进同一 `ContentId` 的 `pending` 纹理：宿主覆盖纹理后重合成即可。
    TextureUpdated,
}

/// 需要上传到渲染后端的字形图像（预乘 RGBA8）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlyphImage {
    /// 宽（像素）。
    pub width: u32,
    /// 高（像素）。
    pub height: u32,
    /// 预乘 RGBA8 像素数据（长度 `width * height * 4`）。
    pub pixels: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct GlyphKey {
    font: FontId,
    glyph_id: u16,
    font_size_bits: u32,
    color: [u8; 4],
    /// 模糊半径（`0` 表示不模糊）。
    blur_bits: u32,
    /// 水平子像素定位档位（0..`SUBPIXEL_VARIANTS_X`）：不同设备像素档位对应不同位图。
    subpixel_x: u8,
}

/// 缓存条目：`None` 表示该字形无位图（空白字形等）。
#[derive(Clone, Copy)]
struct GlyphEntry {
    content: ContentId,
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    /// 像素字节数（`width * height * 4`，字节权重 LRU 用）。
    bytes: usize,
}

/// 图片 / 圆角贴图缓存条目。
#[derive(Clone, Copy)]
struct ImageEntry {
    content: ContentId,
    /// 像素字节数（字节权重 LRU 用）。
    bytes: usize,
}

impl ImageEntry {
    /// 像素字节数：`width * height * 4`（预乘 RGBA8），防乘溢。
    #[inline]
    fn pixel_bytes(width: u32, height: u32) -> usize {
        (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4)
    }

    #[inline]
    fn new(content: ContentId, width: u32, height: u32) -> Self {
        Self {
            content,
            bytes: Self::pixel_bytes(width, height),
        }
    }
}

/// 图片/贴图缓存字节上限（含圆角/阴影/渐变/图片贴图）。
///
/// 权重按解码后像素字节计（`w * h * 4`），与 slint 的 `ImageWeightInBytes` 同思路：
/// 真正吃内存的是贴图而不是键的条数。
const IMAGE_CACHE_BYTES: usize = 64 << 20;

/// 字形缓存字节上限：字形位图同样按 `w * h * 4` 计权。
const GLYPH_CACHE_BYTES: usize = 8 << 20;

/// 远程图片字节缓存上限（宿主下载后注入的原始图片字节）。
///
/// 这是切歌/换歌单时最易累积的一处（每张封面原图几百 KB）。
const REMOTE_ASSET_BYTES: usize = 64 << 20;

/// 已请求下载的远程图片 URL 集合条数上限（动态 URL 场景避免只增不减）。
///
/// `register_remote_image` 成功注入字节后会将 URL 从集合中移除，因此
/// 该集合只记录「仍在等下载」的；上限防宿主未响应/失败的 URL 无限累积。
const REMOTE_ATTEMPTED_LIMIT: usize = 1024;

/// 单条缓存项的最小权重：保证“条数”也被容量约束（`len + weight <= capacity`）。
const MIN_ITEM_WEIGHT: usize = 128;

/// 图片固有尺寸缓存条数上限（`size:{url}` 键；动态 URL 场景避免无界增长）。
const IMAGE_SIZE_CACHE_LIMIT: usize = 1024;

/// 水平子像素定位档数（设备像素 1/4 步进）。
///
/// 将笔位量化到 1/4 设备像素：选最近档位，按档位偏移光栅化字形，
/// 避免分数位置被双线性采样模糊。
const SUBPIXEL_VARIANTS_X: u32 = 4;

/// 子树级 Scene 缓存的单节点条目（实验性）。
///
/// 记录上次构建时该节点对应的层切片范围与祖先上下文。
#[derive(Clone, Debug, PartialEq)]
struct CachedSubtree {
    start: u32,
    len: u32,
    context: SubtreeContext,
}

/// 子树输出依赖的祖先上下文（必须一致才能复用）。
#[derive(Clone, Debug, PartialEq)]
struct SubtreeContext {
    /// 传入的上级 `opacity` 位模式。
    opacity_bits: u32,
    /// 传入的上级 `filter`（会叠加到后代颜色/纹理）；用 `Rc<str>` 共享祖先链。
    filter: Option<Rc<str>>,
    /// 传入的上级裁剪区域。
    clip: Option<ClipRect>,
    /// 传入的上级混合模式。
    blend: BlendMode,
    /// 会覆盖后代层的上级 `transform`。
    transform: Option<LayerTransform>,
}

/// 一次带缓存的构建状态：上一帧索引 + 第一次记录的条目 + 复用计数。
struct SubtreeBuild<'a> {
    /// 上一棵树按 NodeId 索引的 LayoutBox（稀疏安全：匿名块盒的 NodeId 可达 0x8000_0000，
    /// 不能按 arena 下标建 Vec，否则会申请数十 GB）。
    previous_boxes: HashMap<NodeId, &'a LayoutBox>,
    /// 上一帧未缩放 Scene（复用层切片的来源）；与 `previous_boxes` 同一代。
    previous_scene: Option<&'a Scene>,
    /// 上一次构建记录的条目。
    previous_entries: &'a HashMap<NodeId, CachedSubtree>,
    /// 本次构建新记录的条目（完成后替换缓存）。
    next_entries: HashMap<NodeId, CachedSubtree>,
    reused_nodes: usize,
    reused_layers: usize,
}

/// 字节权重：权重 = 像素字节数（下限 `MIN_ITEM_WEIGHT` 兼约束条数）。
struct ImageWeightScale;

impl clru::WeightScale<String, Option<ImageEntry>> for ImageWeightScale {
    #[inline]
    fn weight(&self, _key: &String, value: &Option<ImageEntry>) -> usize {
        match value {
            Some(entry) => entry.bytes.max(MIN_ITEM_WEIGHT),
            None => MIN_ITEM_WEIGHT,
        }
    }
}

/// 字形字节权重（`GlyphEntry::bytes` 已在光栅化时算好）。
struct GlyphWeightScale;

impl clru::WeightScale<GlyphKey, Option<GlyphEntry>> for GlyphWeightScale {
    #[inline]
    fn weight(&self, _key: &GlyphKey, value: &Option<GlyphEntry>) -> usize {
        match value {
            Some(entry) => entry.bytes.max(MIN_ITEM_WEIGHT),
            None => MIN_ITEM_WEIGHT,
        }
    }
}

/// 远程图片字节权重（`Vec<u8>` 长度即字节数）。
struct RemoteAssetWeightScale;

impl clru::WeightScale<String, Vec<u8>> for RemoteAssetWeightScale {
    #[inline]
    fn weight(&self, _key: &String, value: &Vec<u8>) -> usize {
        value.len().max(MIN_ITEM_WEIGHT)
    }
}

/// 图片贴图缓存容量类型（键 `String`，值 `Option<ImageEntry>`）。
type ImageCacheStorage = CLruCache<String, Option<ImageEntry>, std::collections::hash_map::RandomState, ImageWeightScale>;
/// 字形缓存容量类型。
type GlyphCacheStorage = CLruCache<GlyphKey, Option<GlyphEntry>, std::collections::hash_map::RandomState, GlyphWeightScale>;
/// 远程图片字节缓存类型。
type RemoteAssetCache = CLruCache<String, Vec<u8>, std::collections::hash_map::RandomState, RemoteAssetWeightScale>;

fn image_cache_storage() -> ImageCacheStorage {
    CLruCache::with_scale(
        std::num::NonZeroUsize::new(IMAGE_CACHE_BYTES).unwrap_or(std::num::NonZeroUsize::MIN),
        ImageWeightScale,
    )
}

fn glyph_cache_storage() -> GlyphCacheStorage {
    CLruCache::with_scale(
        std::num::NonZeroUsize::new(GLYPH_CACHE_BYTES).unwrap_or(std::num::NonZeroUsize::MIN),
        GlyphWeightScale,
    )
}

fn remote_asset_cache() -> RemoteAssetCache {
    CLruCache::with_scale(
        std::num::NonZeroUsize::new(REMOTE_ASSET_BYTES).unwrap_or(std::num::NonZeroUsize::MIN),
        RemoteAssetWeightScale,
    )
}

/// 字形与图片缓存：把布局树合成为带纹理层的 [`Scene`]。
pub struct GlyphCache {
    next_id: u64,
    entries: GlyphCacheStorage,
    pending: Vec<(ContentId, GlyphImage)>,
    /// 被 LRU 淘汰/覆盖的 ContentId（宿主据此调渲染后端释放对应纹理，否则
    /// WebRender 的 image key 与纹理永远不会释放）。
    retired: Vec<ContentId>,
    /// 磁盘资产根（`add_asset_root` 登记的目录）。
    disk_roots: crate::services::asset_store::DiskAssetStore,
    /// 构建期内嵌的内存资产，优先于磁盘资产根。
    memory_assets: Option<MemoryAssets>,
    /// 资产端口（内存/磁盘/分层），优先于 `memory_assets` / `disk_roots`。
    asset_store: Option<Box<dyn AssetStore>>,
    /// 远程图片字节（完整 URL → 字节），由 `register_remote_image` 注入；
    /// 按字节权重 LRU 限容。
    remote_assets: RemoteAssetCache,
    /// 已请求过下载的远程图片 URL（避免重复派发）；
    /// `register_remote_image` 成功后移除，另有条数上限防只增不减。
    remote_attempted: std::collections::HashSet<String>,
    /// 等待宿主下载的远程图片 URL。
    pending_remote_urls: Vec<String>,
    image_entries: ImageCacheStorage,
    image_sizes: HashMap<String, Option<(u32, u32)>>,
    /// `<canvas>` 动态内容：NodeId → (ContentId, revision, w, h)。
    canvas_entries: HashMap<NodeId, (ContentId, u64, u32, u32)>,
    /// 宿主推送的视频帧：`video://` URL → 最新一帧（预乘 RGBA8）与稳定纹理槽。
    ///
    /// 帧与 Scene 解耦：首帧建立稳定 `ContentId` 并触发一次 Scene 重建；后续帧
    /// 只替换同一 `ContentId` 的纹理（经 `pending`），宿主覆盖纹理后重合成同一
    /// Scene，不重排布局、不重建 Scene。
    video_frames: HashMap<String, VideoFrameState>,
    /// 设备像素比（物理像素 / CSS 像素）。
    scale: f32,
    /// 实验性开关：启用子树级 Scene 缓存（默认关）。
    subtree_cache_enabled: bool,
    /// 上一帧未缩放 Scene（子树切片引用其层）。
    previous_unscaled_scene: Option<Rc<Scene>>,
    /// 子树级缓存：NodeId → 上次构建的层切片与上下文。
    subtree_cache: HashMap<NodeId, CachedSubtree>,
    /// 上次构建缓存时的 DPR；变化则整表失效。
    subtree_cache_scale: Option<f32>,
    /// 是否绘制聚焦文本控件的插入光标。
    caret_visible: bool,
    /// 文本层模板缓存：LayoutBox 地址 → 以盒 rect 原点为原点的文字/装饰层。
    /// 仅在布局身份不变时有效。
    text_layer_cache: HashMap<usize, Vec<Layer>>,
    /// 当前 Scene 构建的布局身份；`None` 时不启用文本层缓存。
    text_layer_identity: Option<u64>,
    /// 诊断：最近一次带缓存构建复用的节点数 / 层数。
    last_subtree_reused_nodes: usize,
    last_subtree_reused_layers: usize,
}

/// 把一棵布局树的全部节点按 `NodeId` 建索引（稀疏安全：匿名块盒的 id 远超 DOM 范围）。
fn collect_box_index<'a>(node: &'a LayoutBox, out: &mut HashMap<NodeId, &'a LayoutBox>) {
    out.insert(node.node, node);
    for child in &node.children {
        collect_box_index(child, out);
    }
}

/// 记录一次子树构建的层切片与上下文（未启用缓存时为空操作）。
fn record_subtree_entry(
    cache: &mut Option<&mut SubtreeBuild<'_>>,
    context: Option<&SubtreeContext>,
    node: NodeId,
    start: usize,
    len: usize,
) {
    if let (Some(state), Some(context)) = (cache.as_mut().map(|state| &mut **state), context) {
        state.next_entries.insert(
            node,
            CachedSubtree {
                start: start as u32,
                len: len as u32,
                context: context.clone(),
            },
        );
    }
}

impl Default for GlyphCache {
    fn default() -> Self {
        Self::new()
    }
}

use clip::*;
use raster::*;
