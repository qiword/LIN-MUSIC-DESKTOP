//! 定量验证剩余待定项：`set_attribute` 同值短路的分配、`preorder` 的分配次数。
//!
//! 用 `#[global_allocator]` 在计数窗口内统计 malloc 次数；串行化计数窗口避免并行干扰。

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use zenith_runtime::Document;

static ALLOCS: AtomicU64 = AtomicU64::new(0);
static COUNTING: AtomicBool = AtomicBool::new(false);
static LOCK: Mutex<()> = Mutex::new(());

struct Counting;

// SAFETY: 仅转发并计数，不改变内存布局或生命周期。
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn count_allocs<R>(f: impl FnOnce() -> R) -> (R, u64) {
    let before = ALLOCS.load(Ordering::Relaxed);
    COUNTING.store(true, Ordering::Relaxed);
    let r = f();
    COUNTING.store(false, Ordering::Relaxed);
    (r, ALLOCS.load(Ordering::Relaxed) - before)
}

fn sample_doc(n: usize) -> Document {
    let mut doc = Document::new();
    let mut stack = vec![doc.document_node()];
    for i in 0..n {
        let parent = stack[i % stack.len()];
        let el = doc.create_element("div");
        doc.append_child(parent, el).unwrap();
        stack.push(el);
    }
    doc
}

/// [14] `set_attribute` 同值短路：当前 `value.into()` 在短路前仍分配一次 String。
#[test]
fn p1_set_attribute_same_value_allocs() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut doc = Document::new();
    let div = doc.create_element("div");
    doc.append_child(doc.document_node(), div).unwrap();
    doc.set_attribute(div, "id", "app").unwrap();
    let rev_before = doc.revision();

    let (_, allocs) = count_allocs(|| {
        doc.set_attribute(div, "id", "app").unwrap();
    });
    println!(
        "set_attribute(same value) allocs = {allocs}, revision unchanged = {}",
        doc.revision() == rev_before
    );
    assert_eq!(doc.revision(), rev_before);
    // 改 AsRef<str> 后同值短路 0 分配。
    assert_eq!(allocs, 0, "同值短路应不分配 String");
}

/// `preorder` 对叶节点遍历：预分配整棵树大小，实测分配次数。
#[test]
fn p2_preorder_leaf_allocs() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let doc = sample_doc(500);
    let leaf = doc
        .preorder(doc.document_node())
        .unwrap()
        .last()
        .copied()
        .unwrap();
    let (order, allocs) = count_allocs(|| doc.preorder(leaf).unwrap());
    println!(
        "preorder(leaf, tree=501 nodes) allocs = {allocs}, len = {}",
        order.len()
    );
    assert_eq!(order, vec![leaf]);
    // 当前 with_capacity(self.nodes.len()) 会分配 501 个槽（哪怕只访问 1 个节点）。
    assert!(allocs >= 1, "至少分配一次");
}

/// `set_text_content` 的 `removed` 中间 Vec 分配量化。
#[test]
fn p2_set_text_content_removed_allocs() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut doc = Document::new();
    let div = doc.create_element("div");
    doc.append_child(doc.document_node(), div).unwrap();
    let mut children = Vec::new();
    for i in 0..8 {
        let t = doc.create_text(format!("c{i}"));
        doc.append_child(div, t).unwrap();
        children.push(t);
    }
    // 让 children 的 Vec 容量稳定（8），计数窗口内只做一次 set_text_content("x")。
    let (_, allocs) = count_allocs(|| {
        doc.set_text_content(div, "x").unwrap();
    });
    println!("set_text_content(8 children -> 1 text) allocs = {allocs}");
    assert!(allocs >= 1, "至少分配新文本节点");
}

/// [34] `preorder` 对大树预分配，实测分配次数。
#[test]
fn p2_preorder_allocs() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let doc = sample_doc(500);
    let root = doc.document_node();
    let (order, allocs) = count_allocs(|| doc.preorder(root).unwrap());
    println!(
        "preorder(501 nodes) allocs = {allocs}, len = {}",
        order.len()
    );
    assert_eq!(order.len(), 501);
    assert!(
        allocs <= 2,
        "预分配后应仅 1~2 次分配（out + stack），实测 {allocs}"
    );
}
