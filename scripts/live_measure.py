#!/usr/bin/env python3
"""Release targets of live editing (ADR-0009), measured on the real windowed viewer (T28).

  scripts/live_measure.py saves     WORK [--cva6 DIR] [--saves N] [--helper off]
      save-to-view per save, viewer RSS and cache size / generations after each save
  scripts/live_measure.py supersede WORK --cva6 DIR [--helper off]
      how long a superseded slang lives after a newer save, and after the viewer is SIGKILLed

WORK is a scratch directory (created). Sources are copied there; the originals are only read.
Without --cva6 the design is tests/fixtures/mini_riscv. The viewer gets its own XDG
directories under WORK. Needs `cargo build --release -p rtlv-app`, a display, Linux.
"""
import argparse
import os
import re
import shutil
import signal
import statistics
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APP = ROOT / "target/release/rtlv-app"


def prepare(a):
    work = Path(a.work).resolve()
    src = work / "src"
    shutil.rmtree(src, ignore_errors=True)
    shutil.rmtree(work / "cache", ignore_errors=True)
    for d in ("var", "xdg", "run", "proj"):
        (work / d).mkdir(parents=True, exist_ok=True)
    (work / "run").chmod(0o700)
    env = dict(os.environ, XDG_CONFIG_HOME=str(work / "xdg"), XDG_RUNTIME_DIR=str(work / "run"))
    if Path("/mnt/wslg/runtime-dir/wayland-0").exists():
        env["WAYLAND_DISPLAY"] = "/mnt/wslg/runtime-dir/wayland-0"
        env.setdefault("GALLIUM_DRIVER", "d3d12")
    if a.helper:
        env["RTLV_SLANG_HELPER"] = a.helper
    if a.cva6:
        shutil.copytree(a.cva6, src, symlinks=True, ignore=shutil.ignore_patterns(".git"))
        env.update(
            CVA6_REPO_DIR=str(src),
            TARGET_CFG="cv32a65x",
            HPDCACHE_DIR=str(src / "core/cache_subsystem/hpdcache"),
            HPDCACHE_TARGET_CFG=str(src / "core/include/cva6_hpdcache_default_config_pkg.sv"),
        )
        edited = [src / "core" / f"{n}.sv" for n in ("alu", "ex_stage", "load_unit")]
        design = ["-f", str(src / "core/Flist.cva6"), "--top", "cva6_example_obi"]
    else:
        shutil.copytree(ROOT / "tests/fixtures/mini_riscv", src)
        files = sorted(src.glob("*.sv"), key=lambda p: (p.name != "rv_pkg.sv", p.name))
        edited = [src / "rv_top.sv"]
        design = [*map(str, files), "--top", "rv_top"]
    command = [str(APP), "--sv", *design, "--cache", str(work / "cache"),
               "--session", str(work / "session.json"), "--project", str(work / "proj"),
               "--size", "1400x900"]
    originals = {p: p.read_text() for p in edited}
    return work, env, command, originals


def variant(work, originals, target, k):
    """The target file with one more net; each `k` is a new content of the same size."""
    text = originals[target]
    at = text.rfind("endmodule")
    out = work / "var" / f"v{k}.sv"
    out.write_text(text[:at] + f"  logic probe_{k};\n  assign probe_{k} = 1'b0;\n" + text[at:])
    return out


def rss_mb(pid):
    try:
        for line in open(f"/proc/{pid}/status"):
            if line.startswith("VmRSS"):
                return int(line.split()[1]) / 1024
    except OSError:
        pass
    return float("nan")


def cache_state(cache):
    seen, total = set(), 0
    for base, _, names in os.walk(cache):
        for n in names:
            try:
                s = os.lstat(os.path.join(base, n))
            except OSError:
                continue
            if s.st_ino not in seen:
                seen.add(s.st_ino)
                total += s.st_blocks * 512
    gens = [n for n in os.listdir(cache) if n.startswith("gen-")] if cache.is_dir() else []
    return total / 1e6, len(gens)


def saves(a):
    work, env, command, originals = prepare(a)
    targets = list(originals)
    steps = []
    for k in range(1, a.saves + 1):
        t = targets[k % len(targets)]
        steps.append(f"put={variant(work, originals, t, k)},{t}")
    p = subprocess.Popen([*command, "--script", ";".join(steps) + ";report"], env=env, text=True,
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, bufsize=1)
    times, rss, gens = [], [], []
    for line in p.stdout:
        m = re.search(r"^live: .* handled in (\d+) ms: (.*)", line)
        if m:
            time.sleep(0.05)
            size, n = cache_state(work / "cache")
            times.append(int(m[1]))
            rss.append(rss_mb(p.pid))
            gens.append(n)
            print(f"save {len(times)}: {m[1]} ms, rss {rss[-1]:.0f} MB, cache {size:.2f} MB, "
                  f"{n} generations: {m[2][:60]}", flush=True)
        elif "rtlv: script" in line:
            print(line.rstrip())
    p.wait()
    if len(times) != a.saves:
        sys.exit(f"only {len(times)} of {a.saves} saves were reported (exit {p.returncode})")
    print(f"save-to-view ms: median {statistics.median(times):.0f}, min {min(times)}, "
          f"max {max(times)}")
    print(f"rss MB: first {rss[0]:.0f}, last {rss[-1]:.0f}, peak {max(rss):.0f}")
    print(f"most generations on disk: {max(gens)}")


def slangs(work):
    out = set()
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            argv = open(f"/proc/{pid}/cmdline", "rb").read().split(b"\0")
            state = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()[0]
        except OSError:
            continue
        if (os.path.basename(argv[0]) in (b"slang", b"rtlv-slang") and state != "Z"
                and b"--version" not in argv and any(str(work).encode() in x for x in argv)):
            out.add(int(pid))
    return out


def wait(condition, limit, what):
    t = time.time()
    while time.time() - t < limit:
        v = condition()
        if v:
            return v
        time.sleep(0.003)
    sys.exit(f"timed out: {what}")


def supersede(a):
    if not a.cva6:
        sys.exit("supersede needs a build long enough to interrupt: --cva6 DIR")
    work, env, command, originals = prepare(a)
    target = next(iter(originals))
    log = open(work / "viewer.log", "w")
    p = subprocess.Popen(command, env=env, stdout=log, stderr=log)

    def quiet():
        wait(lambda: cache_state(work / "cache")[1] and not slangs(work), 200, "build")
        time.sleep(4)
        wait(lambda: not slangs(work), 200, "quiet")
        time.sleep(1)

    def save(k):
        shutil.copy(variant(work, originals, target, k), target)
        return time.time()

    try:
        quiet()
        # stock builds CVA6 in tens of seconds, the helper in about one
        delay = 3.0 if a.helper == "off" else 0.15
        for trial in range(5):
            save(2 * trial + 1)
            old = wait(lambda: slangs(work), 30, "slang start")
            time.sleep(delay)
            old &= slangs(work)
            if not old:
                print(f"trial {trial}: the build finished before it could be superseded")
                quiet()
                continue
            t = save(2 * trial + 2)
            wait(lambda: not old & slangs(work), 200, "old slang gone")
            print(f"trial {trial}: superseded slang gone {1000 * (time.time() - t):.0f} ms after "
                  "the newer save (includes the 200 ms debounce)", flush=True)
            quiet()
        save(99)
        old = wait(lambda: slangs(work), 30, "slang start")
        time.sleep(0.2)
        old &= slangs(work)
        p.send_signal(signal.SIGKILL)
        t = time.time()
        p.wait()
        wait(lambda: not old & slangs(work), 10, "slang outlived the killed viewer")
        print(f"viewer SIGKILLed during a build: slang gone after {1000 * (time.time() - t):.0f} ms")
    finally:
        if p.poll() is None:
            p.kill()
        for pid in slangs(work):
            os.kill(pid, signal.SIGKILL)


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("mode", choices=["saves", "supersede"])
    ap.add_argument("work")
    ap.add_argument("--cva6", help="a CVA6 checkout (copied, never written)")
    ap.add_argument("--saves", type=int, default=30)
    ap.add_argument("--helper", help="value for RTLV_SLANG_HELPER (`off`: stock slang)")
    a = ap.parse_args()
    if not APP.is_file():
        sys.exit(f"{APP} missing: cargo build --release -p rtlv-app")
    {"saves": saves, "supersede": supersede}[a.mode](a)


if __name__ == "__main__":
    main()
