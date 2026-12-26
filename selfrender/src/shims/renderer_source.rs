//! `renderer.js` 预处理（构建期与运行期共用）。
//!
//! - QuickJS 不支持 `??=` / `||=` / `&&=`，降级为 `=`；
//! - 去 `//# sourceMappingURL` 尾行；
//! - 包 try/catch 把启动错误写入 `window.__pocErrors`。

/// 把 `??=` / `||=` / `&&=` 降级为 `=`（QuickJS 语法兼容）。
/// 返回 `(降级后源码, ??=计数, ||=计数, &&=计数)`。
///
/// 单次扫描 + 单份输出缓冲（旧实现三次 `matches().count()` + 三次 `replace()` 会
/// 串行分配多份 1.7MiB 临时字符串）。
pub fn degrade_logical_assignment(source: &str) -> (String, usize, usize, usize) {
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len());
    let (mut n_qq, mut n_or, mut n_and) = (0usize, 0usize, 0usize);
    let mut i = 0usize;
    let mut seg_start = 0usize;
    // 三个模式均纯 ASCII；UTF-8 多字节序列不会包含 ASCII 字节，按字节扫描安全。
    while i < bytes.len() {
        let b0 = bytes.get(i).copied().unwrap_or(0);
        let third = bytes.get(i + 2).copied();
        let hit = match b0 {
            b'?' => bytes.get(i + 1) == Some(&b'?') && third == Some(b'='),
            b'|' => bytes.get(i + 1) == Some(&b'|') && third == Some(b'='),
            b'&' => bytes.get(i + 1) == Some(&b'&') && third == Some(b'='),
            _ => false,
        };
        if hit {
            if let Some(seg) = source.get(seg_start..i) {
                out.push_str(seg);
            }
            out.push('=');
            match b0 {
                b'?' => n_qq += 1,
                b'|' => n_or += 1,
                _ => n_and += 1,
            }
            i += 3;
            seg_start = i;
        } else {
            i += 1;
        }
    }
    if let Some(tail) = source.get(seg_start..) {
        out.push_str(tail);
    }
    (out, n_qq, n_or, n_and)
}

/// 去掉 sourceMappingURL 行（包裹进 try 块后会吞掉 `} catch`）。
pub fn strip_source_mapping(source: &str) -> String {
    // 直接用 String 拼接（不先 collect Vec<&str> 再 join）。
    let mut out = String::with_capacity(source.len());
    let mut first = true;
    for line in source.lines() {
        if line.trim_start().starts_with("//# sourceMappingURL") {
            continue;
        }
        if !first {
            out.push('\n');
        }
        out.push_str(line);
        first = false;
    }
    out
}

/// 包一层 try/catch，把真实启动错误写入 `window.__pocErrors`。
pub fn wrap_renderer(source: &str) -> String {
    format!(
        "try {{\n{}\n}} catch(e) {{ window.__pocErrors.push('BOOT: type=' + typeof e + ' name=' + (e&&e.name) + ' msg=' + (e&&e.message) + ' str=' + String(e).slice(0,120) + ' stack=' + (e&&e.stack)); }}",
        source
    )
}

/// 构建期编译字节码用：降级 + 去 sourceMappingURL + try/catch 包裹（不含 trace 注入）。
#[allow(dead_code)]
pub fn prepare_renderer_for_bytecode(source: &str) -> String {
    let (degraded, ..) = degrade_logical_assignment(source);
    let stripped = strip_source_mapping(&degraded);
    wrap_renderer(&stripped)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 旧的 `replace` 链参考实现（用于对照单次扫描的等价性）。
    fn reference_degrade(source: &str) -> (String, usize, usize, usize) {
        let n_qq = source.matches("??=").count();
        let n_or = source.matches("||=").count();
        let n_and = source.matches("&&=").count();
        let out = source
            .replace("??=", "=")
            .replace("||=", "=")
            .replace("&&=", "=");
        (out, n_qq, n_or, n_and)
    }

    #[test]
    fn degrade_matches_reference_on_tricky_inputs() {
        let cases = [
            "",
            "a ??= b",
            "a ||= b",
            "a &&= b",
            "??==",
            "||==",
            "&&==",
            "?||=",
            "??||=",
            "&&&=",
            "a??=b||=c&&=d",
            "a ??= '??=' && b",
            "emoji 😀 ??= '中文' ||= 1",
            "no assignments here",
        ];
        for case in cases {
            assert_eq!(
                degrade_logical_assignment(case),
                reference_degrade(case),
                "case={case:?}"
            );
        }
    }

    #[test]
    fn strip_source_mapping_drops_mapping_line() {
        let src = "a\nb\n//# sourceMappingURL=renderer.js.map\nc";
        assert_eq!(strip_source_mapping(src), "a\nb\nc");
        let only_mapping = "//# sourceMappingURL=x.map";
        assert_eq!(strip_source_mapping(only_mapping), "");
    }
}
