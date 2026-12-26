//! `worker.main` 宿主（`worker_main` 通道）：列表计算、配置档案与本地音乐元数据。
//!
//! 前端 `window.lx.worker.main` 的每个方法经 `worker_shim.js` 转成
//! `__zenithHostInvoke("worker_main", JSON.stringify({method, args}))`，
//! `handle()` 按 method 分发并返回 JSON 文本（失败为 `Err(message)`，JS 侧 Promise
//! 会 reject）。纯计算与文件操作在 Rust 直接实现；需 `node_modules` 的音频元数据
//! 类转交给 Node 子进程 [`MUSIC_BRIDGE`]。

use std::collections::{HashMap, VecDeque};
use std::io::Write as _;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::hosts::worker_s2t;

/// 音频元数据类的 Node 桥脚本（include_str 内嵌，用 `--input-type=module -e` 执行）。
const MUSIC_BRIDGE: &str = include_str!("../shims/worker_music.mjs");

/// 列表里「不喜欢」名称字段的分隔符（对应前端 `SPLIT_CHAR.DISLIKE_NAME`）。
const DISLIKE_NAME: &str = "@";
/// 不喜欢名称的变体别名（`SPLIT_CHAR.DISLIKE_NAME_ALIAS`）。
const DISLIKE_NAME_ALIAS: &str = "#";

// ---------------------------------------------------------------------------
// 简繁转换（langS2t）
// ---------------------------------------------------------------------------

/// 由简体字查繁体字。表在 `worker_s2t.rs`，与前端 `simplify-chinese-main` 同源。
fn s2t_text(text: &str) -> String {
    let simplified = worker_s2t::SIMPLIFIED;
    let traditional = worker_s2t::TRADITIONAL;
    // 建一次 HashMap，避免逐字线性扫描。
    let mut map: HashMap<char, char> = HashMap::new();
    for (s, t) in simplified.chars().zip(traditional.chars()) {
        map.entry(s).or_insert(t);
    }
    text.chars()
        .map(|ch| map.get(&ch).copied().unwrap_or(ch))
        .collect()
}

/// `langS2t(textBase64)`：base64 文本 → 简转繁 → base64 文本（对应前端
/// `worker/main/common.ts`，输入输出都是 base64）。
fn lang_s2t(args: &[Value]) -> Result<Value, String> {
    let encoded = args
        .first()
        .and_then(Value::as_str)
        .ok_or_else(|| "langS2t：缺少 base64 文本".to_owned())?;
    let bytes = base64_decode(encoded);
    let text = String::from_utf8_lossy(&bytes);
    let out = s2t_text(&text);
    Ok(Value::String(base64_encode(out.as_bytes())))
}

// ---------------------------------------------------------------------------
// 通用：base64（实现位于 `codec.rs`，此处保留薄封装以兼容既有调用）
// ---------------------------------------------------------------------------

pub(crate) fn base64_encode(bytes: &[u8]) -> String {
    crate::infra::codec::base64_encode(bytes)
}

pub(crate) fn base64_decode(text: &str) -> Vec<u8> {
    crate::infra::codec::base64_decode(text).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// 列表工具：字段提取、相似度、排序
// ---------------------------------------------------------------------------

/// 从 `MusicInfo` 里取某个字段（`name`/`singer`/`source`/`interval`/`albumName`）。
fn field_of(item: &Value, field: &str) -> Option<String> {
    match field {
        "albumName" => item
            .get("meta")
            .and_then(|meta| meta.get("albumName"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        _ => item.get(field).and_then(Value::as_str).map(str::to_owned),
    }
}

fn id_of(item: &Value) -> String {
    item.get("id")
        .map(|value| match value {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .unwrap_or_default()
}

/// `interval`(mm:ss) → 秒数（对应 `getIntv`）。
fn interval_seconds(item: &Value) -> i64 {
    let Some(interval) = item.get("interval").and_then(Value::as_str) else {
        return 0;
    };
    if interval.is_empty() {
        return 0;
    }
    let mut total = 0i64;
    let mut unit = 1i64;
    for part in interval.rsplit(':') {
        total += part.parse::<i64>().unwrap_or(0) * unit;
        unit *= 60;
    }
    total
}

/// `similar(a, b)`：按原文的 Levenshtein 归一化（1 - 距离 / max 长度）。
fn similar(a: &str, b: &str) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let (a, b) = if a.chars().count() > b.chars().count() {
        (b, a)
    } else {
        (a, b)
    };
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let al = a_chars.len();
    let bl = b_chars.len();
    let mut mp: Vec<usize> = (0..=bl).collect();
    for i in 1..=al {
        let ai = a_chars.get(i - 1).copied().unwrap_or('\0');
        let mut lt = mp.first().copied().unwrap_or(0);
        if let Some(first) = mp.first_mut() {
            *first += 1;
        }
        for j in 1..=bl {
            let cur = mp.get(j).copied().unwrap_or(0);
            let left = mp.get(j - 1).copied().unwrap_or(0);
            let bj = b_chars.get(j - 1).copied().unwrap_or('\0');
            let tmp = (cur + 1)
                .min(left + 1)
                .min(lt + if ai == bj { 0 } else { 1 });
            lt = cur;
            if let Some(slot) = mp.get_mut(j) {
                *slot = tmp;
            }
        }
    }
    1.0 - (mp.get(bl).copied().unwrap_or(0) as f64 / bl as f64)
}

/// `sortInsert`：按 `num` 降序插入（对应 `common.ts` 的 `sortInsert`）。
fn sort_insert(arr: &mut Vec<(f64, Value)>, num: f64, data: Value) {
    let mut left = 0usize;
    if !arr.is_empty() {
        let mut right = arr.len() - 1;
        loop {
            let middle = (left + right) / 2;
            let Some(&(mid_num, _)) = arr.get(middle) else {
                break;
            };
            if num == mid_num {
                left = middle;
                break;
            } else if num < mid_num {
                if middle == 0 {
                    left = 0;
                    break;
                }
                right = middle - 1;
            } else {
                left = middle + 1;
                if left > right {
                    break;
                }
            }
        }
        while left > 0 && arr.get(left - 1).is_some_and(|(score, _)| *score == num) {
            left -= 1;
        }
    }
    arr.insert(left.min(arr.len()), (num, data));
}

/// `sortListMusicInfo(list, sortType, fieldName, localeId)`。
///
/// 注意前端对 `up`/`down` 的取值：`up` 是升序、`down` 是降序（`localeCompare`
/// 直接比较，`interval` 用 `getIntv` 差）。`random` 用 Fisher–Yates 洗牌。
fn sort_list_music_info(args: &[Value]) -> Result<Value, String> {
    let list = args
        .first()
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| "sortListMusicInfo：缺少 list".to_owned())?;
    let sort_type = args
        .get(1)
        .and_then(Value::as_str)
        .unwrap_or("up")
        .to_owned();
    let field = args
        .get(2)
        .and_then(Value::as_str)
        .unwrap_or("name")
        .to_owned();
    let mut items = list;

    match sort_type.as_str() {
        "random" => {
            // 与前端 `arrShuffle` 相同：从后向前随机交换。
            let mut i = items.len();
            let mut seed = seed_from_time();
            while i > 0 {
                seed = xorshift(seed);
                let j = (seed % i as u64) as usize;
                i -= 1;
                items.swap(i, j);
            }
        }
        "up" | "down" => {
            let ascending = sort_type == "up";
            items.sort_by(|a, b| {
                if field == "interval" {
                    let x = interval_seconds(a);
                    let y = interval_seconds(b);
                    if ascending {
                        if a.get("interval").is_none() {
                            return if b.get("interval").is_none() {
                                std::cmp::Ordering::Equal
                            } else {
                                std::cmp::Ordering::Less
                            };
                        }
                        if b.get("interval").is_none() {
                            return std::cmp::Ordering::Greater;
                        }
                        x.cmp(&y)
                    } else {
                        if a.get("interval").is_none() {
                            return if b.get("interval").is_none() {
                                std::cmp::Ordering::Equal
                            } else {
                                std::cmp::Ordering::Greater
                            };
                        }
                        if b.get("interval").is_none() {
                            return std::cmp::Ordering::Less;
                        }
                        y.cmp(&x)
                    }
                } else {
                    let x = field_of(a, &field);
                    let y = field_of(b, &field);
                    match (x, y) {
                        (None, None) => std::cmp::Ordering::Equal,
                        (None, Some(_)) => {
                            if ascending {
                                std::cmp::Ordering::Less
                            } else {
                                std::cmp::Ordering::Greater
                            }
                        }
                        (Some(_), None) => {
                            if ascending {
                                std::cmp::Ordering::Greater
                            } else {
                                std::cmp::Ordering::Less
                            }
                        }
                        (Some(x), Some(y)) => {
                            if ascending {
                                x.cmp(&y)
                            } else {
                                y.cmp(&x)
                            }
                        }
                    }
                }
            });
        }
        _ => {}
    }
    Ok(Value::Array(items))
}

fn seed_from_time() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15)
}

fn xorshift(mut state: u64) -> u64 {
    state ^= state << 13;
    state ^= state >> 7;
    state ^= state << 17;
    if state == 0 {
        0x9E37_79B9_7F4A_7C15
    } else {
        state
    }
}

// ---------------------------------------------------------------------------
// 去重 / 搜索 / 创建排序列表
// ---------------------------------------------------------------------------

fn strip_variant_regex(name: &str) -> String {
    // 对应前端 `variantRxp2 = /\s|'|\.|,|，|&|"|、|\(|\)|（|）|`|~|-|<|>|\||\/|\]|\[/g`
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if matches!(
            ch,
            ' ' | '\t'
                | '\n'
                | '\r'
                | '\''
                | '.'
                | ','
                | '，'
                | '&'
                | '"'
                | '、'
                | '('
                | ')'
                | '（'
                | '）'
                | '`'
                | '~'
                | '-'
                | '<'
                | '>'
                | '|'
                | '/'
                | ']'
                | '['
        ) {
            continue;
        }
        out.push(ch);
    }
    out
}

/// 去掉“变体”括号段：`(xxx)` / `（xxx）`（对应 `variantRxp = /(\(|（).+(\)|）)/g`）。
///
/// 前端的正则没有 `?`（贪婪），会从第一个左括号吃到最后一个右括号；
/// 这里按同样语义实现：找第一个 `(` 或 `（`，再看其后是否还有 `)` 或 `）`，
/// 若有则整段删除。
fn strip_variant_parens(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::with_capacity(name.len());
    let mut i = 0;
    while i < chars.len() {
        let Some(&ch) = chars.get(i) else {
            break;
        };
        if ch == '(' || ch == '（' {
            // 找最后一个右括号（贪婪匹配）
            let rest = chars.get(i + 1..).unwrap_or(&[]);
            if let Some(last_close) = rest.iter().rposition(|&c| c == ')' || c == '）') {
                i += 1 + last_close + 1;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn filter_duplicate_music(args: &[Value]) -> Result<Value, String> {
    let list = args
        .first()
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| "filterDuplicateMusic：缺少 list".to_owned())?;
    let is_filter_variant = args.get(1).and_then(Value::as_bool).unwrap_or(true);
    let mut list_map: HashMap<String, Vec<Value>> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut duplicate_set = std::collections::HashSet::new();
    for music_info in list {
        let name = music_info
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let key = if is_filter_variant {
            let mut k = strip_variant_regex(&strip_variant_parens(&name));
            if k.is_empty() {
                k = name.split_whitespace().collect::<Vec<_>>().join("");
            }
            k
        } else {
            name.trim().to_owned()
        };
        if list_map.contains_key(&key) {
            duplicate_set.insert(key.clone());
        } else {
            order.push(key.clone());
        }
        list_map.entry(key).or_default().push(music_info);
    }
    let mut duplicate_names: Vec<String> = duplicate_set.into_iter().collect();
    duplicate_names.sort();
    let mut out = Vec::new();
    for name in duplicate_names {
        if let Some(list) = list_map.get(&name) {
            out.extend(list.iter().cloned());
        }
    }
    Ok(Value::Array(out))
}

fn search_list_music(args: &[Value]) -> Result<Value, String> {
    let list = args
        .first()
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| "searchListMusic：缺少 list".to_owned())?;
    let text = args
        .get(1)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_lowercase();
    let mut exact_name: Vec<Value> = Vec::new();
    let mut exact_singer: Vec<Value> = Vec::new();
    let mut exact_album: Vec<Value> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for m_info in &list {
        let name = m_info
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let singer = m_info
            .get("singer")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let album = m_info
            .get("meta")
            .and_then(|meta| meta.get("albumName"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let id = id_of(m_info);
        if name.contains(&text) {
            if seen.insert(id.clone()) {
                exact_name.push(m_info.clone());
            }
        } else if singer.contains(&text) {
            if seen.insert(id.clone()) {
                exact_singer.push(m_info.clone());
            }
        } else if album.contains(&text) {
            if seen.insert(id.clone()) {
                exact_album.push(m_info.clone());
            }
        }
    }
    // 模糊匹配：把 text 拆成字符，用 `.*` 连接，做一个子序列正则（i 标志）。
    // 前端用 `new RegExp`；这里手工做同样的子序列匹配，无需正则引擎。
    let fuzzy_chars: Vec<char> = text.chars().collect();
    let is_subsequence = |haystack: &str| -> bool {
        let lower = haystack.to_lowercase();
        let mut index = 0;
        for ch in lower.chars() {
            if index < fuzzy_chars.len() && fuzzy_chars.get(index) == Some(&ch) {
                index += 1;
            }
        }
        index == fuzzy_chars.len()
    };
    let mut fuzzy_results: Vec<(f64, Value)> = Vec::new();
    for m_info in &list {
        let id = id_of(m_info);
        if seen.contains(&id) {
            // 已在精确命中里？用宽松判断：靠 name/singer/album 是否命中。
        }
        let name = m_info.get("name").and_then(Value::as_str).unwrap_or("");
        let singer = m_info.get("singer").and_then(Value::as_str).unwrap_or("");
        let album = m_info
            .get("meta")
            .and_then(|meta| meta.get("albumName"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let combined = format!("{name}{singer}{album}");
        if is_subsequence(&combined) {
            let score = similar(&text, &combined);
            sort_insert(&mut fuzzy_results, score, m_info.clone());
        }
    }
    let mut out = Vec::new();
    out.extend(exact_name);
    out.extend(exact_singer);
    out.extend(exact_album);
    fuzzy_results.reverse();
    for (_, data) in fuzzy_results {
        out.push(data);
    }
    Ok(Value::Array(out))
}

fn create_sorted_list(args: &[Value]) -> Result<Value, String> {
    let mut list = args
        .first()
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| "createSortedList：缺少 list".to_owned())?;
    let position = args.get(1).and_then(Value::as_u64).unwrap_or(0) as usize;
    let ids: Vec<String> = args
        .get(2)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|value| match value {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect()
        })
        .unwrap_or_default();
    let mut map: HashMap<String, Value> = HashMap::new();
    for item in &list {
        map.insert(id_of(item), item.clone());
    }
    let mut moved: Vec<Value> = Vec::new();
    for id in &ids {
        if let Some(item) = map.remove(id) {
            moved.push(item);
        }
    }
    list.retain(|item| map.contains_key(&id_of(item)));
    let at = position.min(list.len());
    // 对应前端 `arrPushByPosition(list, infos, Math.min(position, list.length))`
    for (offset, item) in moved.into_iter().enumerate() {
        list.insert(at + offset, item);
    }
    Ok(Value::Array(list))
}

// ---------------------------------------------------------------------------
// filterMusicList（播放切歌过滤）
// ---------------------------------------------------------------------------

fn has_dislike(info: &Value, dislike: &DislikeInfo) -> bool {
    let normalize = |raw: Option<&str>| -> String {
        raw.unwrap_or("")
            .replace(DISLIKE_NAME, DISLIKE_NAME_ALIAS)
            .to_lowercase()
            .trim()
            .to_owned()
    };
    let name = normalize(info.get("name").and_then(Value::as_str));
    let singer = normalize(info.get("singer").and_then(Value::as_str));
    dislike.music_names.contains(&name)
        || dislike.singer_names.contains(&singer)
        || dislike
            .names
            .contains(&format!("{name}{DISLIKE_NAME}{singer}"))
}

#[derive(Default)]
struct DislikeInfo {
    music_names: std::collections::HashSet<String>,
    singer_names: std::collections::HashSet<String>,
    names: std::collections::HashSet<String>,
}

fn string_set(value: Option<&Value>) -> std::collections::HashSet<String> {
    value
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn filter_music_list(args: &[Value]) -> Result<Value, String> {
    let params = args
        .first()
        .cloned()
        .ok_or_else(|| "filterMusicList：缺少参数".to_owned())?;
    let list = params
        .get("list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let list_id = params.get("listId").and_then(Value::as_str).unwrap_or("");
    let is_next = params
        .get("isNext")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let player_music_info = params
        .get("playerMusicInfo")
        .filter(|v| !v.is_null())
        .cloned();
    let played_list: Vec<Value> = params
        .get("playedList")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let dislike_info = params.get("dislikeInfo").cloned().unwrap_or(Value::Null);
    let dislike = DislikeInfo {
        music_names: string_set(dislike_info.get("musicNames")),
        singer_names: string_set(dislike_info.get("singerNames")),
        names: string_set(dislike_info.get("names")),
    };

    let mut filtered_played: Vec<Value> = played_list
        .iter()
        .filter(|pm| {
            pm.get("listId").and_then(Value::as_str).unwrap_or("") == list_id
                && !pm
                    .get("isTempPlay")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
        })
        .filter_map(|pm| pm.get("musicInfo").cloned())
        .collect();

    let mut player_index: i64 = -1;
    let mut can_play_list: Vec<Value> = Vec::new();
    let mut filtered_list: Vec<Value> = Vec::new();
    let mut is_dislike = false;

    for s in &list {
        let is_download = s.get("progress").is_some();
        if is_download {
            if !s
                .get("isComplate")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                continue;
            }
        } else if has_dislike(s, &dislike) {
            let player_id = player_music_info.as_ref().map(id_of);
            if Some(id_of(s)) != player_id {
                continue;
            }
            is_dislike = true;
        }
        can_play_list.push(s.clone());
        let sid = id_of(s);
        if let Some(index) = filtered_played.iter().position(|m| id_of(m) == sid) {
            filtered_played.remove(index);
            continue;
        }
        filtered_list.push(s.clone());
    }

    if let Some(player) = player_music_info.as_ref() {
        let player_id = id_of(player);
        if is_dislike {
            if filtered_list.len() <= 1 {
                if !filtered_list.is_empty() {
                    filtered_list.remove(0);
                }
                if can_play_list.len() > 1 {
                    if let Some(current_index) =
                        can_play_list.iter().position(|m| id_of(m) == player_id)
                    {
                        if is_next {
                            let mut index = current_index as i64 - 1;
                            if index < 0 && can_play_list.len() > 1 {
                                index = can_play_list.len() as i64 - 2;
                            }
                            player_index = index;
                        } else {
                            player_index = current_index as i64;
                        }
                        can_play_list.remove(current_index);
                    }
                } else if !can_play_list.is_empty() {
                    can_play_list.remove(0);
                }
            } else {
                if let Some(current_index) =
                    filtered_list.iter().position(|m| id_of(m) == player_id)
                {
                    if is_next {
                        let mut index = current_index as i64 - 1;
                        if index < 0 && filtered_list.len() > 1 {
                            index = filtered_list.len() as i64 - 2;
                        }
                        player_index = index;
                    } else if filtered_list.len() <= 1 {
                        player_index = -1;
                    } else {
                        player_index = current_index as i64;
                    }
                    filtered_list.remove(current_index);
                }
            }
        } else {
            let base = if !filtered_list.is_empty() {
                &filtered_list
            } else {
                &can_play_list
            };
            player_index = base
                .iter()
                .position(|m| id_of(m) == player_id)
                .map(|index| index as i64)
                .unwrap_or(-1);
        }
    }

    Ok(json!({
        "filteredList": filtered_list,
        "canPlayList": can_play_list,
        "playerIndex": player_index,
    }))
}

// ---------------------------------------------------------------------------
// 文件类：配置档案（.lxmc = gzip JSON）、文本/CSV 导出
// ---------------------------------------------------------------------------

fn path_err(path: &str, error: std::io::Error) -> String {
    format!("文件操作失败（{path}）：{error}")
}

/// 对应前端 `readLxConfigFile(path)`：`.json` 直接读文本；否则当作 gzip
/// 压缩的 JSON 读（`.lxmc`），并兼容“被序列化两次”的旧数据。
fn read_lx_config_file(args: &[Value]) -> Result<Value, String> {
    let path = args
        .first()
        .and_then(Value::as_str)
        .ok_or_else(|| "readLxConfigFile：缺少路径".to_owned())?;
    let raw = std::fs::read(path).map_err(|error| path_err(path, error))?;
    if raw.is_empty() {
        return Ok(Value::Null);
    }
    let text = if path.ends_with(".json") {
        // 前端：isJSON 走 utf8，非 JSON 走 buffer 字符串。
        String::from_utf8_lossy(&raw).into_owned()
    } else {
        let mut decoder = flate2::read::GzDecoder::new(&raw[..]);
        let mut out = String::new();
        std::io::Read::read_to_string(&mut decoder, &mut out)
            .map_err(|error| format!("gunzip 失败（{path}）：{error}"))?;
        out
    };
    let mut data: Value =
        serde_json::from_str(&text).map_err(|error| format!("JSON 解析失败（{path}）：{error}"))?;
    // 修复旧版本被序列化两次：`typeof data != 'object'` 时再 parse 一次。
    if !data.is_object() {
        if let Value::String(inner) = &data {
            if let Ok(parsed) = serde_json::from_str::<Value>(inner) {
                data = parsed;
            }
        }
    }
    Ok(data)
}

/// 对应前端 `saveLxConfigFile(path, data)`：路径不以 `.lxmc` 结尾则补上，
/// 然后把 JSON 用 gzip 压缩写入。
fn save_lx_config_file(args: &[Value]) -> Result<Value, String> {
    let mut path = args
        .first()
        .and_then(Value::as_str)
        .ok_or_else(|| "saveLxConfigFile：缺少路径".to_owned())?
        .to_owned();
    let data = args.get(1).cloned().unwrap_or(Value::Null);
    if !path.ends_with(".lxmc") {
        path.push_str(".lxmc");
    }
    let json_text = data.to_string();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    std::io::Write::write_all(&mut encoder, json_text.as_bytes())
        .map_err(|error| format!("gzip 失败（{path}）：{error}"))?;
    let compressed = encoder
        .finish()
        .map_err(|error| format!("gzip 失败（{path}）：{error}"))?;
    std::fs::write(&path, compressed).map_err(|error| path_err(&path, error))?;
    Ok(Value::Null)
}

/// 对应前端 `saveStrToFile(path, str)`：把文本写入文件。
fn save_str_to_file(args: &[Value]) -> Result<Value, String> {
    let path = args
        .first()
        .and_then(Value::as_str)
        .ok_or_else(|| "saveStrToFile：缺少路径".to_owned())?;
    let text = args.get(1).and_then(Value::as_str).unwrap_or("");
    std::fs::write(path, text).map_err(|error| path_err(path, error))?;
    Ok(Value::Null)
}

/// 过滤文件名非法字符（对应 `fileNameRxp = /[\\/:*?#"<>|]/g`）。
fn filter_file_name(name: &str) -> String {
    name.chars()
        .filter(|ch| {
            !matches!(
                ch,
                '\\' | '/' | ':' | '*' | '?' | '#' | '"' | '<' | '>' | '|'
            )
        })
        .collect()
}

fn join_path(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// 列表项的名称/歌手/专辑字段（`exportPlayListTo*` 用）。
fn export_name(item: &Value) -> String {
    item.get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn export_singer(item: &Value) -> String {
    item.get("singer")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn export_album(item: &Value) -> String {
    item.get("meta")
        .and_then(|meta| meta.get("albumName"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

/// 对应前端 `exportPlayListToText(savePath, lists, isMerge)`：写出
/// `name  singer  album` 行。UTF-8 带 BOM。
fn export_play_list_to_text(args: &[Value]) -> Result<Value, String> {
    let save_path = args
        .first()
        .and_then(Value::as_str)
        .ok_or_else(|| "exportPlayListToText：缺少保存路径".to_owned())?;
    let lists = args
        .get(1)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let is_merge = args.get(2).and_then(Value::as_bool).unwrap_or(false);
    let bom = "\u{feff}";
    let build_list_text = |list: &Value| -> String {
        list.get("list")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|m| {
                        format!(
                            "{}  {}  {}",
                            export_name(m),
                            export_singer(m),
                            export_album(m)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default()
    };
    if is_merge {
        let text = lists
            .iter()
            .map(build_list_text)
            .collect::<Vec<_>>()
            .join("\n\n");
        std::fs::write(save_path, format!("{bom}{text}"))
            .map_err(|error| path_err(save_path, error))?;
    } else {
        for list in &lists {
            let name = list.get("name").and_then(Value::as_str).unwrap_or("");
            let file = join_path(
                save_path,
                &format!("lx_list_{}.txt", filter_file_name(name)),
            );
            std::fs::write(&file, format!("{bom}{}", build_list_text(list)))
                .map_err(|error| path_err(&file, error))?;
        }
    }
    Ok(Value::Null)
}

fn csv_filter_str(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut out = text.replace('"', "\"\"");
    if out.contains(',') {
        out = format!("\"{out}\"");
    }
    out
}

/// 对应前端 `exportPlayListToCSV(savePath, lists, isMerge, header)`。
fn export_play_list_to_csv(args: &[Value]) -> Result<Value, String> {
    let save_path = args
        .first()
        .and_then(Value::as_str)
        .ok_or_else(|| "exportPlayListToCSV：缺少保存路径".to_owned())?;
    let lists = args
        .get(1)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let is_merge = args.get(2).and_then(Value::as_bool).unwrap_or(false);
    let header = args.get(3).and_then(Value::as_str).unwrap_or("");
    let bom = "\u{feff}";
    let build_list_text = |list: &Value| -> String {
        list.get("list")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|m| {
                        format!(
                            "{},{},{}",
                            csv_filter_str(&export_name(m)),
                            csv_filter_str(&export_singer(m)),
                            csv_filter_str(&export_album(m))
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default()
    };
    if is_merge {
        let text = lists
            .iter()
            .map(build_list_text)
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(save_path, format!("{bom}{header}{text}"))
            .map_err(|error| path_err(save_path, error))?;
    } else {
        for list in &lists {
            let name = list.get("name").and_then(Value::as_str).unwrap_or("");
            let file = join_path(
                save_path,
                &format!("lx_list_{}.csv", filter_file_name(name)),
            );
            std::fs::write(&file, format!("{bom}{header}{}", build_list_text(list)))
                .map_err(|error| path_err(&file, error))?;
        }
    }
    Ok(Value::Null)
}

// ---------------------------------------------------------------------------
// 音频元数据类：转 Node 子进程（music-metadata / iconv-lite / jschardet / krc）
// ---------------------------------------------------------------------------

/// 用 Node 子进程执行 [`MUSIC_BRIDGE`]，stdin 传 `{method,args}`，stdout 读结果。
fn run_node_music_bridge(method: &str, args: &[Value]) -> Result<Value, String> {
    let node = crate::hosts::user_api::find_node()
        .ok_or_else(|| "未找到 node（音频元数据解析需要 Node 运行时）".to_owned())?;
    let payload = json!({ "method": method, "args": args }).to_string();
    let mut command = Command::new(&node);
    command
        .arg("--input-type=module")
        .arg("-e")
        .arg(MUSIC_BRIDGE)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let mut child = command
        .spawn()
        .map_err(|error| format!("启动音频元数据 Node 子进程失败：{error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(payload.as_bytes());
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("等待音频元数据 Node 子进程失败：{error}"))?;
    let text = String::from_utf8_lossy(&output.stdout);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("音频元数据 Node 子进程无输出：{}", stderr.trim()));
    }
    let parsed: Value = serde_json::from_str(trimmed)
        .map_err(|error| format!("音频元数据子进程返回格式错误：{error}"))?;
    if parsed.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        Ok(parsed.get("value").cloned().unwrap_or(Value::Null))
    } else {
        Err(parsed
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("音频元数据解析失败")
            .to_owned())
    }
}

// ---------------------------------------------------------------------------
// 分发
// ---------------------------------------------------------------------------

/// 处理一条 worker.main 请求：`{"method":"...","args":[...]}`（同步路径，仅测试用；
/// 生产路径走 [`WorkerHost`]，Node 桥方法在后台线程执行）。
#[cfg(test)]
pub fn handle(payload: &str) -> Result<String, String> {
    let (method, args) = parse_request(payload)?;
    let result = if is_node_bridge_method(&method) {
        run_node_music_bridge(&method, &args)?
    } else {
        dispatch(&method, &args)?
    };
    Ok(result.to_string())
}

/// 走 Node 子进程的 3 个方法（在后台线程执行，不阻塞主线程）。
const NODE_BRIDGE_METHODS: [&str; 3] = [
    "createLocalMusicInfos",
    "getMusicFilePic",
    "getMusicFileLyric",
];

fn is_node_bridge_method(method: &str) -> bool {
    NODE_BRIDGE_METHODS.contains(&method)
}

fn parse_request(payload: &str) -> Result<(String, Vec<Value>), String> {
    let value: Value = serde_json::from_str(payload)
        .map_err(|error| format!("worker_main 请求不是有效 JSON：{error}"))?;
    let method = value
        .get("method")
        .and_then(Value::as_str)
        .ok_or_else(|| "worker_main 请求缺少 method".to_owned())?
        .to_owned();
    let args: Vec<Value> = value
        .get("args")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok((method, args))
}

/// 同步分发非 Node 桥方法（纯计算 / 文件 IO）。
fn dispatch(method: &str, args: &[Value]) -> Result<Value, String> {
    match method {
        "langS2t" => lang_s2t(args),
        "filterMusicList" => filter_music_list(args),
        "sortListMusicInfo" => sort_list_music_info(args),
        "filterDuplicateMusic" => filter_duplicate_music(args),
        "searchListMusic" => search_list_music(args),
        "createSortedList" => create_sorted_list(args),
        "readLxConfigFile" => read_lx_config_file(args),
        "saveLxConfigFile" => save_lx_config_file(args),
        "saveStrToFile" => save_str_to_file(args),
        "exportPlayListToText" => export_play_list_to_text(args),
        "exportPlayListToCSV" => export_play_list_to_csv(args),
        other => Err(format!("未知 worker.main 方法：{other}")),
    }
}

/// 异步 `worker.main` 宿主：走 Node 子进程的 3 个方法提交到 `task::shared()`
/// 后台线程，立即返回 `{"async": id}`；结果由主循环 `poll()` 取回并以
/// `worker_main` 事件回派（避免主线程等子进程阻塞 UI）。
pub struct WorkerHost {
    next_id: AtomicU64,
    results: WorkerResultQueue,
}

/// 后台结果队列共享引用（id, 结果）——避免重复写出长类型。
type WorkerResultQueue = Arc<Mutex<VecDeque<(u64, Result<String, String>)>>>;

impl WorkerHost {
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            results: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    /// 处理一条 `worker.main` 请求。
    pub fn handle(&mut self, payload: &str) -> Result<String, String> {
        let (method, args) = parse_request(payload)?;
        if is_node_bridge_method(&method) {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let results = Arc::clone(&self.results);
            crate::infra::task::shared().submit(move || {
                let outcome = run_node_music_bridge(&method, &args).map(|value| value.to_string());
                if let Ok(mut queue) = results.lock() {
                    queue.push_back((id, outcome));
                }
            });
            return Ok(json!({ "async": id }).to_string());
        }
        let result = dispatch(&method, &args)?;
        Ok(result.to_string())
    }

    /// 非阻塞取出已完成的后台结果（供主循环每帧调用）。
    pub fn poll(&self) -> Vec<(u64, Result<String, String>)> {
        let mut out = Vec::new();
        if let Ok(mut queue) = self.results.lock() {
            out.reserve(queue.len());
            out.extend(queue.drain(..));
        }
        out
    }
}

impl Default for WorkerHost {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(method: &str, args: Value) -> Value {
        let out = handle(&json!({ "method": method, "args": args }).to_string())
            .unwrap_or_else(|error| panic!("{method} 失败：{error}"));
        serde_json::from_str(&out).expect("json")
    }

    fn music(id: &str, name: &str, singer: &str, album: &str, interval: &str) -> Value {
        json!({
            "id": id,
            "name": name,
            "singer": singer,
            "source": "kw",
            "interval": interval,
            "meta": { "albumName": album }
        })
    }

    #[test]
    fn lang_s2t_converts_simplified_to_traditional() {
        let encoded = base64_encode("万与专业".as_bytes());
        let out = handle(&json!({ "method": "langS2t", "args": [encoded] }).to_string())
            .expect("langS2t");
        let value: Value = serde_json::from_str(&out).expect("json");
        let decoded = base64_decode(value.as_str().expect("string"));
        assert_eq!(String::from_utf8(decoded).unwrap(), "萬與專業");
    }

    #[test]
    fn lang_s2t_preserves_unknown_and_ascii() {
        let encoded = base64_encode("Hello 123 。".as_bytes());
        let out = handle(&json!({ "method": "langS2t", "args": [encoded] }).to_string())
            .expect("langS2t");
        let value: Value = serde_json::from_str(&out).expect("json");
        let decoded = base64_decode(value.as_str().expect("string"));
        assert_eq!(String::from_utf8(decoded).unwrap(), "Hello 123 。");
    }

    #[test]
    fn sort_list_music_info_by_name_up_and_down() {
        let list = vec![
            music("1", "b", "s", "a", "03:00"),
            music("2", "a", "s", "a", "01:00"),
            music("3", "c", "s", "a", "02:00"),
        ];
        let up = call("sortListMusicInfo", json!([list, "up", "name", "zh-CN"]));
        let names: Vec<&str> = up
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["a", "b", "c"]);
        let down = call("sortListMusicInfo", json!([list, "down", "name", "zh-CN"]));
        let names: Vec<&str> = down
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["c", "b", "a"]);
    }

    #[test]
    fn sort_list_music_info_by_interval() {
        let list = vec![
            music("1", "b", "s", "a", "03:00"),
            music("2", "a", "s", "a", "01:30"),
            music("3", "c", "s", "a", "02:00"),
        ];
        let up = call(
            "sortListMusicInfo",
            json!([list, "up", "interval", "zh-CN"]),
        );
        let ids: Vec<&str> = up
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["2", "3", "1"]);
    }

    #[test]
    fn filter_duplicate_music_keeps_variants_together() {
        let list = vec![
            music("1", "晴天", "周杰伦", "a", "04:00"),
            music("2", "晴天 (Live)", "周杰伦", "a", "04:00"),
            music("3", "稻香", "周杰伦", "a", "03:30"),
        ];
        let out = call("filterDuplicateMusic", json!([list, true]));
        let names: Vec<&str> = out
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["晴天", "晴天 (Live)"]);
    }

    #[test]
    fn filter_duplicate_music_exact_without_variant() {
        let list = vec![
            music("1", "晴天", "周杰伦", "a", "04:00"),
            music("2", "晴天 (Live)", "周杰伦", "a", "04:00"),
        ];
        let out = call("filterDuplicateMusic", json!([list, false]));
        assert!(out.as_array().unwrap().is_empty());
    }

    #[test]
    fn search_list_music_prioritizes_name_singer_album() {
        let list = vec![
            music("1", "稻香", "周杰伦", "魔杰座", "03:30"),
            music("2", "晴天", "周杰伦", "叶惠美", "04:00"),
            music("3", "周杰伦", "周杰伦", "专辑", "04:00"),
            music("4", "其他", "其他", "晴天专辑", "04:00"),
        ];
        let out = call("searchListMusic", json!([list, "晴天"]));
        let ids: Vec<&str> = out
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        // 歌名命中 → 歌手名命中（周杰伦含“周杰伦”不匹配）→ 专辑名命中。
        assert_eq!(ids[0], "2");
        assert_eq!(ids[1], "4");
    }

    #[test]
    fn create_sorted_list_moves_items_to_position() {
        let list = vec![
            music("1", "a", "s", "a", "01:00"),
            music("2", "b", "s", "a", "01:00"),
            music("3", "c", "s", "a", "01:00"),
        ];
        let out = call("createSortedList", json!([list, 1, ["3"]]));
        let ids: Vec<&str> = out
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["1", "3", "2"]);
    }

    #[test]
    fn filter_music_list_keeps_current_index_without_dislike() {
        let list = vec![
            music("1", "a", "s", "a", "01:00"),
            music("2", "b", "s", "a", "01:00"),
            music("3", "c", "s", "a", "01:00"),
        ];
        let out = call(
            "filterMusicList",
            json!([{
                "listId": "default",
                "list": list,
                "playedList": [],
                "playerMusicInfo": music("2", "b", "s", "a", "01:00"),
                "dislikeInfo": { "names": [], "musicNames": [], "singerNames": [] },
                "isNext": true
            }]),
        );
        // 无 dislike 时：filteredList 保持原列表，playerIndex 指向当前歌曲。
        assert_eq!(out["playerIndex"], 1);
        assert_eq!(out["filteredList"].as_array().unwrap().len(), 3);
        assert_eq!(out["canPlayList"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn filter_music_list_when_next_on_disliked_returns_prev_index() {
        let list = vec![
            music("1", "a", "s", "a", "01:00"),
            music("2", "b", "s", "a", "01:00"),
            music("3", "c", "s", "a", "01:00"),
        ];
        let out = call(
            "filterMusicList",
            json!([{
                "listId": "default",
                "list": list,
                "playedList": [],
                "playerMusicInfo": music("2", "b", "s", "a", "01:00"),
                "dislikeInfo": { "names": [], "musicNames": ["b"], "singerNames": [] },
                "isNext": true
            }]),
        );
        // 当前歌曲被 dislike，过滤后 [1,3]，isNext → 前一首索引 0。
        assert_eq!(out["filteredList"].as_array().unwrap().len(), 2);
        assert_eq!(out["playerIndex"], 0);
    }

    #[test]
    fn filter_music_list_drops_disliked_current_song() {
        let list = vec![
            music("1", "a", "s", "a", "01:00"),
            music("2", "b", "s", "a", "01:00"),
        ];
        let out = call(
            "filterMusicList",
            json!([{
                "listId": "default",
                "list": list,
                "playedList": [],
                "playerMusicInfo": music("2", "b", "s", "a", "01:00"),
                "dislikeInfo": { "names": [], "musicNames": ["b"], "singerNames": [] },
                "isNext": false
            }]),
        );
        assert_eq!(out["filteredList"].as_array().unwrap().len(), 1);
        assert_eq!(out["filteredList"][0]["id"], "1");
    }

    #[test]
    fn save_and_read_lx_config_roundtrips_as_gzip() {
        let path = std::env::temp_dir().join(format!("lx-config-test-{}.lxmc", std::process::id()));
        let path_str = path.to_str().unwrap();
        let _ = std::fs::remove_file(&path);
        let data = json!({ "a": 1, "b": ["x"] });
        call("saveLxConfigFile", json!([path_str, data]));
        assert!(path.exists(), "应写入 gzip 文件");
        let raw = std::fs::read(&path).unwrap();
        assert_eq!(&raw[..2], &[0x1f, 0x8b], "应以 gzip 魔数开头");
        let read = call("readLxConfigFile", json!([path_str]));
        assert_eq!(read, data);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn export_play_list_to_csv_writes_header_and_rows() {
        let dir = std::env::temp_dir().join(format!("lx-export-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let dir_str = dir.to_str().unwrap();
        let merge_file = dir.join("merged.csv");
        let merge_str = merge_file.to_str().unwrap();
        let lists = json!([{
            "name": "我的列表",
            "list": [
                music("1", "晴天", "周杰伦", "叶惠美", "04:00")
            ]
        }]);
        // 合并模式：直接写 savePath 文件。
        call(
            "exportPlayListToCSV",
            json!([merge_str, lists, true, "name,singer,album\n"]),
        );
        let merged = std::fs::read_to_string(&merge_file).unwrap();
        assert!(merged.starts_with('\u{feff}'), "应带 BOM");
        assert!(merged.contains("晴天,周杰伦,叶惠美"), "{merged}");
        // 非合并模式：每个列表写 `lx_list_<name>.csv` 到目录。
        call(
            "exportPlayListToCSV",
            json!([dir_str, lists, false, "name,singer,album\n"]),
        );
        let per_list = std::fs::read_to_string(dir.join("lx_list_我的列表.csv")).unwrap();
        assert!(per_list.contains("晴天,周杰伦,叶惠美"), "{per_list}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_method_is_rejected() {
        assert!(handle(&json!({ "method": "nope", "args": [] }).to_string()).is_err());
    }

    #[test]
    fn create_local_music_infos_parses_wav_via_node_bridge() {
        if crate::hosts::user_api::find_node().is_none() {
            return;
        }
        // 生成 1 秒 8000Hz 16bit 单声道 WAV，再用 Node 桥解析为本地音乐条目。
        let path = std::env::temp_dir().join(format!("lx-worker-music-{}.wav", std::process::id()));
        let samples: Vec<i16> = (0..8000)
            .map(|i| ((i as f32 * 0.055).sin() * 10000.0) as i16)
            .collect();
        let data_size = (samples.len() * 2) as u32;
        let mut wav = Vec::with_capacity(44 + data_size as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_size).to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&8000u32.to_le_bytes());
        wav.extend_from_slice(&16000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_size.to_le_bytes());
        for sample in &samples {
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        std::fs::write(&path, &wav).expect("write wav");
        let path_str = path.to_str().unwrap();
        let out = call("createLocalMusicInfos", json!([[path_str]]));
        let list = out.as_array().expect("array");
        assert_eq!(list.len(), 1, "应解析出一个条目：{out}");
        assert_eq!(list[0]["source"], "local");
        assert_eq!(list[0]["meta"]["filePath"], path_str);
        assert_eq!(list[0]["meta"]["ext"], "wav");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn worker_host_runs_node_bridge_async_and_polls_result() {
        if crate::hosts::user_api::find_node().is_none() {
            return;
        }
        use std::time::{Duration, Instant};
        let mut host = WorkerHost::new();
        let started = Instant::now();
        let raw = host
            .handle(&json!({ "method": "createLocalMusicInfos", "args": [[]] }).to_string())
            .expect("handle");
        let elapsed = started.elapsed();
        let value: Value = serde_json::from_str(&raw).expect("json");
        let id = value
            .get("async")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| panic!("Node 桥方法应返回 {{async:id}}：{value}"));
        assert!(
            elapsed < Duration::from_millis(200),
            "worker_host.handle 不应等 Node 子进程（实际 {elapsed:?}）"
        );
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut outcome = None;
        while Instant::now() < deadline {
            for (rid, result) in host.poll() {
                if rid == id {
                    outcome = Some(result);
                }
            }
            if outcome.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let result = outcome.expect("后台 Node 桥结果应经 poll 取回");
        let value: Value =
            serde_json::from_str(&result.expect("createLocalMusicInfos")).expect("result json");
        assert!(value.as_array().is_some(), "空列表应返回数组：{value}");
    }

    #[test]
    fn get_music_file_lyric_reads_sibling_lrc() {
        if crate::hosts::user_api::find_node().is_none() {
            return;
        }
        let audio =
            std::env::temp_dir().join(format!("lx-worker-lyric-{}.mp3", std::process::id()));
        let lrc = std::env::temp_dir().join(format!("lx-worker-lyric-{}.lrc", std::process::id()));
        // 写一个空文件当“音频”（不用真解析：只要 .lrc 存在就会优先走 lrc 分支）。
        std::fs::write(&audio, b"").unwrap();
        std::fs::write(&lrc, "[00:00.00]测试歌词\n[00:01.00]第二句").unwrap();
        let out = call("getMusicFileLyric", json!([audio.to_str().unwrap()]));
        let lyric = out["lyric"].as_str().unwrap_or("");
        assert!(lyric.contains("测试歌词"), "{out}");
        let _ = std::fs::remove_file(&audio);
        let _ = std::fs::remove_file(&lrc);
    }
}
