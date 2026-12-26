# lx-selfrender

基于 `zenith-runtime`（QuickJS + DOM shim + WebRender + wgpu）的自渲染宿主，替代 Electron/Chromium 运行 LX Music 前端。`dist/` 在构建期由 `build.rs` 内嵌进二进制（内存资产 + `renderer.js` 预编译为 QuickJS 字节码），产物 `target/release/lx-selfrender` 运行时不依赖 `dist/`。

## 构建 / 运行

先在前端仓库根产出 `dist/`：

```sh
bun install
bun run build:renderer
```

再在仓库根构建并运行自渲染宿主（`run.sh` 会自动使用 `shell.nix`）：

```sh
./run.sh
```

`run.sh` 默认读取仓库根 `shell.nix`（可用 `SHELL_NIX` 覆盖）。

## 常用参数

以下命令均在仓库根执行：

```sh
./run.sh                  # 默认 GPU 10bit，失败自动回退 8bit
./run.sh --10bit          # 强制 10bit
./run.sh --10bit-dump p   # 10bit 并 dump 首帧到 p（PNG）
./run.sh --8bit           # 强制 8bit GL
./run.sh --hdr [nits]     # 10bit + HDR PQ（默认 1000 nit）
./run.sh --size 1280x800  # 指定窗口物理尺寸
./run.sh --vue            # Vue 演示页
./run.sh --diag / --trace # DOM 诊断 / 取证探针
./run.sh --build          # 只构建不启动
```

## 调试

- `ZEN_JS_SOURCE=1`（或 `ZEN_REAL_TRACE=1`）：跳过 `renderer.jsc`，改用 `renderer.js` 源码动态编译；
- `ZEN_REAL_TRACE=1`：注入挂载链路 trace，脚本写入 `/tmp/lx-wrapped.js`；
- `LX_STATE_FILE=/tmp/lx-state.json`：覆盖状态快照路径。

## 状态快照

关闭窗口时先推进 2.5s 虚拟时钟，再调用 `__zenithBuildStateSnapshot()` 写入
`$XDG_DATA_HOME/lx-music-desktop/state-snapshot.json`（Flatpak 为 `~/.var/app/cn.toside.music.desktop/data/lx-music-desktop/state-snapshot.json`），下次启动由宿主 `lx_state load` 恢复。

覆盖 `appSetting`、`get_data/save_data`（页面/播放进度/搜索历史/滚动位置等）、播放与用户列表、自定义音源、关闭前实时播放状态。

窗口交互：`-webkit-app-region: drag` 区域可拖动，标题栏双击最大化/还原，`winMain_max` 映射为 `set_maximized(!is_maximized())`。

## Flatpak

依赖 `flatpak-builder` 与 `org.freedesktop.{Platform,Sdk}//24.08`：

```sh
./tools/flatpak/build-flatpak.sh                              # 重建前端 + Rust + 打包
./tools/flatpak/build-flatpak.sh --skip-frontend --skip-rust  # 复用现有构建
flatpak install --user ./flatpak-build/lx-music-desktop-jsc-<version>-x86_64.flatpak
flatpak run cn.toside.music.desktop
```

L2/L3（计算样式/几何盒）对照工具见 `tools/`（`cdp_l2l3.mjs` / `diff_l2l3.mjs`）。
