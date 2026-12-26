<p align="center"><img width="120" src="./doc/images/icon.png" alt="Lin Music"></p>

<h1 align="center">Lin Music 桌面版</h1>

<p align="center">基于 <a href="https://github.com/lyswhut/lx-music-desktop">LX Music（洛雪音乐助手）</a> 的 Vue 3 桌面版改造项目</p>

## 简介

Lin Music 是 LX Music Desktop 的本地改造分支：保留原有的 **Vue 3 前端**（`src-ui/`）与音乐搜索、歌单、排行榜、我的列表、自定义音源等功能，并在此基础上进行界面与功能调整。

- **前端**：Vue 3 + TypeScript/JavaScript + webpack 5，构建产物输出到 `dist/`。

在原有音乐功能基础上，新增了 **B 站在线视频**（推荐 / 音乐 / 搜索 / 收藏、合集分 P 播放）以及音乐与视频共用的收藏等能力。

## 功能

### 原有音乐能力
- 在线音乐搜索、歌单、排行榜（依赖自定义音源脚本）；
- 播放列表 / 我的收藏 / 我的列表、稍后播放、下载列表等；
- 播放器播放条、桌面歌词、主题、快捷键等上游前端能力。

### 在线视频（B 站）
左侧栏「在线视频 → 视频」进入视频页，包含四个页签：

| 页签 | 数据来源 / 规则 |
| --- | --- |
| **推荐** | B 站首页推荐流 `x/web-interface/wbi/index/top/feed/rcmd`（WBI 签名 + `buvid3`）；每页 20 条，`fresh_idx=page` 翻页，过滤 `goto != av` 的广告/非视频条目；仅保留接口返回顺序，无本地排序 |
| **音乐** | B 站音乐区排行 `x/web-interface/ranking/v2?rid=3`（单页），过滤 1 分钟以下的视频（`duration >= 60`） |
| **搜索** | B 站视频搜索 `x/web-interface/search/type?search_type=video`（需要 `buvid3` Cookie），随顶部搜索框输入关键字搜索 |
| **收藏** | 本地持久化的视频收藏列表（`videoFavorites`），新收藏排在最前，点击可播放 |

- **搜索框**：视频页默认搜索源为「B站」；音乐搜索页的搜索源列表也提供「B站」，在音乐搜索页选择 B站 后只在**按下搜索**时跳转到视频页并按 B站搜索（不在音乐搜索页内显示视频结果）。视频页重复搜索同一关键字也会重新触发。
- **合集视频（多 P）**：播放页左侧显示「内容导航」栏（仅多 P 视频显示，宽 180px），列出全部分 P（标题 + 时长），点击切换分 P；
  - 当前分 P 高亮；
  - 一个分 P 播放完毕后自动切换到下一个分 P（最后一个分 P 结束后停止）；
  - 播放条的「上一首 / 下一首」在视频模式下切换分 P（手动操作首尾循环）。
- **视频播放**：支持视频播放；离开播放页后视频继续播放，播放条保持接管并可点击封面返回播放页。

### 播放器与界面调整
- 播放条新增/合并的心形收藏按钮：
  - 音乐模式：收藏 / 取消收藏当前歌曲（写入「我的收藏」`loveList`）；
  - 视频模式：收藏 / 取消收藏当前视频（写入 `videoFavorites`）；
  - 已收藏显示实心心形，未收藏显示描边心形；右键心形保留音乐模式下的「添加到列表」弹窗。
- 播放器右侧图标统一为主色风格；音量按钮弹层改为竖向滑块（绿色填充轨、圆形滑块、百分比、底部喇叭静音按钮）；播放模式弹层改为竖向图文菜单（随机模式 / 顺序模式 / 单曲模式 / 列表循环 / 禁用切换）。
- 左侧栏宽度 165px，顶部品牌名称为 **Lin Music** 并居中；视频页内容导航栏宽 180px 位于视频左侧。

## 快速开始

### 构建与运行

```sh
# 1) 安装前端依赖（需要 Bun，engines 见 package.json）
bun install

# 2) 构建前端到 dist/
bun run build:renderer

# 3) 构建并运行（脚本自动在 nix-shell 中构建）
./run.sh
```

> 修改前端后需重新执行 `bun run build:renderer` 并重新构建运行。
> 直接用 webpack 构建也可：`NODE_ENV=production ./node_modules/.bin/webpack --config build-config/renderer/webpack.config.prod.js`。

### 常用参数

- `./run.sh` 支持：`--diag`（调试输出）、`--trace`（调试追踪）、`--size 1280x800`（窗口尺寸）、`--8bit` / `--10bit` / `--hdr [nits]`（渲染模式）、`--build`（只构建不启动）等。

## 数据存储

关闭窗口时会把当前状态汇总写入快照，下次启动时恢复：

- Linux：`$XDG_DATA_HOME/lx-music-desktop/state-snapshot.json`（通常为 `~/.local/share/lx-music-desktop/state-snapshot.json`）；
- Flatpak：`~/.var/app/cn.toside.music.desktop/data/lx-music-desktop/state-snapshot.json`；
- 可用 `LX_STATE_FILE` 覆盖路径。

快照涵盖：

- `appSetting`（音量、语言、主题、播放方式等全部设置）；
- `get_data/save_data`：`viewPrevState`（上次页面/查询）、`playInfo`（列表/索引/进度）、搜索历史、列表滚动位置/选中项/更新信息、榜单/歌单/搜索设置、`videoFavorites`（视频收藏）；
- 播放列表内容与用户列表元数据；
- 自定义音源列表与脚本。

## Flatpak 打包

依赖 `flatpak-builder` 与 `org.freedesktop.Platform//24.08` / `org.freedesktop.Sdk//24.08`：

```sh
./tools/flatpak/build-flatpak.sh                              # 重建前端与程序 + 打包
./tools/flatpak/build-flatpak.sh --skip-frontend --skip-rust  # 复用现有构建

flatpak install --user ./flatpak-build/lx-music-desktop-jsc-<version>-x86_64.flatpak
flatpak run cn.toside.music.desktop
```

打包脚本、清单与启动器位于 `tools/flatpak/`。

## 发布 Release

推送 `v*` tag 会自动触发 GitHub Actions 构建并创建 GitHub Release（上传 `lx-selfrender` 与 Flatpak 包）：

```sh
git tag v2.12.7
git push origin v2.12.7
```

## 目录结构

```
src-ui/       Vue 3 前端源码（renderer / common / lang 等）
tools/flatpak/ Flatpak 打包脚本与清单
doc/          图片资源（README 截图）
DOC/          构建记录与改造文档
dist/         前端构建产物
```

## 与原版 LX Music 的关系与已知限制

- 本项目基于 [lx-music-desktop](https://github.com/lyswhut/lx-music-desktop) v2.12.7 源码修改，原项目版权归原作者所有。
- **依赖完整 Electron/Node 主进程的上游能力**（如 Scheme URL 调用、数据同步服务、开放 API、部分系统集成）在本改造版中未接入或未验证。
- 当前版本主要面向 Linux 环境开发与验证。
- 视频播放使用 Symphonia 解码音频，仅支持 AAC-LC（`mp4a.40.2`）音轨；仅提供 HE-AAC 音轨的视频可能无声。

## 致谢与上游

- 上游项目：[LX Music Desktop（洛雪音乐助手）](https://github.com/lyswhut/lx-music-desktop)；上游文档：[桌面版常见问题](https://lyswhut.github.io/lx-music-doc/desktop/faq)、[音乐播放列表机制](https://lyswhut.github.io/lx-music-doc/desktop/faq/playlist)、[可用的鼠标、键盘快捷操作](https://lyswhut.github.io/lx-music-doc/desktop/faq/hotkey)。
- 视频接口/请求头约定参考 [bilibili-linux](https://github.com/msojocs/bilibili-linux)。

## AI 辅助声明

本项目在开发过程中使用了 AI 辅助工具参与代码编写、重构、界面样式调整与文档撰写。所有由 AI 生成或辅助修改的内容均经过人工审查、构建与测试后合入项目；AI 工具不参与项目决策，也不对使用本项目产生的任何后果承担责任。项目的最终解释、维护与版权归属以项目作者为准。

## 项目协议

本项目基于 [Apache License 2.0](./LICENSE) 许可证发行，以下协议沿用自上游项目，是对于 Apache License 2.0 的补充，如有冲突，以以下协议为准。

---

*词语约定：本协议中的“本项目”指 LX Music（洛雪音乐助手）桌面版项目及其改造分支 Lin Music；“使用者”指签署本协议的使用者；“官方音乐平台”指对本项目内置的包括酷我、酷狗、咪咕等音乐源的官方平台统称；“版权数据”指包括但不限于图像、音频、名字等在内的他人拥有所属版权的数据。*

### 一、数据来源

1.1 本项目的各官方平台在线数据来源原理是从其公开服务器中拉取数据（与未登录状态在官方平台 APP 获取的数据相同），经过对数据简单地筛选与合并后进行展示，因此本项目不对数据的合法性、准确性负责。

1.2 本项目本身没有获取某个音频数据的能力，本项目使用的在线音频数据来源来自软件设置内“自定义源”设置所选择的“源”返回的在线链接。例如播放某首歌，本项目所做的只是将希望播放的歌曲名、艺术家等信息传递给“源”，若“源”返回了一个链接，则本项目将认为这就是该歌曲的音频数据而进行使用，至于这是不是正确的音频数据本项目无法校验其准确性，所以使用本项目的过程中可能会出现希望播放的音频与实际播放的音频不对应或者无法播放的问题。

1.3 本项目的非官方平台数据（例如“我的列表”内列表）来自使用者本地系统或者使用者连接的同步服务，本项目不对这些数据的合法性、准确性负责。

### 二、版权数据

2.1 使用本项目的过程中可能会产生版权数据。对于这些版权数据，本项目不拥有它们的所有权。为了避免侵权，使用者务必在 **24 小时内** 清除使用本项目的过程中所产生的版权数据。

### 三、音乐平台别名

3.1 本项目内的官方音乐平台别名为本项目内对官方音乐平台的一个称呼，不包含恶意。如果官方音乐平台觉得不妥，可联系本项目更改或移除。

### 四、资源使用

4.1 本项目内使用的部分包括但不限于字体、图片等资源来源于互联网。如果出现侵权可联系本项目移除。

### 五、免责声明

5.1 由于使用本项目产生的包括由于本协议或由于使用或无法使用本项目而引起的任何性质的任何直接、间接、特殊、偶然或结果性损害（包括但不限于因商誉损失、停工、计算机故障或故障引起的损害赔偿，或任何及所有其他商业损害或损失）由使用者负责。

### 六、使用限制

6.1 本项目完全免费，且开源发布于 GitHub 面向全世界人用作对技术的学习交流。本项目不对项目内的技术可能存在违反当地法律法规的行为作保证。

6.2 **禁止在违反当地法律法规的情况下使用本项目。** 对于使用者在明知或不知当地法律法规不允许的情况下使用本项目所造成的任何违法违规行为由使用者承担，本项目不承担由此造成的任何直接、间接、特殊、偶然或结果性责任。

### 七、版权保护

7.1 音乐平台不易，请尊重版权，支持正版。

### 八、非商业性质

8.1 本项目仅用于对技术可行性的探索及研究，不接受任何商业（包括但不限于广告等）合作及捐赠。

### 九、接受协议

9.1 若你使用了本项目，即代表你接受本协议。

---

若对此有疑问请 mail to: lyswhut+qq.com（请将 `+` 替换为 `@`）
