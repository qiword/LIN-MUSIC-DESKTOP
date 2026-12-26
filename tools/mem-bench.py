#!/usr/bin/env python3
"""lx-music-desktop 内存消耗采样。

在 Xvfb 虚拟显示里用 nixpkgs electron 跑 dist/，定期采样所有 electron
进程（main / renderer / gpu / utility）的 RSS/VMS，汇总输出。

用法（在 LIN-MUSIC-DESKTOP/ 下）：
  python3 tools/mem-bench.py --duration 25
  python3 tools/mem-bench.py --duration 25 --sample 0.5 --display :99

说明：
- 不依赖用户图形会话，Xvfb 起独立 :99，跑完即关。
- 用 nixpkgs electron 43.8.11（ABI 148，与仓库自带 better-sqlite3 绑定兼容）。
- RSS 单位 MB；总 RSS = 所有 electron 进程 VmRSS 之和。
"""
import argparse
import os
import re
import signal
import subprocess
import sys
import time

APP_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LOG = "/tmp/lx-music-mem-bench.log"


def electron_processes():
    """返回所有 electron 进程的 (pid, rss_mb, vms_mb, comm)。"""
    out = []
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        try:
            with open(f"/proc/{entry}/comm") as f:
                comm = f.read().strip()
            if "electron" not in comm.lower():
                continue
            with open(f"/proc/{entry}/status") as f:
                st = f.read()
            def val(key):
                for line in st.splitlines():
                    if line.startswith(key + ":"):
                        return int(line.split(":", 1)[1].strip().split()[0])
                return 0
            out.append((int(entry), val("VmRSS") / 1024.0, val("VmSize") / 1024.0, comm))
        except (OSError, ValueError, IndexError):
            pass
    return out


def wait_for_app(timeout=30):
    deadline = time.time() + timeout
    while time.time() < deadline:
        procs = electron_processes()
        # app 至少要有 main + 1 个 renderer（comm 里出现 electron）
        if len(procs) >= 2:
            return True
        time.sleep(0.3)
    return False


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--duration", type=int, default=25, help="采样秒数")
    ap.add_argument("--sample", type=float, default=0.5, help="采样间隔秒")
    ap.add_argument("--display", default=":99", help="Xvfb 显示号")
    args = ap.parse_args()

    env = os.environ.copy()
    env["DISPLAY"] = args.display
    env["WAYLAND_DISPLAY"] = ""

    print(f"[mem-bench] Xvfb {args.display} + electron 43 (dist/)")
    print(f"[mem-bench] 时长 {args.duration}s，间隔 {args.sample}s")

    # 1) 起 Xvfb
    xvfb = subprocess.Popen(
        ["Xvfb", args.display, "-screen", "0", "1280x800x24", "-nolisten", "tcp"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    time.sleep(1.5)

    # 2) 起 electron（nixpkgs 版本，自带依赖）
    run = "electron --no-sandbox --ozone-platform=x11 ."
    electron = subprocess.Popen(
        ["nix-shell", "-p", "electron", "--run", run],
        cwd=APP_DIR, env=env,
        stdout=open(LOG, "w"), stderr=subprocess.STDOUT,
        start_new_session=True,
    )

    try:
        if not wait_for_app():
            print("[mem-bench] 错误：electron 未启动，日志：", file=sys.stderr)
            os.system(f"tail -40 {LOG}")
            return 1

        samples = []
        smaps_snapshot = None
        cmd_map = {}
        t_end = time.time() + args.duration
        while time.time() < t_end:
            procs = electron_processes()
            for p in procs:
                if p[0] not in cmd_map:
                    try:
                        with open(f"/proc/{p[0]}/cmdline") as cf:
                            cmd_map[p[0]] = cf.read().replace("\0", " ").strip()
                    except OSError:
                        cmd_map[p[0]] = ""
            if procs:
                total_rss = sum(p[1] for p in procs)
                total_vms = sum(p[2] for p in procs)
                samples.append({
                    "t": time.time(), "rss": total_rss, "vms": total_vms,
                    "n": len(procs), "procs": procs,
                })
                # 记录最大 RSS 进程的 smaps 拆分（kill 前读）
                top = max(procs, key=lambda x: x[1])[0]
                try:
                    with open(f"/proc/{top}/smaps_rollup") as sf:
                        sm = {}
                        for line in sf:
                            k, _, rest = line.partition(":")
                            parts = rest.strip().split()
                            if parts:
                                sm[k] = int(parts[0])
                    smaps_snapshot = (top, sm)
                except (OSError, ValueError):
                    pass
            time.sleep(args.sample)
    finally:
        # 3) 收尾：只杀自己启动的进程组，不碰用户已有的 electron（如 QQ）
        try:
            os.killpg(electron.pid, signal.SIGTERM)
        except (OSError, ProcessLookupError):
            pass
        try:
            electron.wait(timeout=5)
        except subprocess.TimeoutExpired:
            electron.kill()
        xvfb.terminate()
        try:
            xvfb.wait(timeout=5)
        except subprocess.TimeoutExpired:
            xvfb.kill()

    if not samples:
        print("[mem-bench] 错误：未采到样本")
        return 1

    rss = [s["rss"] for s in samples]
    vms = [s["vms"] for s in samples]
    nproc = [s["n"] for s in samples]
    avg = lambda xs: sum(xs) / len(xs) if xs else 0.0

    print("\n===== 内存（MB，全部 electron 进程合计）=====")
    print(f"  采样数: {len(rss)}  进程数: {min(nproc)}~{max(nproc)}")
    print(f"  RSS 首/末/峰值: {rss[0]:.1f} / {rss[-1]:.1f} / {max(rss):.1f}")
    print(f"  RSS 均值: {avg(rss):.1f}")
    print(f"  VMS 均值: {avg(vms):.1f}")
    # 稳态：去掉前 6 个样本（启动预热）
    steady = rss[6:] if len(rss) > 12 else rss
    if len(rss) >= 16:
        growth = steady[-1] - steady[0] if len(steady) > 1 else 0.0
        print(f"  RSS 稳态增长: {growth:+.1f} MB ({'疑似泄漏' if growth > 30 else '稳定 ✓'})")
    print(f"  RSS 序列(MB): {' '.join(f'{v:.0f}' for v in rss[::4])}")

    # 末样本按进程拆分
    last = samples[-1]["procs"]
    print("\n===== 末样本进程拆分（RSS MB）=====")
    for pid, r, v, comm in sorted(last, key=lambda x: -x[1]):
        cmd = cmd_map.get(pid, "")
        if "--type=gpu-process" in cmd:
            kind = "gpu"
        elif "--type=renderer" in cmd:
            kind = "renderer"
        elif "--type=utility" in cmd:
            kind = "utility"
        else:
            kind = "main"
        print(f"  pid={pid:<7} {kind:<10} RSS={r:7.1f}  VMS={v:8.1f}  comm={comm}")

    if smaps_snapshot:
        top_pid, sm = smaps_snapshot
        mb = lambda k: sm.get(k, 0) / 1024.0
        print(f"\n===== 最大进程 pid={top_pid} smaps_rollup（MB）=====")
        print(f"  Rss={mb('Rss'):.1f}  Pss={mb('Pss'):.1f}")
        print(f"  Anonymous={mb('Anonymous'):.1f}  File-backed≈{mb('Rss') - mb('Anonymous'):.1f}")
        print(f"  Private_Dirty={mb('Private_Dirty'):.1f}  Shared_Dirty={mb('Shared_Dirty'):.1f}")

    return 0


if __name__ == "__main__":
    sys.exit(main())
