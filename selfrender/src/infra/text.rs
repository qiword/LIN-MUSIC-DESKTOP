//! 文本序列化辅助。
//!
//! 把普通文本编码为 JSON 字符串字面量（含双引号），供宿主返回值/事件负载拼接使用。
//! 只处理 JSON 字符串必需转义；`< 0x20` 的控制字符输出 `\uXXXX`。

/// 把 `text` 编码为 JSON 字符串字面量（含外层双引号）。
pub fn json_string_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => {
                // 直接写 \uXXXX（8 个 ASCII 字节），不走 format!（避免分配）。
                const HEX: &[u8; 16] = b"0123456789abcdef";
                let code = ch as u32;
                out.push('\\');
                out.push('u');
                for shift in [12, 8, 4, 0] {
                    let nibble = (code >> shift) & 0x0f;
                    out.push(HEX.get(nibble as usize).copied().unwrap_or(b'0') as char);
                }
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}
