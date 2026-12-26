//! 通用编解码：base64 / hex / md5 / random bytes（供 `hosts` 各模块共用）。
//!
//! 只依赖标准库；纯计算、无全局状态。

// ---------------------------------------------------------------------------
// base64（不引入外部 crate）
// ---------------------------------------------------------------------------

/// 标准 base64 字母表（A-Z、a-z、0-9、+、/）。
const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// 取 `B64_TABLE` 第 `index` 个字符（`index & 63` 保证在表内，`get` 不 panic）。
fn b64(index: u32) -> char {
    B64_TABLE
        .get((index & 63) as usize)
        .copied()
        .unwrap_or(b'A') as char
}

pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut chunks = bytes.chunks_exact(3);
    for chunk in chunks.by_ref() {
        let Some(&b0) = chunk.first() else { continue };
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let n = ((b0 as u32) << 16) | ((b1 as u32) << 8) | b2 as u32;
        out.push(b64(n >> 18));
        out.push(b64(n >> 12));
        out.push(b64(n >> 6));
        out.push(b64(n));
    }
    let rem = chunks.remainder();
    if let Some(&b0) = rem.first() {
        let b1 = rem.get(1).copied().unwrap_or(0);
        let n = ((b0 as u32) << 16) | ((b1 as u32) << 8);
        out.push(b64(n >> 18));
        out.push(b64(n >> 12));
        if rem.len() > 1 {
            out.push(b64(n >> 6));
        } else {
            out.push('=');
        }
        out.push('=');
    }
    out
}

pub fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for ch in text.chars() {
        let value = match ch {
            'A'..='Z' => ch as u32 - 'A' as u32,
            'a'..='z' => ch as u32 - 'a' as u32 + 26,
            '0'..='9' => ch as u32 - '0' as u32 + 52,
            '+' => 62,
            '/' => 63,
            '=' => break,
            '\r' | '\n' | ' ' | '\t' => continue,
            _ => return Err(format!("非法 base64 字符：{ch}")),
        };
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// hex
// ---------------------------------------------------------------------------

pub fn hex_of(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS.get((byte >> 4) as usize & 0x0f).copied().unwrap_or(b'0') as char);
        out.push(DIGITS.get((byte & 0x0f) as usize).copied().unwrap_or(b'0') as char);
    }
    out
}

pub fn hex_decode(text: &str) -> Result<Vec<u8>, String> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err("hex 长度必须为偶数".to_owned());
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let [high_byte, low_byte] = pair else {
            continue;
        };
        let high = (*high_byte as char)
            .to_digit(16)
            .ok_or_else(|| "非法 hex".to_owned())?;
        let low = (*low_byte as char)
            .to_digit(16)
            .ok_or_else(|| "非法 hex".to_owned())?;
        out.push(((high << 4) | low) as u8);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// md5（RFC 1321，最小实现）
// ---------------------------------------------------------------------------

pub fn md5_hex(text: &str) -> String {
    hex_of(&md5_bytes(text.as_bytes()))
}

pub fn md5_bytes(input: &[u8]) -> [u8; 16] {
    let mut message = input.to_vec();
    let original_len_bits = (input.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&original_len_bits.to_le_bytes());

    let mut a0: u32 = 0x6745_2301;
    let mut b0: u32 = 0xefcd_ab89;
    let mut c0: u32 = 0x98ba_dcfe;
    let mut d0: u32 = 0x1032_5476;

    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    for chunk in message.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (index, word) in chunk.chunks_exact(4).enumerate() {
            let [w0, w1, w2, w3] = word else { continue };
            if let Some(slot) = m.get_mut(index) {
                *slot = u32::from_le_bytes([*w0, *w1, *w2, *w3]);
            }
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a
                .wrapping_add(f)
                .wrapping_add(K.get(i).copied().unwrap_or(0))
                .wrapping_add(m.get(g).copied().unwrap_or(0));
            b = b.wrapping_add(sum.rotate_left(S.get(i).copied().unwrap_or(0)));
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    for (slot, word) in out.chunks_exact_mut(4).zip([a0, b0, c0, d0]) {
        let bytes = word.to_le_bytes();
        if let [b0, b1, b2, b3] = slot {
            *b0 = bytes[0];
            *b1 = bytes[1];
            *b2 = bytes[2];
            *b3 = bytes[3];
        }
    }
    out
}

// ---------------------------------------------------------------------------
// random bytes
// ---------------------------------------------------------------------------

pub fn random_bytes(count: usize) -> Vec<u8> {
    use std::io::Read;
    let mut buffer = vec![0u8; count];
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        if file.read_exact(&mut buffer).is_ok() {
            return buffer;
        }
    }
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9_7f4a_7c15);
    for byte in buffer.iter_mut() {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        *byte = (seed >> 33) as u8;
    }
    buffer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrips_and_matches_rfc4648() {
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_decode("Zm9vYmFy").expect("decode"), b"foobar");
        assert_eq!(base64_decode("Zm8=").expect("decode"), b"fo");
    }

    #[test]
    fn hex_and_md5_match_known_vectors() {
        assert_eq!(hex_of(&[0x00, 0xff, 0x10]), "00ff10");
        assert_eq!(hex_decode("00ff10").expect("hex"), vec![0x00, 0xff, 0x10]);
        assert!(hex_decode("abc").is_err());
        assert_eq!(md5_hex(""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn random_bytes_respects_length() {
        let a = random_bytes(16);
        assert_eq!(a.len(), 16);
        let b = random_bytes(16);
        assert_ne!(a, b, "两次随机应不同");
    }
}
