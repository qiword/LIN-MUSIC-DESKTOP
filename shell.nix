# 用途：LIN-MUSIC-DESKTOP 统一构建/运行环境（前端 webpack/Bun + 自渲染宿主 zenith-runtime/WebRender/wgpu）。
# 用法：
#   nix-shell shell.nix --run 'bun install'
#   nix-shell shell.nix --run 'bun run build:renderer'   # 产出 dist/
#   cd selfrender && nix-shell ../shell.nix --run 'cargo build --release --offline'
#   cd selfrender && ./run.sh                            # 自动使用 ../shell.nix
# 说明：better-sqlite3 用 build-config/lib/ 下仓库自带的预编译 .node，无需 node-gyp。
#       自渲染链路所需的 EGL/Vulkan/GBM/winit 系统库由 buildInputs 提供。

{ pkgs ? import <nixpkgs> { } }:

let
  # zenith-runtime 自渲染链路（winit + EGL/WebRender + wgpu 10bit）的系统依赖。
  # EGL 与 wayland/x11 由 `khronos-egl`/winit 运行期 dlopen；构建期需要它们的 .pc。
  zenithDeps = with pkgs; [
    freetype
    libpng
    zlib
    bzip2
    brotli
    udev
    wayland
    libxkbcommon
    libGL
    libgbm
    vulkan-loader
    mesa
  ];
in
pkgs.mkShell {
  name = "lx-music-desktop";

  nativeBuildInputs = with pkgs; [ pkg-config ];

  buildInputs = zenithDeps;

  packages = with pkgs; [
    nodejs        # 24.x，package.json engines >= 22
    bun           # 包管理器 + JS 编译（bun install / bun build --compile）
    python3       # 兜底：万一有原生模块需要 node-gyp
    rustc
    cargo
    rustfmt
    clippy
  ];

  # pkg-config 要能找到所有 .pc
  PKG_CONFIG_PATH = "${pkgs.lib.makeSearchPath "lib/pkgconfig" zenithDeps}:${pkgs.lib.makeSearchPath "share/pkgconfig" zenithDeps}";

  # Vulkan ICD（wgpu-compose 的 DMA-BUF 导入需要 Vulkan 后端）：virtio GPU + lavapipe 兜底。
  VK_ICD_FILENAMES = "${pkgs.mesa}/share/vulkan/icd.d/virtio_icd.x86_64.json:${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.x86_64.json";

  shellHook = ''
    # ash 用 libloading dlopen libvulkan.so.1，追加 loader 路径（保留 nix-shell 既有值）。
    export LD_LIBRARY_PATH="${pkgs.vulkan-loader}/lib:${pkgs.mesa}/lib:$LD_LIBRARY_PATH"
    echo "lx-music-desktop 构建环境就绪"
    echo "  node $(node --version)  bun $(bun --version)  npm $(npm --version)"
    echo "  rustc $(rustc --version)"
    echo "  cargo $(cargo --version)"
    echo ""
    echo "前端：bun install / bun run build:renderer"
    echo "自渲染：cd selfrender && cargo build --release --offline"
  '';
}
