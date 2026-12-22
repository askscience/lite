#!/usr/bin/env python3
"""Copies a LiteAura game's sources into its Lite app, or refreshes the copy.

    scripts/sync-game.py happywalk|oorbit [--liteaura DIR]

LiteAura's game project (plugins/<name>/game: a Bevy crate or a Godot project)
goes to apps/<name>/game, file by file; LiteAura is only read. What was copied is
recorded with its SHA-256 in apps/<name>/.port.json ("game"), as
scripts/port-plugin.py does for plugin cores: a file edited in Lite since the last
copy is kept and named, and when LiteAura's side of it changed too the script says
so (merge it by hand, then run with --accept FILE). A file LiteAura dropped is
removed here unless it was edited.
"""

import argparse
import hashlib
import json
import subprocess
import sys
from pathlib import Path

LITE = Path(__file__).resolve().parent.parent


def digest(data):
    return hashlib.sha256(data).hexdigest()


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("name", choices=["happywalk", "oorbit"])
    ap.add_argument("--liteaura", type=Path, default=Path.home() / "shiny")
    ap.add_argument("--accept", action="append", default=[], metavar="FILE",
                    help="LiteAura's change to this edited file is merged: do not name it again")
    a = ap.parse_args()
    src = a.liteaura / "plugins" / a.name / "game"
    dst = LITE / "apps" / a.name / "game"
    # Tracked files only: no build output, no editor cache.
    files = subprocess.run(["git", "-C", str(src), "ls-files", "-z", "."], capture_output=True, check=True).stdout
    files = sorted(f.decode() for f in files.split(b"\0") if f)
    if not files:
        sys.exit(f"{src}: no tracked files")
    state_file = LITE / "apps" / a.name / ".port.json"
    state = json.loads(state_file.read_text()) if state_file.exists() else {}
    old = state.get("game", {})
    new, copied, merge = {}, 0, []
    for f in files:
        data = (src / f).read_bytes()
        have = (dst / f).read_bytes() if (dst / f).is_file() else None
        theirs = digest(data)
        if have is not None and f in old and digest(have) != old[f] and digest(have) != theirs:
            # Edited here: ours stays, the hash stays LiteAura's last seen one.
            if old[f] != theirs and f not in a.accept:
                merge.append(f)
                new[f] = old[f]
            else:
                new[f] = theirs
            continue
        if f in old and have is None:
            new[f] = theirs  # removed here on purpose
            continue
        if have != data:
            (dst / f).parent.mkdir(parents=True, exist_ok=True)
            (dst / f).write_bytes(data)
            copied += 1
        new[f] = theirs
    for f in sorted(set(old) - set(files)):
        p = dst / f
        if p.is_file() and digest(p.read_bytes()) == old[f]:
            p.unlink()
    state["game"] = new
    state_file.write_text(json.dumps(state, indent=1, sort_keys=True) + "\n")
    edited = [f for f in new if (dst / f).is_file() and digest((dst / f).read_bytes()) != new[f]]
    print(f"{a.name}: {copied} files copied, {len(files)} in all, {len(edited)} edited in Lite")
    for f in merge:
        print(f"  merge by hand, LiteAura changed it too: {f}")


if __name__ == "__main__":
    main()
