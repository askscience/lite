#!/usr/bin/env python3
"""What a work branch needs built and tested (.github/workflows/check.yml).

    scripts/ci-changed.py [--base REF] [--before COMMIT] [--message TEXT]

Compares HEAD with where the branch left REF (default origin/master) and prints
`name=value` lines for $GITHUB_OUTPUT:

  test      workspace crates to test: the changed ones and every crate that
            depends on one of them, `-p` before each name
  test_gnu  those of them with C++ inside: Ubuntu has no C++ compiler for musl, so
            they are tested on its own C library (their packages are built in Alpine)
  build     the ones with programs, except those that link the distribution's
            libraries (PER_DISTRO in scripts/package.sh)
  shared    of `build`, those on the shared lite-ui (scripts/shared-build.sh), by name
  static    the others of `build`, `-p` before each name
  voice     true when lite-voice is built (it needs its native archive)
  own       folders of changed workspaces of their own (apps/happywalk)
  swayfx, browser, games   true when what each of them is built from changed;
            with --before COMMIT (the branch's head before this push) only when
            it changed since then, for they are slow and rarely touched

  qwen      true when asked with [build: qwen-tts], never by itself: the engine
            of Qwen3-TTS is built once and pinned (voice/native/qwen-tts.sh)

`[readers: RUN]` alone builds nothing: the job `readers` takes the programs of that run.
A commit message can ask for more: `[build: lite-files lite-pdf]` adds crates
(lite-browser and `games` too), `[build: all]` takes the whole workspace.
Crates new in the branch need nothing: they are in the workspace's Cargo.toml.
"""

import argparse
import json
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def run(*cmd: str) -> str:
    return subprocess.run(cmd, cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True).stdout


def changed_files(since: str) -> list:
    return [f for f in run("git", "diff", "--name-only", "--no-renames", since, "HEAD").split("\n") if f]


def per_distro() -> set:
    m = re.search(r'^PER_DISTRO="([^"]*)"', (ROOT / "scripts/package.sh").read_text(), re.M)
    return set(m.group(1).split()) if m else {"lite-browser"}


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="origin/master")
    ap.add_argument("--message", default="")
    ap.add_argument("--before", default="")
    a = ap.parse_args()

    base = run("git", "merge-base", a.base, "HEAD").strip()
    files = changed_files(base)
    # A new branch has no commit before, a rebased one lost it.
    known = a.before.strip("0") and subprocess.run(["git", "merge-base", "--is-ancestor", a.before, "HEAD"], cwd=ROOT, stderr=subprocess.DEVNULL).returncode == 0
    pushed = changed_files(a.before) if known else files

    pkgs = {}
    for p in json.loads(run("cargo", "metadata", "--no-deps", "--format-version", "1"))["packages"]:
        pkgs[p["name"]] = {
            "dir": Path(p["manifest_path"]).parent.relative_to(ROOT).as_posix(),
            "deps": {d["name"] for d in p["dependencies"] if d.get("path")},
            "bin": any("bin" in t["kind"] for t in p["targets"]),
        }

    asked = set()
    for m in re.findall(r"\[build:([^\]]*)\]", a.message):
        asked |= set(m.replace(",", " ").split())
    everything = "all" in asked
    # The programs of an earlier run are only read again: nothing to build.
    again = re.search(r"\[readers: *\d+\]", a.message) is not None

    # The folders that are workspaces of their own.
    alone = {
        f.parent.relative_to(ROOT).as_posix()
        for f in ROOT.glob("apps/*/Cargo.toml")
        if re.search(r"^\[workspace\]", f.read_text(), re.M)
    }

    # The crate a file belongs to: the deepest folder with one.
    dirs = {v["dir"]: k for k, v in pkgs.items()}
    changed, own = set(), set()
    for f in files:
        for d in map(str, Path(f).parents):
            if d in alone:
                own.add(d)
                break
            if d in dirs:
                changed.add(dirs[d])
                break
    # The build's own settings, alone: they reach every crate. With crates changed
    # beside them (a new one, a new dependency) those say what to build.
    if not changed and any(f in ("Cargo.toml", "Cargo.lock") or f.startswith(".cargo/") for f in files):
        everything = True
    changed |= {n for n in asked if n in pkgs}
    # lite-session's wallpaper is painted by it (scripts/package.sh).
    if any(f.startswith("session/") for f in files):
        changed.add("lite-background")
    if everything:
        changed = set(pkgs)
    while True:
        more = {n for n, p in pkgs.items() if n not in changed and p["deps"] & changed}
        if not more:
            break
        changed |= more

    if again:
        changed = set()
    skip = per_distro()
    # The crates that compile C++ and those that link one of them (the browser is tested without its own).
    cxx = {n for n, p in pkgs.items() if n not in skip and (f := ROOT / p["dir"] / "build.rs").is_file() and ".cpp(true)" in f.read_text()}
    while more := {n for n, p in pkgs.items() if n not in cxx and p["deps"] & cxx}:
        cxx |= more
    build = sorted(n for n in changed if pkgs[n]["bin"] and n not in skip)
    on_ui = set(run("python3", "scripts/ui-features.py", "--list").split())
    touched = lambda *prefixes: any(f.startswith(prefixes) for f in pushed)
    flag = lambda b: "true" if b else "false"
    out = {
        "test": " ".join(f"-p {n}" for n in sorted(changed - cxx)),
        "test_gnu": " ".join(f"-p {n}" for n in sorted(changed & cxx)),
        "build": " ".join(f"-p {n}" for n in build),
        "shared": " ".join(n for n in build if n in on_ui),
        "static": " ".join(f"-p {n}" for n in build if n not in on_ui),
        "voice": flag("lite-voice" in build),
        "own": " ".join(sorted(own)),
        "swayfx": flag(touched("packaging/swayfx/") or "swayfx" in asked),
        "browser": flag(touched("packaging/browser/", "apps/browser/") or "lite-browser" in asked),
        "games": flag(touched("packaging/games/", "games/", "apps/oorbit/", "apps/happywalk/", "crates/oorbit-sim/", "scripts/games-test.py") or "games" in asked),
        "qwen": flag("qwen-tts" in asked),
    }
    for k, v in out.items():
        print(f"{k}={v}")


if __name__ == "__main__":
    main()
