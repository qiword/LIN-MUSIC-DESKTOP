//! 端口层（Ports）：领域核心与外界交互的纯 Trait 契约与纯值类型。
//!
//! 只依赖 `core` / `domain` 与零依赖 crate，不碰图形 API / 文件系统，
//! 不回指 `services` / `adapter_*`。
//!
//! - 渲染出站端口：`ports_render::{RenderBackend, TextureSource, Scene, ...}`；
//! - 宿主调用端口：`HostInvoke`（`__zenithHostInvoke` 的 Rust 侧回调）；
//! - 资产解析端口：`AssetStore`；
//! - 字体端口：`FontProvider`；
//! - 整形端口：`TextShaper`；
//! - 样式端口：`StyleEngine`；
//! - 布局端口：`LayoutEngine`。
//!
//! 画布 2D 不在此抽 trait：调用方仅在 `services` 内部，后端也属内部实现。

use std::cell::RefCell;
use std::rc::Rc;

// 渲染出站端口统一从本地 `ports_render` 转出，保持公共类型身份。
pub use crate::ports_render::*;

/// 一次合成的结果（三态，区分「已上屏」「暂缓重试」与「真失败」）。
///
/// 遮挡、无 drawable、节流都属于暂缓重试，不应与真正的后端错误混在一起，
/// 否则调用方容易误判并引发无意义重试循环。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrawOutcome {
    /// 本帧已提交上屏。
    Presented,
    /// 本帧暂缓：无 drawable / 被遮挡 / 等下帧重试；不是错误。
    Deferred,
    /// 本帧被直接跳过（如无需重绘）。
    Skipped,
}

use crate::core::PointerKind;
use crate::domain::document::Document;
use crate::domain::layout::LayoutTree;
use crate::domain::style::{
    AnimationSpec, ComputedStyle, FontFeatureSetting, FontKerning, FontStyle, FontVariantNumeric,
};
use crate::domain::text::{FontId, ShapedText};

/// 宿主调用处理器：`(命令名, JSON 负载) -> Ok(JSON 结果) | Err(文本)`。
pub type HostInvoke = Rc<RefCell<dyn FnMut(&str, &str) -> Result<String, String>>>;

/// 资产解析端口：URL 或相对路径 → 资产字节。
///
/// 实现者可以是内嵌的 [`crate::assets::MemoryAssets`] 或磁盘资产根；
/// `glyphs` / `image` 只认本端口，不直接 `std::fs`。
pub trait AssetStore {
    /// 按 `app://` URL 或相对路径解析资产字节。
    fn resolve(&self, url: &str) -> Option<&[u8]>;

    /// 资产是否来自内存（内嵌）——决定缓存有效性。
    fn is_memory(&self) -> bool {
        false
    }
}

/// 字体端口：文本整形与字形光栅化的能力边界。
///
/// 使布局单测可注入假字体实现，不依赖 `fontdb`/`swash`。
pub trait FontProvider {
    /// 字体句柄（`FontId` 的内部 id）。
    type FontId: Copy;

    /// 返回第一个已加载字体。
    fn first_font(&self) -> Option<Self::FontId>;

    /// 按家族名查询字体。
    fn query_font(&self, family: &str) -> Option<Self::FontId>;

    /// 整形一段文本（返回带像素单位的字形序列与度量）。
    fn shape(&self, font: Self::FontId, text: &str, font_size: f32) -> Option<ShapedRun>;
}

/// 与 `domain` 无关的最小整形结果（供端口返回；具体类型由 `services::text` 实现）。
#[derive(Clone, Debug, PartialEq)]
pub struct ShapedRun {
    /// 水平总前进量（像素）。
    pub width: f32,
    /// 行高度量（像素，> 0）。
    pub height: f32,
    /// 字形个数。
    pub glyph_count: usize,
}

/// 指针动作的便捷构造：把端口上的事件种类转成 [`crate::core::Action::Pointer`]。
pub fn pointer_action(x: f32, y: f32, kind: PointerKind) -> crate::core::Action {
    crate::core::Action::Pointer { x, y, kind }
}

/// 文本整形端口：布局层依赖的能力（字体查询 + 带样式整形）。
///
/// 布局层只依赖本 trait，不直接依赖具体字体引擎。
pub trait TextShaper {
    /// 按家族名 + 字重 + 字形 + 字宽选择最接近的字体面。
    fn query_font_with_style(
        &self,
        family: &str,
        weight: f32,
        style: FontStyle,
        stretch: f32,
    ) -> Option<FontId>;

    /// 带样式属性的单行整形（字距、词距、数字特性、kerning、额外特性）。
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
    ) -> Option<ShapedText>;

    /// 同 [`Self::shape_styled`]，但给定该元素的用户回退字体链（CSS `font-family`
    /// 列表中主字体之后可解析出的字体）。
    ///
    /// 主字体缺字时先按 `fallbacks` 顺序逐字符回退，再轮到引擎全局回退与按需发现。
    /// 默认实现忽略回退链。
    #[allow(clippy::too_many_arguments)]
    fn shape_styled_with_fallbacks(
        &self,
        font: FontId,
        _fallbacks: &[FontId],
        text: &str,
        font_size: f32,
        letter_spacing: f32,
        word_spacing: f32,
        variant: FontVariantNumeric,
        kerning: FontKerning,
        extra_features: &[FontFeatureSetting],
    ) -> Option<ShapedText> {
        self.shape_styled(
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
}

/// 样式引擎端口：解析 CSS 并计算每个元素的 [`ComputedStyle`]。
///
/// `Sheet` 是引擎自定的已解析样式表句柄。
pub trait StyleEngine {
    /// 已解析的样式表句柄。
    type Sheet;

    /// 解析一段 CSS 文本。
    fn parse_sheet(&self, css: &str) -> Self::Sheet;

    /// 计算样式：返回 `document.len()` 长度的槽位（非元素为 `None`），沿 DOM 前序。
    fn compute_styles(
        &self,
        document: &Document,
        sheets: &[&Self::Sheet],
        viewport: (f32, f32),
    ) -> Vec<Option<ComputedStyle>>;
}

/// 布局引擎端口：文档 + 样式表 + 视口 → 布局树（可实现增量/缓存）。
pub trait LayoutEngine {
    /// 已解析的样式表句柄（与样式引擎一致）。
    type Sheet;

    /// 布局一帧，返回本帧布局树（借用至下次调用）。
    fn layout<'a>(
        &'a mut self,
        document: &Document,
        sheets: &[&Self::Sheet],
        viewport: (f32, f32),
        text: Option<&dyn TextShaper>,
        default_font: Option<FontId>,
    ) -> &'a LayoutTree;

    /// 与 [`Self::layout`] 相同，并额外返回上一帧构建 Scene 时所用布局树，
    /// 以及「布局树分配代际」（仅在布局树被重建、新分配盒时递增；原地平移不变）。
    ///
    /// 供子树级 Scene 缓存做当前树与上一帧树的比对。默认实现没有历史树（返回 `None`）、
    /// 代际为 `0`；带回退缓存的引擎在真正重算时保留被替换的旧树，命中缓存时返回 `Some(当前树)`。
    fn layout_with_previous<'a>(
        &'a mut self,
        document: &Document,
        sheets: &[&Self::Sheet],
        viewport: (f32, f32),
        text: Option<&dyn TextShaper>,
        default_font: Option<FontId>,
    ) -> (&'a LayoutTree, Option<&'a LayoutTree>, u64) {
        (
            self.layout(document, sheets, viewport, text, default_font),
            None,
            0,
        )
    }

    /// 设置设备像素比（供布局做设备像素取整；默认实现忽略）。
    fn set_scale(&mut self, _scale: f32) {}

    /// 各节点的 CSS 动画参数（与节点 id 对齐的列表，`None` 表示无动画）。
    /// 供 `RuntimeSession` 的 CSS 动画引擎每帧推进。
    fn animation_specs(&self) -> Vec<(u32, Option<AnimationSpec>)> {
        Vec::new()
    }
}
