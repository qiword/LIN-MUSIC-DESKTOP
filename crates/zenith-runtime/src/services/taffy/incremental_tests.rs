use super::*;
use crate::services::stylo::parse_stylesheet;

fn snapshot(tree: &LayoutTree) -> Vec<(u32, f32, f32, f32, f32)> {
    fn walk(out: &mut Vec<(u32, f32, f32, f32, f32)>, b: &LayoutBox) {
        out.push((b.node.0, b.rect.x, b.rect.y, b.rect.width, b.rect.height));
        for c in &b.children {
            walk(out, c);
        }
    }
    let mut out = Vec::new();
    if let Some(root) = &tree.root {
        walk(&mut out, root);
    }
    out
}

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

fn assert_same(session_tree: &LayoutTree, full: &LayoutTree, what: &str) {
    let a = snapshot(session_tree);
    let b = snapshot(full);
    assert_eq!(a, b, "incremental != full after {what}");
}

fn snapshot_without_anonymous_ids(tree: &LayoutTree) -> Vec<(u32, f32, f32, f32, f32)> {
    fn walk(out: &mut Vec<(u32, f32, f32, f32, f32)>, b: &LayoutBox) {
        let node = if b.node.0 >= 0x8000_0000 {
            u32::MAX
        } else {
            b.node.0
        };
        out.push((node, b.rect.x, b.rect.y, b.rect.width, b.rect.height));
        for c in &b.children {
            walk(out, c);
        }
    }
    let mut out = Vec::new();
    if let Some(root) = &tree.root {
        walk(&mut out, root);
    }
    out
}

fn assert_same_geometry(session_tree: &LayoutTree, full: &LayoutTree, what: &str) {
    let a = snapshot_without_anonymous_ids(session_tree);
    let b = snapshot_without_anonymous_ids(full);
    assert_eq!(a, b, "incremental != full after {what}");
}

fn forced_resync_root_box(
    document: &Document,
    sheet: &ParsedStylesheet,
    old_vp: (f32, f32),
    new_vp: (f32, f32),
) -> LayoutBox {
    let root = document.document_element().expect("root");
    let mut cache_old = crate::services::stylo::StyleCache::new();
    let styles_old = cache_old.styles(document, &[sheet], old_vp);
    let old_context = LayoutContext {
        document,
        styles: styles_old,
        text_engine: None,
        default_font: None,
        image_sizes: None,
    };
    let mut tree: TaffyTree<TextLeaf> = TaffyTree::new();
    let mut taffy_of: HashMap<NodeId, taffy::NodeId> = HashMap::new();
    build_node(&old_context, &mut tree, &mut taffy_of, root, true, old_vp).expect("build root");

    let mut cache_new = crate::services::stylo::StyleCache::new();
    let styles_new = cache_new.styles(document, &[sheet], new_vp);
    let new_context = LayoutContext {
        document,
        styles: styles_new,
        text_engine: None,
        default_font: None,
        image_sizes: None,
    };
    let _ = resync_style_for_viewport(&new_context, &mut tree, &mut taffy_of, Some(root), new_vp);

    let root_taffy = *taffy_of.get(&root).expect("root taffy");
    let available = TaffySize {
        width: AvailableSpace::Definite(new_vp.0),
        height: AvailableSpace::Definite(new_vp.1),
    };
    let mut measure = |inputs: taffy::LayoutInput,
                       _node_id: taffy::NodeId,
                       node_context: Option<&mut TextLeaf>,
                       style: &TaffyStyle|
     -> taffy::LayoutOutput {
        leaf_layout(&new_context, inputs, node_context, style, new_vp)
    };
    tree.compute_layout_with_measure(root_taffy, available, &mut measure)
        .expect("compute layout");
    convert_box(&new_context, &tree, &taffy_of, root, (0.0, 0.0), new_vp).expect("convert root")
}

fn assert_forced_resync_matches_full(
    document: &Document,
    sheet: &ParsedStylesheet,
    old_vp: (f32, f32),
    new_vp: (f32, f32),
) {
    let resynced = LayoutTree {
        viewport: new_vp,
        root: Some(forced_resync_root_box(document, sheet, old_vp, new_vp)),
    };
    let full = layout_document(document, &[sheet], new_vp.0, new_vp.1, None, None);
    assert_same(&resynced, &full, "forced viewport resync");
}

#[test]
fn incremental_text_change_matches_full_layout() {
    let mut document = Document::parse_html(
        "<html><body><div id='a'>hello world</div><div id='b'>fixed</div></body></html>",
    );
    let sheet = parse_stylesheet("html, body { margin: 0; } #a { width: 100px; }");
    let mut session = LayoutSession::new();
    let first = session
        .layout(&document, &[&sheet], 400.0, 300.0, None, None)
        .clone();
    assert_same(
        &first,
        &layout_document(&document, &[&sheet], 400.0, 300.0, None, None),
        "initial",
    );

    let a = document.get_element_by_id("a").unwrap();
    document
        .set_text_data(
            document.children(a).unwrap()[0],
            "changed much longer text that wraps",
        )
        .unwrap();
    let after = session
        .layout(&document, &[&sheet], 400.0, 300.0, None, None)
        .clone();
    let full = layout_document(&document, &[&sheet], 400.0, 300.0, None, None);
    assert_same(&after, &full, "text change");
    // 尺寸确实变了（不是缓存残留）
    let box_a = find_box(after.root.as_ref().unwrap(), a).unwrap();
    let full_a = find_box(full.root.as_ref().unwrap(), a).unwrap();
    assert_eq!(box_a.rect, full_a.rect);
    assert!(full_a.rect.height > 10.0);
}

#[test]
fn incremental_style_change_matches_full_layout() {
    let mut document = Document::parse_html(
        "<html><body><div id='a' style='width:50px'>x</div><div id='b'>y</div></body></html>",
    );
    let sheet = parse_stylesheet("html, body { margin: 0; }");
    let mut session = LayoutSession::new();
    session.layout(&document, &[&sheet], 400.0, 300.0, None, None);
    let b = document.get_element_by_id("b").unwrap();
    document
        .set_attribute(b, "style", "width: 200px; height: 30px")
        .unwrap();
    let after = session
        .layout(&document, &[&sheet], 400.0, 300.0, None, None)
        .clone();
    let full = layout_document(&document, &[&sheet], 400.0, 300.0, None, None);
    assert_same(&after, &full, "style change");
    let box_b = find_box(after.root.as_ref().unwrap(), b).unwrap();
    assert!(
        (box_b.rect.width - 200.0).abs() < 0.5,
        "width={}",
        box_b.rect.width
    );
}

#[test]
fn incremental_append_child_matches_full_layout() {
    let mut document = Document::parse_html(
        "<html><body><div id='row' style='display:flex'><div id='a'>a</div></div></body></html>",
    );
    let sheet = parse_stylesheet("html, body { margin: 0; } #a { width: 40px; }");
    let mut session = LayoutSession::new();
    session.layout(&document, &[&sheet], 400.0, 300.0, None, None);
    let row = document.get_element_by_id("row").unwrap();
    let new_child = document.create_element("div");
    document
        .set_attribute(new_child, "style", "width: 60px; height: 20px")
        .unwrap();
    document.append_child(row, new_child).unwrap();
    let after = session
        .layout(&document, &[&sheet], 400.0, 300.0, None, None)
        .clone();
    let full = layout_document(&document, &[&sheet], 400.0, 300.0, None, None);
    assert_same(&after, &full, "append child");
    let new_box = find_box(after.root.as_ref().unwrap(), new_child).expect("new child box");
    assert!(
        (new_box.rect.width - 60.0).abs() < 0.5,
        "width={}",
        new_box.rect.width
    );
}

#[test]
fn incremental_container_with_pseudos_and_many_children_matches_full_layout() {
    let mut html = String::from("<html><body><div id='row' class='a'>");
    for _ in 0..20 {
        html.push_str("<div class='cell'></div>");
    }
    html.push_str("</div></body></html>");
    let mut document = Document::parse_html(&html);
    let sheet = parse_stylesheet(
        "html, body { margin: 0; } \
         #row { display: flex; flex-direction: row; width: 400px; } \
         #row.a { height: 40px; } #row.b { height: 42px; } \
         #row::before { content: ''; display: block; width: 10px; height: 10px; } \
         #row::after { content: ''; display: block; width: 12px; height: 10px; } \
         .cell { width: 5px; height: 20px; }",
    );
    let mut session = LayoutSession::new();
    session.layout(&document, &[&sheet], 400.0, 300.0, None, None);
    let row = document.get_element_by_id("row").unwrap();
    document.set_attribute(row, "class", "b").unwrap();
    let after = session
        .layout(&document, &[&sheet], 400.0, 300.0, None, None)
        .clone();
    let full = layout_document(&document, &[&sheet], 400.0, 300.0, None, None);
    assert_same(&after, &full, "container with pseudos and many children");
    let row_box = find_box(after.root.as_ref().unwrap(), row).expect("row box");
    assert_eq!(row_box.children.len(), 22);
    assert!(
        (row_box.children.first().unwrap().rect.width - 10.0).abs() < 0.5,
        "::before width={}",
        row_box.children.first().unwrap().rect.width
    );
    assert!(
        (row_box.children.last().unwrap().rect.width - 12.0).abs() < 0.5,
        "::after width={}",
        row_box.children.last().unwrap().rect.width
    );
    assert!((row_box.rect.height - 42.0).abs() < 0.5);
}

#[test]
fn incremental_plain_container_with_many_children_matches_full_layout() {
    let mut html = String::from("<html><body><div id='root' class='a'>");
    for _ in 0..50 {
        html.push_str("<div class='cell'></div>");
    }
    html.push_str("</div></body></html>");
    let mut document = Document::parse_html(&html);
    let sheet = parse_stylesheet(
        "html, body { margin: 0; } \
         #root { display: flex; flex-direction: column; width: 400px; } \
         #root.a { height: 100px; } #root.b { height: 120px; } \
         .cell { width: 10px; height: 2px; }",
    );
    let mut session = LayoutSession::new();
    session.layout(&document, &[&sheet], 400.0, 300.0, None, None);
    let root = document.get_element_by_id("root").unwrap();
    document.set_attribute(root, "class", "b").unwrap();
    let after = session
        .layout(&document, &[&sheet], 400.0, 300.0, None, None)
        .clone();
    let full = layout_document(&document, &[&sheet], 400.0, 300.0, None, None);
    assert_same(&after, &full, "plain container with many children");
    let root_box = find_box(after.root.as_ref().unwrap(), root).expect("root box");
    assert_eq!(root_box.children.len(), 50);
    assert!((root_box.rect.height - 120.0).abs() < 0.5);
}

#[test]
fn viewport_change_with_pseudo_and_percent_matches_full_layout() {
    let document = Document::parse_html(
        "<html><body><div id='root' style='display:flex;flex-direction:column;width:50%;height:50vh'><div class='cell' style='width:25%;height:50%'></div></div></body></html>",
    );
    let sheet = parse_stylesheet(
        "html, body { margin: 0; } #root::before { content: ''; display: block; width: 10%; height: 10%; }",
    );
    let root = document.get_element_by_id("root").unwrap();
    let mut session = LayoutSession::new();
    let first = session
        .layout(&document, &[&sheet], 400.0, 300.0, None, None)
        .clone();
    let first_box = find_box(first.root.as_ref().unwrap(), root).expect("first root");
    assert!((first_box.rect.width - 200.0).abs() < 0.5);
    assert!((first_box.rect.height - 150.0).abs() < 0.5);

    let second = session
        .layout(&document, &[&sheet], 800.0, 600.0, None, None)
        .clone();
    let full = layout_document(&document, &[&sheet], 800.0, 600.0, None, None);
    assert_same(&second, &full, "viewport change with pseudo and percent");
    let second_box = find_box(second.root.as_ref().unwrap(), root).expect("second root");
    assert!((second_box.rect.width - 400.0).abs() < 0.5);
    assert!((second_box.rect.height - 300.0).abs() < 0.5);
}

#[test]
fn forced_resync_updates_pseudo_viewport_width() {
    let document = Document::parse_html(
        "<html><body><div id='root' style='display:flex;flex-direction:row;width:100%;height:20px'><div class='cell' style='width:10px;height:10px'></div></div></body></html>",
    );
    let sheet = parse_stylesheet(
        "html, body { margin: 0; } #root::before { content: ''; display: block; width: 2vw; height: 10px; }",
    );
    assert_forced_resync_matches_full(&document, &sheet, (400.0, 300.0), (800.0, 600.0));
}

#[test]
fn forced_resync_creates_media_query_pseudo() {
    let document = Document::parse_html(
        "<html><body><div id='root' style='display:flex;flex-direction:row;width:100%;height:20px'></div></body></html>",
    );
    let sheet = parse_stylesheet(
        "html, body { margin: 0; } #root { display: flex; width: 100%; height: 20px; } \
         @media (min-width: 600px) { #root::after { content: ''; display: block; width: 10px; height: 10px; } }",
    );
    assert_forced_resync_matches_full(&document, &sheet, (400.0, 300.0), (800.0, 600.0));
    assert_forced_resync_matches_full(&document, &sheet, (800.0, 600.0), (400.0, 300.0));
}

#[test]
fn forced_resync_updates_flex_text_parent_style() {
    let document = Document::parse_html(
        "<html><body><div id='root' style='display:flex;flex-direction:column;width:200px;font-size:2vw;line-height:2'>hello</div></body></html>",
    );
    let sheet = parse_stylesheet("html, body { margin: 0; }");
    assert_forced_resync_matches_full(&document, &sheet, (400.0, 300.0), (800.0, 600.0));
    assert_forced_resync_matches_full(&document, &sheet, (800.0, 600.0), (400.0, 300.0));
}

#[test]
fn forced_resync_updates_ifc_text_run_style() {
    let document = Document::parse_html(
        "<html><body><div id='root' style='width:100px;font-size:2vw;line-height:2'>hello</div></body></html>",
    );
    let sheet = parse_stylesheet("html, body { margin: 0; }");
    assert_forced_resync_matches_full(&document, &sheet, (400.0, 300.0), (800.0, 600.0));
    assert_forced_resync_matches_full(&document, &sheet, (800.0, 600.0), (400.0, 300.0));
}

#[test]
fn forced_resync_toggles_media_display_and_inline_block() {
    let document = Document::parse_html(
        "<html><body><div id='root' style='width:400px'>\
         <div id='a' class='inl'></div><div id='b'></div><div id='c'><span></span></div>\
         </div></body></html>",
    );
    let sheet = parse_stylesheet(
        "html, body { margin: 0; }\
         #root { width: 400px; }\
         .inl { display: inline-block; width: 10px; height: 10px; }\
         @media (min-width: 600px) {\
           .inl { display: block; width: 20px; height: 20px; }\
           #b { display: none; }\
         }",
    );
    let resynced = LayoutTree {
        viewport: (800.0, 600.0),
        root: Some(forced_resync_root_box(
            &document,
            &sheet,
            (400.0, 300.0),
            (800.0, 600.0),
        )),
    };
    let full = layout_document(&document, &[&sheet], 800.0, 600.0, None, None);
    assert_same_geometry(&resynced, &full, "media toggle inline/block");
    let resynced = LayoutTree {
        viewport: (400.0, 300.0),
        root: Some(forced_resync_root_box(
            &document,
            &sheet,
            (800.0, 600.0),
            (400.0, 300.0),
        )),
    };
    let full = layout_document(&document, &[&sheet], 400.0, 300.0, None, None);
    assert_same_geometry(&resynced, &full, "media toggle inline/block back");
}

#[test]
fn forced_resync_reflows_flex_text_on_width_change() {
    let document = Document::parse_html(
        "<html><body><div id='root' style='display:flex;flex-direction:column;width:100%;line-height:2'>\
         hello world this is a longer text that should wrap at narrow width\
         </div></body></html>",
    );
    let sheet = parse_stylesheet("html, body { margin: 0; }");
    assert_forced_resync_matches_full(&document, &sheet, (400.0, 300.0), (800.0, 600.0));
    assert_forced_resync_matches_full(&document, &sheet, (800.0, 600.0), (400.0, 300.0));
}

#[test]
fn layout_with_history_reports_previous_tree() {
    let mut document = Document::parse_html(
        "<html><body><div id='a' style='width:50px'>x</div><div id='b'>y</div></body></html>",
    );
    let sheet = parse_stylesheet("html, body { margin: 0; }");
    let mut session = LayoutSession::new();
    let (first, previous, alloc_first) =
        session.layout_with_history(&document, &[&sheet], 400.0, 300.0, None, None);
    assert!(previous.is_none(), "首帧没有上一棵树");
    let first_snapshot = snapshot(first);
    let (cached, cached_previous, alloc_cached) =
        session.layout_with_history(&document, &[&sheet], 400.0, 300.0, None, None);
    assert_eq!(snapshot(cached), first_snapshot, "缓存命中应复用当前树");
    assert_eq!(alloc_cached, alloc_first, "缓存命中不递增布局树分配代际");
    let cached_previous = cached_previous.expect("缓存命中返回当前树作为上一帧");
    assert_eq!(snapshot(cached_previous), first_snapshot);

    let b = document.get_element_by_id("b").unwrap();
    document
        .set_attribute(b, "style", "width: 200px; height: 30px")
        .unwrap();
    let (changed, previous, alloc_changed) =
        session.layout_with_history(&document, &[&sheet], 400.0, 300.0, None, None);
    assert!(
        alloc_changed > alloc_first,
        "重建布局树（新分配盒）应递增分配代际"
    );
    let previous = previous.expect("重算后应返回旧树");
    assert_eq!(snapshot(previous), first_snapshot, "上一棵树应为重算前结果");
    let changed_snapshot = snapshot(changed);
    assert_ne!(changed_snapshot, first_snapshot);
    let full = layout_document(&document, &[&sheet], 400.0, 300.0, None, None);
    assert_eq!(changed_snapshot, snapshot(&full));
}

#[test]
fn incremental_ancestor_class_cascade_matches_full_layout() {
    let mut document = Document::parse_html(
        "<html><body><div id='root' class='a'><div id='c1' class='cell'></div><div id='c2' class='cell'></div></div></body></html>",
    );
    let sheet = parse_stylesheet(
        "html, body { margin: 0; } #root { display: flex; width: 100px; } \
         #root.a .cell { width: 2px; height: 10px; } \
         #root.b .cell { width: 4px; height: 10px; }",
    );
    let mut session = LayoutSession::new();
    let _ = session.layout(&document, &[&sheet], 400.0, 300.0, None, None);
    let root = document.get_element_by_id("root").unwrap();
    document.set_attribute(root, "class", "b").unwrap();
    let after = session
        .layout(&document, &[&sheet], 400.0, 300.0, None, None)
        .clone();
    let full = layout_document(&document, &[&sheet], 400.0, 300.0, None, None);
    assert_same(&after, &full, "ancestor class cascade");
    let c1 = find_box(
        after.root.as_ref().unwrap(),
        document.get_element_by_id("c1").unwrap(),
    )
    .unwrap();
    assert!(
        (c1.rect.width - 4.0).abs() < 0.5,
        "c1 width={}",
        c1.rect.width
    );
}
