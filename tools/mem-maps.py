#!/usr/bin/env python3
"""深挖 electron 主进程的文件映射：按 mmap 路径聚合 smaps。

启动 app（Xvfb + nixpkgs electron），等稳定后读主进程 /proc/<pid>/smaps，
按映射文件/匿名类型聚合 Rss/Pss/Private_Dirty，输出 Top N。

用法：
  python3 tools/mem-maps.py --duration 15 --top 20
"""
import argparse
import os
import signal
import subprocess
import sys
import time

APP_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LOG = "/tmp/lx-music-mem-maps.log"


def electron_procs():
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
            rss = 0
            for line in st.splitlines():
                if line.startswith("VmRSS:"):
                    rss = int(line.split(":", 1)[1].strip().split()[0])
                    break
            out.append((int(entry), rss))
        except (OSError, ValueError):
            pass
    return out


def parse_smaps(pid):
    """返回 [(path, rss_kb, pss_kb, private_dirty_kb, shared_dirty_kb, anon_kb)]。"""
    mappings = []
    cur = None
    try:
        with open(f"/proc/{pid}/smaps") as f:
            for line in f:
                # 映射头：以 hex 地址范围开头，如 "7f00-7f01 rw-p ..."
                first = line.split(None, 1)[0] if line.strip() else ""
                if "-" in first and all(c in "0123456789abcdefABCDEF" for c in first.split("-")[0]):
                    parts = line.split()
                    path = parts[5] if len(parts) >= 6 else "[anon]"
                    cur = {"path": path, "rss": 0, "pss": 0, "pdirty": 0, "sdirty": 0, "anon": 0}
                    mappings.append(cur)
                    continue
                if cur is None:
                    continue
                if line.startswith("Rss:"):
                    cur["rss"] = int(line.split()[1])
                elif line.startswith("Pss:"):
                    cur["pss"] = int(line.split()[1])
                elif line.startswith("Private_Dirty:"):
                    cur["pdirty"] = int(line.split()[1])
                elif line.startswith("Shared_Dirty:"):
                    cur["sdirty"] = int(line.split()[1])
                elif line.startswith("Anonymous:"):
                    cur["anon"] = int(line.split()[1])
    except OSError:
        pass
    return mappings


def aggregate(path):
    """把 /dev/shm/xxx (deleted) 之类归一到前缀。"""
    if not path or path.startswith("[") or "anon" in path.lower():
        return path or "[anon]"
    # 去掉 (deleted) 后缀
    p = path.replace(" (deleted)", "")
    # 保留路径本身（mmap 的具体文件就是关键）
    return p


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--duration", type=int, default=15, help="启动后等待秒数")
    ap.add_argument("--top", type=int, default=20)
    ap.add_argument("--display", default=":99")
    args = ap.parse_args()

    env = os.environ.copy()
    env["DISPLAY"] = args.display
    env["WAYLAND_DISPLAY"] = ""

    xvfb = subprocess.Popen(
        ["Xvfb", args.display, "-screen", "0", "1280x800x24", "-nolisten", "tcp"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    time.sleep(1.5)
    run = "electron --no-sandbox --ozone-platform=x11 ."
    electron = subprocess.Popen(
        ["nix-shell", "-p", "electron", "--run", run],
        cwd=APP_DIR, env=env,
        stdout=open(LOG, "w"), stderr=subprocess.STDOUT,
        start_new_session=True,
    )

    try:
        deadline = time.time() + 30
        while time.time() < deadline:
            if len(electron_procs()) >= 2:
                break
            time.sleep(0.3)
        print(f"[mem-maps] 启动后等待 {args.duration}s 使内存稳定...")
        time.sleep(args.duration)

        procs = electron_procs()
        if not procs:
            print("[mem-maps] 错误：app 已退出")
            os.system(f"tail -30 {LOG}")
            return 1
        main_pid = max(procs, key=lambda x: x[1])[0]
        print(f"[mem-maps] 主进程 pid={main_pid}  RSS={max(procs, key=lambda x: x[1])[1]/1024:.1f}MB")

        maps = parse_smaps(main_pid)
        # 按归一化路径聚合
        agg = {}
        for m in maps:
            key = aggregate(m["path"])
            a = agg.setdefault(key, {"rss": 0, "pss": 0, "pdirty": 0, "sdirty": 0, "anon": 0, "count": 0})
            for k in ("rss", "pss", "pdirty", "sdirty", "anon"):
                a[k] += m[k]
            a["count"] += 1

        total_rss = sum(a["rss"] for a in agg.values()) / 1024.0
        print(f"\n映射段数: {len(maps)}  聚合类别: {len(agg)}  合计 Rss: {total_rss:.1f} MB")
        print(f"\n{'路径':<52} {'Rss MB':>9} {'Pss MB':>9} {'PrivD MB':>9} {'ShrD MB':>9} {'段':>4}")
        print("-" * 100)
        for key, a in sorted(agg.items(), key=lambda kv: -kv[1]["rss"])[:args.top]:
            mb = lambda v: v / 1024.0
            print(f"{key[:51]:<52} {mb(a['rss']):9.1f} {mb(a['pss']):9.1f} "
                  f"{mb(a['pdirty']):9.1f} {mb(a['sdirty']):9.1f} {a['count']:4d}")
    finally:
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
    return 0


if __name__ == "__main__":
    sys.exit(main())
