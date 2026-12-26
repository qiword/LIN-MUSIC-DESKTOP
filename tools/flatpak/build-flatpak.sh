#!/bin/sh
# 用途：把 LIN-MUSIC-DESKTOP 打成单文件 Flatpak 安装包。
#
# 用法：
#   ./build-flatpak.sh                  # 重建前端与程序 + Flatpak 包
#   ./build-flatpak.sh --skip-frontend  # 跳过 bun run build:renderer（dist 已最新）
#   ./build-flatpak.sh --skip-rust      # 跳过程序构建（二进制已最新）
#
# 产物：flatpak-build/lx-music-desktop-jsc-<version>-x86_64.flatpak
# 安装：flatpak install --user ./flatpak-build/lx-music-desktop-jsc-<version>-x86_64.flatpak
set -eu

APP_DIR=$(cd "$(dirname "$0")" && pwd)
REPO_ROOT=$(cd "$APP_DIR/../.." && pwd)
BUILD_ROOT="$REPO_ROOT/flatpak-build"
STAGE="$APP_DIR/files"
MANIFEST="$APP_DIR/cn.toside.music.desktop.yml"
APP_ID=cn.toside.music.desktop

SKIP_FRONTEND=0
SKIP_RUST=0
for arg in "$@"; do
    case "$arg" in
        --skip-frontend) SKIP_FRONTEND=1 ;;
        --skip-rust) SKIP_RUST=1 ;;
        -h|--help)
            sed -n '2,10p' "$0"
            exit 0
            ;;
        *)
            echo "未知参数：$arg（可用：--skip-frontend / --skip-rust）" >&2
            exit 2
            ;;
    esac
done

VERSION=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$REPO_ROOT/package.json")

if [ "$SKIP_FRONTEND" -eq 0 ]; then
    echo "==> 构建前端 dist/（bun run build:renderer）" >&2
    ( cd "$REPO_ROOT" && nix-shell ./shell.nix --run 'bun run build:renderer' )
fi

if [ "$SKIP_RUST" -eq 0 ]; then
    echo "==> 构建应用二进制（内嵌前端资源）" >&2
    ( cd "$REPO_ROOT/selfrender" && nix-shell ../shell.nix --run 'cargo build --release --manifest-path ./Cargo.toml --offline' )
fi

BIN="$REPO_ROOT/selfrender/target/release/lx-selfrender"
if [ ! -x "$BIN" ]; then
    echo "缺少构建产物：$BIN（请先运行 cargo build --release）" >&2
    exit 1
fi

echo "==> 准备 Flatpak 文件（patchelf 解释器/RUNPATH → freedesktop runtime）" >&2
rm -rf "$STAGE"
mkdir -p "$STAGE/icons"
cp "$BIN" "$STAGE/lx-selfrender"
chmod u+w "$STAGE/lx-selfrender"
if command -v strip >/dev/null 2>&1; then
    strip --strip-unneeded "$STAGE/lx-selfrender" 2>/dev/null || true
fi
# NixOS 产物的 PT_INTERP 与 RUNPATH 指向 /nix/store；改为 Flatpak 运行时路径。
patchelf --set-interpreter /lib64/ld-linux-x86-64.so.2 "$STAGE/lx-selfrender"
patchelf --remove-rpath "$STAGE/lx-selfrender"

for size in 16 32 48 64 128 256 512; do
    cp "$REPO_ROOT/resources/icons/${size}x${size}.png" "$STAGE/icons/"
done

# 可选：内嵌 wl-clipboard（剪贴板 IPC 走 wl-copy/wl-paste；Flatpak runtime 不自带）。
if command -v wl-copy >/dev/null 2>&1 && command -v wl-paste >/dev/null 2>&1; then
    WLC_BIN=$(readlink -f "$(command -v wl-copy)")
    WLC_DIR=$(dirname "$WLC_BIN")
    if [ -f "$WLC_DIR/.wl-copy-wrapped" ]; then
        cp "$WLC_DIR/.wl-copy-wrapped" "$STAGE/wl-copy"
    else
        cp "$WLC_BIN" "$STAGE/wl-copy"
    fi
    WP_BIN=$(readlink -f "$(command -v wl-paste)")
    WP_DIR=$(dirname "$WP_BIN")
    if [ -f "$WP_DIR/.wl-paste-wrapped" ]; then
        cp "$WP_DIR/.wl-paste-wrapped" "$STAGE/wl-paste"
    else
        cp "$WP_BIN" "$STAGE/wl-paste"
    fi
    for tool in wl-copy wl-paste; do
        if ! readelf -h "$STAGE/$tool" >/dev/null 2>&1; then
            rm -f "$STAGE/$tool"
            continue
        fi
        chmod u+w "$STAGE/$tool"
        strip --strip-unneeded "$STAGE/$tool" 2>/dev/null || true
        patchelf --set-interpreter /lib64/ld-linux-x86-64.so.2 "$STAGE/$tool"
        patchelf --remove-rpath "$STAGE/$tool"
    done
    if [ ! -f "$STAGE/wl-copy" ] || [ ! -f "$STAGE/wl-paste" ]; then
        echo "提示：wl-clipboard 不可用，跳过剪贴板工具（应用内复制粘贴不可用）" >&2
    fi
else
    echo "提示：未找到 wl-copy/wl-paste，跳过剪贴板工具（应用内复制粘贴不可用）" >&2
fi

echo "==> flatpak-builder 构建（$(flatpak --version)）" >&2
rm -rf "$BUILD_ROOT"
mkdir -p "$BUILD_ROOT/repo"
BUILD_ARGS="--force-clean --repo=$BUILD_ROOT/repo --state-dir=$BUILD_ROOT/state"
if ! flatpak-builder --user $BUILD_ARGS "$BUILD_ROOT/build" "$MANIFEST"; then
    echo "==> flatpak-builder 失败，尝试 --disable-rofiles-fuse 重试" >&2
    rm -rf "$BUILD_ROOT"
    mkdir -p "$BUILD_ROOT/repo"
    flatpak-builder --user --disable-rofiles-fuse $BUILD_ARGS "$BUILD_ROOT/build" "$MANIFEST"
fi

OUT="$BUILD_ROOT/lx-music-desktop-jsc-${VERSION}-x86_64.flatpak"
rm -f "$OUT"
flatpak build-bundle "$BUILD_ROOT/repo" "$OUT" "$APP_ID" stable

echo "==> 完成：$OUT" >&2
echo "    安装：flatpak install --user \"$OUT\"" >&2
echo "    运行：flatpak run $APP_ID" >&2
