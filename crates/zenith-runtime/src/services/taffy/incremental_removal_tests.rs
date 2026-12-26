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

#[test]
fn incremental_remove_child_matches_full_layout() {
    let mut document = Document::parse_html(
        "<html><body><div id='row' style='display:flex'><div id='a' style='width:40px'>a</div><div id='b'>b</div></div></body></html>",
    );
    let sheet = parse_stylesheet("html, body { margin: 0; }");
    let mut session = LayoutSession::new();
    session.layout(&document, &[&sheet], 400.0, 300.0, None, None);
    let row = document.get_element_by_id("row").unwrap();
    let a = document.get_element_by_id("a").unwrap();
    document.remove_child(row, a).unwrap();
    let after = session
        .layout(&document, &[&sheet], 400.0, 300.0, None, None)
        .clone();
    let full = layout_document(&document, &[&sheet], 400.0, 300.0, None, None);
    assert_eq!(
        snapshot(&after),
        snapshot(&full),
        "remove child incremental != full"
    );
}
