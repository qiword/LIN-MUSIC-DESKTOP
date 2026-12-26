//! 计算样式（ComputedStyle）。
//!
//! 在 [`super::cascade`] 的「属性名 → CSS 值文本」之上解析布局与绘制所需的
//! 强类型属性，并处理基础继承（`color`、`font-size`）。
//!
//! 属性集保持精简，只覆盖布局/渲染实际消费的部分。

use std::collections::BTreeMap;

use crate::ports::Color as PremulColor;

use super::ParsedStylesheet;
use super::cascade::cascade_style;
use super::typed::TypedDeclaration;
use crate::services::dom::{Document, NodeId};

/// 非预乘 sRGB 颜色，各通道 0–255。
// 值类型（Rgba/Display/Dimension/ComputedStyle 等）已迁到六边形核心域
// [`crate::domain::style`]；这里保留旧路径 re-export，`services::stylo::*` 导入不变。
pub use crate::domain::style::*;

mod apply;
mod apply_cascaded;
mod parse_basic;
mod parse_box;
mod parse_color;
mod parse_decor;
mod parse_font;
mod parse_geometry;
mod parse_transform;
mod style;
#[cfg(test)]
mod tests;

use apply_cascaded::*;
use parse_basic::*;
use parse_box::*;
use parse_decor::*;
use parse_font::*;
use parse_geometry::*;
use parse_transform::*;

pub use apply::{compute_style, compute_style_from_cascade};
pub use parse_color::parse_color;
pub(crate) use parse_decor::split_whitespace_ignoring_parens;
pub(super) use parse_font::parse_font_family_list;
pub(super) use parse_geometry::parse_dimension;
pub(crate) use parse_transform::for_each_css_function;
