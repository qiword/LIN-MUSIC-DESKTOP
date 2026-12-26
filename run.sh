#!/bin/sh
# LIN-MUSIC-DESKTOP 自渲染宿主启动脚本。
# 用法：./run.sh [--build|--10bit|--8bit|--hdr [nits]|--10bit-dump [png]|--size WxH|--diag|--trace|--vue]
# 环境：SHELL_NIX 默认仓库根 shell.nix；其余 ZEN_* 见 selfrender/README.md。
set -eu

ROOT=$(cd "$(dirname "$0")" && pwd)
APP="$ROOT/selfrender"
SHELL_NIX="${SHELL_NIX:-$ROOT/shell.nix}"
BIN="$APP/target/release/lx-selfrender"

build() {
  nix-shell "$SHELL_NIX" --run "cargo build --release --manifest-path \"$APP/Cargo.toml\""
}

launch() {
  build
  exec nix-shell "$SHELL_NIX" --run \
    "WAYLAND_DISPLAY=\"${WAYLAND_DISPLAY:-}\" DISPLAY=\"${DISPLAY:-}\" $1 $BIN"
}

cd "$APP"

case "${1:-}" in
  --build)
    build
    ;;
  --10bit)
    launch 'ZEN_REAL_FRONTEND=1 env -u ZEN_NO_10BIT'
    ;;
  --10bit-dump)
    DUMP=${2:-/tmp/lx_10bit.png}
    launch "ZEN_REAL_FRONTEND=1 ZEN_10BIT_DUMP=\"$DUMP\" env -u ZEN_NO_10BIT"
    ;;
  --8bit)
    launch 'ZEN_REAL_FRONTEND=1 ZEN_NO_10BIT=1'
    ;;
  --hdr)
    NITS=${2:-1000}
    launch "ZEN_REAL_FRONTEND=1 ZEN_HDR=1 ZEN_HDR_PEAK_NITS=\"$NITS\" env -u ZEN_NO_10BIT"
    ;;
  --vue)
    launch 'ZEN_VUE_DEMO=1'
    ;;
  --diag)
    launch 'ZEN_REAL_FRONTEND=1 ZEN_VUE_DIAG=1'
    ;;
  --trace)
    launch 'ZEN_REAL_FRONTEND=1 ZEN_REAL_TRACE=1'
    ;;
  --size)
    SZ=${2:-1280x800}
    launch "ZEN_REAL_FRONTEND=1 ZEN_WINDOW_SIZE=\"$SZ\""
    ;;
  gui|"")
    launch 'ZEN_REAL_FRONTEND=1'
    ;;
  *)
    echo "用法：./run.sh [--build|--10bit|--8bit|--hdr [nits]|--10bit-dump [png]|--size WxH|--diag|--trace|--vue]" >&2
    exit 2
    ;;
esac
