"""What each package says about itself: its short description and its changelog.

A package's notes are in <its folder>/store/changes.json (for the packages
without a folder, packaging/changes/<package>.json), newest first:

    {"releases": [{"version": "0.3.0", "date": "2026-12-24",
                   "changes": {"en": ["..."], "it": ["..."]}}]}

The same file feeds the deb and rpm changelogs and the releases software centres
show. English is required; another language falls back to it.
"""

import json
import re
import textwrap
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SYNOPSIS_MAX = 70


def folder(pkg):
    """The source folder of a package, or None."""
    name = pkg.removeprefix("lite-")
    for f in (ROOT / "apps" / name, ROOT / name):
        if f.is_dir() and pkg not in ("lite-desktop", "lite-core", "lite-archive-keyring", "lite-swayfx", "lite-browser"):
            return f
    return ROOT / "apps" / name if pkg == "lite-browser" else None


def releases(pkg, version, day):
    """The package's releases, newest first; `version` is always the first."""
    f = folder(pkg)
    path = f / "store/changes.json" if f else ROOT / f"packaging/changes/{pkg}.json"
    found = json.loads(path.read_text())["releases"] if path.is_file() else []
    if not found or found[0]["version"] != version:
        found = [{"version": version, "date": day, "changes": {"en": [f"Version {version}."]}}] + found
    return found


def synopsis(text):
    """One line of at most SYNOPSIS_MAX: the name in front dropped, cut at a clause."""
    t = re.split(r"\s?: ", text.strip(), maxsplit=1)[-1].rstrip(".")
    for mark in (". ", "; ", " (", ": ", ", and ", ", with ", ", "):
        while len(t) > SYNOPSIS_MAX and mark in t:
            t = t.rsplit(mark, 1)[0]
    if len(t) > SYNOPSIS_MAX:
        t = t[:SYNOPSIS_MAX + 1].rsplit(" ", 1)[0]
    t = re.sub(r"^(a|an|the) ", "", t, flags=re.I)
    return t[:1].upper() + t[1:]


def extended(text):
    """A description wrapped as Debian and Fedora want it."""
    t = text.strip()
    t = t[:1].upper() + t[1:]
    return textwrap.fill(t if t.endswith(".") else t + ".", 76)
