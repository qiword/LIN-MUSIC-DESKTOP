//! DOM 兼容门面。
//!
//! DOM 节点树定义在 [`crate::domain::document`]；这里保留旧导入路径的 re-export。

pub use crate::domain::document::{
    Document, DomError, ElementData, Node, NodeId, NodeKind, parse_html,
};
