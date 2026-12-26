//! DOM 桥接：把 Arena [`Document`] 暴露给 QuickJS（rquickjs）脚本。
//!
//! - Rust 侧只暴露底层原语对象 `__zenithDom`（节点 id 为 `i32`）；
//! - 浏览器 DOM API 由 `dom_shim.js` 实现，浏览器环境（`window` 等）由
//!   `browser_shim.js` 补齐，两者直接读写这些原语；
//! - 回调通过线程局部的「活动文档」指针访问 [`Document`]，仅在求值期有效。
//!
//! 唯一需要 `unsafe` 的是读取活动文档/布局钩子指针。

use std::cell::Cell;
use std::ptr;
use std::rc::Rc;

use rquickjs::{Array, Coerced, Ctx, Exception, Function, IntoJs, Object, Value};

use crate::domain::document::ElementStateBit;
use crate::services::canvas::SharedCanvasStore;
use crate::services::dom::{Document, NodeId, NodeKind};

thread_local! {
    /// 当前正在执行 JS 的文档指针（仅在求值期间非空）。
    static ACTIVE_DOCUMENT: Cell<*mut Document> = const { Cell::new(ptr::null_mut()) };
}

/// 设置活动文档，返回之前的指针（供恢复）。
pub(crate) fn set_active_document(document: *mut Document) -> *mut Document {
    ACTIVE_DOCUMENT.with(|cell| cell.replace(document))
}

/// 恢复活动文档指针。
pub(crate) fn restore_active_document(previous: *mut Document) {
    ACTIVE_DOCUMENT.with(|cell| cell.set(previous));
}

/// 按需同步布局钩子：几何读取前调用，若布局过期则同步重排并返回 rects JSON，
/// 否则返回 `None`。
///
/// 钩子由 [`super::JsRuntime::set_layout_query_hook`] 安装。
pub type LayoutQueryHook = Box<dyn FnMut(&mut Document) -> Option<String>>;

thread_local! {
    /// 按需同步布局钩子的裸指针（单线程求值期生命周期，同 ACTIVE_DOCUMENT）。
    static ACTIVE_LAYOUT_HOOK: Cell<*mut LayoutQueryHook> = const { Cell::new(ptr::null_mut()) };
}

/// 设置当前求值期的按需布局钩子，返回旧指针（供恢复）。
pub(crate) fn set_layout_hook(hook: *mut LayoutQueryHook) -> *mut LayoutQueryHook {
    ACTIVE_LAYOUT_HOOK.with(|cell| cell.replace(hook))
}

/// 恢复按需布局钩子。
pub(crate) fn restore_layout_hook(previous: *mut LayoutQueryHook) {
    ACTIVE_LAYOUT_HOOK.with(|cell| cell.set(previous));
}

/// 调用按需布局钩子（若已安装）。
fn query_layout_hook(document: *mut Document) -> Option<String> {
    let pointer = ACTIVE_LAYOUT_HOOK.with(|cell| cell.get());
    if pointer.is_null() {
        return None;
    }
    // SAFETY: 钩子指针只在会话求值 JS 期间指向栈上的 Hook 值；此时没有其他借用。
    let hook = unsafe { &mut *pointer };
    // SAFETY: 文档指针来自 `ACTIVE_DOCUMENT`，只在单线程 JS 求值期有效且无其他借用。
    let document = unsafe { &mut *document };
    hook(document)
}

fn active_document() -> *mut Document {
    let pointer = ACTIVE_DOCUMENT.with(|cell| cell.get());
    assert!(!pointer.is_null(), "DOM 回调执行时没有活动文档");
    pointer
}

/// 对活动文档做一次可变访问（仅在 JS 回调内调用）。
fn with_document<R>(f: impl FnOnce(&mut Document) -> R) -> R {
    let pointer = active_document();
    // SAFETY: 指针只在单线程求值期间指向 `JsRuntime` 持有的 Document，
    // 求值期间不存在其他借用。
    let document = unsafe { &mut *pointer };
    f(document)
}

fn to_id(raw: i32) -> NodeId {
    NodeId(raw as u32)
}

/// 安装 `__zenithDom` 原语对象，并求值 DOM / 浏览器 shim。
pub(crate) fn install(ctx: &Ctx<'_>, canvas_store: SharedCanvasStore) -> rquickjs::Result<()> {
    install_bridge(ctx, canvas_store)?;
    ctx.eval::<(), _>(include_str!("dom_shim.js"))?;
    ctx.eval::<(), _>(include_str!("browser_shim.js"))?;
    Ok(())
}

fn install_bridge<'js>(ctx: &Ctx<'js>, canvas_store: SharedCanvasStore) -> rquickjs::Result<()> {
    let bridge = Object::new(ctx.clone())?;

    bridge.set(
        "createElement",
        Function::new(ctx.clone(), |tag: Coerced<String>| -> i32 {
            with_document(|doc| doc.create_element(&tag.0).0 as i32)
        })?,
    )?;
    bridge.set(
        "createText",
        Function::new(ctx.clone(), |text: Coerced<String>| -> i32 {
            with_document(|doc| doc.create_text(text.0).0 as i32)
        })?,
    )?;
    bridge.set(
        "createComment",
        Function::new(ctx.clone(), |text: Coerced<String>| -> i32 {
            with_document(|doc| doc.create_comment(text.0).0 as i32)
        })?,
    )?;
    bridge.set(
        "getElementById",
        Function::new(ctx.clone(), |id: Coerced<String>| -> i32 {
            with_document(|doc| {
                doc.get_element_by_id(&id.0)
                    .map_or(-1, |node| node.0 as i32)
            })
        })?,
    )?;
    bridge.set(
        "appendChild",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, parent: i32, child: i32| -> rquickjs::Result<()> {
                with_document(|doc| {
                    doc.append_child(to_id(parent), to_id(child))
                        .map_err(|error| Exception::throw_type(&ctx, &error.to_string()))
                })
            },
        )?,
    )?;
    bridge.set(
        "insertBefore",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, parent: i32, child: i32, reference: i32| -> rquickjs::Result<()> {
                with_document(|doc| {
                    doc.insert_before(to_id(parent), to_id(child), to_id(reference))
                        .map_err(|error| Exception::throw_type(&ctx, &error.to_string()))
                })
            },
        )?,
    )?;
    bridge.set(
        "removeChild",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, parent: i32, child: i32| -> rquickjs::Result<()> {
                with_document(|doc| {
                    doc.remove_child(to_id(parent), to_id(child))
                        .map_err(|error| Exception::throw_type(&ctx, &error.to_string()))
                })
            },
        )?,
    )?;
    bridge.set(
        "removeNode",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, node: i32| -> rquickjs::Result<()> {
                with_document(|doc| {
                    doc.detach_node(to_id(node))
                        .map_err(|error| Exception::throw_type(&ctx, &error.to_string()))
                })
            },
        )?,
    )?;
    bridge.set(
        "setAttribute",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>,
             node: i32,
             name: Coerced<String>,
             value: Coerced<String>|
             -> rquickjs::Result<()> {
                with_document(|doc| {
                    doc.set_attribute(to_id(node), &name.0, &value.0)
                        .map_err(|error| Exception::throw_type(&ctx, &error.to_string()))
                })
            },
        )?,
    )?;
    bridge.set(
        "getAttribute",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, node: i32, name: Coerced<String>| -> rquickjs::Result<Value<'js>> {
                let value =
                    with_document(|doc| doc.get_attribute(to_id(node), &name.0).map(str::to_owned));
                match value {
                    Some(text) => Ok(text.into_js(&ctx)?),
                    None => Ok(Value::new_null(ctx.clone())),
                }
            },
        )?,
    )?;
    bridge.set(
        "removeAttribute",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, node: i32, name: Coerced<String>| -> rquickjs::Result<bool> {
                with_document(|doc| {
                    doc.remove_attribute(to_id(node), &name.0)
                        .map_err(|error| Exception::throw_type(&ctx, &error.to_string()))
                })
            },
        )?,
    )?;
    bridge.set(
        "attributeNames",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, node: i32| -> rquickjs::Result<Array<'js>> {
                let names: Vec<String> = with_document(|doc| {
                    doc.element(to_id(node))
                        .map(|element| element.attributes().keys().cloned().collect())
                        .unwrap_or_default()
                });
                let array = Array::new(ctx.clone())?;
                for (index, name) in names.into_iter().enumerate() {
                    array.set(index, name)?;
                }
                Ok(array)
            },
        )?,
    )?;
    bridge.set(
        "nodeType",
        Function::new(ctx.clone(), |node: i32| -> i32 {
            with_document(|doc| match doc.node(to_id(node)).map(|n| n.kind()) {
                Some(NodeKind::Element(_)) => 1,
                Some(NodeKind::Text(_)) => 3,
                Some(NodeKind::Comment(_)) => 8,
                Some(NodeKind::Document) => 9,
                None => 0,
            })
        })?,
    )?;
    bridge.set(
        "tagName",
        Function::new(ctx.clone(), |node: i32| -> String {
            with_document(|doc| {
                doc.element(to_id(node))
                    .map(|element| element.tag_name().to_owned())
                    .unwrap_or_default()
            })
        })?,
    )?;
    bridge.set(
        "textData",
        Function::new(ctx.clone(), |node: i32| -> String {
            with_document(|doc| match doc.node(to_id(node)).map(|n| n.kind()) {
                Some(NodeKind::Text(text) | NodeKind::Comment(text)) => text.clone(),
                _ => String::new(),
            })
        })?,
    )?;
    bridge.set(
        "setTextData",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, node: i32, text: Coerced<String>| -> rquickjs::Result<()> {
                with_document(|doc| {
                    doc.set_text_data(to_id(node), &text.0)
                        .map_err(|error| Exception::throw_type(&ctx, &error.to_string()))
                })
            },
        )?,
    )?;
    bridge.set(
        "textContent",
        Function::new(ctx.clone(), |node: i32| -> String {
            with_document(|doc| doc.text_content(to_id(node)).unwrap_or_default())
        })?,
    )?;
    bridge.set(
        "setTextContent",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, node: i32, text: Coerced<String>| -> rquickjs::Result<()> {
                with_document(|doc| {
                    doc.set_text_content(to_id(node), &text.0)
                        .map_err(|error| Exception::throw_type(&ctx, &error.to_string()))
                })
            },
        )?,
    )?;
    bridge.set(
        "parent",
        Function::new(ctx.clone(), |node: i32| -> i32 {
            with_document(|doc| {
                doc.parent(to_id(node))
                    .ok()
                    .flatten()
                    .map_or(-1, |parent| parent.0 as i32)
            })
        })?,
    )?;
    bridge.set(
        "children",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, node: i32| -> rquickjs::Result<Array<'js>> {
                let id = to_id(node);
                let children: Vec<u32> = with_document(|doc| {
                    doc.children(id)
                        .map(|children| children.iter().map(|child| child.0).collect())
                        .unwrap_or_default()
                });
                let array = Array::new(ctx.clone())?;
                for (index, child) in children.into_iter().enumerate() {
                    array.set(index, child as i32)?;
                }
                Ok(array)
            },
        )?,
    )?;
    bridge.set(
        "parseFragment",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>,
             html: Coerced<String>,
             context: Option<i32>|
             -> rquickjs::Result<Array<'js>> {
                let context = context.filter(|id| *id >= 0).map(to_id);
                let ids: Vec<u32> = with_document(|doc| {
                    doc.parse_fragment_in_context(context, &html.0)
                        .into_iter()
                        .map(|node| node.0)
                        .collect()
                });
                let array = Array::new(ctx.clone())?;
                for (index, node) in ids.into_iter().enumerate() {
                    array.set(index, node as i32)?;
                }
                Ok(array)
            },
        )?,
    )?;
    bridge.set(
        "cloneNode",
        Function::new(ctx.clone(), |node: i32, deep: bool| -> i32 {
            with_document(|doc| {
                doc.clone_node(to_id(node), deep)
                    .map_or(-1, |clone| clone.0 as i32)
            })
        })?,
    )?;
    bridge.set(
        "contains",
        Function::new(ctx.clone(), |ancestor: i32, node: i32| -> bool {
            with_document(|doc| {
                let ancestor = to_id(ancestor);
                let mut current = to_id(node);
                loop {
                    if current == ancestor {
                        return true;
                    }
                    match doc.parent(current).ok().flatten() {
                        Some(parent) => current = parent,
                        None => return false,
                    }
                }
            })
        })?,
    )?;
    bridge.set(
        "setCaret",
        Function::new(
            ctx.clone(),
            |node: i32, start: i32, end: i32, focus: i32| -> i32 {
                with_document(|doc| {
                    if node < 0 {
                        doc.clear_text_selection();
                    } else {
                        doc.set_text_selection_focus(
                            to_id(node),
                            start.max(0) as usize,
                            end.max(0) as usize,
                            focus.max(0) as usize,
                        );
                    }
                });
                0
            },
        )?,
    )?;
    bridge.set(
        "setScroll",
        Function::new(ctx.clone(), |node: i32, top: f64, left: f64| -> i32 {
            if node >= 0 {
                with_document(|doc| {
                    doc.set_scroll_offset(to_id(node), left as f32, top as f32);
                });
            }
            0
        })?,
    )?;
    // 同步 checkbox/radio 的 `checked` 到 Rust 动态状态，供 CSS `:checked` 选择器。
    bridge.set(
        "setChecked",
        Function::new(ctx.clone(), |node: i32, checked: bool| -> i32 {
            if node >= 0 {
                with_document(|doc| {
                    let _ = doc.set_dynamic_state(to_id(node), |state| state.checked = checked);
                });
            }
            0
        })?,
    )?;
    // 同步 JS `element.focus()` / `blur()` 到 Rust 动态状态，供 CSS `:focus` 选择器。
    bridge.set(
        "setFocus",
        Function::new(ctx.clone(), |node: i32| -> i32 {
            with_document(|doc| {
                doc.clear_dynamic_state_bit(ElementStateBit::Focus);
                if node >= 0 {
                    let _ = doc.set_dynamic_state(to_id(node), |state| state.focus = true);
                }
            });
            0
        })?,
    )?;
    // 按需同步布局：几何读取前调用；布局过期时同步重排并返回 rects JSON
    // （空串表示布局仍最新）。
    bridge.set(
        "syncLayout",
        Function::new(ctx.clone(), || -> String {
            let pointer = active_document();
            query_layout_hook(pointer).unwrap_or_default()
        })?,
    )?;
    bridge.set(
        "log",
        Function::new(ctx.clone(), |message: Coerced<String>| {
            println!("{}", message.0);
        })?,
    )?;

    ctx.globals().set("__zenithDom", bridge)?;

    // Canvas 2D：JS 把 canvas 录制的命令 JSON 交给 Rust 光栅化并缓存。
    // 返回空串表示成功，非空为错误文本。
    let flush_store = Rc::clone(&canvas_store);
    let canvas_flush = Function::new(
        ctx.clone(),
        move |node_id: i32, json: Coerced<String>, width: i32, height: i32| -> String {
            if node_id < 0 || width <= 0 || height <= 0 {
                return "无效画布参数".to_owned();
            }
            match flush_store.borrow_mut().flush(
                node_id as u32,
                &json.0,
                width as u32,
                height as u32,
            ) {
                Ok(()) => String::new(),
                Err(error) => error,
            }
        },
    )?;
    ctx.globals().set("__zenithCanvasFlush", canvas_flush)?;
    Ok(())
}
