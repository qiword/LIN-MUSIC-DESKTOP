//! CSS Animations 引擎（`@keyframes` + `animation-*`）。
//!
//! - [`KeyframesCatalog`]：从 `ParsedStylesheet` 提取 `@keyframes` 规则；
//! - [`AnimationSpec`]：某元素由 `animation-*` 声明的动画参数；
//! - [`AnimationEngine`]：每帧推进动画，把插值出的声明写入 `Document::set_animation_style`，
//!   由级联层在行内样式之后应用（动画覆盖普通声明，不覆盖 `!important`）。
//!
//! 插值支持数值+单位、颜色、`transform` 函数列表与 `opacity` 等；其余离散切换。

use std::collections::HashMap;

use style::shared_lock::SharedRwLockReadGuard;
use style::stylesheets::CssRule;

use crate::domain::document::{Document, NodeId};
use crate::services::stylo::CascadedStyle;
use crate::services::stylo::ParsedStylesheet;

/// 单个关键帧：`offset`（0..=1）与该帧声明的（属性名, CSS 值文本）。
#[derive(Clone, Debug)]
pub struct KeyframeStep {
    pub offset: f32,
    pub declarations: Vec<(String, String)>,
}

/// 一个 `@keyframes` 规则。
#[derive(Clone, Debug)]
pub struct KeyframesRule {
    pub name: String,
    pub steps: Vec<KeyframeStep>,
}

/// 全部 `@keyframes` 规则（按名字索引）。
#[derive(Default, Clone, Debug)]
pub struct KeyframesCatalog {
    rules: HashMap<String, KeyframesRule>,
}

impl KeyframesCatalog {
    /// 从样式表里提取 `@keyframes`（递归进入 `@media`）。
    pub fn from_sheet(sheet: &ParsedStylesheet) -> Self {
        let guard = sheet.stylesheet().shared_lock.read();
        let contents = sheet.stylesheet().contents.read_with(&guard);
        let mut rules = HashMap::new();
        collect_keyframes(contents.rules(&guard), &guard, &mut rules);
        Self { rules }
    }

    /// 取某个名字的关键帧规则。
    pub fn get(&self, name: &str) -> Option<&KeyframesRule> {
        self.rules.get(name)
    }

    /// 规则数量（测试/诊断用）。
    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }
}

fn collect_keyframes(
    rules: &[CssRule],
    guard: &SharedRwLockReadGuard,
    out: &mut HashMap<String, KeyframesRule>,
) {
    for rule in rules {
        match rule {
            CssRule::Keyframes(keyframes) => {
                let keyframes = keyframes.read_with(guard);
                let name = keyframes.name.as_atom().to_string();
                if name.is_empty() {
                    continue;
                }
                let mut steps = Vec::new();
                for locked in &keyframes.keyframes {
                    let keyframe = locked.read_with(guard);
                    let block = keyframe.block.read_with(guard);
                    let declarations = compile_animation_block(block);
                    if declarations.is_empty() {
                        continue;
                    }
                    // `KeyframeSelectors` 的元组字段对 `zenith-runtime` 私有：用
                    // ToCss 序列化成 "0%, 50%" 再解析出各个 offset。
                    for offset in keyframe_offsets(&keyframe.selector) {
                        steps.push(KeyframeStep {
                            offset,
                            declarations: declarations.clone(),
                        });
                    }
                }
                steps.sort_by(|a, b| {
                    a.offset
                        .partial_cmp(&b.offset)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                out.insert(name.clone(), KeyframesRule { name, steps });
            }
            CssRule::Media(media) => {
                let inner = media.rules.read_with(guard);
                collect_keyframes(&inner.0, guard, out);
            }
            _ => {}
        }
    }
}

/// 把 `KeyframeSelectors` 解析成 offset 列表（0..=1）。
fn keyframe_offsets(selectors: &style::stylesheets::keyframes_rule::KeyframeSelectors) -> Vec<f32> {
    use stylo_traits::ToCss;
    let mut text = String::new();
    if selectors
        .to_css(&mut stylo_traits::CssWriter::new(&mut text))
        .is_err()
    {
        return Vec::new();
    }
    let mut offsets = Vec::new();
    for part in text.split(',') {
        let part = part.trim().to_ascii_lowercase();
        if part == "from" {
            offsets.push(0.0);
        } else if part == "to" {
            offsets.push(1.0);
        } else if let Some(percent) = part.strip_suffix('%')
            && let Ok(value) = percent.trim().parse::<f32>()
        {
            offsets.push((value / 100.0).clamp(0.0, 1.0));
        }
    }
    offsets
}

/// 把关键帧声明块序列化为 `(属性名, 值文本)` 列表。
fn compile_animation_block(
    block: &style::properties::PropertyDeclarationBlock,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (declaration, _importance) in block.declaration_importance_iter() {
        let mut name = declaration.id().name().into_owned();
        let mut value = String::new();
        if declaration.to_css(&mut value).is_err() {
            value.clear();
        }
        if value.trim().is_empty()
            && let Some((source_name, raw)) = declaration.unparsed_variable_declaration()
        {
            name = source_name;
            value = raw;
        }
        if value.trim().is_empty() {
            continue;
        }
        // `-webkit-transform` 等前缀别名归一化为标准属性名。
        const WEBKIT_PREFIX: &str = "-webkit-";
        if name.starts_with(WEBKIT_PREFIX) {
            name.replace_range(..WEBKIT_PREFIX.len(), "");
        }
        out.push((name, value));
    }
    out
}

pub use crate::domain::style::AnimationSpec;

impl AnimationSpec {
    /// 从级联结果解析动画参数（取第一条动画；逗号分隔的多条动画按第一条处理）。
    pub fn from_cascaded(cascaded: &CascadedStyle) -> Option<Self> {
        let name_value = cascaded.get("animation-name")?;
        let first_name = name_value
            .split(',')
            .map(str::trim)
            .find(|part| !part.is_empty() && *part != "none")?;
        let duration_ms = parse_time_ms(cascaded.get("animation-duration")).unwrap_or(0.0);
        let delay_ms = parse_time_ms(cascaded.get("animation-delay")).unwrap_or(0.0);
        let iterations = parse_iterations(cascaded.get("animation-iteration-count")).unwrap_or(1.0);
        let timing_function = cascaded
            .get("animation-timing-function")
            .map(str::to_owned)
            .unwrap_or_else(|| "ease".to_owned());
        let direction = cascaded
            .get("animation-direction")
            .map(str::to_owned)
            .unwrap_or_else(|| "normal".to_owned());
        let fill_mode = cascaded
            .get("animation-fill-mode")
            .map(str::to_owned)
            .unwrap_or_else(|| "none".to_owned());
        let play_state = cascaded
            .get("animation-play-state")
            .map(str::to_owned)
            .unwrap_or_else(|| "running".to_owned());
        Some(Self {
            name: first_name.to_string(),
            duration_ms,
            delay_ms,
            iterations,
            timing_function,
            direction,
            fill_mode,
            play_state,
        })
    }
}

fn parse_time_ms(value: Option<&str>) -> Option<f64> {
    let text = value?.trim().split(',').next()?.trim();
    if let Some(ms) = text.strip_suffix("ms") {
        return ms.trim().parse::<f64>().ok().map(|v| v.max(0.0));
    }
    if let Some(seconds) = text.strip_suffix('s') {
        return seconds
            .trim()
            .parse::<f64>()
            .ok()
            .map(|v| (v * 1000.0).max(0.0));
    }
    text.parse::<f64>().ok().map(|v| (v * 1000.0).max(0.0))
}

fn parse_iterations(value: Option<&str>) -> Option<f64> {
    let text = value?.trim().split(',').next()?.trim();
    if text.eq_ignore_ascii_case("infinite") {
        return Some(f64::INFINITY);
    }
    text.parse::<f64>().ok().map(|v| v.max(0.0))
}

/// 一条正在运行的动画（节点的某个 `animation-name`）。
#[derive(Clone, Debug)]
struct ActiveAnimation {
    spec: AnimationSpec,
    /// 已累计的虚拟时间（毫秒，含 delay 与多轮迭代）。
    elapsed_ms: f64,
    /// 上次写入的样式文本（相同则跳过 `set_animation_style`，避免无效重绘）。
    last_style: String,
}

/// CSS 动画引擎：维护每个节点上的活动动画并在每帧推进。
#[derive(Default)]
pub struct AnimationEngine {
    active: HashMap<NodeId, ActiveAnimation>,
    /// 上次同步动画规格时的文档 revision（仅 DOM 变更时重新扫描）。
    synced_revision: Option<u64>,
    /// 关键帧目录（按样式表内容缓存）。
    catalog: KeyframesCatalog,
    catalog_key: Option<(usize, usize)>,
}

impl AnimationEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// 自样式表刷新关键帧目录（仅在样式表变化时重建）。
    pub fn ensure_catalog(&mut self, sheet: &ParsedStylesheet) {
        let key = (sheet.id() as usize, sheet.rule_count());
        if self.catalog_key == Some(key) {
            return;
        }
        self.catalog = KeyframesCatalog::from_sheet(sheet);
        self.catalog_key = Some(key);
    }

    /// 同步动画规格：文档 revision 变化时，重扫带 `animation-*` 的元素。
    ///
    /// `specs` 由样式缓存提供（元素 → 动画参数），避免这里重复级联。
    /// 返回是否清理了残留的动画期样式（动画声明被移除的元素）。
    fn sync_specs(
        &mut self,
        document: &mut Document,
        specs: &[(NodeId, Option<AnimationSpec>)],
    ) -> bool {
        let mut cleared = false;
        let mut seen = Vec::new();
        for (node, spec) in specs {
            if let Some(spec) = spec {
                if self.catalog.get(&spec.name).is_none() {
                    continue;
                }
                seen.push(*node);
                match self.active.get_mut(node) {
                    Some(active) => {
                        if active.spec.name != spec.name {
                            active.spec = spec.clone();
                            active.elapsed_ms = 0.0;
                            active.last_style.clear();
                        } else {
                            // 同一动画：保留已播放时间，只更新参数。
                            active.spec = spec.clone();
                        }
                    }
                    None => {
                        self.active.insert(
                            *node,
                            ActiveAnimation {
                                spec: spec.clone(),
                                elapsed_ms: 0.0,
                                last_style: String::new(),
                            },
                        );
                    }
                }
            }
        }
        // 移除已无动画声明的节点，同时清掉上次写入的动画期样式，避免停在动画中途。
        self.active.retain(|node, _| {
            if seen.contains(node) {
                true
            } else {
                if document.set_animation_style(*node, None) {
                    cleared = true;
                }
                false
            }
        });
        cleared
    }

    /// 推进一帧：返回是否有节点样式发生变化（需要重绘/重排）。
    ///
    /// `specs` 在 DOM 变更时由样式缓存重新收集；`document` 用于写动画期样式。
    pub fn tick(
        &mut self,
        dt_ms: f64,
        document: &mut Document,
        specs: &[(NodeId, Option<AnimationSpec>)],
        document_revision: u64,
    ) -> bool {
        // 每次推进都以最新规格为准（样式缓存首帧后才产出规格；`sync_specs`
        // 本身幂等：同一动画只更新时间、不重置已播放时间）。
        let mut changed = self.sync_specs(document, specs);
        self.synced_revision = Some(document_revision);
        if self.active.is_empty() {
            return changed;
        }
        let dt = if dt_ms.is_finite() && dt_ms > 0.0 {
            dt_ms
        } else {
            0.0
        };
        let mut finished = Vec::new();
        for (node, active) in self.active.iter_mut() {
            if active.spec.play_state == "paused" {
                continue;
            }
            active.elapsed_ms += dt;
            let progress = animation_progress(active);
            let Some(progress) = progress else {
                // 动画没开始（还在 delay 前），且没有 fill-backwards：保持初始。
                continue;
            };
            let Some(keyframes) = self.catalog.get(&active.spec.name) else {
                continue;
            };
            let style = interpolate_keyframes(keyframes, progress);
            if style != active.last_style {
                let text_changed = document.set_animation_style(*node, Some(&style));
                active.last_style = style;
                if text_changed {
                    changed = true;
                }
            }
            if animation_done(active) {
                finished.push(*node);
            }
        }
        for node in finished {
            let Some(active) = self.active.get(&node) else {
                continue;
            };
            let fill = active.spec.fill_mode.as_str();
            if !(fill == "forwards" || fill == "both") {
                // 不保留结束帧：清掉动画期样式，回到作者样式。
                if document.set_animation_style(node, None) {
                    changed = true;
                }
            }
            self.active.remove(&node);
        }
        changed
    }

    /// 当前是否有正在运行的动画（供宿主决定是否继续出帧）。
    pub fn has_running(&self) -> bool {
        self.active.values().any(|a| a.spec.play_state != "paused")
    }

    /// 下一次动画推进的唤醒间隔（毫秒）；没有活动动画返回 `None`。
    pub fn next_wake_ms(&self) -> Option<f64> {
        if self.active.is_empty() {
            None
        } else {
            Some(16.0)
        }
    }
}

/// 计算动画当前进度（0..=1，含方向与迭代）；未到 delay 返回 `None`。
fn animation_progress(active: &ActiveAnimation) -> Option<f32> {
    let spec = &active.spec;
    let duration = spec.duration_ms;
    let delay = spec.delay_ms;
    if active.elapsed_ms < delay {
        return None;
    }
    if duration <= 0.0 {
        return Some(1.0);
    }
    let local = active.elapsed_ms - delay;
    let total_iterations = spec.iterations;
    let iterations = local / duration;
    if iterations >= total_iterations {
        return Some(1.0);
    }
    let fractional = iterations.fract();
    let mut progress = fractional as f32;
    let cycle = iterations.floor() as i64;
    match spec.direction.as_str() {
        "reverse" => progress = 1.0 - progress,
        "alternate" => {
            if cycle % 2 != 0 {
                progress = 1.0 - progress;
            }
        }
        "alternate-reverse" if cycle % 2 == 0 => progress = 1.0 - progress,
        _ => {}
    }
    Some(progress.clamp(0.0, 1.0))
}

fn animation_done(active: &ActiveAnimation) -> bool {
    let spec = &active.spec;
    if !spec.iterations.is_finite() {
        return false;
    }
    let total = spec.delay_ms + spec.duration_ms * spec.iterations;
    active.elapsed_ms >= total
}

/// 按进度插值关键帧，返回「属性名: 值」声明文本（CSS 文本，交给级联解析）。
fn interpolate_keyframes(rule: &KeyframesRule, progress: f32) -> String {
    let steps = &rule.steps;
    if steps.is_empty() {
        return String::new();
    }
    if steps.len() == 1 {
        return style_text(&steps[0].declarations);
    }
    // 找 progress 所在区间（首帧 offset > progress 用首帧；末帧 offset < progress 用末帧）。
    let mut start = &steps[0];
    let mut end = &steps[steps.len() - 1];
    for window in steps.windows(2) {
        if progress >= window[0].offset && progress <= window[1].offset {
            start = &window[0];
            end = &window[1];
            break;
        }
    }
    if progress <= steps[0].offset {
        return style_text(&steps[0].declarations);
    }
    if progress >= steps[steps.len() - 1].offset {
        return style_text(&steps[steps.len() - 1].declarations);
    }
    let span = end.offset - start.offset;
    let local = if span > 0.0 {
        ((progress - start.offset) / span).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let mut names: Vec<&str> = Vec::new();
    for (name, _) in start.declarations.iter().chain(end.declarations.iter()) {
        if !names.contains(&name.as_str()) {
            names.push(name.as_str());
        }
    }
    let mut out = String::new();
    for name in names {
        let from = start
            .declarations
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str());
        let to = end
            .declarations
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str());
        if let Some(value) = interpolate_property(from, to, local) {
            if !out.is_empty() {
                out.push_str("; ");
            }
            out.push_str(name);
            out.push_str(": ");
            out.push_str(&value);
        }
    }
    out
}

fn style_text(declarations: &[(String, String)]) -> String {
    let mut out = String::new();
    for (name, value) in declarations {
        if !out.is_empty() {
            out.push_str("; ");
        }
        out.push_str(name);
        out.push_str(": ");
        out.push_str(value);
    }
    out
}

/// 插值单个属性值（文本）；`from`/`to` 可能缺一边。
fn interpolate_property(from: Option<&str>, to: Option<&str>, progress: f32) -> Option<String> {
    match (from, to) {
        (None, Some(to)) => Some(to.to_owned()),
        (Some(from), None) => Some(from.to_owned()),
        (None, None) => None,
        (Some(from), Some(to)) => Some(interpolate_value(from, to, progress)),
    }
}

/// 插值两个 CSS 值文本；不支持的类型按 50% 离散切换。
pub fn interpolate_value(from: &str, to: &str, progress: f32) -> String {
    let from = from.trim();
    let to = to.trim();
    if from == to {
        return from.to_owned();
    }
    if let (Some(n0), Some(n1)) = (parse_numeric(from), parse_numeric(to))
        && n0.unit.eq_ignore_ascii_case(n1.unit)
    {
        let value = n0.number + (n1.number - n0.number) * progress as f64;
        return format_number(value) + n0.unit;
    }
    if let (Some(c0), Some(c1)) = (parse_color(from), parse_color(to)) {
        let mix = |a: f32, b: f32| a + (b - a) * progress;
        return format!(
            "rgba({}, {}, {}, {:.3})",
            mix(c0[0], c1[0]).round() as u32,
            mix(c0[1], c1[1]).round() as u32,
            mix(c0[2], c1[2]).round() as u32,
            mix(c0[3], c1[3]) / 255.0
        );
    }
    if let (Some(t0), Some(t1)) = (
        parse_transform_functions(from),
        parse_transform_functions(to),
    ) && t0.len() == t1.len()
        && t0
            .iter()
            .zip(t1.iter())
            .all(|(a, b)| a.name == b.name && a.args.len() == b.args.len())
    {
        let mut out = String::new();
        for (a, b) in t0.iter().zip(t1.iter()) {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&a.name);
            out.push('(');
            for (index, (x, y)) in a.args.iter().zip(b.args.iter()).enumerate() {
                if index > 0 {
                    out.push(',');
                }
                let value = match (x.as_ref(), y.as_ref()) {
                    (Some(x), Some(y)) if x.unit.eq_ignore_ascii_case(y.unit) => {
                        format_number(x.number + (y.number - x.number) * progress as f64) + x.unit
                    }
                    _ => {
                        // 非数值参数（如关键词混用）：离散切换。
                        if progress < 0.5 {
                            a.args_raw[index].to_owned()
                        } else {
                            b.args_raw[index].to_owned()
                        }
                    }
                };
                out.push_str(&value);
            }
            out.push(')');
        }
        return out;
    }
    if progress < 0.5 {
        from.to_owned()
    } else {
        to.to_owned()
    }
}

fn format_number(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    if (rounded - rounded.round()).abs() < f64::EPSILON {
        format!("{}", rounded.round() as i64)
    } else {
        let text = format!("{rounded:.3}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

struct Numeric<'a> {
    number: f64,
    unit: &'a str,
}

fn parse_numeric(text: &str) -> Option<Numeric<'_>> {
    let text = text.trim();
    let split = text
        .char_indices()
        .find(|(_, ch)| ch.is_ascii_alphabetic() || *ch == '%')
        .map(|(i, _)| i)
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let number = number.trim().parse::<f64>().ok()?;
    if !number.is_finite() {
        return None;
    }
    Some(Numeric {
        number,
        unit: unit.trim(),
    })
}

fn parse_color(text: &str) -> Option<[f32; 4]> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("transparent") {
        return Some([0.0, 0.0, 0.0, 0.0]);
    }
    if let Some(hex) = text.strip_prefix('#') {
        let mut digits = [0u32; 8];
        let mut count = 0usize;
        for ch in hex.chars() {
            let slot = digits.get_mut(count)?;
            *slot = ch.to_digit(16)?;
            count += 1;
        }
        match count {
            3 => {
                return Some([
                    (digits[0] * 17) as f32,
                    (digits[1] * 17) as f32,
                    (digits[2] * 17) as f32,
                    255.0,
                ]);
            }
            4 => {
                return Some([
                    (digits[0] * 17) as f32,
                    (digits[1] * 17) as f32,
                    (digits[2] * 17) as f32,
                    (digits[3] * 17) as f32,
                ]);
            }
            6 => {
                return Some([
                    (digits[0] * 16 + digits[1]) as f32,
                    (digits[2] * 16 + digits[3]) as f32,
                    (digits[4] * 16 + digits[5]) as f32,
                    255.0,
                ]);
            }
            8 => {
                return Some([
                    (digits[0] * 16 + digits[1]) as f32,
                    (digits[2] * 16 + digits[3]) as f32,
                    (digits[4] * 16 + digits[5]) as f32,
                    (digits[6] * 16 + digits[7]) as f32,
                ]);
            }
            _ => return None,
        }
    }
    let inner = if text
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("rgba("))
    {
        text.get(5..)
    } else if text
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("rgb("))
    {
        text.get(4..)
    } else {
        return None;
    }?;
    let inner = inner.strip_suffix(')')?;
    let mut parts = inner.split(',').map(str::trim);
    let r = parts.next()?.parse::<f32>().ok()?;
    let g = parts.next()?.parse::<f32>().ok()?;
    let b = parts.next()?.parse::<f32>().ok()?;
    let a = if let Some(part) = parts.next() {
        // 第 4 个分量可能是 0..1 浮点或百分号。
        let alpha = part.trim_end_matches('%').parse::<f32>().ok()?;
        if part.ends_with('%') {
            alpha / 100.0
        } else {
            alpha
        }
    } else {
        1.0
    };
    Some([r, g, b, (a * 255.0).clamp(0.0, 255.0)])
}

struct TransformFunction<'a> {
    name: String,
    args: Vec<Option<Numeric<'a>>>,
    args_raw: Vec<&'a str>,
}

fn parse_transform_functions(text: &str) -> Option<Vec<TransformFunction<'_>>> {
    let mut functions = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let name_end = rest.find('(')?;
        let name = rest[..name_end].trim().to_ascii_lowercase();
        let after = &rest[name_end + 1..];
        let end = after.find(')')?;
        let inner = &after[..end];
        let mut args = Vec::new();
        let mut args_raw = Vec::new();
        for part in inner.split(',') {
            let trimmed = part.trim();
            args_raw.push(trimmed);
            // 函数参数可带单位（`10px` / `50%`）或无单位（`scale(1.05)`）。
            args.push(parse_numeric(trimmed));
        }
        functions.push(TransformFunction {
            name,
            args,
            args_raw,
        });
        rest = after[end + 1..].trim();
    }
    if functions.is_empty() {
        None
    } else {
        Some(functions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animation_spec_skips_none_name() {
        let doc = Document::parse_html("<html><body><div id='box'></div></body></html>");
        let box_node = doc.get_element_by_id("box").expect("box");
        let sheet = crate::services::stylo::parse_stylesheet(
            "div { animation-name: none, spin; animation-duration: 1s; }",
        );
        let cascaded =
            crate::services::stylo::cascade_style(&doc, box_node, &[&sheet], (1280.0, 720.0));
        let spec = AnimationSpec::from_cascaded(&cascaded).expect("spec");
        assert_eq!(spec.name, "spin");
        assert_eq!(spec.duration_ms, 1000.0);
    }

    #[test]
    fn parses_keyframes_from_stylesheet() {
        let sheet = crate::services::stylo::parse_stylesheet(
            "@keyframes flash { 0%, 50% { opacity: 1 } 25%, 75% { opacity: 0 } }",
        );
        let catalog = KeyframesCatalog::from_sheet(&sheet);
        let rule = catalog.get("flash").expect("flash keyframes");
        assert_eq!(rule.steps.len(), 4, "{:?}", rule.steps);
        let offsets: Vec<f32> = rule.steps.iter().map(|s| s.offset).collect();
        assert_eq!(offsets, vec![0.0, 0.25, 0.5, 0.75]);
        assert_eq!(rule.steps[0].declarations[0].0, "opacity");
    }

    #[test]
    fn interpolates_numeric_color_and_transform() {
        assert_eq!(interpolate_value("0px", "10px", 0.5), "5px");
        assert_eq!(interpolate_value("0%", "100%", 0.5), "50%");
        assert_eq!(interpolate_value("1", "0", 0.25), "0.75");
        assert_eq!(interpolate_value("red", "red", 0.5), "red");
        assert_eq!(
            interpolate_value("rgba(0, 0, 0, 1)", "rgba(255, 255, 255, 1)", 0.5),
            "rgba(128, 128, 128, 1.000)"
        );
        assert_eq!(
            interpolate_value("translateY(0px)", "translateY(10px)", 0.5),
            "translatey(5px)"
        );
        assert_eq!(
            interpolate_value("scale3d(1,1,1)", "scale3d(1.05,1.05,1.05)", 0.5),
            "scale3d(1.025,1.025,1.025)"
        );
        // 颜色解析：十六进制大小写、rgb() 前缀大小写与百分比 alpha。
        assert_eq!(
            interpolate_value("#FF0000", "#0000FF", 0.5),
            "rgba(128, 0, 128, 1.000)"
        );
        assert_eq!(
            interpolate_value("RGB(10, 20, 30)", "RGB(40, 50, 60)", 0.5),
            "rgba(25, 35, 45, 1.000)"
        );
        assert_eq!(
            interpolate_value("rgba(0, 0, 0, 50%)", "rgba(255, 255, 255, 100%)", 0.5),
            "rgba(128, 128, 128, 0.750)"
        );
    }
}
