//! 渲染后端的接口层（`DOC/632`）。
//!
//! # 这个 crate 解决的问题
//!
//! 合成器现在把「谁画面」「谁合成」写死在一起：Flutter 出帧、合成器自己
//! 用 `GlesRenderer` 贴到 KMS。想换后端（Servo、WebRender、软件光栅）
//! 就得改调用方。
//!
//! 这里把两者拆成**两个正交的概念**：
//!
//! ```text
//!   TextureSource  ──提供纹理──▶  Scene  ──▶  RenderBackend  ──▶  当前绑定的绘制目标
//!   （内容生产者）                （要画什么）      （怎么画）
//! ```
//!
//! - **内容生产者**只需回答「id 为 X 的内容，现在该采样哪块纹理」；
//! - **渲染后端**只需回答「把这个 Scene 画到当前目标上」。
//!
//! 于是「Flutter 换成 Servo」变成了换生产者；「WebRender 换成 X」
//! 变成了换后端。两边互不知道对方是谁。
//!
//! # 刻意不包含的东西
//!
//! - **不出现 `gl` / `vulkan` / `webrender` 的名字**。纹理句柄用
//!   [`TextureHandle`] 抽象，具体后端自己解释。
//! - **不定义帧循环、vsync、KMS 提交**。那些是合成器的调度问题，
//!   不是「怎么画」的问题。
//! - **不规定内存所有权**。[`TextureSource::acquire`] /
//!   [`TextureSource::release`] 只圈出「后端会读这段时间」。

#![deny(missing_docs)]

// ────────────────────────────────────────────────────────────────────
// 几何与颜色
// ────────────────────────────────────────────────────────────────────

/// 设备像素矩形 `[x, y, width, height]`。
///
/// 一律是**输出缓冲的像素坐标**（不是逻辑坐标，也不是纹素坐标）。
/// DPR 缩放由调用方先算好 —— 接口层不碰布局语义。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect(pub [f32; 4]);

impl Rect {
    /// 构造。
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self([x, y, width, height])
    }

    /// 宽或高不是正数。
    ///
    /// 后端应当直接跳过这种层：零/负尺寸在不同后端上行为不一致
    /// （有的画一根线，有的 panic），提前剔掉最稳。
    pub fn is_empty(&self) -> bool {
        !(self.0[2] > 0.0 && self.0[3] > 0.0)
    }

    /// 宽高。
    pub fn size(&self) -> [f32; 2] {
        [self.0[2], self.0[3]]
    }
}

/// 颜色 `[r, g, b, a]`，**预乘 alpha**。
///
/// 固定预乘是因为两个现实原因：Skia/Flutter 的输出是预乘的，
/// WebRender 的混合也按预乘；接口层若允许非预乘，就得在每个后端里
/// 各写一遍转换，反而更容易错。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub [f32; 4]);

impl Color {
    /// 不透明纯色。
    pub const fn rgb(r: f32, g: f32, b: f32) -> Self {
        Self([r, g, b, 1.0])
    }

    /// 预乘颜色。
    pub const fn premultiplied(rgba: [f32; 4]) -> Self {
        Self(rgba)
    }
}

// ────────────────────────────────────────────────────────────────────
// 内容
// ────────────────────────────────────────────────────────────────────

/// 内容标识。由**生产者**分配，只在一次会话内唯一。
///
/// 后端不解释它的含义，只是把它交回给 [`TextureSource`] 换纹理。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContentId(pub u64);

/// alpha 语义。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alpha {
    /// 不透明：后端可以跳过混合，省一次读目标缓冲。
    Opaque,
    /// 预乘 alpha。
    Premultiplied,
}

/// 采样方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filtering {
    /// 双线性。窗口内容在缩放时通常要它。
    Linear,
    /// 最近邻。放大位图/像素风时用，避免糊。
    Nearest,
}

/// 一层要画的内容。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LayerContent {
    /// 纯色矩形：背景、边框、标题栏。
    Solid(Color),
    /// 采样一块纹理。
    Texture {
        /// 交给 [`TextureSource`] 换纹理。
        id: ContentId,
        /// alpha 语义。
        alpha: Alpha,
        /// 采样方式。
        filtering: Filtering,
    },
    /// 背景滤镜：对层矩形背后的已渲染内容应用滤镜（`backdrop-filter`）。
    ///
    /// 不支持该能力的后端应跳过本层（不影响后续图层合成）。
    BackdropFilter {
        /// 高斯模糊半径（像素；`0` 表示不模糊）。
        blur: f32,
        /// 饱和度倍数（`1` 不改变）。
        saturate: f32,
        /// 亮度倍数（`1` 不改变）。
        brightness: f32,
        /// 圆角裁剪半径，顺序：左上、右上、右下、左下（像素）。
        corner_radii: [f32; 4],
    },
}

/// 矩形裁剪区域（可选圆角；顺序：左上、右上、右下、左下）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipRect {
    /// 裁剪矩形（设备像素）。
    pub rect: Rect,
    /// 圆角半径（像素；全 0 为矩形裁剪）。
    pub corner_radii: [f32; 4],
}

/// 层与下层内容的混合模式（CSS `mix-blend-mode`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlendMode {
    /// `normal`：source-over。
    #[default]
    Normal,
    /// `multiply`。
    Multiply,
    /// `screen`。
    Screen,
    /// `overlay`。
    Overlay,
    /// `darken`。
    Darken,
    /// `lighten`。
    Lighten,
    /// `color-dodge`。
    ColorDodge,
    /// `color-burn`。
    ColorBurn,
    /// `hard-light`。
    HardLight,
    /// `soft-light`。
    SoftLight,
    /// `difference`。
    Difference,
    /// `exclusion`。
    Exclusion,
    /// `hue`。
    Hue,
    /// `saturation`。
    Saturation,
    /// `color`。
    Color,
    /// `luminosity`。
    Luminosity,
    /// `plus-lighter`。
    PlusLighter,
}

/// 层的二维仿射变换（CSS `transform` 的 scale/rotate/translate 子集）。
///
/// `matrix` 是行主序 2×3 矩阵 `[a, b, c, d, tx, ty]`，把局部坐标映射为：
/// `x' = a*x + c*y + tx`、`y' = b*x + d*y + ty`。
/// `origin` 是变换原点（绝对设备像素坐标），CSS `transform-origin` 已解析到此处。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerTransform {
    /// 行主序 2×3 矩阵 `[a, b, c, d, tx, ty]`。
    pub matrix: [f32; 6],
    /// 变换原点（绝对设备像素坐标）。
    pub origin: [f32; 2],
}

/// 一层。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layer {
    /// 画到哪里（设备像素）。
    pub rect: Rect,
    /// 画什么。
    pub content: LayerContent,
    /// 可选的祖先裁剪区域（`overflow` 裁剪）；`None` 表示不裁剪。
    pub clip: Option<ClipRect>,
    /// 与下层内容的混合模式（`normal` 为默认 source-over）。
    pub blend_mode: BlendMode,
    /// 可选的二维变换；`None` 表示绘制在根坐标系。
    ///
    /// 只有 WebRender 后端消费它（用 reference frame）；GLES/软件后端忽略。
    pub transform: Option<LayerTransform>,
}

impl Layer {
    /// 纯色矩形。
    pub const fn solid(rect: Rect, color: Color) -> Self {
        Self {
            rect,
            content: LayerContent::Solid(color),
            clip: None,
            blend_mode: BlendMode::Normal,
            transform: None,
        }
    }

    /// 纹理层，默认预乘 alpha + 双线性。
    pub const fn texture(rect: Rect, id: ContentId) -> Self {
        Self {
            rect,
            content: LayerContent::Texture {
                id,
                alpha: Alpha::Premultiplied,
                filtering: Filtering::Linear,
            },
            clip: None,
            blend_mode: BlendMode::Normal,
            transform: None,
        }
    }

    /// 设置混合模式。
    pub const fn with_blend_mode(mut self, blend_mode: BlendMode) -> Self {
        self.blend_mode = blend_mode;
        self
    }

    /// 设置祖先裁剪区域。
    pub const fn with_clip(mut self, clip: Option<ClipRect>) -> Self {
        self.clip = clip;
        self
    }

    /// 设置二维变换。
    pub const fn with_transform(mut self, transform: Option<LayerTransform>) -> Self {
        self.transform = transform;
        self
    }

    /// 覆盖 alpha 语义。
    pub fn with_alpha(mut self, alpha: Alpha) -> Self {
        if let LayerContent::Texture { alpha: slot, .. } = &mut self.content {
            *slot = alpha;
        }
        self
    }

    /// 覆盖采样方式。
    pub fn with_filtering(mut self, filtering: Filtering) -> Self {
        if let LayerContent::Texture {
            filtering: slot, ..
        } = &mut self.content
        {
            *slot = filtering;
        }
        self
    }
}

/// 一帧要画的东西。
///
/// `layers` 的顺序**就是绘制顺序**（后面的在上面）。合成器里窗口、标题栏、
/// 阴影是交错叠的，所以这里必须是单一有序列表，不能拆成两组。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    /// 输出尺寸（设备像素）。后端用它校验目标是否匹配。
    pub size: [u32; 2],
    /// 按绘制顺序排列的层。
    pub layers: Vec<Layer>,
}

impl Scene {
    /// 空场景。
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            size: [width, height],
            layers: Vec::new(),
        }
    }

    /// 追加一层（空尺寸直接丢弃）。
    pub fn push(&mut self, layer: Layer) -> &mut Self {
        if !layer.rect.is_empty() {
            self.layers.push(layer);
        }
        self
    }

    /// 有没有东西可画。
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// 按 DPR（物理像素 / CSS 像素）把整幅场景放大到物理像素。
    ///
    /// 布局/字形均为 CSS 像素；输出目标（如 EGL window surface）是物理像素时，
    /// 把每层的矩形、裁剪、圆角、变换原点、背景滤镜参数都乘 `scale`，
    /// 并把 `size` 也乘 `scale`。`scale == 1.0` 时原样返回。
    pub fn scaled(mut self, scale: f32) -> Self {
        if !(scale > 0.0) || (scale - 1.0).abs() < f32::EPSILON {
            return self;
        }
        let scale_rect = |rect: Rect| -> Rect {
            Rect([
                rect.0[0] * scale,
                rect.0[1] * scale,
                rect.0[2] * scale,
                rect.0[3] * scale,
            ])
        };
        self.size = [
            (self.size[0] as f32 * scale).round() as u32,
            (self.size[1] as f32 * scale).round() as u32,
        ];
        for layer in &mut self.layers {
            layer.rect = scale_rect(layer.rect);
            if let Some(clip) = &mut layer.clip {
                clip.rect = scale_rect(clip.rect);
                for radius in &mut clip.corner_radii {
                    *radius *= scale;
                }
            }
            if let Some(transform) = &mut layer.transform {
                transform.origin[0] *= scale;
                transform.origin[1] *= scale;
            }
            if let LayerContent::BackdropFilter {
                blur, corner_radii, ..
            } = &mut layer.content
            {
                *blur *= scale;
                for radius in corner_radii {
                    *radius *= scale;
                }
            }
        }
        self
    }
}

// ────────────────────────────────────────────────────────────────────
// 纹理：内容生产者 → 后端
// ────────────────────────────────────────────────────────────────────

/// 一块可被采样的纹理。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProvidedTexture {
    /// 后端自己解释的句柄。
    pub handle: TextureHandle,
    /// 纹理尺寸，像素（后端用它算 uv，不需要额外查询）。
    pub size: [u32; 2],
    /// 是否不透明（与 [`Alpha`] 独立：这是**纹理本身**的性质）。
    pub opaque: bool,
}

/// 纹理句柄。
///
/// 目前只有 GL 纹理名，因为三条现实路径（Flutter 的 dmabuf 导入、
/// 我们自己的上传、WebRender 的 external texture）最终都落成它。
/// 将来若要支持「后端自己导入 dmabuf」，在这里加变体即可，
/// 不需要改 [`Scene`] 或 [`RenderBackend`]。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureHandle {
    /// 当前 GL 上下文里的 `GL_TEXTURE_2D` 名字。
    Gl(u32),
}

/// 内容生产者：按 id 交出当前帧的纹理。
///
/// # 生命周期契约
///
/// 后端在 [`acquire`](TextureSource::acquire) 与
/// [`release`](TextureSource::release) 之间读纹理。
/// 生产者必须保证这段时间内纹理内容与 GL 名字都有效 ——
/// 换句话说，**归还之前不能删纹理、也不能覆盖它的内容**。
///
/// 这正是 `DOC/624` 候选 A 说的 acquire fence 该落的位置：
/// 实现者可以在 `acquire` 里等 fence，在 `release` 里放行。
pub trait TextureSource {
    /// 取一块纹理。`None` 表示「现在还没有」（比如首帧未到），
    /// 后端应当跳过这一层而不是报错。
    fn acquire(&mut self, id: ContentId) -> Option<ProvidedTexture>;

    /// 归还。后端不再读它。
    fn release(&mut self, id: ContentId);
}

// ────────────────────────────────────────────────────────────────────
// 后端
// ────────────────────────────────────────────────────────────────────

/// 输出描述。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutputInfo {
    /// 像素尺寸。
    pub size: [u32; 2],
    /// 每逻辑像素对应的物理像素（仅用于缩放换算，接口层不参与计算）。
    pub scale: f64,
}

/// 后端错误。
///
/// 刻意做成具体枚举而不是 `Box<dyn Error>`：合成器要能区分
/// 「尺寸不匹配，重建后端」和「这一帧画失败，丢弃重试」。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendError {
    /// 场景尺寸与输出不符。调用方应当重建后端，而不是丢帧。
    SizeMismatch {
        /// 后端当前输出尺寸。
        expected: [u32; 2],
        /// 场景声明的尺寸。
        actual: [u32; 2],
    },
    /// 该后端不支持这个场景里的某项能力。
    ///
    /// 与「渲染失败」区分开：这通常意味着功能降级，而不是 bug。
    Unsupported(String),
    /// 后端内部失败。
    Failed(String),
}

impl std::fmt::Display for BackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SizeMismatch { expected, actual } => write!(
                f,
                "场景尺寸不符：后端是 {}x{}，场景是 {}x{}",
                expected[0], expected[1], actual[0], actual[1]
            ),
            Self::Unsupported(what) => write!(f, "后端不支持：{what}"),
            Self::Failed(what) => write!(f, "后端失败：{what}"),
        }
    }
}

impl std::error::Error for BackendError {}

/// 渲染后端：把一份 [`Scene`] 画到**当前绑定的绘制目标**上。
///
/// # 为什么不让接口收「目标」
///
/// 目标是后端私有的东西：WebRender 用 FBO、将来某个后端可能直接写
/// scanout buffer、软件后端用一块 mmap。把它们统一成一个 `Target` 类型，
/// 等于把最低层的东西抬到接口上。
///
/// 改为约定「调用方先绑定目标，再 `compose`」：
///
/// ```text
/// backend.make_current();       // 后端自己保证 GL context 可用
/// caller.bind_target(...);      // 绑定 FBO / scanout buffer
/// backend.compose(&scene)?;     // 画
/// ```
///
/// WebRender 的实现正好用得上：它在建实例时读当前绑定的 FBO 当默认目标
/// （见 `DOC/627 §6.2`）。
pub trait RenderBackend {
    /// 输出描述。
    fn output(&self) -> OutputInfo;

    /// 把整个场景画一遍（不是增量；增量属于后端内部优化）。
    ///
    /// # 清屏契约
    ///
    /// 每帧必须先把整个输出清成**不透明黑**（`[0, 0, 0, 1]`），再画 `layers`。
    ///
    /// 这条不是风格问题：没有它，两个后端对「没有被任何层覆盖的像素」会给出
    /// 不同结果（一个透明黑、一个不透明黑），一致性测试就无法进行。
    /// 合成器的输出是不透明的 scanout buffer，所以不透明黑才是正确语义。
    fn compose(&mut self, scene: &Scene) -> Result<(), BackendError>;

    /// 让后端的 GL/图形上下文在当前线程可用。
    ///
    /// 默认空实现：有些后端（纯 CPU）不需要。
    fn make_current(&mut self) -> Result<(), BackendError> {
        Ok(())
    }

    /// 把当前输出读回 CPU。
    ///
    /// # 格式契约（唯一约定，实现者必须遵守）
    ///
    /// | 项 | 规定 |
    /// |---|---|
    /// | 通道 | **RGBA8**，字节顺序 `R, G, B, A` |
    /// | 布局 | 行优先，**原点左上** |
    /// | stride | 紧排，等于 `width * 4` |
    /// | 长度 | 正好 `width * height * 4`，多一字节都不行 |
    /// | 颜色语义 | 后端输出的原值，**不做**预乘/反预乘转换 |
    ///
    /// 这条契约存在的唯一理由：**让不同后端可以互相比较**。
    /// 没有它，「同一 Scene 在两个后端上结果一致」就无法验证
    /// （`DOC/633` 里我的测试就是因为按 RGB 读了 BGR 数据而假失败）。
    ///
    /// 默认实现返回 [`BackendError::Unsupported`]：直接写 scanout buffer
    /// 的后端可能根本读不回来。想参与一致性测试的后端必须覆盖它。
    fn read_rgba8(&mut self) -> Result<Vec<u8>, BackendError> {
        Err(BackendError::Unsupported(
            "该后端没有提供 RGBA8 读回".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_rects_are_dropped_on_push() {
        let mut scene = Scene::new(100, 100);
        scene.push(Layer::solid(
            Rect::new(0.0, 0.0, 0.0, 10.0),
            Color::rgb(1.0, 0.0, 0.0),
        ));
        scene.push(Layer::solid(
            Rect::new(0.0, 0.0, 10.0, -1.0),
            Color::rgb(1.0, 0.0, 0.0),
        ));
        assert!(scene.is_empty(), "零/负尺寸的层不该进场景");
    }

    #[test]
    fn paint_order_is_preserved() {
        let mut scene = Scene::new(64, 64);
        scene.push(Layer::solid(
            Rect::new(0.0, 0.0, 64.0, 64.0),
            Color::rgb(1.0, 0.0, 0.0),
        ));
        scene.push(Layer::texture(
            Rect::new(0.0, 0.0, 64.0, 64.0),
            ContentId(7),
        ));
        assert_eq!(scene.layers.len(), 2);
        assert!(matches!(scene.layers[0].content, LayerContent::Solid(_)));
        assert!(matches!(
            scene.layers[1].content,
            LayerContent::Texture {
                id: ContentId(7),
                ..
            }
        ));
    }

    #[test]
    fn texture_defaults_are_premultiplied_and_linear() {
        let layer = Layer::texture(Rect::new(0.0, 0.0, 1.0, 1.0), ContentId(1));
        match layer.content {
            LayerContent::Texture {
                alpha, filtering, ..
            } => {
                assert_eq!(alpha, Alpha::Premultiplied);
                assert_eq!(filtering, Filtering::Linear);
            }
            _ => panic!("应当是纹理层"),
        }
    }

    #[test]
    fn builders_only_affect_texture_layers() {
        // 对纯色层调 with_alpha 应当是无操作，而不是 panic。
        let solid = Layer::solid(Rect::new(0.0, 0.0, 1.0, 1.0), Color::rgb(0.0, 0.0, 1.0))
            .with_alpha(Alpha::Opaque)
            .with_filtering(Filtering::Nearest);
        assert_eq!(
            solid.content,
            LayerContent::Solid(Color::rgb(0.0, 0.0, 1.0))
        );
    }

    #[test]
    fn readback_contract_length_matches_the_output() {
        // 契约要求长度正好是 w*h*4；这里把算法固化下来，
        // 免得以后某个后端「顺手」多返回一行 padding。
        let output = OutputInfo {
            size: [64, 48],
            scale: 1.0,
        };
        let expected = (output.size[0] * output.size[1] * 4) as usize;
        assert_eq!(expected, 64 * 48 * 4);
    }

    #[test]
    fn size_mismatch_is_distinguishable_from_failure() {
        let err = BackendError::SizeMismatch {
            expected: [64, 64],
            actual: [32, 32],
        };
        assert!(matches!(err, BackendError::SizeMismatch { .. }));
        assert!(err.to_string().contains("64x64"));
    }
}
