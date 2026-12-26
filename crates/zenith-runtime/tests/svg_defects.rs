//! 针对 `domain/svg.rs` 修改建议的验证测试。
//!
//! 量化 `parse_view_box` 堆分配，并检查换行分隔、inf/NaN、两函数等价性。

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use zenith_runtime::domain::{
    SVG_DEFAULT_SIZE, SvgIntrinsic, SvgLength, SvgUsedSize, parse_view_box, resolve_svg_used_size,
    resolve_svg_used_size_xy,
};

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

/// [优化 1] `parse_view_box` 应零堆分配（改为迭代器取前 4 个）。
#[test]
fn p1_parse_view_box_zero_allocs() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let text = "0 0 24 24";
    let (result, allocs) = count_allocs(|| parse_view_box(text));
    println!("parse_view_box({text:?}) = {result:?}, allocs = {allocs}");
    assert_eq!(result, Some((24.0, 24.0)));
    assert_eq!(allocs, 0, "若失败：仍使用 Vec<f32> 收集（一次堆分配）");
}

/// [bug 5] 含换行/回车的 viewBox 应正确解析。
#[test]
fn p1_parse_view_box_whitespace() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(parse_view_box("0 0\n 24 24"), Some((24.0, 24.0)));
    assert_eq!(parse_view_box("0,\t0\r\n24, 24"), Some((24.0, 24.0)));
    assert_eq!(parse_view_box("0 0 24 24 99"), Some((24.0, 24.0)));
    assert_eq!(parse_view_box("0 0 0 24"), None);
    assert_eq!(parse_view_box("0 0 24 -1"), None);
    assert_eq!(parse_view_box("0 0 24"), None);
}

/// [问题 6] `SvgLength::parse` 应拒绝非有限数 `"inf"` / `"NaN"`。
#[test]
fn p1_svg_length_rejects_non_finite() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    println!(
        "parse(inf) = {:?}, parse(NaN) = {:?}, parse(50%) = {:?}",
        SvgLength::parse(Some("inf")),
        SvgLength::parse(Some("NaN")),
        SvgLength::parse(Some("50%"))
    );
    assert_eq!(SvgLength::parse(Some("inf")), SvgLength::Auto);
    assert_eq!(SvgLength::parse(Some("infinity")), SvgLength::Auto);
    assert_eq!(SvgLength::parse(Some("NaN")), SvgLength::Auto);
    assert_eq!(SvgLength::parse(Some("50%")), SvgLength::Percent(50.0));
    assert_eq!(SvgLength::parse(Some("23px")), SvgLength::Absolute(23.0));
}

/// [优化 2] `resolve_svg_used_size` 与 `_xy` 在 `available_height: None` 时等价。
#[test]
fn p2_resolve_variants_equivalent() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cases = [
        SvgIntrinsic {
            width: SvgLength::Absolute(0.0),
            height: SvgLength::Absolute(0.0),
            view_box: Some((24.0, 12.0)),
        },
        SvgIntrinsic {
            width: SvgLength::Percent(50.0),
            height: SvgLength::Percent(25.0),
            view_box: None,
        },
        SvgIntrinsic {
            width: SvgLength::Auto,
            height: SvgLength::Absolute(0.0),
            view_box: Some((4.0, 2.0)),
        },
    ];
    for intrinsic in cases {
        let a = resolve_svg_used_size(&intrinsic, None, None, 400.0, SVG_DEFAULT_SIZE);
        let b = resolve_svg_used_size_xy(&intrinsic, None, None, 400.0, None, SVG_DEFAULT_SIZE);
        assert_eq!(a, b);
    }
    let height_definite = cases[1];
    let xy = resolve_svg_used_size_xy(
        &height_definite,
        None,
        None,
        400.0,
        Some(200.0),
        SVG_DEFAULT_SIZE,
    );
    assert_eq!(
        xy,
        SvgUsedSize {
            width: 200.0,
            height: 50.0
        }
    );
}

/// [剩余小问题] 实测 `"23PX"`、`"50 %"` 等边缘输入的实际行为。
#[test]
fn p3_minor_parsing_edge_cases() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // CSS 单位大小写不敏感；数字与单位间不允许空格（词法上是两个 token）。
    let cases = [
        ("23px", SvgLength::Absolute(23.0)),
        ("23PX", SvgLength::Absolute(23.0)),
        ("23Px", SvgLength::Absolute(23.0)),
        ("50%", SvgLength::Percent(50.0)),
        ("50 %", SvgLength::Auto),
        ("23 px", SvgLength::Auto),
    ];
    for (input, expected) in cases {
        let got = SvgLength::parse(Some(input));
        println!("SvgLength::parse({input:?}) = {got:?} (期望 {expected:?})");
        assert_eq!(got, expected, "输入 {input:?}");
    }
}

/// [剩余小问题] HTML 解析后的 viewBox 属性大小写与 `from_document` 命中情况。
#[test]
fn p3_html_parsed_svg_viewbox_case() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for (label, markup) in [
        ("camel", "<svg id=\"s\" viewBox=\"0 0 24 24\"></svg>"),
        ("lower", "<svg id=\"s\" viewbox=\"0 0 24 24\"></svg>"),
    ] {
        let doc = zenith_runtime::Document::parse_html(markup);
        let s = doc.get_element_by_id("s").expect("svg");
        let camel = doc.get_attribute(s, "viewBox");
        let lower = doc.get_attribute(s, "viewbox");
        let parsed = parse_view_box(camel.or(lower).unwrap_or(""));
        println!("{label}: viewBox={camel:?}, viewbox={lower:?}, parsed={parsed:?}");
        assert_eq!(parsed, Some((24.0, 24.0)));
    }
}

/// [优点核对] 类型尺寸与 Copy 语义。
#[test]
fn p2_copy_types_are_compact() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    println!(
        "size_of: SvgLength={}, SvgIntrinsic={}, SvgUsedSize={}",
        std::mem::size_of::<SvgLength>(),
        std::mem::size_of::<SvgIntrinsic>(),
        std::mem::size_of::<SvgUsedSize>()
    );
    assert_eq!(std::mem::size_of::<SvgLength>(), 8);
    assert_eq!(std::mem::size_of::<SvgUsedSize>(), 8);
    assert!(std::mem::size_of::<SvgIntrinsic>() <= 32);
}
