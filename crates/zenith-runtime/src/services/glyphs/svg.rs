//! SVG 资源/图层发射与缓存。

use super::*;

impl GlyphCache {
    /// 把资源 URL 归一化为相对路径（去掉 query/fragment/scheme，剔除 `.`/`..`）。
    /// `data:` / `http(s):` 等外部资源返回 `None`。
    pub(super) fn asset_path(url: &str) -> Option<String> {
        let clean = url.split(['?', '#']).next().unwrap_or(url).trim();
        if clean.is_empty()
            || clean.starts_with("data:")
            || clean.starts_with("http://")
            || clean.starts_with("https://")
        {
            return None;
        }
        let without_scheme = match clean.find("://") {
            Some(index) => {
                let after = &clean[index + 3..];
                match after.find('/') {
                    Some(slash) => &after[slash + 1..],
                    None => after,
                }
            }
            None => clean,
        };
        let normalized: Vec<&str> = without_scheme
            .split('/')
            .filter(|part| !part.is_empty() && *part != "." && *part != "..")
            .collect();
        if normalized.is_empty() {
            return None;
        }
        Some(normalized.join("/"))
    }

    /// 取资源字节：优先资产端口，其次内存资产表，最后磁盘资产根。
    ///
    /// 返回 (字节, 归一化相对路径)。
    pub(super) fn asset(&self, url: &str) -> Option<(&[u8], PathBuf)> {
        // 远程图片（由宿主下载后注入）必须在 asset_path 之前查。
        // 用 `peek`（不移动 LRU）：本函数返回借用切片，`&self` 不可变借用。
        if let Some(bytes) = self.remote_assets.peek(url) {
            return Some((bytes.as_slice(), PathBuf::from(url)));
        }
        let path = Self::asset_path(url)?;
        if let Some(store) = self.asset_store.as_ref()
            && let Some(bytes) = store.resolve(url)
        {
            return Some((bytes, PathBuf::from(path)));
        }
        if let Some(assets) = self.memory_assets.as_ref()
            && let Some(bytes) = assets.get(&path)
        {
            return Some((bytes, PathBuf::from(path)));
        }
        if let Some(bytes) = self.disk_roots.resolve(url) {
            return Some((bytes, PathBuf::from(path)));
        }
        None
    }

    pub(super) fn source_size(&mut self, url: &str) -> Option<(u32, u32)> {
        // 视频帧：尺寸由宿主推送的帧决定，不走资产/远程图片下载。
        if let Some(size) = self.video_frame_size(url) {
            return Some(size);
        }
        with_key_buf(|key| {
            key_write!(key, "size:{url}");
            if let Some(cached) = self.image_sizes.get(key) {
                return *cached;
            }
            let size = self
                .asset(url)
                .and_then(|(bytes, path)| image::image_dimensions_bytes(&path, bytes));
            if size.is_none() {
                // 没拿到字节的 http(s) 图片：让宿主去下载（下载后 `register_remote_image`
                // 注入并清缓存，这里下帧就能拿到尺寸）。
                self.note_remote_image_url(url);
            }
            self.image_size_cache_insert(key.clone(), size);
            size
        })
    }

    /// 内联 `<svg>`：把序列化的 SVG 用 resvg 光栅化为贴图（乘 opacity）。
    ///
    /// `currentColor` 用元素计算后的 `color` 替换；缓存按（markup, 尺寸, 颜色, opacity）建键。
    pub(super) fn push_svg_layer(
        &mut self,
        scene: &mut Scene,
        layout_box: &LayoutBox,
        markup: &str,
        opacity: f32,
    ) {
        let rect = layout_box.rect;
        if rect.width <= 0.5 || rect.height <= 0.5 || opacity <= 0.0 {
            return;
        }
        // 防御：非有限或异常大的尺寸会让 usvg 分配巨量内存。
        if !rect.width.is_finite()
            || !rect.height.is_finite()
            || rect.width > 4096.0
            || rect.height > 4096.0
        {
            return;
        }
        let width = rect.width.round().max(1.0) as u32;
        let height = rect.height.round().max(1.0) as u32;
        let Some(entry) = self.svg_entry(markup, width, height, layout_box.color, opacity) else {
            return;
        };
        scene.push(Layer {
            rect: Rect::new(rect.x, rect.y, rect.width, rect.height),
            content: LayerContent::Texture {
                id: entry.content,
                alpha: Alpha::Premultiplied,
                filtering: Filtering::Linear,
            },
            clip: None,
            blend_mode: BlendMode::Normal,
            transform: None,
        });
    }

    pub(super) fn svg_entry(
        &mut self,
        markup: &str,
        width: u32,
        height: u32,
        color: Rgba,
        opacity: f32,
    ) -> Option<ImageEntry> {
        with_key_buf(|key| {
            key_write!(
                key,
                "svg:{width}x{height}:{},{},{},{},{:08x}:{}",
                color.r,
                color.g,
                color.b,
                color.a,
                key_q3(opacity),
                markup
            );
            if let Some(entry) = self.image_cache_get(key) {
                return entry;
            }
            let entry = self.build_svg_entry(markup, width, height, color, opacity);
            self.image_cache_insert(key.clone(), entry);
            entry
        })
    }

    /// 设置/替换 SVG 开标签里的一个属性（覆盖已有值，含单引号形式）。
    pub(super) fn set_svg_root_attr(tag: &str, name: &str, value: &str) -> String {
        let mut out = tag.to_owned();
        // 查找 `name=`（大小写敏感；viewBox 单独规范化）。
        let needle = format!("{name}=");
        if let Some(pos) = out.find(&needle) {
            let after = &out[pos + needle.len()..];
            let quote = after.chars().next().unwrap_or('"');
            if (quote == '"' || quote == '\'')
                && let Some(end) = after[1..].find(quote)
            {
                let value_start = pos + needle.len() + 1;
                let value_end = value_start + end;
                out.replace_range(value_start..value_end, value);
                return out;
            }
        }
        out.push(' ');
        out.push_str(&needle);
        out.push('"');
        out.push_str(value);
        out.push('"');
        out
    }

    pub(super) fn build_svg_entry(
        &mut self,
        markup: &str,
        width: u32,
        height: u32,
        color: Rgba,
        opacity: f32,
    ) -> Option<ImageEntry> {
        // `currentColor` 在 resvg 里不会继承外部 CSS 的 color，替成计算后的值。
        let css_color = format!(
            "rgba({},{},{},{:.3})",
            color.r,
            color.g,
            color.b,
            f32::from(color.a) / 255.0
        );
        // 根 <svg> 的 width/height 用布局算出的目标像素尺寸强制覆盖，
        // 并把小写的 `viewbox=` 规范化回 `viewBox=`（usvg 只认大写）。
        let mut patched = markup.replace("currentColor", &css_color);
        if let Some(tag_end) = patched.find("<svg") {
            let after = &patched[tag_end + 4..];
            if let Some(close) = after.find('>') {
                let open_tag = &after[..close];
                let mut new_tag = open_tag.replace("viewbox=", "viewBox=");
                new_tag = Self::set_svg_root_attr(&new_tag, "width", &width.to_string());
                new_tag = Self::set_svg_root_attr(&new_tag, "height", &height.to_string());
                patched.replace_range(tag_end + 4..tag_end + 4 + close, &new_tag);
            }
        }
        if *debug_flags::SVG_DEBUG {
            eprintln!(
                "[svg-debug] {}x{} markup={}",
                width,
                height,
                patched.chars().take(500).collect::<String>()
            );
        }
        let rendered = image::render_svg_data(patched.as_bytes(), width, height, opacity);
        if rendered.is_none() && *debug_flags::SVG_DEBUG {
            eprintln!("[svg-debug] render_svg_data returned None");
        }
        let pixels = rendered?;
        let content = ContentId(self.next_id);
        self.next_id += 1;
        self.pending.push((
            content,
            GlyphImage {
                width,
                height,
                pixels,
            },
        ));
        Some(ImageEntry::new(content, width, height))
    }
}
