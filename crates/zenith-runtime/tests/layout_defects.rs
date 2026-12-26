//! 针对 `domain/layout.rs` 分析建议的验证测试。
//!
//! 量化 `LayoutBox` 尺寸、核对模块文档与代码位置、验证背景单层字段与多层列表关系。

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use zenith_runtime::domain::layout::{
    BorderSide, CaretBox, LayoutBox, LayoutRect, LayoutTree, SelectionBox, TextLine,
};
use zenith_runtime::domain::style::{
    BackgroundPosition, BackgroundRepeat, BackgroundSize, BorderStyle, Rgba,
};
use zenith_runtime::{Document, ParsedStylesheet, layout_document};

/// [问题 1] `LayoutBox` 尺寸与内存占用实测。
#[test]
fn p1_layout_box_size_guard_assessment() {
    println!(
        "size_of::<LayoutBox>() = {}",
        std::mem::size_of::<LayoutBox>()
    );
    println!(
        "size_of::<LayoutTree>() = {}",
        std::mem::size_of::<LayoutTree>()
    );
    println!(
        "size_of::<TextLine>() = {}",
        std::mem::size_of::<TextLine>()
    );
    println!(
        "size_of::<BorderSide>() = {}",
        std::mem::size_of::<BorderSide>()
    );
    println!(
        "size_of::<LayoutRect>() = {}",
        std::mem::size_of::<LayoutRect>()
    );
    println!(
        "size_of::<SelectionBox>() = {}",
        std::mem::size_of::<SelectionBox>()
    );
    println!(
        "size_of::<CaretBox>() = {}",
        std::mem::size_of::<CaretBox>()
    );
    assert_eq!(std::mem::size_of::<LayoutBox>(), 1096);
    assert!(
        std::mem::size_of::<LayoutBox>() <= 1152,
        "超出尺寸护栏上限（含 56 字节余量）"
    );
}

/// [问题 3] 模块文档说 `LayoutBox` / `LayoutTree` / `TextLine` 在 `services::layout`，
/// 实际在 `domain::layout` 且已公开导出（本测试能 import 即证明矛盾）。
#[test]
fn p1_doc_vs_code_location_contradiction() {
    let doc = Document::parse_html("<html><body><div id=\"a\">x</div></body></html>");
    let tree: LayoutTree = layout_document(&doc, &[], 300.0, 200.0, None, None);
    let root: &LayoutBox = tree.root.as_ref().expect("root");
    let _: &[TextLine] = &root.text_lines;
    println!(
        "domain::layout 导出了 LayoutBox/LayoutTree/TextLine: root={:?}, viewport={:?}",
        root.node, tree.viewport
    );
    assert!(tree.root.is_some());
}

/// [问题 8] 单层背景字段与 `background_layers[0]` 的关系（实测 CSS 解析后是否镜像）。
#[test]
fn p2_background_single_fields_mirror_first_layer() {
    let doc = Document::parse_html(
        r##"<html><body><div id="bg" style="background-image: linear-gradient(red, blue), url('a.png'); background-size: cover, 50% 50%;"></div></body></html>"##,
    );
    let sheet = ParsedStylesheet::parse("");
    let tree = layout_document(&doc, &[&sheet], 300.0, 200.0, None, None);
    let bg_id = doc.get_element_by_id("bg").expect("bg element");
    let bg = find_by_node(&tree, bg_id).expect("bg box");
    println!(
        "background_layers.len()={}, background_gradient={:?}, background_image={:?}",
        bg.background_layers.len(),
        bg.background_gradient,
        bg.background_image
    );
    assert_eq!(
        bg.background_layers.len(),
        2,
        "两层背景应都进入 background_layers"
    );
    assert_eq!(bg.background_gradient, bg.background_layers[0].gradient);
    assert_eq!(bg.background_image, bg.background_layers[0].image);
    assert_eq!(bg.background_size, bg.background_layers[0].size);
    assert_eq!(bg.background_repeat, bg.background_layers[0].repeat);
    assert_eq!(bg.background_position, bg.background_layers[0].position);
}

/// [问题 11] `CaretBox.selection` 只存单行选区（当前设计针对单行 input）。
#[test]
fn p2_caret_selection_single_line_capacity() {
    let selection = SelectionBox {
        x: 0.0,
        y: 0.0,
        width: 10.0,
        height: 16.0,
        color: Rgba::BLACK,
    };
    let caret = CaretBox {
        x: 10.0,
        y: 0.0,
        width: 1.0,
        height: 16.0,
        color: Rgba::BLACK,
        selection: Some(selection),
    };
    assert!(caret.selection.is_some());
    // `selection` 是 Option<SelectionBox> 而非 Vec，结构上只能表达单行高亮。
    println!(
        "size_of::<Option<SelectionBox>>() = {}",
        std::mem::size_of::<Option<SelectionBox>>()
    );
    assert_eq!(std::mem::size_of::<Option<SelectionBox>>(), 24);
}

/// [问题 6] `border` / `border_radius` 数组索引语义（上/右/下/左、左上/右上/右下/左下）。
#[test]
fn p2_array_index_convention() {
    let sides = [BorderSide::NONE; 4];
    assert_eq!(sides[0], BorderSide::NONE);
    assert_eq!(
        BorderSide::NONE.style,
        BorderStyle::None,
        "BorderSide::NONE 应为零宽透明无边框"
    );
    let r = LayoutRect::new(1.0, 2.0, 10.0, 20.0);
    assert_eq!(r.bottom(), 22.0);
    let _ = (
        BackgroundSize::Auto,
        BackgroundRepeat::default(),
        (BackgroundPosition::default(), BackgroundPosition::default()),
    );
}

fn find_by_node<'a>(tree: &'a LayoutTree, id: zenith_runtime::NodeId) -> Option<&'a LayoutBox> {
    let mut stack = vec![tree.root.as_ref()?];
    while let Some(box_) = stack.pop() {
        if box_.node == id {
            return Some(box_);
        }
        for child in box_.children.iter().rev() {
            stack.push(child);
        }
    }
    None
}
