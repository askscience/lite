#!/usr/bin/env python3
"""The licences of the crates a program is built from, as one text.

    scripts/release/crate-licenses.py MANIFEST [--target TRIPLE] > THIRD-PARTY.txt

Follows the normal dependencies of the package in MANIFEST (Cargo.toml) as cargo
resolves them for TRIPLE, leaves Lite's own crates out and prints each crate with its
licence, then every licence text found in their sources, each once with the crates
it belongs to. A crate that ships no text is listed with its SPDX expression.
"""

import argparse
import json
import subprocess
import sys
from pathlib import Path

NAMES = ("license", "licence", "copying", "copyright", "notice", "unlicense")


def texts_of(crate):
    """The licence files of a crate's folder. A crate from a git workspace often has
    its texts at the top of the checkout only, with those of the fonts it embeds."""
    def pick(folder):
        return [f for f in sorted(folder.iterdir())
                if f.is_file() and f.name.lower().startswith(NAMES) and f.suffix.lower() not in (".rs", ".toml", ".html")]
    folder = Path(crate["manifest_path"]).parent
    found = pick(folder)
    if found or not crate["source"].startswith("git+"):
        return found
    # ~/.cargo/git/checkouts/<repository>/<revision>/...
    for up in folder.parents:
        found = pick(up)
        if found or up.parent.parent.name == "checkouts":
            return found + sorted(up.glob("assets/fonts/OFL*"))
    return []


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("manifest", type=Path)
    ap.add_argument("--target", default="x86_64-unknown-linux-gnu")
    a = ap.parse_args()
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", a.target, "--manifest-path", str(a.manifest)],
        check=True, capture_output=True, text=True).stdout)
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root = next(p["id"] for p in meta["packages"] if Path(p["manifest_path"]) == a.manifest.resolve())
    seen, todo = set(), [root]
    while todo:
        i = todo.pop()
        if i in seen:
            continue
        seen.add(i)
        for d in nodes[i]["deps"]:
            # Build scripts and tests are not in the program.
            if any(k["kind"] is None for k in d["dep_kinds"]):
                todo.append(d["pkg"])
    crates = sorted((packages[i] for i in seen if packages[i]["source"]), key=lambda p: (p["name"], p["version"]))
    if not crates:
        sys.exit("no crates found")
    texts = {}
    print("This program contains the following Rust crates.\n")
    for p in crates:
        name = f"{p['name']} {p['version']}"
        print(f"{name}: {p['license'] or 'see its licence file'}" + (f" ({p['repository']})" if p["repository"] else ""))
        for f in texts_of(p):
            text = f.read_text(errors="replace").strip()
            if text:
                texts.setdefault(" ".join(text.split()), [text, []])[1].append(name)
    for text, users in texts.values():
        print("\n" + "-" * 78 + "\n" + ", ".join(users) + "\n\n" + text)


if __name__ == "__main__":
    main()
