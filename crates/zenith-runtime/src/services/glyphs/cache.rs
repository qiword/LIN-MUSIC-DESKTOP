//! GlyphCache 构造、scale / 子树缓存开关、资产与字形/图片缓存管理。

use super::*;

// 诊断计数器（ZEN_SCENE_PROBE）：图片缓存命中/未命中/淘汰次数。
pub(super) static IMAGE_CACHE_HIT: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
pub(super) static IMAGE_CACHE_MISS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
pub(super) static IMAGE_CACHE_SWEEP: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// 图片缓存键是否属于某个 URL（键形如 `prefix:{url}:...` / `size:{url}`）。
///
/// 只有嵌入 URL 的键会随 URL 失效；rounded/shadow/svg 与 URL 无关。
fn image_cache_key_references_url(key: &str, url: &str) -> bool {
    const PREFIXES: [&str; 5] = ["image:", "image-blur:", "dropshadow:", "bg:", "size:"];
    for prefix in PREFIXES {
        if let Some(rest) = key.strip_prefix(prefix)
            && let Some(after) = rest.strip_prefix(url)
            && (after.is_empty() || after.starts_with(':'))
        {
            return true;
        }
    }
    false
}

/// 图片条目权重（与 `ImageWeightScale` 一致）；负缓存 `None` 按最小权重。
#[inline]
fn image_entry_weight(entry: &Option<ImageEntry>) -> usize {
    match entry {
        Some(found) => found.bytes.max(MIN_ITEM_WEIGHT),
        None => MIN_ITEM_WEIGHT,
    }
}

/// 字形条目权重（与 `GlyphWeightScale` 一致）。
#[inline]
fn glyph_entry_weight(entry: &Option<GlyphEntry>) -> usize {
    match entry {
        Some(found) => found.bytes.max(MIN_ITEM_WEIGHT),
        None => MIN_ITEM_WEIGHT,
    }
}

impl GlyphCache {
    /// 新建空缓存。
    pub fn new() -> Self {
        Self {
            next_id: 1,
            entries: glyph_cache_storage(),
            pending: Vec::new(),
            retired: Vec::new(),
            disk_roots: crate::services::asset_store::DiskAssetStore::default(),
            memory_assets: None,
            asset_store: None,
            remote_assets: remote_asset_cache(),
            remote_attempted: std::collections::HashSet::new(),
            pending_remote_urls: Vec::new(),
            image_entries: image_cache_storage(),
            image_sizes: HashMap::new(),
            canvas_entries: HashMap::new(),
            video_frames: HashMap::new(),
            scale: 1.0,
            subtree_cache_enabled: false,
            previous_unscaled_scene: None,
            subtree_cache: HashMap::new(),
            subtree_cache_scale: None,
            caret_visible: true,
            text_layer_cache: HashMap::new(),
            text_layer_identity: None,
            last_subtree_reused_nodes: 0,
            last_subtree_reused_layers: 0,
        }
    }

    /// 测试钩子：把三处字节权重缓存的容量改小，避免单测填充 64MB。
    #[cfg(test)]
    pub(super) fn set_cache_limits_for_test(
        &mut self,
        image_bytes: usize,
        glyph_bytes: usize,
        remote_bytes: usize,
    ) {
        let cap = |bytes: usize| {
            std::num::NonZeroUsize::new(bytes.max(1)).unwrap_or(std::num::NonZeroUsize::MIN)
        };
        self.image_entries.resize(cap(image_bytes));
        self.entries.resize(cap(glyph_bytes));
        self.remote_assets.resize(cap(remote_bytes));
    }

    /// 测试钩子：当前各缓存权重（字节）之和。
    #[cfg(test)]
    pub(super) fn cache_weights_for_test(&self) -> (usize, usize, usize) {
        (
            self.image_entries.weight(),
            self.entries.weight(),
            self.remote_assets.weight(),
        )
    }

    /// 子树缓存失效的**统一入口**：清层切片缓存、上一帧 Scene 与 DPR 标记。
    ///
    /// 任何会让「上一帧 Scene 的层切片不再可复用」的变更（DPR / 光标相位 /
    /// 开关 / 资产/远程图片 / 首帧构建）都应调它，避免各处漏清。
    pub(super) fn invalidate_subtree_cache(&mut self) {
        self.subtree_cache.clear();
        self.previous_unscaled_scene = None;
        self.subtree_cache_scale = None;
    }

    /// 设置设备像素比（DPR = 物理像素 / CSS 像素）。
    ///
    /// 字形按 `font_size * scale` 栅格化；scale 变化时清空全部缓存（旧位图与
    /// 不含 scale 的贴图键会与新 DPR 不匹配）。
    pub fn set_scale(&mut self, scale: f32) {
        if scale.is_finite() && scale > 0.0 && (self.scale - scale).abs() > f32::EPSILON {
            self.scale = scale;
            self.retire_all_glyph_images();
            self.retire_all_image_entries();
            self.image_sizes.clear();
            // 子树缓存按旧 DPR 栅格化，一并作废。
            self.invalidate_subtree_cache();
            self.text_layer_cache.clear();
            self.text_layer_identity = None;
        }
    }

    /// 标记当前 Scene 构建的布局身份：身份变化时清空文本层模板缓存；
    /// 滚动快路径只平移坐标、身份不变时复用。
    pub fn begin_scene_identity(&mut self, identity: u64) {
        if self.text_layer_identity != Some(identity) {
            self.text_layer_identity = Some(identity);
            self.text_layer_cache.clear();
        }
    }

    /// 实验性开关：启用子树级 Scene 缓存（默认关）。
    ///
    /// 开启后对「相对上一帧 LayoutBox 全等且祖先上下文一致」的子树复用上一帧 Scene 的层切片。
    /// 切换开关会清空全部缓存状态。
    pub fn set_subtree_cache_enabled(&mut self, enabled: bool) {
        if self.subtree_cache_enabled != enabled {
            self.subtree_cache_enabled = enabled;
            self.invalidate_subtree_cache();
            self.last_subtree_reused_nodes = 0;
            self.last_subtree_reused_layers = 0;
        }
    }

    /// 子树级 Scene 缓存是否开启。
    pub fn subtree_cache_enabled(&self) -> bool {
        self.subtree_cache_enabled
    }

    /// 诊断：最近一次带缓存构建复用的 (节点数, 层数)。
    pub fn last_subtree_reuse(&self) -> (usize, usize) {
        (
            self.last_subtree_reused_nodes,
            self.last_subtree_reused_layers,
        )
    }

    /// 当前设备像素比。
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// 设置插入光标闪烁相位（显示/隐藏）；相位变化时清空子树缓存（旧切片含旧相位）。
    pub fn set_caret_visible(&mut self, visible: bool) {
        if self.caret_visible != visible {
            self.caret_visible = visible;
            self.invalidate_subtree_cache();
        }
    }

    /// 添加一个资源根目录（用于解析 `background-image` / `<img>` 的相对路径）。
    pub fn add_asset_root(&mut self, root: impl Into<PathBuf>) {
        self.disk_roots.add_root(root.into());
    }

    /// 清空资源根目录。
    pub fn clear_asset_roots(&mut self) {
        self.disk_roots.clear_roots();
    }

    /// 设置资产端口（[`crate::ports::AssetStore`]）：图片资源解析优先向端口询问。
    pub fn set_asset_store(&mut self, store: Box<dyn AssetStore>) {
        self.asset_store = Some(store);
        self.retire_all_image_entries();
        self.image_sizes.clear();
    }

    /// 设置构建期内嵌的内存资产表，优先从内存表取字节。
    pub fn set_memory_assets(&mut self, assets: MemoryAssets) {
        self.memory_assets = Some(assets);
        // 资产来源改变，清空图片尺寸/贴图缓存，避免命中旧路径的结果。
        self.retire_all_image_entries();
        self.image_sizes.clear();
    }

    /// 注入已下载完成的远程图片（完整 URL → 字节）。
    ///
    /// 失效该 URL 的尺寸/贴图缓存（首次渲染可能缓存了 `None` 负结果）；
    /// 返回 `true` 表示有新图可用，宿主应重绘。
    pub fn register_remote_image(&mut self, url: &str, bytes: Vec<u8>) -> bool {
        if bytes.is_empty() {
            return false;
        }
        // 已收到该 URL 的字节：不再是「已尝试未完成」，允许其在 LRU 淘汰后重新派发下载。
        self.remote_attempted.remove(url);
        if self
            .remote_assets
            .get(url)
            .is_some_and(|existing| existing.as_slice() == bytes.as_slice())
        {
            return false;
        }
        // `put_with_weight` 会按字节权重 LRU 自动淘汰最旧条目；单张超预算返回 `Err`（不缓存）。
        if self.remote_assets.put_with_weight(url.to_owned(), bytes).is_err() {
            // 单张超过远程图片预算：不缓存，不影响其它条目。
        }
        // 只失效该 URL 自己的尺寸/贴图缓存，避免全清导致封面陆续到达时反复重光栅。
        // 先收集要删的键（迭代器只可读），再 pop 并记录 retired 的 ContentId。
        self.image_sizes
            .retain(|key, _| !image_cache_key_references_url(key, url));
        self.retire_image_entries_matching(|key| image_cache_key_references_url(key, url));
        self.invalidate_subtree_cache();
        true
    }

    /// 取走自上次调用以来发现、尚未下载的远程图片 URL（宿主据此派发下载）。
    pub fn take_pending_remote_urls(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_remote_urls)
    }

    /// 记录一个需要下载的远程图片 URL（未尝试过才入队）。
    ///
    /// `remote_attempted` 有容量上限（`REMOTE_ATTEMPTED_LIMIT`）：超限时任意清一半，
    /// 避免动态 URL / 下载失败的 URL 使集合无限增长。
    pub(super) fn note_remote_image_url(&mut self, url: &str) {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return;
        }
        if self.remote_assets.contains(url) {
            return;
        }
        if self
            .remote_attempted
            .len()
            >= REMOTE_ATTEMPTED_LIMIT
            && !self.remote_attempted.contains(url)
        {
            let drop_count = self.remote_attempted.len() / 2;
            let remove: Vec<String> = self
                .remote_attempted
                .iter()
                .take(drop_count)
                .cloned()
                .collect();
            for old in remove {
                self.remote_attempted.remove(&old);
            }
        }
        if self.remote_attempted.insert(url.to_owned()) {
            self.pending_remote_urls.push(url.to_owned());
        }
    }

    /// 查询图片的固有像素尺寸（必要时登记远程下载）。
    ///
    /// 本地资产/已下载远程图直接读字节；未知的 http(s) 图片会登记待下载。
    pub fn intrinsic_image_size(&mut self, url: &str) -> Option<(u32, u32)> {
        self.source_size(url)
    }

    /// 已缓存的图片 / 圆角贴图数量。
    pub fn cached_image_count(&self) -> usize {
        self.image_entries.len()
    }

    /// 已缓存的图片固有尺寸条目数（`size:{url}`）。
    pub fn image_sizes_count(&self) -> usize {
        self.image_sizes.len()
    }

    /// 图片尺寸缓存插入：超限时清掉任意一半条目（负结果条目后续会重新查询）。
    ///
    /// `image_sizes` 无帧代际 LRU，动态 URL 下用容量上限防止无限增长。
    pub(super) fn image_size_cache_insert(&mut self, key: String, size: Option<(u32, u32)>) {
        if self.image_sizes.len() >= IMAGE_SIZE_CACHE_LIMIT && !self.image_sizes.contains_key(&key)
        {
            let drop_count = self.image_sizes.len() / 2;
            let remove: Vec<String> = self.image_sizes.keys().take(drop_count).cloned().collect();
            for old in remove {
                self.image_sizes.remove(&old);
            }
        }
        self.image_sizes.insert(key, size);
    }

    /// 注入一个 `<canvas>` 元素的最新渲染结果。
    ///
    /// revision 与上次相同则复用已有纹理；否则用同一 ContentId 更新像素并加入待上传队列。
    /// 同一 `node_id` 始终复用同一 ContentId，使后端可释放旧纹理（否则 GPU 纹理累积）。
    pub fn set_canvas(
        &mut self,
        node_id: NodeId,
        width: u32,
        height: u32,
        rgba: &[u8],
        revision: u64,
    ) {
        if let Some((_, old_revision, old_w, old_h)) = self.canvas_entries.get(&node_id).copied()
            && old_revision == revision
            && old_w == width
            && old_h == height
        {
            return;
        }
        // 复用已有 ContentId；仅首次分配新 ID。
        let content = if let Some((id, _, _, _)) = self.canvas_entries.get(&node_id).copied() {
            // 同一帧内若重复 set（revision 连续变化），pending 里只保留最新一条。
            self.pending.retain(|(cid, _)| *cid != id);
            id
        } else {
            let id = ContentId(self.next_id);
            self.next_id += 1;
            id
        };
        self.pending.push((
            content,
            GlyphImage {
                width,
                height,
                pixels: rgba.to_vec(),
            },
        ));
        self.canvas_entries
            .insert(node_id, (content, revision, width, height));
    }

    /// 图片缓存查询（命中时 `clru` 会把键移到 LRU 队头）。
    ///
    /// 返回 `Some(entry)` 表示键已缓存（`None` 表示无贴图结果，如无法解码）；
    /// `None` 表示未缓存。
    pub(super) fn image_cache_get(&mut self, key: &str) -> Option<Option<ImageEntry>> {
        match self.image_entries.get(key) {
            Some(entry) => {
                IMAGE_CACHE_HIT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Some(*entry)
            }
            None => {
                IMAGE_CACHE_MISS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if *debug_flags::CACHE_DEBUG {
                    eprintln!("[cache-miss] {key}");
                }
                None
            }
        }
    }

    /// 图片缓存插入：按字节权重 LRU 淘汰（手动腾容并记录被淘汰的 ContentId）。
    ///
    /// 单条贴图超过总预算时按“不缓存”处理（本帧仍用刚生成的贴图），
    /// 不 panic、不清空其它条目。
    pub(super) fn image_cache_insert(&mut self, key: String, entry: Option<ImageEntry>) {
        let cap = self.image_entries.capacity();
        let new_weight = image_entry_weight(&entry);
        if new_weight >= cap {
            // 单张超过总预算：不缓存，不驱逐其它条目。
            IMAGE_CACHE_SWEEP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        // 覆盖同 key：先移除旧值（旧 ContentId 也要回收）。
        if let Some(Some(old)) = self.image_entries.pop(key.as_str()) {
            self.retired.push(old.content);
        }
        // 手动腾容，确保 put_with_weight 不丢归还的 entry；被淘汰条目的 ContentId 记录 retired。
        while self.image_entries.len() + self.image_entries.weight() + new_weight >= cap {
            let Some((_, value)) = self.image_entries.pop_back() else {
                break;
            };
            if let Some(old) = value {
                self.retired.push(old.content);
            }
        }
        if self.image_entries.put_with_weight(key, entry).is_err() {
            IMAGE_CACHE_SWEEP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// 字形缓存命中（`clru` `get` 会把键移到 LRU 队头）。
    pub(super) fn glyph_cache_get(&mut self, key: &GlyphKey) -> Option<Option<GlyphEntry>> {
        self.entries.get(key).copied()
    }

    /// 字形缓存插入：按字节权重 LRU 淘汰（手动腾容并记录被淘汰的 ContentId）。
    pub(super) fn glyph_cache_insert(&mut self, key: GlyphKey, entry: Option<GlyphEntry>) {
        let cap = self.entries.capacity();
        let new_weight = glyph_entry_weight(&entry);
        if new_weight >= cap {
            // 单张超过字形预算：不缓存，不驱逐其它条目。
            return;
        }
        if let Some(Some(old)) = self.entries.pop(&key) {
            self.retired.push(old.content);
        }
        while self.entries.len() + self.entries.weight() + new_weight >= cap {
            let Some((_, value)) = self.entries.pop_back() else {
                break;
            };
            if let Some(old) = value {
                self.retired.push(old.content);
            }
        }
        if self.entries.put_with_weight(key, entry).is_err() {
            // 单张超过字形预算：不缓存，不影响其它条目。
        }
    }

    /// 把全部图片缓存条目的 ContentId 记入 retired 并清空缓存。
    fn retire_all_image_entries(&mut self) {
        self.retired.extend(
            self.image_entries
                .iter()
                .filter_map(|(_, value)| value.as_ref().map(|entry| entry.content)),
        );
        self.image_entries.clear();
    }

    /// 把全部字形缓存条目的 ContentId 记入 retired 并清空缓存。
    fn retire_all_glyph_images(&mut self) {
        self.retired.extend(
            self.entries
                .iter()
                .filter_map(|(_, value)| value.as_ref().map(|entry| entry.content)),
        );
        self.entries.clear();
    }

    /// 按谓词移除图片缓存条目（命中谓词的 key），被移除条目的 ContentId 记入 retired。
    fn retire_image_entries_matching(&mut self, matches: impl Fn(&str) -> bool) {
        let keys: Vec<String> = self
            .image_entries
            .iter()
            .filter(|(key, _)| matches(key.as_str()))
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            if let Some(Some(entry)) = self.image_entries.pop(key.as_str()) {
                self.retired.push(entry.content);
            }
        }
    }

    /// 取出并清空新生成的字形图像（交给渲染后端上传）。
    pub fn take_pending_images(&mut self) -> Vec<(ContentId, GlyphImage)> {
        std::mem::take(&mut self.pending)
    }

    /// 收敛判定/诊断：尚未被取走的上传图像数（`pending`）。
    pub fn pending_image_count(&self) -> usize {
        self.pending.len()
    }

    /// 收敛判定/诊断：尚未被取走的退役纹理数（`retired`）。
    pub fn retired_image_count(&self) -> usize {
        self.retired.len()
    }

    /// 取出并清空被 LRU 淘汰/覆盖的 ContentId（宿主应让渲染后端释放对应纹理）。
    pub fn take_retired_images(&mut self) -> Vec<ContentId> {
        std::mem::take(&mut self.retired)
    }

    /// 已缓存条目数量（含无位图的空白字形）。
    pub fn cached_glyph_count(&self) -> usize {
        self.entries.len()
    }

    /// 诊断：各缓存的（条数，字节权重）快照。
    ///
    /// 返回 `(glyph_len, glyph_weight, image_len, image_weight, remote_len,
    /// remote_weight, image_sizes_len, canvas_len, text_layer_len, subtree_len)`。
    pub fn cache_stats(&self) -> CacheStats {
        CacheStats {
            glyph_len: self.entries.len(),
            glyph_weight: self.entries.weight(),
            image_len: self.image_entries.len(),
            image_weight: self.image_entries.weight(),
            remote_len: self.remote_assets.len(),
            remote_weight: self.remote_assets.weight(),
            image_sizes_len: self.image_sizes.len(),
            canvas_len: self.canvas_entries.len(),
            text_layer_len: self.text_layer_cache.len(),
            subtree_len: self.subtree_cache.len(),
        }
    }
}

/// 缓存统计快照（`ZEN_MEM_DIAG` 诊断输出）。
#[derive(Clone, Copy, Debug, Default)]
pub struct CacheStats {
    /// 字形缓存条数。
    pub glyph_len: usize,
    /// 字形缓存字节权重。
    pub glyph_weight: usize,
    /// 图片贴图缓存条数。
    pub image_len: usize,
    /// 图片贴图缓存字节权重。
    pub image_weight: usize,
    /// 远程图片字节缓存条数。
    pub remote_len: usize,
    /// 远程图片字节缓存字节权重。
    pub remote_weight: usize,
    /// 图片固有尺寸缓存条数。
    pub image_sizes_len: usize,
    /// `<canvas>` 内容缓存条数。
    pub canvas_len: usize,
    /// 文本层模板缓存条数。
    pub text_layer_len: usize,
    /// 子树缓存条数。
    pub subtree_len: usize,
}
