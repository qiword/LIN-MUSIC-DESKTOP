//! 资产存储实现（`AssetStore` 端口）：内存内嵌 / 磁盘资产根 / 分层组合。
//!
//! 字形/图片层只依赖 [`AssetStore`] 端口；磁盘读取仅发生在本模块。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::ports::AssetStore;

/// 内存内嵌资产适配器（包装 [`crate::assets::MemoryAssets`]）。
#[derive(Debug, Clone, Default)]
pub struct MemoryAssetStore {
    assets: crate::assets::MemoryAssets,
    /// URL/相对路径 → 字节的补充表（例如构建期生成的 `embedded_assets()`）。
    entries: BTreeMap<String, &'static [u8]>,
}

impl MemoryAssetStore {
    /// 用内存资产表构造。
    pub fn new(assets: crate::assets::MemoryAssets) -> Self {
        Self {
            assets,
            entries: BTreeMap::new(),
        }
    }

    /// 追加一张「相对路径 → 静态字节」表（例如 `EMBEDDED_TABLE`）。
    pub fn with_table(mut self, table: &[(&str, &'static [u8])]) -> Self {
        for (path, bytes) in table {
            self.entries
                .insert((*path).trim_start_matches('/').to_owned(), bytes);
        }
        self
    }

    /// 只带显式表的便捷构造。
    pub fn from_table(table: &[(&str, &'static [u8])]) -> Self {
        let mut store = Self::default();
        for (path, bytes) in table {
            store
                .entries
                .insert((*path).trim_start_matches('/').to_owned(), bytes);
        }
        store
    }
}

impl AssetStore for MemoryAssetStore {
    fn resolve(&self, url: &str) -> Option<&[u8]> {
        let path = url
            .strip_prefix(crate::assets::APP_ORIGIN)
            .unwrap_or(url)
            .split(['?', '#'])
            .next()
            .unwrap_or("")
            .trim_start_matches('/');
        if let Ok(resolved) = self.assets.resolve(url) {
            return Some(resolved.bytes);
        }
        if let Some(bytes) = self.entries.get(path) {
            return Some(*bytes);
        }
        self.assets.get(path)
    }

    fn is_memory(&self) -> bool {
        true
    }
}

/// 磁盘资产根适配器：从磁盘目录读文件。
///
/// `resolve` 返回的字节指向进程内缓存表，避免重复读取；路径越出资产根（`..`）被拒绝。
#[derive(Debug, Default)]
pub struct DiskAssetStore {
    roots: Vec<PathBuf>,
    cache: std::cell::RefCell<BTreeMap<String, Option<&'static [u8]>>>,
}

impl DiskAssetStore {
    /// 用若干资产根目录构造。
    pub fn new(roots: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            roots: roots.into_iter().collect(),
            cache: std::cell::RefCell::new(BTreeMap::new()),
        }
    }

    /// 追加资产根。
    pub fn add_root(&mut self, root: impl Into<PathBuf>) {
        self.roots.push(root.into());
    }

    /// 清空资产根。
    pub fn clear_roots(&mut self) {
        self.roots.clear();
        self.cache.borrow_mut().clear();
    }

    /// 资产根列表。
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// 在资产根里定位一个相对路径（拒绝 `..`）。
    fn locate(&self, relative: &str) -> Option<PathBuf> {
        let relative = relative.trim_start_matches('/');
        if relative.is_empty() || relative.split('/').any(|segment| segment == "..") {
            return None;
        }
        for root in &self.roots {
            let candidate = root.join(relative);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }
}

impl AssetStore for DiskAssetStore {
    fn resolve(&self, url: &str) -> Option<&[u8]> {
        let relative = url
            .strip_prefix(crate::assets::APP_ORIGIN)
            .unwrap_or(url)
            .split(['?', '#'])
            .next()
            .unwrap_or("");
        let relative = relative.trim_start_matches('/');
        if relative.is_empty() {
            return None;
        }
        if let Some(Some(hit)) = self.cache.borrow().get(relative) {
            return Some(*hit);
        }
        let path = self.locate(relative)?;
        let bytes = std::fs::read(path).ok()?;
        // 资产文件在进程存活期内视为不变；`Box::leak` 匹配端口的 `'static` 签名。
        let leaked: &'static [u8] = Box::leak(bytes.into_boxed_slice());
        self.cache
            .borrow_mut()
            .insert(relative.to_owned(), Some(leaked));
        Some(leaked)
    }
}

/// 分层资产解析器：优先内存，其次磁盘。
pub struct LayeredAssetStore {
    memory: Option<MemoryAssetStore>,
    disk: Option<DiskAssetStore>,
}

impl LayeredAssetStore {
    /// 构造分层资产解析器。
    pub fn new(memory: Option<MemoryAssetStore>, disk: Option<DiskAssetStore>) -> Self {
        Self { memory, disk }
    }
}

impl AssetStore for LayeredAssetStore {
    fn resolve(&self, url: &str) -> Option<&[u8]> {
        if let Some(memory) = &self.memory
            && let Some(bytes) = memory.resolve(url)
        {
            return Some(bytes);
        }
        self.disk.as_ref().and_then(|disk| disk.resolve(url))
    }

    fn is_memory(&self) -> bool {
        self.memory.as_ref().is_some_and(|m| m.is_memory())
    }
}

/// 供测试/诊断：给定目录是否存在。
pub fn dir_exists(path: &Path) -> bool {
    path.is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zenith-assets-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp root");
        std::fs::write(dir.join("style.css"), b"body{}").expect("write css");
        std::fs::create_dir_all(dir.join("img")).expect("img dir");
        std::fs::write(dir.join("img/logo.png"), b"PNG").expect("write png");
        dir
    }

    #[test]
    fn disk_resolves_app_url_query_fragment_and_caches() {
        let root = temp_root("disk");
        let store = DiskAssetStore::new([root.clone()]);
        assert_eq!(
            store.resolve("app://localhost/style.css?v=1#top"),
            Some(&b"body{}"[..])
        );
        assert_eq!(store.resolve("/img/logo.png"), Some(&b"PNG"[..]));
        // 第二次命中缓存，仍返回同一份字节。
        assert_eq!(store.resolve("style.css"), Some(&b"body{}"[..]));
        assert_eq!(store.resolve("missing.css"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn disk_rejects_path_traversal_and_empty_path() {
        let root = temp_root("traversal");
        let store = DiskAssetStore::new([root.clone()]);
        assert_eq!(store.resolve("../secret"), None);
        assert_eq!(store.resolve("img/../../secret"), None);
        assert_eq!(store.resolve("/"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn disk_clear_roots_invalidates_resolution() {
        let root = temp_root("clear");
        let mut store = DiskAssetStore::new([root.clone()]);
        assert!(store.resolve("style.css").is_some());
        let old = store.resolve("style.css").unwrap();
        assert_eq!(old, b"body{}");
        store.clear_roots();
        assert_eq!(store.resolve("style.css"), None);
        assert!(store.roots().is_empty());
        // 重新加入根后再次解析（Box::leak 的字节仍然可读，不悬垂）。
        store.add_root(&root);
        assert!(store.resolve("style.css").is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn layered_prefers_memory_then_disk() {
        let root = temp_root("layered");
        let memory =
            MemoryAssetStore::from_table(&[("style.css", b"memory"), ("only-mem.txt", b"m")]);
        let store = LayeredAssetStore::new(Some(memory), Some(DiskAssetStore::new([root.clone()])));
        assert_eq!(store.resolve("style.css"), Some(&b"memory"[..]));
        assert_eq!(store.resolve("only-mem.txt"), Some(&b"m"[..]));
        assert_eq!(store.resolve("img/logo.png"), Some(&b"PNG"[..]));
        assert_eq!(store.resolve("missing"), None);
        assert!(store.is_memory());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn memory_store_strips_origin_and_supports_table() {
        let store = MemoryAssetStore::from_table(&[("/a/b.css", b"b")]);
        assert_eq!(
            store.resolve("app://localhost/a/b.css?x=1"),
            Some(&b"b"[..])
        );
        assert_eq!(store.resolve("a/b.css"), Some(&b"b"[..]));
        assert!(store.is_memory());
        assert_eq!(store.resolve("nope"), None);
    }
}
