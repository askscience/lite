#!/usr/bin/env python3
"""Copies LiteAura library crates into crates/ (or refreshes the copies).

    python3 crates/sync.py [CRATE...] [--liteaura DIR]

CRATE is a folder name under LiteAura's crates/ (tsassist). With no name, every
crate copied before (listed in crates/.sync.json) is refreshed. LiteAura itself
is only read.

It is the crate step of scripts/port-plugin.py on its own, for crates Lite uses
directly rather than through a ported plugin core: each crate goes to
crates/<name> with the local crates it uses, workspace-inherited fields are
resolved, the copy joins the workspace, and the dependencies it adds to
Cargo.lock get the versions in LiteAura's own Cargo.lock. A file edited in Lite
since the last copy is kept (a note is printed); delete it to take LiteAura's
again.
"""

import argparse
import importlib.util
import json
import sys
import tomllib
from pathlib import Path

LITE = Path(__file__).resolve().parent.parent


def port_plugin():
    spec = importlib.util.spec_from_file_location("port_plugin", LITE / "scripts" / "port-plugin.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("crates", nargs="*")
    ap.add_argument("--liteaura", type=Path, default=Path.home() / "shiny")
    a = ap.parse_args()

    pp = port_plugin()
    state_file = LITE / "crates" / ".sync.json"
    state = json.loads(state_file.read_text()) if state_file.exists() else {}
    names = a.crates or sorted(state.get("synced", []))
    if not names:
        print("nothing to sync: name a crate of LiteAura's crates/", file=sys.stderr)
        return 2
    root = a.liteaura.resolve()
    ws_package = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8")).get("workspace", {}).get("package", {})
    kept, members = [], []
    for name in names:
        folder = root / "crates" / name
        if not (folder / "Cargo.toml").exists():
            print(f"{folder}: not a crate", file=sys.stderr)
            return 1
        if pp.host_bound(folder):
            print(f"{name}: needs the LiteAura host, not copied", file=sys.stderr)
            return 1
        members += pp.vendor_crate(folder, LITE, ws_package, state, kept)
    state["synced"] = sorted(set(state.get("synced", [])) | set(names))
    state_file.write_text(json.dumps(state, indent=1, sort_keys=True) + "\n", encoding="utf-8")

    before = pp.lock_packages(LITE / "Cargo.lock")
    pp.add_members(LITE, list(dict.fromkeys(members)))
    pinned = pp.pin_like_liteaura(LITE, root / "Cargo.lock", before)
    print(f"copied: {', '.join(dict.fromkeys(m.split('/')[1] for m in members))}")
    if pinned:
        print(f"  {len(pinned)} new dependencies set to LiteAura's versions")
    for k in kept:
        print(f"  kept (edited in Lite): {k}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
