//! Node `crypto` / `zlib` 的 Rust 后端（`lx_crypto` / `lx_zlib` 通道）。
//!
//! 由 `node_shim.js` 的 `crypto` / `zlib` 模块调用，处理 AES-CBC/ECB、md5、
//! randomBytes 与 zlib inflate/deflate。
//!
//! 协议（请求/响应均为 JSON 文本）：
//! - `lx_crypto`: `{op: "aes-encrypt"|"aes-decrypt"|"md5"|"random-bytes", ...}`
//! - `lx_zlib`: `{op: "inflate"|"deflate"|"deflate-raw", data, enc}`
//!
//! `handle_*` 返回的元串由宿主桥包成 `{"ok":true,"value":...}` 或
//! `{"ok":false,"error":"..."}`。

use serde_json::{json, Value};

use crate::infra::codec::{base64_decode, base64_encode, hex_decode, hex_of, md5_bytes, random_bytes};

/// 处理 `lx_crypto` 请求。`Ok` 返回值的 JSON 文本由宿主桥再包一层 `{ok, value}`；
/// `Err` 由宿主桥包成 `{ok:false, error}`。
pub fn handle_crypto(payload: &str) -> Result<String, String> {
    dispatch_crypto(payload).map(|value| value.to_string())
}

/// 处理 `lx_zlib` 请求。`Ok` 由宿主桥包 `{ok, value}`；`Err` 包 `{ok:false, error}`。
pub fn handle_zlib(payload: &str) -> Result<String, String> {
    dispatch_zlib(payload).map(|value| value.to_string())
}

fn dispatch_crypto(payload: &str) -> Result<Value, String> {
    let request: Value = serde_json::from_str(payload)
        .map_err(|error| format!("crypto 请求不是有效 JSON：{error}"))?;
    let op = request
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| "crypto 请求缺少 op".to_owned())?;
    match op {
        "aes-encrypt" | "aes-128-ecb-encrypt" | "aes-decrypt" | "aes-128-ecb-decrypt" => {
            let encrypt = op.ends_with("encrypt") && !op.ends_with("decrypt");
            let mode = match request.get("mode").and_then(Value::as_str) {
                Some(mode) => mode,
                None => {
                    if op.contains("ecb") {
                        "aes-128-ecb"
                    } else {
                        "aes-128-cbc"
                    }
                }
            };
            let data = decode_field(&request, "data")?;
            // key / iv 固定用 hex（data 的 `enc` 只描述 data）。
            let key = request
                .get("key")
                .and_then(Value::as_str)
                .map(hex_decode)
                .transpose()?
                .unwrap_or_default();
            let iv = request
                .get("iv")
                .and_then(Value::as_str)
                .map(hex_decode)
                .transpose()?
                .unwrap_or_default();
            let out = if encrypt {
                aes_encrypt(&data, mode, &key, &iv)?
            } else {
                aes_decrypt(&data, mode, &key, &iv)?
            };
            Ok(json!({ "value": base64_encode(&out), "enc": "base64" }))
        }
        "md5" => {
            // md5 的 data 缺省按 utf8 文本处理（与 `Buffer.from(str)` 一致）；
            // 二进制调用方显式带 `enc: "base64"`。
            let digest = if request.get("enc").is_none() {
                let text = request
                    .get("data")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "md5 缺少 data".to_owned())?;
                md5_bytes(text.as_bytes())
            } else {
                let data = decode_field(&request, "data")?;
                md5_bytes(&data)
            };
            Ok(json!({ "value": hex_of(&digest) }))
        }
        "random-bytes" => {
            let size = request
                .get("size")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .clamp(0.0, 65536.0) as usize;
            Ok(json!({ "value": hex_of(&random_bytes(size)) }))
        }
        other => Err(format!("不支持的 crypto 操作：{other}")),
    }
}

fn dispatch_zlib(payload: &str) -> Result<Value, String> {
    let request: Value = serde_json::from_str(payload)
        .map_err(|error| format!("zlib 请求不是有效 JSON：{error}"))?;
    let op = request
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| "zlib 请求缺少 op".to_owned())?;
    let data = decode_field(&request, "data")?;
    let out = match op {
        "inflate" => inflate_bytes(&data)?,
        "deflate" => deflate_bytes(&data)?,
        "deflate-raw" => deflate_raw_bytes(&data)?,
        other => return Err(format!("不支持的 zlib 操作：{other}")),
    };
    Ok(json!({ "value": base64_encode(&out), "enc": "base64" }))
}

/// 按 `enc`（默认 `base64`，支持 `hex` / `utf8`）解码一个字段。
fn decode_field(request: &Value, name: &str) -> Result<Vec<u8>, String> {
    let raw = request
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("缺少字段 {name}"))?;
    let enc = request
        .get("enc")
        .and_then(Value::as_str)
        .unwrap_or("base64");
    decode_with(raw, enc)
}

fn decode_with(raw: &str, enc: &str) -> Result<Vec<u8>, String> {
    // 不分配小写化字符串；直接忽略大小写比较。
    if enc.eq_ignore_ascii_case("hex") {
        return hex_decode(raw);
    }
    if enc.eq_ignore_ascii_case("utf8")
        || enc.eq_ignore_ascii_case("utf-8")
        || enc.eq_ignore_ascii_case("text")
    {
        return Ok(raw.as_bytes().to_vec());
    }
    if enc.eq_ignore_ascii_case("binary") || enc.eq_ignore_ascii_case("latin1") {
        return Ok(raw.chars().map(|c| c as u8).collect());
    }
    base64_decode(raw)
}

/// 与 Node `createCipheriv(mode, key, iv)` 对齐的 AES 加密（PKCS7 填充）。
///
/// 支持 `aes-128-cbc` / `aes-192-cbc` / `aes-256-cbc` 与 `aes-128-ecb` / `aes-192-ecb` /
/// `aes-256-ecb`。ECB 忽略 `iv`（与 Node 一致，`iv` 传空串）。
pub fn aes_encrypt(input: &[u8], mode: &str, key: &[u8], iv: &[u8]) -> Result<Vec<u8>, String> {
    let normalized = mode.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "aes-128-cbc" | "aes-192-cbc" | "aes-256-cbc" => cbc_encrypt(input, &normalized, key, iv),
        "aes-128-ecb" | "aes-192-ecb" | "aes-256-ecb" => ecb_encrypt(input, &normalized, key),
        other => Err(format!("不支持的 AES 模式：{other}")),
    }
}

/// 与 Node `createDecipheriv(mode, key, iv)` 对齐的 AES 解密（去 PKCS7 填充）。
pub fn aes_decrypt(input: &[u8], mode: &str, key: &[u8], iv: &[u8]) -> Result<Vec<u8>, String> {
    let normalized = mode.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "aes-128-cbc" | "aes-192-cbc" | "aes-256-cbc" => cbc_decrypt(input, &normalized, key, iv),
        "aes-128-ecb" | "aes-192-ecb" | "aes-256-ecb" => ecb_decrypt(input, &normalized, key),
        other => Err(format!("不支持的 AES 模式：{other}")),
    }
}

fn cbc_encrypt(input: &[u8], mode: &str, key: &[u8], iv: &[u8]) -> Result<Vec<u8>, String> {
    use aes::cipher::block_padding::Pkcs7;
    use aes::cipher::{BlockEncryptMut, KeyIvInit};
    let iv = normalize_iv(iv)?;
    let iv = aes::cipher::generic_array::GenericArray::from_slice(&iv);
    match (mode, key.len()) {
        ("aes-128-cbc", 16) => {
            let cipher = cbc::Encryptor::<aes::Aes128>::new(key.into(), iv);
            Ok(cipher.encrypt_padded_vec_mut::<Pkcs7>(input))
        }
        ("aes-192-cbc", 24) => {
            let cipher = cbc::Encryptor::<aes::Aes192>::new(key.into(), iv);
            Ok(cipher.encrypt_padded_vec_mut::<Pkcs7>(input))
        }
        ("aes-256-cbc", 32) => {
            let cipher = cbc::Encryptor::<aes::Aes256>::new(key.into(), iv);
            Ok(cipher.encrypt_padded_vec_mut::<Pkcs7>(input))
        }
        (_, len) => Err(format!("{mode} 需要匹配的密钥长度（收到 {len}）")),
    }
}

fn cbc_decrypt(input: &[u8], mode: &str, key: &[u8], iv: &[u8]) -> Result<Vec<u8>, String> {
    use aes::cipher::block_padding::Pkcs7;
    use aes::cipher::{BlockDecryptMut, KeyIvInit};
    let iv = normalize_iv(iv)?;
    let iv = aes::cipher::generic_array::GenericArray::from_slice(&iv);
    let decrypt = |error: aes::cipher::block_padding::UnpadError| format!("AES 解密失败：{error}");
    match (mode, key.len()) {
        ("aes-128-cbc", 16) => cbc::Decryptor::<aes::Aes128>::new(key.into(), iv)
            .decrypt_padded_vec_mut::<Pkcs7>(input)
            .map_err(decrypt),
        ("aes-192-cbc", 24) => cbc::Decryptor::<aes::Aes192>::new(key.into(), iv)
            .decrypt_padded_vec_mut::<Pkcs7>(input)
            .map_err(decrypt),
        ("aes-256-cbc", 32) => cbc::Decryptor::<aes::Aes256>::new(key.into(), iv)
            .decrypt_padded_vec_mut::<Pkcs7>(input)
            .map_err(decrypt),
        (_, len) => Err(format!("{mode} 需要匹配的密钥长度（收到 {len}）")),
    }
}

/// PKCS7 填充到 16 字节块边界。
fn pkcs7_pad(input: &[u8]) -> Vec<u8> {
    let pad = 16 - (input.len() % 16);
    let mut out = Vec::with_capacity(input.len() + pad);
    out.extend_from_slice(input);
    out.extend(std::iter::repeat_n(pad as u8, pad));
    out
}

/// 去 PKCS7 填充（校验最后一个字节的填充长度）。
fn pkcs7_unpad(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.is_empty() || !data.len().is_multiple_of(16) {
        return Err("AES 解密失败：密文长度不是块大小的整数倍".to_owned());
    }
    let Some(&last) = data.last() else {
        return Err("AES 解密失败：密文为空".to_owned());
    };
    let pad = last as usize;
    if pad == 0 || pad > 16 {
        return Err("AES 解密失败：PKCS7 填充不合法".to_owned());
    }
    let Some(keep) = data.len().checked_sub(pad) else {
        return Err("AES 解密失败：PKCS7 填充不合法".to_owned());
    };
    let Some(padding) = data.get(keep..) else {
        return Err("AES 解密失败：PKCS7 填充不合法".to_owned());
    };
    if padding.iter().any(|byte| *byte as usize != pad) {
        return Err("AES 解密失败：PKCS7 填充不合法".to_owned());
    }
    Ok(data.get(..keep).map(<[u8]>::to_vec).unwrap_or_default())
}

/// ECB 加密（PKCS7 填充）；每个 16 字节块独立加密。
fn ecb_encrypt(input: &[u8], mode: &str, key: &[u8]) -> Result<Vec<u8>, String> {
    let padded = pkcs7_pad(input);
    let mut out = Vec::with_capacity(padded.len());
    let expected = match mode {
        "aes-128-ecb" => 16,
        "aes-192-ecb" => 24,
        "aes-256-ecb" => 32,
        _ => return Err(format!("不支持的 AES 模式：{mode}")),
    };
    if key.len() != expected {
        return Err(format!(
            "{mode} 需要 {expected} 字节密钥（收到 {}）",
            key.len()
        ));
    }
    match mode {
        "aes-128-ecb" => ecb_encrypt_with::<aes::Aes128>(&padded, key, &mut out)?,
        "aes-192-ecb" => ecb_encrypt_with::<aes::Aes192>(&padded, key, &mut out)?,
        _ => ecb_encrypt_with::<aes::Aes256>(&padded, key, &mut out)?,
    }
    Ok(out)
}

fn ecb_encrypt_with<
    C: aes::cipher::BlockCipher + aes::cipher::KeyInit + aes::cipher::BlockEncrypt,
>(
    padded: &[u8],
    key: &[u8],
    out: &mut Vec<u8>,
) -> Result<(), String> {
    use aes::cipher::generic_array::GenericArray;
    let cipher = C::new_from_slice(key)
        .map_err(|_| format!("AES 密钥长度不合法（收到 {} 字节）", key.len()))?;
    for block in padded.chunks_exact(16) {
        let mut block_arr = GenericArray::<u8, _>::clone_from_slice(block);
        cipher.encrypt_block(&mut block_arr);
        out.extend_from_slice(&block_arr);
    }
    Ok(())
}

/// ECB 解密（去 PKCS7 填充）。
fn ecb_decrypt(input: &[u8], mode: &str, key: &[u8]) -> Result<Vec<u8>, String> {
    let expected = match mode {
        "aes-128-ecb" => 16,
        "aes-192-ecb" => 24,
        "aes-256-ecb" => 32,
        _ => return Err(format!("不支持的 AES 模式：{mode}")),
    };
    if key.len() != expected {
        return Err(format!(
            "{mode} 需要 {expected} 字节密钥（收到 {}）",
            key.len()
        ));
    }
    if input.is_empty() || !input.len().is_multiple_of(16) {
        return Err("AES 解密失败：密文长度不是块大小的整数倍".to_owned());
    }
    let mut out = Vec::with_capacity(input.len());
    match mode {
        "aes-128-ecb" => ecb_decrypt_with::<aes::Aes128>(input, key, &mut out)?,
        "aes-192-ecb" => ecb_decrypt_with::<aes::Aes192>(input, key, &mut out)?,
        _ => ecb_decrypt_with::<aes::Aes256>(input, key, &mut out)?,
    }
    pkcs7_unpad(&out)
}

fn ecb_decrypt_with<
    C: aes::cipher::BlockCipher + aes::cipher::KeyInit + aes::cipher::BlockDecrypt,
>(
    input: &[u8],
    key: &[u8],
    out: &mut Vec<u8>,
) -> Result<(), String> {
    use aes::cipher::generic_array::GenericArray;
    let cipher = C::new_from_slice(key)
        .map_err(|_| format!("AES 密钥长度不合法（收到 {} 字节）", key.len()))?;
    for block in input.chunks_exact(16) {
        let mut block_arr = GenericArray::<u8, _>::clone_from_slice(block);
        cipher.decrypt_block(&mut block_arr);
        out.extend_from_slice(&block_arr);
    }
    Ok(())
}

/// Node 允许 CBC 传空 IV（按全 0 处理）；非空时必须 16 字节。
fn normalize_iv(iv: &[u8]) -> Result<[u8; 16], String> {
    if iv.is_empty() {
        return Ok([0u8; 16]);
    }
    if iv.len() != 16 {
        return Err(format!("AES CBC 需要 16 字节 IV（收到 {}）", iv.len()));
    }
    let mut out = [0u8; 16];
    out.copy_from_slice(iv);
    Ok(out)
}

pub fn inflate_bytes(data: &[u8]) -> Result<Vec<u8>, String> {
    use flate2::read::ZlibDecoder;
    use std::io::Read;
    let mut decoder = ZlibDecoder::new(data);
    // 预分配减少 read_to_end 的多次扩容（解压后大小通常 >= 输入）。
    let mut out = Vec::with_capacity(data.len().saturating_mul(2).max(64));
    decoder
        .read_to_end(&mut out)
        .map_err(|error| format!("zlib inflate 失败：{error}"))?;
    Ok(out)
}

pub fn deflate_bytes(data: &[u8]) -> Result<Vec<u8>, String> {
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::Write;
    let mut encoder = ZlibEncoder::new(
        Vec::with_capacity(data.len() / 2 + 64),
        Compression::default(),
    );
    encoder
        .write_all(data)
        .map_err(|error| format!("zlib deflate 失败：{error}"))?;
    encoder
        .finish()
        .map_err(|error| format!("zlib deflate 失败：{error}"))
}

/// 与 Node `zlib.deflateRaw` 对齐（无 zlib 头的原始 deflate）。
pub fn deflate_raw_bytes(data: &[u8]) -> Result<Vec<u8>, String> {
    use flate2::write::DeflateEncoder;
    use flate2::Compression;
    use std::io::Write;
    let mut encoder = DeflateEncoder::new(
        Vec::with_capacity(data.len() / 2 + 64),
        Compression::default(),
    );
    encoder
        .write_all(data)
        .map_err(|error| format!("zlib deflateRaw 失败：{error}"))?;
    encoder
        .finish()
        .map_err(|error| format!("zlib deflateRaw 失败：{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ecb_roundtrip_matches_node_crypto() {
        // Node 对照：aes-128-ecb, key = [112,87,39,61,199,250,41,191,57,68,45,114,221,94,140,228]
        // 加密 "{\"id\":16}" 后解密应还原。
        let key = [
            112u8, 87, 39, 61, 199, 250, 41, 191, 57, 68, 45, 114, 221, 94, 140, 228,
        ];
        let plain = b"{\"id\":16}";
        let encrypted = aes_encrypt(plain, "aes-128-ecb", &key, &[]).expect("encrypt");
        let decrypted = aes_decrypt(&encrypted, "aes-128-ecb", &key, &[]).expect("decrypt");
        assert_eq!(decrypted, plain);
    }

    #[test]
    fn cbc_roundtrip_and_md5() {
        let key = b"0CoJUm6Qyw8W8jud";
        let iv = b"0102030405060708";
        let encrypted = aes_encrypt(b"hello", "aes-128-cbc", key, iv).expect("encrypt");
        assert_eq!(
            hex_of(&encrypted),
            "f89f50def2f32c616eaa5585421dd3dc",
            "须与 Node `crypto.createCipheriv` 的输出一致"
        );
        let decrypted = aes_decrypt(&encrypted, "aes-128-cbc", key, iv).expect("decrypt");
        assert_eq!(decrypted, b"hello");
        assert_eq!(
            crate::infra::codec::md5_hex("abc"),
            "900150983cd24fb0d6963f7d28e17f72"
        );
    }

    #[test]
    fn crypto_host_handles_aes_md5_random() {
        let payload = json!({
            "op": "aes-encrypt",
            "mode": "aes-128-ecb",
            "enc": "hex",
            "data": hex_of(b"hello"),
            "key": hex_of(&[112u8, 87, 39, 61, 199, 250, 41, 191, 57, 68, 45, 114, 221, 94, 140, 228]),
            "iv": "",
        })
        .to_string();
        let response: Value =
            serde_json::from_str(&handle_crypto(&payload).expect("crypto ok")).expect("json");
        let encoded = response["value"].as_str().expect("value");
        let encrypted = base64_decode(encoded).expect("b64");
        let key = [
            112u8, 87, 39, 61, 199, 250, 41, 191, 57, 68, 45, 114, 221, 94, 140, 228,
        ];
        assert_eq!(
            aes_decrypt(&encrypted, "aes-128-ecb", &key, &[]).expect("dec"),
            b"hello"
        );

        let md5: Value =
            serde_json::from_str(&handle_crypto(r#"{"op":"md5","data":"abc"}"#).expect("md5 ok"))
                .expect("md5");
        assert_eq!(md5["value"], "900150983cd24fb0d6963f7d28e17f72");

        let random: Value = serde_json::from_str(
            &handle_crypto(r#"{"op":"random-bytes","size":16}"#).expect("random ok"),
        )
        .expect("random");
        assert_eq!(random["value"].as_str().expect("hex").len(), 32);
    }

    #[test]
    fn zlib_roundtrips_inflate_and_deflate_raw() {
        let deflated = deflate_bytes(b"hello zlib").expect("deflate");
        let payload = json!({ "op": "inflate", "data": base64_encode(&deflated) }).to_string();
        let response: Value =
            serde_json::from_str(&handle_zlib(&payload).expect("zlib ok")).expect("json");
        let inflated = base64_decode(response["value"].as_str().expect("value")).expect("b64");
        assert_eq!(inflated, b"hello zlib");

        let raw = deflate_raw_bytes(b"hello raw").expect("deflate raw");
        assert!(!raw.is_empty());
        use flate2::read::DeflateDecoder;
        use std::io::Read;
        let mut decoder = DeflateDecoder::new(raw.as_slice());
        let mut out = Vec::new();
        decoder.read_to_end(&mut out).expect("raw inflate");
        assert_eq!(out, b"hello raw");
    }
}
