//! 图片固有尺寸共享表：布局（读取）与字形/宿主（解析写入）共用。
//!
//! `<img>` 等替换元素的 `width`/`height` 为 `auto` 时需要图片自然尺寸，
//! 但布局与字形缓存不应互相持有。这里用共享表解耦：
//!
//! 1. 布局查 [`ImageIntrinsicSizes::lookup`]，未知 URL 登记到 `pending`；
//! 2. 宿主取走 `pending`，解析尺寸后经 [`ImageIntrinsicSizes::resolve`] 回写；
//! 3. 尺寸变化递增 `generation`，布局会话据此重排；
//! 4. 远程图片下载完成后经 [`ImageIntrinsicSizes::update_known`] 更新。

use std::collections::HashMap;

/// 图片固有尺寸共享表。
#[derive(Default, Debug)]
pub struct ImageIntrinsicSizes {
    /// URL → 已知尺寸（CSS px）；`None` 表示已查询但暂无尺寸。
    sizes: HashMap<String, Option<(f32, f32)>>,
    /// 布局遇到但尚未解析的 URL，等待宿主取出并查询。
    pending: Vec<String>,
    /// 尺寸表代际：条目结果变化时递增，供布局缓存失效判断。
    generation: u64,
}

impl ImageIntrinsicSizes {
    /// 查询 URL 的固有尺寸。未知 URL 会登记到 `pending`（同一 URL 只登记一次）。
    pub fn lookup(&mut self, url: &str) -> Option<(f32, f32)> {
        if let Some(size) = self.sizes.get(url) {
            return *size;
        }
        if !self.pending.iter().any(|pending| pending == url) {
            self.pending.push(url.to_owned());
        }
        None
    }

    /// 取走等待解析的 URL 列表（宿主解析后调用 [`Self::resolve`] 回写）。
    pub fn take_pending(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending)
    }

    /// 回写某个 URL 的查询结果；尺寸变化时递增代际（首次记为 `None` 不递增）。
    pub fn resolve(&mut self, url: &str, size: Option<(f32, f32)>) {
        let changed = match self.sizes.get(url) {
            Some(previous) => *previous != size,
            None => size.is_some(),
        };
        self.sizes.insert(url.to_owned(), size);
        if changed {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// 更新已登记条目的尺寸（仅当该 URL 已被布局查询过且尺寸变化时写入）。
    pub fn update_known(&mut self, url: &str, size: Option<(f32, f32)>) {
        let Some(previous) = self.sizes.get(url).copied() else {
            return;
        };
        if previous == size {
            return;
        }
        self.sizes.insert(url.to_owned(), size);
        self.generation = self.generation.wrapping_add(1);
    }

    /// 当前尺寸表代际。
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_records_pending_once_and_generation_tracks_changes() {
        let mut sizes = ImageIntrinsicSizes::default();
        // 未知 URL 返回 None 并只登记一次 pending。
        assert_eq!(sizes.lookup("https://example.com/a.png"), None);
        assert_eq!(sizes.lookup("https://example.com/a.png"), None);
        assert_eq!(
            sizes.take_pending(),
            vec!["https://example.com/a.png".to_owned()]
        );
        // 首次记为 None（已查询但没有尺寸）不改变布局结果，不递增代际。
        sizes.resolve("https://example.com/a.png", None);
        assert_eq!(sizes.generation(), 0);
        // 已登记的 None → Some 递增代际。
        sizes.resolve("https://example.com/a.png", Some((300.0, 200.0)));
        assert_eq!(sizes.generation(), 1);
        assert_eq!(
            sizes.lookup("https://example.com/a.png"),
            Some((300.0, 200.0))
        );
        // 相同结果不重复递增。
        sizes.resolve("https://example.com/a.png", Some((300.0, 200.0)));
        assert_eq!(sizes.generation(), 1);
        // update_known 只更新已登记条目。
        sizes.update_known("https://example.com/b.png", Some((10.0, 10.0)));
        assert_eq!(sizes.generation(), 1);
        sizes.update_known("https://example.com/a.png", Some((100.0, 100.0)));
        assert_eq!(sizes.generation(), 2);
    }

    #[test]
    fn pending_reuses_taken_list_and_ignores_unknown_updates() {
        let mut sizes = ImageIntrinsicSizes::default();
        // 空表 take_pending 为空，不分配/不 panic。
        assert!(sizes.take_pending().is_empty());
        // 多个未知 URL 按查询顺序登记且去重。
        sizes.lookup("a");
        sizes.lookup("b");
        sizes.lookup("a");
        assert_eq!(sizes.take_pending(), vec!["a".to_owned(), "b".to_owned()]);
        assert!(sizes.take_pending().is_empty(), "取走后 pending 应清空");
        // take_pending 后的相同 URL 可再次登记（未被记录）。
        sizes.lookup("a");
        assert_eq!(sizes.take_pending(), vec!["a".to_owned()]);
        // update_known 对未登记条目不做任何事，也不递增代际。
        sizes.update_known("never-queried", Some((1.0, 2.0)));
        assert_eq!(sizes.generation(), 0);
        assert_eq!(sizes.lookup("never-queried"), None);
    }

    #[test]
    fn resolve_tracks_none_to_none_and_some_to_none_transitions() {
        let mut sizes = ImageIntrinsicSizes::default();
        // 首次 resolve None → 不递增。
        sizes.resolve("u", None);
        assert_eq!(sizes.generation(), 0);
        // None → None 不递增。
        sizes.resolve("u", None);
        assert_eq!(sizes.generation(), 0);
        // None → Some 递增。
        sizes.resolve("u", Some((5.0, 6.0)));
        assert_eq!(sizes.generation(), 1);
        // Some → None 递增（尺寸丢失也应触发重排）。
        sizes.resolve("u", None);
        assert_eq!(sizes.generation(), 2);
        assert_eq!(sizes.lookup("u"), None);
    }
}
