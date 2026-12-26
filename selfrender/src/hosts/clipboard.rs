//! 系统剪贴板桥（`__zenithHostInvoke("lx_clipboard", ...)`）。
//!
//! Wayland 环境通过 `wl-paste` / `wl-copy` 子进程读写文本剪贴板；
//! 工具缺失或失败时读取返回空串、写入返回错误。

/// 读取系统剪贴板文本；失败返回空串。
pub fn read_system_clipboard() -> String {
    let Ok(output) = std::process::Command::new("wl-paste")
        .arg("--no-newline")
        .output()
    else {
        return String::new();
    };
    if !output.status.success() {
        return String::new();
    }
    // 常见情况输出为合法 UTF-8：直接 reuse 缓冲区（避免 from_utf8_lossy+into_owned 的一次拷贝）。
    match String::from_utf8(output.stdout) {
        Ok(text) => text,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    }
}

/// 写入系统剪贴板文本（`wl-copy`；等待父进程退出以确认写入成功）。
pub fn write_system_clipboard(text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("启动 wl-copy 失败：{error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        if let Err(error) = stdin.write_all(text.as_bytes()) {
            let _ = child.kill();
            return Err(format!("写入 wl-copy 失败：{error}"));
        }
    }
    let status = child
        .wait()
        .map_err(|error| format!("等待 wl-copy 失败：{error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("wl-copy 退出码 {status}"))
    }
}
