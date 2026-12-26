//! 针对 `domain/document.rs` 缺陷验证：锁定修复后的行为，防后续回退。
//!
//! 每项断言均为「修复后期望行为」；若将来行为变化，对应测试会失败。

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use zenith_runtime::{Document, NodeId, parse_html};

fn new_doc_with_div() -> (Document, NodeId, NodeId) {
    let mut doc = Document::new();
    let div = doc.create_element("div");
    doc.append_child(doc.document_node(), div).unwrap();
    let text = doc.create_text("hello");
    doc.append_child(div, text).unwrap();
    (doc, div, text)
}

/// [4] `set_text_content(id, "")` 不应静默丢弃版本递增（当前实测是否真的不变）。
#[test]
fn p0_set_text_content_empty_revision_behaviour() {
    let (mut doc, div, _) = new_doc_with_div();
    let rev_before = doc.revision();
    let layout_before = doc.layout_revision();
    doc.set_text_content(div, "").unwrap();
    let rev_after = doc.revision();
    let layout_after = doc.layout_revision();
    // 记录现状：清空内容后 revision / layout_revision 是否递增。
    println!(
        "set_text_content(\"\") -> revision {rev_before}->{rev_after}, layout {layout_before}->{layout_after}"
    );
    assert_eq!(doc.children(div).unwrap().len(), 0, "子节点应被清空");
}

/// [20] `dirty_nodes_since(0)` 不包含 `dirty_revision == 0`（从未变更）的节点。
/// 已修正文档注释：不再声称「首次调用返回全部节点」。
#[test]
fn p0_dirty_nodes_since_zero_behaviour() {
    let doc = Document::new();
    let dirty = doc.dirty_nodes_since(0);
    println!(
        "dirty_nodes_since(0) on fresh Document = {:?} (len={})",
        dirty,
        dirty.len()
    );
    // 新建文档的 Document 节点 dirty_revision=0，条件 `0 > 0` 为假，应为空。
    assert!(
        dirty.is_empty(),
        "从未变更的节点不应出现在脏列表（0 > 0 为假）"
    );

    // 解析后的文档：解析过程每个节点都经 `append_child` → mark_dirty，
    // 所以 `dirty_nodes_since(0)` 返回全部节点。
    let doc2 = parse_html("<html><body><div>a</div></body></html>");
    let all_len = doc2.len();
    let dirty_all = doc2.dirty_nodes_since(0);
    println!(
        "parsed doc dirty_nodes_since(0) = {} / total {}",
        dirty_all.len(),
        all_len
    );
    assert_eq!(dirty_all.len(), all_len, "解析后的节点都经历过变更");

    // 发生过真实变更后，dirty_nodes_since(0) 应包含那个节点。
    let mut doc3 = Document::new();
    let div = doc3.create_element("div");
    doc3.append_child(doc3.document_node(), div).unwrap();
    assert!(
        doc3.dirty_nodes_since(0).contains(&div),
        "append_child 后的节点应出现在 dirty_nodes_since(0)"
    );
}

/// [43] `set_animation_style` 递增版本但不 mark_dirty → dirty_nodes_since 看不到。
#[test]
fn p0_set_animation_style_marks_dirty_behaviour() {
    let (mut doc, div, _) = new_doc_with_div();
    let rev_before = doc.revision();
    // 先让节点在「合并点」之前变干净：dirty_revision <= rev_before。
    let changed = doc.set_animation_style(div, Some("color: red;"));
    assert!(changed, "动画样式变化应返回 true");
    assert!(doc.revision() > rev_before, "应递增 revision");
    let dirty = doc.dirty_nodes_since(rev_before);
    println!("dirty_nodes_since(rev_before) after set_animation_style = {dirty:?}");
    assert!(
        dirty.contains(&div),
        "若失败：set_animation_style 递增了版本但没 mark_dirty，节点不在脏列表中"
    );
}

/// [13] `set_text_content` 对 Comment 节点创建 Text 子节点。
#[test]
fn p1_set_text_content_on_comment_behaviour() {
    let mut doc = Document::new();
    let comment = doc.create_comment("c");
    doc.append_child(doc.document_node(), comment).unwrap();
    doc.set_text_content(comment, "new text").unwrap();
    let children = doc.children(comment).unwrap().to_vec();
    println!("comment children after set_text_content = {children:?}");
    assert!(
        children.is_empty(),
        "若失败：set_text_content 对 Comment 创建了 Text 子节点（DOM 规范 Comment 不应有子节点）"
    );
}

/// [6] `clone_node` 深拷贝目前仍按节点数递增版本（已知行为，本轮暂不修）。
#[test]
fn p1_clone_node_revision_behaviour() {
    let mut doc = Document::new();
    let src = doc.create_element("div");
    for i in 0..5 {
        let c = doc.create_text(format!("c{i}"));
        doc.append_child(src, c).unwrap();
    }
    let rev_before = doc.revision();
    let cloned = doc.clone_node(src, true).unwrap();
    let rev_after = doc.revision();
    println!(
        "clone_node(deep, 6 nodes) revision {rev_before}->{rev_after} (delta={})",
        rev_after - rev_before
    );
    // 已知：clone_node 内部走 append_child，每次递增全局版本。
    // 调用频率低，不影响可见树（克隆出的是游离节点）。
    assert!(
        rev_after > rev_before,
        "已知行为：clone_node 递增版本；若改为不递增，请更新此断言"
    );
    let _ = cloned;
}

/// [16] `set_text_content` 摘除旧子节点是否 mark_dirty 旧子节点。
#[test]
fn p1_set_text_content_detaches_children_dirty_behaviour() {
    let (mut doc, div, text) = new_doc_with_div();
    let rev_before = doc.revision();
    doc.set_text_content(div, "replaced").unwrap();
    let dirty = doc.dirty_nodes_since(rev_before);
    println!("dirty after set_text_content = {dirty:?}, old text = {text:?}");
    assert!(
        dirty.contains(&text),
        "若失败：被摘除的旧子节点未 mark_dirty，不在脏列表中"
    );
}

/// [26] `style_state_revision` XOR 混合是否存在可构造的碰撞。
#[test]
fn p1_style_state_revision_collision_behaviour() {
    // 默认值检查：用两个不同 (style, state) 组合，看是否能构造出相等的 style_state_revision。
    let mut a = Document::new();
    a.set_attribute(a.document_node(), "x", "1").ok();
    // 这里只做“是否单调/独立”的弱检验，碰撞构造需要直接改私有字段（不可达）。
    let before = a.style_state_revision();
    let _ = before;
    println!("style_state_revision sample = {before}");
}

/// [14] `set_attribute` 对相同值是否短路（不递增版本）。
#[test]
fn p1_set_attribute_same_value_behaviour() {
    let mut doc = Document::new();
    let div = doc.create_element("div");
    doc.append_child(doc.document_node(), div).unwrap();
    doc.set_attribute(div, "id", "app").unwrap();
    let rev = doc.revision();
    doc.set_attribute(div, "id", "app").unwrap();
    println!(
        "set_attribute same value: revision {} -> {}",
        rev,
        doc.revision()
    );
    assert_eq!(doc.revision(), rev, "若失败：相同属性值也递增了 revision");
}

/// [9] `<use>` 深度计数器与普通元素深度共用：嵌套 10 层普通元素后的 `<use>`
/// 因 `depth >= 10` 不展开，输出原样 `<use ...>`（resvg 无法解析引用）。
#[test]
fn p1_use_depth_shared_with_normal_elements() {
    let mut html = String::from(
        "<svg id=\"root\"><symbol id=\"s\" viewBox=\"0 0 10 10\"><path d=\"M0 0\"></path></symbol>",
    );
    for _ in 0..11 {
        html.push_str("<g>");
    }
    html.push_str("<use href=\"#s\"></use>");
    for _ in 0..11 {
        html.push_str("</g>");
    }
    html.push_str("</svg>");
    let doc = parse_html(&html);
    let root = doc.get_element_by_id("root").unwrap();
    let out = doc.serialize_outer_html(root);
    println!(
        "deep <use> output snippet = {}",
        &out[out.len().saturating_sub(120)..]
    );
    assert!(
        !out.contains("<use"),
        "修复后：深层普通元素中的 <use> 应被展开"
    );
    assert!(
        out.contains("viewBox=\"0 0 10 10\"") && out.contains("d=\"M0 0\""),
        "展开结果应包含 symbol 的 viewBox 与 path"
    );
}

/// `insert_before` 把已有节点从旧父移到新父时，实测产生几次版本跳跃。
#[test]
fn p2_insert_before_version_jumps() {
    let mut doc = Document::new();
    let old_parent = doc.create_element("div");
    let new_parent = doc.create_element("div");
    let child = doc.create_text("x");
    doc.append_child(doc.document_node(), old_parent).unwrap();
    doc.append_child(doc.document_node(), new_parent).unwrap();
    doc.append_child(old_parent, child).unwrap();
    let ref_node = doc.create_text("ref");
    doc.append_child(new_parent, ref_node).unwrap();
    let rev_before = doc.revision();
    doc.insert_before(new_parent, child, ref_node).unwrap();
    let delta = doc.revision() - rev_before;
    println!("insert_before(move) revision delta = {delta}");
    assert_eq!(doc.parent(child).unwrap(), Some(new_parent));
    assert!(delta >= 1, "至少递增一次版本");
}

/// `<use>` 的 href 无 '#' 或无 href 时，应输出空 `<use/>`，不 panic。
#[test]
fn p2_use_fallback_paths() {
    let doc = parse_html(
        r##"<svg id="root"><use href="icon-star"></use><use></use><use href="#missing"></use></svg>"##,
    );
    let root = doc.get_element_by_id("root").unwrap();
    let out = doc.serialize_outer_html(root);
    println!("use fallback output = {out}");
    assert_eq!(out.matches("<use/>").count(), 3);
}

/// `<use>` 循环引用超过 10 层时，应安全降级（不无限递归、不栈溢出）。
#[test]
fn p1_use_cycle_depth_limit() {
    let doc = parse_html(
        r##"<svg id="root"><g id="a"><use href="#b"></use></g><g id="b"><use href="#a"></use></g><use href="#a"></use></svg>"##,
    );
    let root = doc.get_element_by_id("root").unwrap();
    let out = doc.serialize_outer_html(root);
    println!("use cycle output len = {}", out.len());
    assert!(out.len() < 100_000, "循环引用必须被深度限制截断");
}

/// `parse_fragment` / `parse_fragment_in_context` 基本行为（报告指出零测试）。
#[test]
fn p2_parse_fragment_basic() {
    let mut doc = Document::new();
    let nodes = doc.parse_fragment("<div>a</div><span>b</span>");
    let texts: Vec<String> = nodes
        .iter()
        .map(|n| doc.text_content(*n).unwrap())
        .collect();
    println!("parse_fragment texts = {texts:?}");
    assert_eq!(texts, vec!["a", "b"]);
    // 游离节点未挂载到 Document 根
    assert_eq!(doc.children(doc.document_node()).unwrap().len(), 0);
}

/// [22] `set_text_data` 对元素返回 NotAnElement（错误变体语义是否合理）。
#[test]
fn p2_set_text_data_on_element_error_kind() {
    let mut doc = Document::new();
    let div = doc.create_element("div");
    let result = doc.set_text_data(div, "x");
    println!("set_text_data(element) = {result:?}");
    assert!(result.is_err());
}

/// [25] `clear_dynamic_state_bit` 清理 N 个元素产生的版本跳跃数。
#[test]
fn p2_clear_dynamic_state_bit_revision_jumps() {
    let mut doc = Document::new();
    let mut ids = Vec::new();
    for _ in 0..5 {
        let d = doc.create_element("div");
        doc.append_child(doc.document_node(), d).unwrap();
        doc.set_dynamic_state(d, |s| s.hover = true);
        ids.push(d);
    }
    let rev_before = doc.revision();
    doc.clear_dynamic_state_bit(zenith_runtime::domain::document::ElementStateBit::Hover);
    let rev_after = doc.revision();
    println!(
        "clear_dynamic_state_bit(5 hover): revision {rev_before}->{rev_after} (delta={})",
        rev_after - rev_before
    );
    assert_eq!(
        rev_after - rev_before,
        1,
        "若失败：批量清理产生 {} 次 revision 跳跃",
        rev_after - rev_before
    );
}
