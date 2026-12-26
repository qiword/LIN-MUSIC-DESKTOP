#!/usr/bin/env python3
"""lx-music 两版内存对比采样（隔离在虚拟显示中，不碰用户图形会话）。

- electron: Xvfb :99 + nixpkgs electron 43（`--ozone-platform=x11`）
- selfrender: weston headless（独立 XDG_RUNTIME_DIR）+ lx-selfrender 真实前端

只统计各自启动进程组（含后代）的进程，汇总 VmRSS / Pss，按 0.5s 采样。

用法（在 zenithvm/ 下）：
  python3 LIN-MUSIC-DESKTOP/tools/mem-compare.py --duration 30 --interval 0.5
  python3 LIN-MUSIC-DESKTOP/tools/mem-compare.py --only electron
  python3 LIN-MUSIC-DESKTOP/tools/mem-compare.py --only selfrender
"""
import argparse
import json
import os
import signal
import statistics
import subprocess
import sys
import time

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
APP_DIR = os.path.join(ROOT, "LIN-MUSIC-DESKTOP")
WORK = os.path.join(ROOT, "tmp", "memcmp")
SHELL_NIX = os.path.join(ROOT, "UT61EPLUS-GUI", "shell.nix")
SELF_BIN = os.path.join(APP_DIR, "selfrender", "target", "release", "lx-selfrender")


def proc_pgid(pid):
    try:
        with open(f"/proc/{pid}/stat") as f:
            data = f.read()
        rp = data.rfind(")")
        if rp < 0:
            return None
        rest = data[rp + 2:].split()
        state = rest[0]
        pgrp = int(rest[2])
        return pgrp, state
    except (OSError, ValueError, IndexError):
        return None


def proc_children_map():
    kids = {}
    for e in os.listdir("/proc"):
        if not e.isdigit():
            continue
        try:
            with open(f"/proc/{e}/stat") as f:
                data = f.read()
            rp = data.rfind(")")
            if rp < 0:
                continue
            rest = data[rp + 2:].split()
            ppid = int(rest[1])
            kids.setdefault(ppid, []).append(int(e))
        except (OSError, ValueError, IndexError):
            pass
    return kids


def group_pids(pgid):
    """pgid 相同或为 pgid 进程后代的全部存活进程。"""
    members = []
    for e in os.listdir("/proc"):
        if not e.isdigit():
            continue
        st = proc_pgid(int(e))
        if st and st[0] == pgid and st[1] != "Z":
            members.append(int(e))
    # 补齐子树（防 setsid 的辅助进程）
    kids = proc_children_map()
    seen = set(members)
    stack = list(members)
    while stack:
        p = stack.pop()
        for c in kids.get(p, []):
            if c not in seen:
                st = proc_pgid(c)
                if st and st[1] != "Z":
                    seen.add(c)
                    members.append(c)
                    stack.append(c)
    return members


def read_status(pid):
    out = {"rss": 0.0, "vms": 0.0, "threads": 0, "name": ""}
    try:
        with open(f"/proc/{pid}/status") as f:
            for line in f:
                if line.startswith("Name:"):
                    out["name"] = line.split(":", 1)[1].strip()
                elif line.startswith("VmRSS:"):
                    out["rss"] = int(line.split()[1]) / 1024.0
                elif line.startswith("VmSize:"):
                    out["vms"] = int(line.split()[1]) / 1024.0
                elif line.startswith("Threads:"):
                    out["threads"] = int(line.split()[1])
    except (OSError, ValueError):
        pass
    return out


def read_smaps_rollup(pid):
    keys = [
        "Rss", "Pss", "Pss_Anon", "Pss_File", "Pss_Shmem",
        "Private_Clean", "Private_Dirty", "Shared_Clean", "Shared_Dirty",
        "Anonymous", "Swap",
    ]
    out = {k: 0.0 for k in keys}
    try:
        with open(f"/proc/{pid}/smaps_rollup") as f:
            for line in f:
                k, _, rest = line.partition(":")
                if k in out:
                    out[k] = int(rest.strip().split()[0]) / 1024.0
    except (OSError, ValueError):
        pass
    return out


def read_cmdline(pid):
    try:
        with open(f"/proc/{pid}/cmdline") as f:
            return f.read().replace("\0", " ").strip()
    except OSError:
        return ""


def sample_group(pgid, exclude_shell=True):
    procs = []
    for pid in sorted(group_pids(pgid)):
        st = read_status(pid)
        if exclude_shell and st["name"] in ("bash", "sh", "nix-shell"):
            continue
        sm = read_smaps_rollup(pid)
        procs.append({
            "pid": pid,
            "name": st["name"],
            "threads": st["threads"],
            "rss": st["rss"],
            "vms": st["vms"],
            "pss": sm["Pss"],
            "pss_anon": sm["Pss_Anon"],
            "pss_file": sm["Pss_File"],
            "pss_shmem": sm["Pss_Shmem"],
            "private_clean": sm["Private_Clean"],
            "private_dirty": sm["Private_Dirty"],
            "shared_clean": sm["Shared_Clean"],
            "shared_dirty": sm["Shared_Dirty"],
            "anonymous": sm["Anonymous"],
            "swap": sm["Swap"],
            "cmdline": read_cmdline(pid),
        })
    agg = {
        "rss": sum(p["rss"] for p in procs),
        "vms": sum(p["vms"] for p in procs),
        "pss": sum(p["pss"] for p in procs),
        "pss_anon": sum(p["pss_anon"] for p in procs),
        "pss_file": sum(p["pss_file"] for p in procs),
        "pss_shmem": sum(p["pss_shmem"] for p in procs),
        "private_clean": sum(p["private_clean"] for p in procs),
        "private_dirty": sum(p["private_dirty"] for p in procs),
        "shared_clean": sum(p["shared_clean"] for p in procs),
        "shared_dirty": sum(p["shared_dirty"] for p in procs),
        "anonymous": sum(p["anonymous"] for p in procs),
    }
    return agg, procs


def kill_group(p, grace=5.0):
    if p is None:
        return
    try:
        os.killpg(p.pid, signal.SIGTERM)
    except (OSError, ProcessLookupError):
        pass
    try:
        p.wait(timeout=grace)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(p.pid, signal.SIGKILL)
        except (OSError, ProcessLookupError):
            pass
        try:
            p.wait(timeout=3)
        except subprocess.TimeoutExpired:
            pass


class Bench:
    def __init__(self, name, duration, interval):
        self.name = name
        self.duration = duration
        self.interval = interval
        self.procs_to_kill = []
        self.log_path = os.path.join(WORK, f"{name}.log")
        self.log = None

    def cleanup(self):
        for p in reversed(self.procs_to_kill):
            kill_group(p)
        self.procs_to_kill.clear()
        if self.log:
            self.log.close()
            self.log = None

    def launch(self, cmd, cwd, env):
        self.log = open(self.log_path, "w")
        p = subprocess.Popen(
            cmd, cwd=cwd, env=env,
            stdout=self.log, stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        self.procs_to_kill.append(p)
        return p

    def wait_primary(self, pgid, predicate, timeout=60):
        """等主应用进程出现（排除 nix-shell 启动器）。"""
        deadline = time.time() + timeout
        while time.time() < deadline:
            for pid in group_pids(pgid):
                st = read_status(pid)
                if st["name"] in ("bash", "sh", "nix-shell"):
                    continue
                cmd = read_cmdline(pid)
                if predicate(st["name"], cmd):
                    return True
            if any(p.pid == pgid and p.poll() is not None for p in self.procs_to_kill):
                return False
            time.sleep(0.2)
        return False


def bench_electron(args):
    b = Bench("electron", args.duration, args.interval)
    display = args.display
    env = os.environ.copy()
    env["DISPLAY"] = display
    env["WAYLAND_DISPLAY"] = ""
    try:
        xvfb = b.launch(
            ["Xvfb", display, "-screen", "0", "1280x800x24", "-nolisten", "tcp"],
            cwd=WORK, env=env,
        )
        time.sleep(1.5)
        run = "exec electron --no-sandbox --ozone-platform=x11 ."
        app = b.launch(
            ["nix-shell", "-p", "electron", "--run", run],
            cwd=APP_DIR, env=env,
        )
        started = b.wait_primary(
            app.pid,
            lambda name, cmd: name.lower() == "electron" and "--type=" not in cmd,
            timeout=60,
        )
        if not started:
            print("[electron] 启动失败，日志：", file=sys.stderr)
            os.system(f"tail -40 {b.log_path}")
            return None
        # 稳定后开始计时（旧脚本口径：>=2 进程即视为已起）
        samples = collect(b, app.pid)
        b.cleanup()
        return {"samples": samples, "xvfb": {"pid": xvfb.pid}}
    finally:
        b.cleanup()


def bench_selfrender(args):
    b = Bench("selfrender", args.duration, args.interval)
    xdg = os.path.join(WORK, "xdg")
    os.makedirs(xdg, exist_ok=True)
    os.chmod(xdg, 0o700)
    env = os.environ.copy()
    env["XDG_RUNTIME_DIR"] = xdg
    env["DISPLAY"] = ""
    env["WAYLAND_DISPLAY"] = ""
    socket = "wayland-memcmp"
    try:
        # 清理残留 socket
        try:
            os.unlink(os.path.join(xdg, socket))
        except OSError:
            pass
        weston = b.launch(
            ["nix-shell", "-p", "weston", "--run",
             f"exec weston --backend=headless-backend.so --socket={socket} "
             f"--width=1280 --height=800 --no-config"],
            cwd=WORK, env=env,
        )
        # 等 socket 出现
        deadline = time.time() + 20
        while time.time() < deadline:
            if os.path.exists(os.path.join(xdg, socket)):
                break
            time.sleep(0.2)
        else:
            print("[selfrender] weston 未就绪，日志：", file=sys.stderr)
            os.system(f"tail -40 {WORK}/selfrender.log")
            return None
        app_env = env.copy()
        app_env["WAYLAND_DISPLAY"] = socket
        app_env["ZEN_REAL_FRONTEND"] = "1"
        app_env["ZEN_WINDOW_SIZE"] = "1280x800"
        run = (
            "exec env -u DISPLAY "
            f"XDG_RUNTIME_DIR={xdg} WAYLAND_DISPLAY={socket} "
            "ZEN_REAL_FRONTEND=1 ZEN_WINDOW_SIZE=1280x800 "
            f"{SELF_BIN}"
        )
        app = b.launch(
            ["nix-shell", SHELL_NIX, "--run", run],
            cwd=ROOT, env=env,
        )
        started = b.wait_primary(
            app.pid,
            lambda name, cmd: "lx-selfrender" in name or "lx-selfrender" in cmd,
            timeout=40,
        )
        if not started:
            print("[selfrender] 启动失败，日志：", file=sys.stderr)
            os.system(f"tail -60 {b.log_path}")
            return None
        # 等第一帧（进程已启动，采样从启动即开始；日志仅事后核对）
        samples = collect(b, app.pid)
        # 记录 weston 自身内存（不计入 app 合计）
        weston_mem = None
        try:
            wagg, wprocs = sample_group(weston.pid)
            weston_mem = {"agg": wagg, "procs": wprocs}
        except Exception:
            pass
        b.cleanup()
        return {"samples": samples, "weston": weston_mem}
    finally:
        b.cleanup()


def collect(b, pgid):
    samples = []
    t0 = time.time()
    next_t = t0
    while True:
        now = time.time()
        if now >= t0 + b.duration:
            break
        agg, procs = sample_group(pgid)
        if procs:
            samples.append({"t": round(now - t0, 3), "agg": agg, "procs": procs})
        next_t += b.interval
        sleep = next_t - time.time()
        if sleep > 0:
            time.sleep(sleep)
    return samples


def summarize(name, samples):
    if not samples:
        print(f"[{name}] 无样本")
        return
    rss = [s["agg"]["rss"] for s in samples]
    pss = [s["agg"]["pss"] for s in samples]
    nprocs = [len(s["procs"]) for s in samples]
    # 稳态：去掉前 10s 启动预热
    steady = [s for s in samples if s["t"] >= 10.0] or samples
    sr = [s["agg"]["rss"] for s in steady]
    sp = [s["agg"]["pss"] for s in steady]
    sa = [s["agg"]["pss_anon"] for s in steady]
    sf = [s["agg"]["pss_file"] for s in steady]
    sd = [s["agg"]["private_dirty"] for s in steady]
    last = samples[-1]
    print(f"\n===== {name}（{len(samples)} 样本，{len(samples[-1]['procs'])} 进程）=====")
    print(f"  RSS  首/峰/末: {rss[0]:.1f} / {max(rss):.1f} / {rss[-1]:.1f} MB")
    print(f"  PSS  首/峰/末: {pss[0]:.1f} / {max(pss):.1f} / {pss[-1]:.1f} MB")
    print(f"  稳态(t>=10s) RSS 均值/中位/范围: {statistics.mean(sr):.1f} / {statistics.median(sr):.1f} / {min(sr):.1f}~{max(sr):.1f} MB")
    print(f"  稳态(t>=10s) PSS 均值/中位/范围: {statistics.mean(sp):.1f} / {statistics.median(sp):.1f} / {min(sp):.1f}~{max(sp):.1f} MB")
    print(f"  稳态 PSS 组成: Pss_Anon={statistics.mean(sa):.1f}  Pss_File={statistics.mean(sf):.1f}  Private_Dirty={statistics.mean(sd):.1f} MB")
    print(f"  稳态 PSS 首末变化: {sp[-1] - sp[0]:+.1f} MB（{'疑似增长' if sp[-1] - sp[0] > 30 else '稳定 ✓'}）")
    print(f"  进程数范围: {min(nprocs)}~{max(nprocs)}")
    print(f"  RSS 序列(MB): {' '.join(f'{v:.0f}' for v in rss[::max(1, len(rss)//12)])}")
    print(f"  PSS 序列(MB): {' '.join(f'{v:.0f}' for v in pss[::max(1, len(pss)//12)])}")
    print("\n  末样本进程拆分:")
    for p in sorted(last["procs"], key=lambda x: -x["rss"]):
        cmd = p["cmdline"]
        if "--type=gpu-process" in cmd:
            kind = "gpu"
        elif "--type=renderer" in cmd:
            kind = "renderer"
        elif "--type=utility" in cmd:
            kind = "utility"
        elif "lx-selfrender" in cmd:
            kind = "selfrender"
        elif "electron" in p["name"].lower():
            kind = "main"
        else:
            kind = p["name"]
        print(
            f"    pid={p['pid']:<7} {kind:<11} RSS={p['rss']:7.1f} PSS={p['pss']:7.1f} "
            f"Anon={p['pss_anon']:6.1f} File={p['pss_file']:6.1f} Thr={p['threads']}"
        )


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--duration", type=float, default=30.0)
    ap.add_argument("--interval", type=float, default=0.5)
    ap.add_argument("--display", default=":99")
    ap.add_argument("--only", choices=["electron", "selfrender"], default=None)
    args = ap.parse_args()

    os.makedirs(WORK, exist_ok=True)
    results = {}
    if args.only in (None, "electron"):
        res = bench_electron(args)
        if res:
            results["electron"] = res
            summarize("electron", res["samples"])
    if args.only in (None, "selfrender"):
        res = bench_selfrender(args)
        if res:
            results["selfrender"] = res
            summarize("selfrender", res["samples"])
            if res.get("weston"):
                w = res["weston"]["agg"]
                print(f"  [weston headless 合成器自身（未计入）] RSS={w['rss']:.1f} PSS={w['pss']:.1f} MB")
                for p in res["weston"]["procs"]:
                    print(f"    weston pid={p['pid']} name={p['name']} RSS={p['rss']:.1f} PSS={p['pss']:.1f}")
    with open(os.path.join(WORK, "results.json"), "w") as f:
        json.dump(results, f, ensure_ascii=False, indent=1)
    print(f"\n[json] {os.path.join(WORK, 'results.json')}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
