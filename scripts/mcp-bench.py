#!/usr/bin/env python3
"""Measures the apps' MCP servers (docs/mcp.md).

    scripts/mcp-bench.py [-n RUNS] [--bin DIR] [APP...]

For each app (default: every app whose desktop entry carries X-Lite-MCP), it
starts `DIR/lite-<app> --mcp` in an empty temporary home RUNS times and reports:

- start: from spawn to the `initialize` answer (median, in ms);
- list: the `tools/list` round trip (median, in ms);
- rss: VmRSS after `tools/list` (median, in KiB);
- size: the binary's size;
- chars: the instructions and the full tool list as the model would read them
  (about 4 characters per token), and the index (tool names only).

DIR defaults to target/release. Nothing is written outside the temporary homes.
"""

import argparse
import json
import os
import shutil
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def apps_with_mcp():
    out = []
    for d in sorted((ROOT / "apps").glob("*/data/lite-*.desktop")):
        if "X-Lite-MCP=" in d.read_text(encoding="utf-8"):
            out.append(d.stem.removeprefix("lite-"))
    return out


def rpc(p, msg):
    p.stdin.write((json.dumps(msg) + "\n").encode())
    p.stdin.flush()
    if "id" not in msg:
        return None
    line = p.stdout.readline()
    return json.loads(line)


def run_once(binary: Path):
    home = Path(tempfile.mkdtemp(prefix="lite-mcp-bench-"))
    env = {
        "HOME": str(home), "XDG_DATA_HOME": str(home / "data"), "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_CACHE_HOME": str(home / "cache"), "XDG_RUNTIME_DIR": str(home / "run"), "PATH": os.environ.get("PATH", ""),
        "LANG": "C", "TZ": "UTC",
    }
    (home / "run").mkdir()
    try:
        t0 = time.perf_counter()
        p = subprocess.Popen([str(binary), "--mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env)
        init = rpc(p, {"jsonrpc": "2.0", "id": 1, "method": "initialize",
                       "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "bench", "version": "0"}}})
        t1 = time.perf_counter()
        rpc(p, {"jsonrpc": "2.0", "method": "notifications/initialized"})
        lst = rpc(p, {"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
        t2 = time.perf_counter()
        rss = 0
        for line in Path(f"/proc/{p.pid}/status").read_text().splitlines():
            if line.startswith("VmRSS:"):
                rss = int(line.split()[1])
        p.stdin.close()
        p.wait(timeout=5)
        return (t1 - t0) * 1000, (t2 - t1) * 1000, rss, init["result"], lst["result"]["tools"]
    finally:
        shutil.rmtree(home, ignore_errors=True)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("apps", nargs="*")
    ap.add_argument("-n", type=int, default=9)
    ap.add_argument("--bin", type=Path, default=ROOT / "target" / "release")
    a = ap.parse_args()
    print(f"{'app':12} {'start ms':>9} {'list ms':>8} {'rss KiB':>8} {'size KiB':>9} {'tools':>5} {'instr ch':>8} {'full ch':>8} {'~tokens':>7} {'index ch':>8}")
    for app in a.apps or apps_with_mcp():
        binary = a.bin / f"lite-{app}"
        if not binary.exists():
            print(f"{app:12} (no {binary})")
            continue
        runs = [run_once(binary) for _ in range(a.n)]
        init, tools = runs[-1][3], runs[-1][4]
        instr = len(init.get("instructions", ""))
        full = instr + sum(len(json.dumps(t, ensure_ascii=False, separators=(",", ":"))) for t in tools)
        index = sum(len(t["name"]) + 2 for t in tools)
        print(f"{app:12} {statistics.median(r[0] for r in runs):9.1f} {statistics.median(r[1] for r in runs):8.2f} "
              f"{int(statistics.median(r[2] for r in runs)):8d} {binary.stat().st_size // 1024:9d} {len(tools):5d} "
              f"{instr:8d} {full:8d} {full // 4:7d} {index:8d}")


if __name__ == "__main__":
    main()
