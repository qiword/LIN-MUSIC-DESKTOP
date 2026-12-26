//! 画布共享存储：JS bridge 写入光栅化结果，渲染会话读取并注入 Scene。
//!
//! 每个 canvas 对应一个 DOM 节点 id。JS 侧每帧调用 `__zenithCanvasFlushAll()`，
//! 将各 canvas 录制的命令交给 `__zenithCanvasFlush(id, json, w, h)`，
//! 这里解析命令、光栅化为预乘 RGBA8 并缓存。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::domain::canvas::CanvasImage;
use crate::services::canvas::{parse_commands, rasterize};

/// 一个 canvas 的已渲染状态。
#[derive(Clone, Debug)]
struct CanvasEntry {
    image: CanvasImage,
    /// 每次 flush 递增，供 GlyphCache 判断是否需重新上传纹理。
    revision: u64,
}

/// 画布共享存储（JS 写、渲染读）。
#[derive(Default)]
pub struct CanvasStore {
    entries: HashMap<u32, CanvasEntry>,
    /// 全局内容变化计数（纳入场景输入指纹）。
    total_revision: u64,
}

impl CanvasStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// 解析命令并光栅化，缓存到 `node_id`。返回是否成功。
    pub fn flush(
        &mut self,
        node_id: u32,
        json: &str,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        let commands = parse_commands(json)?;
        let image = rasterize(&commands, width, height).map_err(|e| e.to_string())?;
        let revision = self.entries.get(&node_id).map_or(1, |e| e.revision + 1);
        self.entries
            .insert(node_id, CanvasEntry { image, revision });
        self.total_revision = self.total_revision.wrapping_add(1);
        Ok(())
    }

    /// 当前所有 canvas 的 `(node_id, image, revision)`（供构图注入）；迭代顺序不确定。
    pub fn entries(&self) -> impl Iterator<Item = (u32, &CanvasImage, u64)> {
        self.entries
            .iter()
            .map(|(id, entry)| (*id, &entry.image, entry.revision))
    }

    pub fn image(&self, node_id: u32) -> Option<&CanvasImage> {
        self.entries.get(&node_id).map(|e| &e.image)
    }

    pub fn revision_of(&self, node_id: u32) -> u64 {
        self.entries.get(&node_id).map_or(0, |e| e.revision)
    }

    pub fn total_revision(&self) -> u64 {
        self.total_revision
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// 共享句柄（单线程；嵌套 `borrow_mut` 会触发 `RefCell` 运行时 panic）。
pub type SharedCanvasStore = Rc<RefCell<CanvasStore>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flush_stores_image_and_bumps_revision() {
        let mut store = CanvasStore::new();
        let cmd = r##"[["fr",0,0,2,2,"#ff0000",1]]"##;
        store.flush(7, cmd, 4, 4).expect("flush");
        let img = store.image(7).expect("image");
        assert_eq!(img.width, 4);
        assert_eq!(&img.rgba[0..4], &[255, 0, 0, 255]);
        assert_eq!(store.revision_of(7), 1);

        store.flush(7, cmd, 4, 4).expect("flush again");
        assert_eq!(store.revision_of(7), 2);
        assert_eq!(store.total_revision(), 2);
    }

    #[test]
    fn distinct_nodes_have_independent_revisions() {
        let mut store = CanvasStore::new();
        let cmd = r##"[["cr",0,0,1,1]]"##;
        store.flush(1, cmd, 2, 2).unwrap();
        store.flush(1, cmd, 2, 2).unwrap();
        store.flush(2, cmd, 2, 2).unwrap();
        assert_eq!(store.revision_of(1), 2);
        assert_eq!(store.revision_of(2), 1);
    }
}
