#!/usr/bin/env python3
"""Keeps the shared lite-ui the same library whatever is built with it.

    scripts/ui-features.py [--write | --list]

Cargo gives a dependency every feature that anything in the build asks for, and a
crate built with other features has other symbols: one app built alone would get
a lite-ui that differs from the one built with all of them, and could not load the
published one. So lite-ui asks itself for every feature that the whole set of
apps turns on in its dependencies, in a block of ui/features/Cargo.toml that this
script writes. Without --write it only checks, and fails when the block is out of date.
--list prints the programs built against the shared library.
"""
import json
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = ROOT / "ui/features/Cargo.toml"
TARGET = "x86_64-unknown-linux-musl"
BEGIN = "\n# Written by scripts/ui-features.py: features the apps turn on in lite-ui's dependencies.\n"
END = "# End of scripts/ui-features.py.\n"
# Built against each distribution's libraries, or for a server: not against this library.
NOT_SHARED = {"browser", "happywalk", "oorbit", "sync-server"}


def apps():
    out = []
    for f in sorted((ROOT / "apps").glob("*/Cargo.toml")):
        if f.parent.name not in NOT_SHARED and re.search(r"^lite-ui *=", f.read_text(), re.M):
            out.append(tomllib.loads(f.read_text())["package"]["name"])
    return out


def features(packages):
    """{(name, version, host): features} of what lite-ui is made of when `packages` are built.

    Cargo's unit graph, not `cargo tree`: it keeps apart what is compiled for the
    program from what is compiled to run during the build (macros, build scripts),
    and each of the two has its own features."""
    cargo = ["cargo", "build", "--unit-graph", "-Z", "unstable-options", "--release", "--target", TARGET,
             "--locked" if "--write" not in sys.argv else "--offline"]
    for p in packages:
        cargo += ["-p", p]
    # The graph is an unstable option: stable cargo gives it only when asked this way.
    text = subprocess.run(cargo, cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True,
                          env={**os.environ, "RUSTC_BOOTSTRAP": "1"}).stdout
    units = json.loads(text)["units"]
    stack = [i for i, u in enumerate(units) if u["target"]["name"] == "lite_ui"]
    seen, out = set(), {}
    while stack:
        i = stack.pop()
        if i in seen:
            continue
        seen.add(i)
        u = units[i]
        stack += [d["index"] for d in u["dependencies"]]
        # "registry+https://...#name@1.2.3"; lite-ui's own crates are paths and are left out.
        if not u["pkg_id"].startswith("registry+") or u["mode"] != "build":
            continue
        name, version = u["pkg_id"].rsplit("#", 1)[1].split("@")
        if u["target"]["kind"] != ["custom-build"]:
            out.setdefault((name, version, u["platform"] is None), set()).update(u["features"])
    return out


def differing():
    alone, together = features(["lite-ui"]), features(apps())
    return {p: together[p] for p, has in alone.items() if p in together and together[p] != has}


def block(wanted):
    out = BEGIN
    for host, table in ((False, "dependencies"), (True, "build-dependencies")):
        lines = []
        for (name, version, of_host), has in sorted(wanted.items()):
            if of_host != host:
                continue
            major, minor = version.split(".")[:2]
            key = f"{name}-{major}-{minor}".replace("_", "-")
            listed = ", ".join(f'"{f}"' for f in sorted(has))
            lines.append(f'{key} = {{ package = "{name}", version = "{major}.{minor}", default-features = false, features = [{listed}] }}')
        out += f"[{table}]\n" + "".join(line + "\n" for line in lines)
    return out + END


def main():
    if "--list" in sys.argv:
        print(*apps())
        return
    if "--write" not in sys.argv:
        wrong = differing()
        if wrong:
            sys.exit("lite-ui would differ between builds; run scripts/ui-features.py --write: " + " ".join(sorted({n for n, _, _ in wrong})))
        return
    wanted = {}
    original = MANIFEST.read_text()
    base = re.sub(re.escape(BEGIN) + ".*?" + re.escape(END), "", original, flags=re.S)
    MANIFEST.write_text(base)
    # A feature can bring a crate whose own features differ: until nothing does.
    for _ in range(8):
        wrong = differing()
        if not wrong:
            print(f"{len(wanted)} dependencies pinned")
            return
        for p, features in wrong.items():
            wanted.setdefault(p, set()).update(features)
        MANIFEST.write_text(base + block(wanted))
    MANIFEST.write_text(original)
    sys.exit("still different after eight rounds: " + " ".join(sorted({n for n, _, _ in differing()})))


if __name__ == "__main__":
    main()
