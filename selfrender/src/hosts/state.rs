//! 状态快照持久化（`lx_state`）：关闭时写入，启动时由前端 shim 读回。
//!
//! 快照为前端 `__zenithBuildStateSnapshot()` 生成的 JSON 文本。
//! 路径：`$XDG_DATA_HOME/lx-music-desktop/state-snapshot.json`；
//! `LX_STATE_FILE` 可覆盖（调试/测试）。

use std::path::{Path, PathBuf};

/// 覆盖快照文件路径的环境变量（调试/测试）。
pub const STATE_FILE_ENV: &str = "LX_STATE_FILE";

/// 解析快照文件路径。
pub fn state_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(STATE_FILE_ENV) {
        if !path.is_empty() {
            return Some(PathBuf::from(path));
        }
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".local").join("share"))
        })?;
    Some(base.join("lx-music-desktop").join("state-snapshot.json"))
}

/// 读取快照文本（不存在、空文件或无法读取返回 `None`）。
pub fn load() -> Option<String> {
    let path = state_path()?;
    load_from(&path)
}

/// 从指定文件读取快照文本。
pub fn load_from(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

/// 读取状态快照中上次保存的窗口尺寸（设置页 `common.windowSizeId`）。
pub fn saved_window_size() -> Option<(u32, u32)> {
    let text = load()?;
    saved_window_size_from(&text)
}

/// 从快照 JSON 文本解析 `appSetting['common.windowSizeId']` 对应尺寸。
pub fn saved_window_size_from(text: &str) -> Option<(u32, u32)> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let id = value
        .get("appSetting")?
        .get("common.windowSizeId")?
        .as_u64()?;
    crate::app::window_actions::window_size_by_id(id as u32)
}

/// 写入快照文本到默认路径，返回实际写入的文件路径。
pub fn save(json: &str) -> Result<PathBuf, String> {
    let path =
        state_path().ok_or_else(|| "无法确定状态快照路径（缺少 XDG_DATA_HOME/HOME）".to_owned())?;
    save_to(&path, json)?;
    Ok(path)
}

/// 写到指定文件：先写同目录临时文件再 rename，避免半写损坏旧快照。
pub fn save_to(path: &Path, json: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|error| {
                format!("创建状态快照目录失败（{}）：{error}", parent.display())
            })?;
        }
    }
    let mut tmp_name = path.as_os_str().to_os_string();
    tmp_name.push(".tmp");
    let tmp = PathBuf::from(tmp_name);
    std::fs::write(&tmp, json)
        .map_err(|error| format!("写状态快照临时文件失败（{}）：{error}", tmp.display()))?;
    std::fs::rename(&tmp, path)
        .map_err(|error| format!("提交状态快照失败（{}）：{error}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{load_from, save_to, saved_window_size_from};

    fn temp_path(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "lx-state-store-{tag}-{}-{nanos}.json",
            std::process::id()
        ))
    }

    #[test]
    fn save_and_load_roundtrip_and_overwrite() {
        let path = temp_path("roundtrip");
        let first = r#"{"version":1,"appSetting":{"player.volume":0.42}}"#;
        save_to(&path, first).expect("保存快照");
        assert_eq!(load_from(&path).as_deref(), Some(first));

        let second = r#"{"version":1,"data":{"viewPrevState":{"url":"/search"}}}"#;
        save_to(&path, second).expect("覆盖快照");
        assert_eq!(load_from(&path).as_deref(), Some(second));
        let mut tmp_name = path.as_os_str().to_os_string();
        tmp_name.push(".tmp");
        assert!(
            !std::path::Path::new(&tmp_name).exists(),
            "临时文件应在 rename 后移除"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn missing_or_empty_file_loads_none() {
        let path = temp_path("empty");
        assert_eq!(load_from(&path), None);
        save_to(&path, "   \n").expect("写空快照");
        assert_eq!(load_from(&path), None);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn saved_window_size_from_reads_window_size_id() {
        let snap = r#"{"version":1,"appSetting":{"common.windowSizeId":2}}"#;
        assert_eq!(saved_window_size_from(snap), Some((1020, 660)));
        assert_eq!(saved_window_size_from(r#"{"version":1,"appSetting":{}}"#), None);
        assert_eq!(saved_window_size_from("not json"), None);
        assert_eq!(
            saved_window_size_from(r#"{"version":1,"appSetting":{"common.windowSizeId":9}}"#),
            None
        );
    }
}
