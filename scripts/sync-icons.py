#!/usr/bin/env python3
"""Copies LiteAura's icon library into icons/ (re-runnable).

    scripts/sync-icons.py [--from DIR]

DIR is LiteAura's shared web UI (default ~/shiny/web/ui). It copies:

- the base catalog (`icons/`): the `ui`, `hud`, `apps` and `artifacts`
  namespaces, the `insights/weather-*` and `place-*` glyphs (PICKS), their index.json (other names dropped)
  and the catalog page INDEX.md, into icons/base/;
- the sets `iconsets/infinity`, `infinity-dark` and `frostedglass`, with their
  index.json and notices, into icons/<set>/.

Every copy starts from an empty folder, so names removed upstream go away here
too. See docs/icons.md.
"""

import argparse
import json
import os
import re
import shutil
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "icons")
# The namespaces Lite uses; `artifacts` is Traveler's (its cards, the map's categories).
NAMESPACES = ("ui", "hud", "apps", "artifacts")
# Single icons taken from the other namespaces (by name prefix): the weather
# glyphs of the top bar's weather chip and menu, the places of Traveler's map.
PICKS = {"insights": ("weather-", "place-")}
SETS = ("infinity", "infinity-dark", "frostedglass")

# Credits written next to each copy (the sets ship no notice of their own, except
# FrostedGlass, whose NOTICE.md is copied as it is).
BASE_NOTICE = """# Base catalog (Slot-Beauty)

Copied from LiteAura's shared icon library (`web/ui/icons/`) by
`scripts/sync-icons.py`.

- The line icons are curated from the KDE **Slot-Beauty** icon theme by L4ki
  (<https://github.com/L4ki/Slot-Plasma-Themes>), free software released under
  the GNU General Public License, version 3 (GPL-3.0); see `../LICENSE`.
- Glyphs marked "in-house" in INDEX.md were drawn for LiteAura and are GPL-3.0
  like the rest of it.
- `ui/brain` derives from Lucide (<https://lucide.dev/icons/brain>), ISC license;
  `ui/brain-off` adds a slash to it.

LiteAura's converter (`scripts/kde-icons/convert.py`) renamed the files to the
catalog names, removed embedded styles, wrote `currentColor` into the symbolic
icons and derived a viewBox for each one.
"""

INFINITY_NOTICE = """# Infinity

These icons are curated from the **Infinity** icon theme
(<https://github.com/rogts/infinity-icon-theme>), a Breeze-derived KDE theme by
the Infinity and KDE authors, free software released under the GNU General
Public License, version 3 (GPL-3.0); see `../LICENSE`.

Copied from LiteAura (`web/ui/iconsets/{name}/`) by `scripts/sync-icons.py`.
LiteAura's converter renamed them to the catalog names, removed embedded styles,
rasters and blur filters, and derived a viewBox for each one.
"""


def die(msg):
    print(f"sync-icons: {msg}", file=sys.stderr)
    sys.exit(1)


def fresh(path):
    shutil.rmtree(path, ignore_errors=True)
    os.makedirs(path)


def copy_tree(src, dst, prefixes=None):
    """Copies the SVG files of a namespace folder (those starting with one of
    `prefixes` when given); returns (files, bytes)."""
    n = size = 0
    os.makedirs(dst, exist_ok=True)
    for name in sorted(os.listdir(src)):
        if not name.endswith(".svg") or (prefixes and not name.startswith(prefixes)):
            continue
        shutil.copyfile(os.path.join(src, name), os.path.join(dst, name))
        n += 1
        size += os.path.getsize(os.path.join(dst, name))
    return n, size


def write_index(src, dst, keep, picks=None):
    """index.json with only the namespaces and picked names copied (and their
    tint palettes)."""
    picks = picks or {}
    with open(src) as f:
        index = json.load(f)
    names = {}
    for ns, listed in index.get("names", {}).items():
        if ns in keep:
            names[ns] = listed
        elif ns in picks:
            names[ns] = [n for n in listed if n.split("/", 1)[-1].startswith(picks[ns])]
    index["names"] = names
    allowed = {n for names in index["names"].values() for n in names}
    index["tint"] = {n: p for n, p in index.get("tint", {}).items() if n in allowed}
    with open(dst, "w") as f:
        json.dump(index, f, separators=(",", ":"))
        f.write("\n")
    return index


def write_catalog(src, dst):
    """INDEX.md: LiteAura's generated catalog, the sections Lite uses only."""
    with open(src) as f:
        text = f.read()
    sections = re.split(r"(?m)^## ", text)
    keep = [s for s in sections[1:] if s.startswith(("HUD", "UI", "Plugin"))]
    head = (
        "<!-- Copied from LiteAura by scripts/sync-icons.py: do not edit. -->\n\n"
        "# Icon catalog\n\n"
        "Every name below resolves through the active icon set (`icons/<set>/`), a theme\n"
        "override (`<theme dir>/<theme>/icons/`), then this base catalog. Use it from\n"
        "Rust with `lite_ui::icon::draw(cv, \"group/name\", cx, cy, size, color)`; see\n"
        "docs/icons.md.\n\n"
    )
    with open(dst, "w") as f:
        f.write(head + "".join("## " + s for s in keep).rstrip() + "\n")


def missing_files(base, index):
    return [n for names in index["names"].values() for n in names if not os.path.exists(os.path.join(base, n + ".svg"))]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--from", dest="src", default=os.path.expanduser("~/shiny/web/ui"))
    args = ap.parse_args()
    src = args.src
    if not os.path.isfile(os.path.join(src, "icons", "index.json")):
        die(f"no icon library at {src} (icons/index.json)")

    os.makedirs(OUT, exist_ok=True)
    total = 0

    base = os.path.join(OUT, "base")
    fresh(base)
    files = size = 0
    for ns in NAMESPACES:
        n, s = copy_tree(os.path.join(src, "icons", ns), os.path.join(base, ns))
        files, size = files + n, size + s
    for ns, prefixes in PICKS.items():
        n, s = copy_tree(os.path.join(src, "icons", ns), os.path.join(base, ns), prefixes)
        files, size = files + n, size + s
    index = write_index(os.path.join(src, "icons", "index.json"), os.path.join(base, "index.json"), NAMESPACES, PICKS)
    write_catalog(os.path.join(src, "icons", "INDEX.md"), os.path.join(base, "INDEX.md"))
    with open(os.path.join(base, "NOTICE.md"), "w") as f:
        f.write(BASE_NOTICE)
    if missing := missing_files(base, index):
        die(f"base index lists missing files: {missing[:5]}")
    print(f"base           {files:4d} icons {size / 1024:7.0f} KiB")
    total += size

    for name in SETS:
        sdir = os.path.join(src, "iconsets", name)
        if not os.path.isfile(os.path.join(sdir, "index.json")):
            die(f"no set {name} at {sdir}")
        dst = os.path.join(OUT, name)
        fresh(dst)
        files = size = 0
        for ns in NAMESPACES:
            if os.path.isdir(os.path.join(sdir, ns)):
                n, s = copy_tree(os.path.join(sdir, ns), os.path.join(dst, ns))
                files, size = files + n, size + s
        index = write_index(os.path.join(sdir, "index.json"), os.path.join(dst, "index.json"), NAMESPACES)
        notice = os.path.join(sdir, "NOTICE.md")
        if os.path.isfile(notice):
            shutil.copyfile(notice, os.path.join(dst, "NOTICE.md"))
        else:
            with open(os.path.join(dst, "NOTICE.md"), "w") as f:
                f.write(INFINITY_NOTICE.replace("{name}", name))
        if missing := missing_files(dst, index):
            die(f"{name} index lists missing files: {missing[:5]}")
        print(f"{name:14} {files:4d} icons {size / 1024:7.0f} KiB")
        total += size

    shutil.copyfile(os.path.join(ROOT, "LICENSE"), os.path.join(OUT, "LICENSE"))
    print(f"total                {total / 1024:7.0f} KiB in {os.path.relpath(OUT, ROOT)}/")


if __name__ == "__main__":
    main()
