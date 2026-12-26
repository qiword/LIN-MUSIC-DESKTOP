use super::*;
use crate::services::stylo::parse_stylesheet;

fn find_box<'a>(tree: &'a LayoutBox, node: NodeId) -> Option<&'a LayoutBox> {
    if tree.node == node {
        return Some(tree);
    }
    for child in &tree.children {
        if let Some(found) = find_box(child, node) {
            return Some(found);
        }
    }
    None
}

/// 窗口 resize（视口变化）时，增量路径必须让 `height: 100vh` / `width: 100vw`
/// 这类视口相关样式跟着新视口走（旧实现因样式缓存/taffy 未重映射而停在旧尺寸）。
#[test]
fn viewport_resize_updates_viewport_units_and_matches_full_layout() {
    let document = Document::parse_html(
        "<html><body><div id='screen' style='height: 100vh; width: 100vw'>x</div></body></html>",
    );
    let sheet = parse_stylesheet("html, body { margin: 0; }");
    let screen = document.get_element_by_id("screen").unwrap();
    let mut session = LayoutSession::new();

    let first = session
        .layout(&document, &[&sheet], 400.0, 300.0, None, None)
        .clone();
    let b1 = find_box(first.root.as_ref().unwrap(), screen).expect("screen box");
    assert!(
        (b1.rect.height - 300.0).abs() < 0.5,
        "首帧高度={}",
        b1.rect.height
    );

    // 同一个 LayoutSession，DOM 未变，只改视口（模拟窗口最大化）。
    let second = session
        .layout(&document, &[&sheet], 800.0, 600.0, None, None)
        .clone();
    let b2 = find_box(second.root.as_ref().unwrap(), screen).expect("screen box");
    assert!(
        (b2.rect.width - 800.0).abs() < 0.5,
        "resize 后宽度={}",
        b2.rect.width
    );
    assert!(
        (b2.rect.height - 600.0).abs() < 0.5,
        "resize 后高度={}",
        b2.rect.height
    );

    // 与整树重建的全量布局一致。
    let full = layout_document(&document, &[&sheet], 800.0, 600.0, None, None);
    let bf = find_box(full.root.as_ref().unwrap(), screen).expect("full screen box");
    assert!((b2.rect.width - bf.rect.width).abs() < 0.5);
    assert!((b2.rect.height - bf.rect.height).abs() < 0.5);
}

#[test]
fn viewport_resize_rebuilds_table_and_matches_full_layout() {
    let document = Document::parse_html(
        "<html><body><table id='t' style='width:100%'><tr><td id='a' style='width:50%;height:20px'>a</td><td id='b' style='width:50%;height:20px'>b</td></tr></table></body></html>",
    );
    let sheet = parse_stylesheet("html, body { margin: 0; }");
    let mut session = LayoutSession::new();
    let _ = session.layout(&document, &[&sheet], 200.0, 100.0, None, None);
    let after = session
        .layout(&document, &[&sheet], 400.0, 200.0, None, None)
        .clone();
    let full = layout_document(&document, &[&sheet], 400.0, 200.0, None, None);
    let after_root = after.root.as_ref().expect("after root");
    let full_root = full.root.as_ref().expect("full root");
    for id in ["t", "a", "b"] {
        let node = document.get_element_by_id(id).unwrap();
        let a_box = find_box(after_root, node).expect(id);
        let f_box = find_box(full_root, node).expect(id);
        assert_eq!(a_box.rect, f_box.rect, "{id} rect");
    }
    let a = find_box(after_root, document.get_element_by_id("a").unwrap()).unwrap();
    assert!(
        a.rect.width > 150.0,
        "resize 后单元格应变宽: {}",
        a.rect.width
    );
}
