#!/usr/bin/env python3
"""Says what a single package release publishes, from its tag.

    scripts/release/one-app.py lite-studio-v0.2.6 [MORE-TAGS...] [--published SITE]

Several packages named together are built, tried and published once, not once each.

Prints `app=`, `version=` and `kind=` (how it is built) for the workflow. The tag
must name the version the source has. Nothing is registered: a new folder under
apps/ is a package like the others.

With the published site it also prints `only=`, the packages to build: the app,
and lite-desktop too (`release=` its new packaging revision) when the app was
never published, so installed systems get it; and lite-core when its version is new.
"""

import argparse
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
# How the packages that are not plain static programs are built.
KINDS = {"lite-browser": "browser", "lite-happywalk": "games", "lite-oorbit": "games", "lite-voice": "voice"}
FOLDERS = {"lite-voice": "voice/Cargo.toml", "lite-ui": "ui/Cargo.toml", "lite-session": "session/VERSION.toml", "lite-icons": "icons/VERSION.toml",
           "lite-boot": "boot/VERSION.toml", "lite-t2": "t2/VERSION.toml", "lite-experimental": "experimental/VERSION.toml"}


def toml(path):
    return tomllib.loads((ROOT / path).read_text())


def version_of(app):
    path = FOLDERS.get(app, f"apps/{app.removeprefix('lite-')}/Cargo.toml")
    if not (ROOT / path).is_file():
        sys.exit(f"no package {app}")
    data = toml(path)
    found = data.get("package", data).get("version")
    return path, found


def published(site):
    """{package: (version, release)} of the site's apt repository."""
    index = (Path(site) / "apt/dists/lite/main/binary-amd64/Packages").read_text()
    out = {}
    for block in index.split("\n\n"):
        fields = dict(line.split(": ", 1) for line in block.splitlines() if ": " in line and not line.startswith(" "))
        if "Package" in fields:
            version, _, release = fields["Version"].rpartition("-")
            out[fields["Package"]] = (version, int(release))
    return out


def one(tag, packages):
    """(package, version) of a tag, checked against the source."""
    m = re.fullmatch(r"(lite-[a-z0-9-]+)-v(\d+\.\d+\.\d+)", tag)
    if not m:
        sys.exit("a tag like lite-studio-v0.2.6, please")
    app, version = m.groups()
    if app == "lite-desktop":
        sys.exit("lite-desktop is the whole release: tag v<version>")
    if app == "lite-core":
        sys.exit("lite-core goes out by itself with the next package, once its version is raised")
    if packages.get(app, {}).get("hold"):
        sys.exit(f"{app} is on hold in packaging/packages.toml")
    path, found = version_of(app)
    if found != version:
        sys.exit(f"the tag says {version}, {path} says {found}")
    return app, version


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("tags", nargs="+")
    ap.add_argument("--published")
    args = ap.parse_args()
    packages = toml("packaging/packages.toml")["package"]
    named = [one(t, packages) for t in args.tags]
    apps = [a for a, _ in named]
    trial = {bool(packages.get(a, {}).get("experimental")) for a in apps}
    if len(trial) > 1:
        sys.exit("experimental packages go out by themselves")
    kinds = {KINDS.get(a, "static") for a in apps}
    if len(apps) > 1 and not kinds <= {"static", "voice"}:
        sys.exit("lite-browser and the games are built per distribution: one tag each")
    kind = "voice" if "voice" in kinds else kinds.pop()
    print(f"app={' '.join(apps)}\nversion={' '.join(v for _, v in named)}\nkind={kind}\nexperimental={'1' if True in trial else ''}")
    if not args.published:
        return
    there = published(args.published)
    only = list(apps)
    # What lite-desktop pulls in: every app but servers, what goes in the live image only and the per-distribution ones.
    desktop = {f"lite-{p.parent.name}" for p in (ROOT / "apps").glob("*/Cargo.toml")} - {a for a, k in KINDS.items() if k != "voice"}
    desktop = {a for a in desktop if not any(packages.get(a, {}).get(k) for k in ("hold", "server", "iso", "experimental"))} | {"lite-ui"}
    new = [a for a in apps if a not in there and a in desktop]
    if new:
        missing = sorted(desktop - set(there) - set(apps))
        if missing:
            sys.exit(f"also never published: {', '.join(missing)}. Publish those too, or release all of Lite")
        source = packages["lite-desktop"]["version"]
        old, release = there["lite-desktop"]
        if source != old:
            sys.exit(f"lite-desktop is {source} here and {old} online: release all of Lite")
        only.append("lite-desktop")
        print(f"release={release + 1}")
    # The basic desktop is only a list: it goes with the first release after a change.
    core = packages["lite-core"]
    if True not in trial and there.get("lite-core", ("",))[0] != core["version"]:
        missing = sorted(p for p in core["depends"] if p.startswith("lite-") and p not in there and p not in apps)
        if missing:
            sys.exit(f"lite-core asks for {', '.join(missing)}, never published")
        only.append("lite-core")
    print(f"only={' '.join(only)}")


if __name__ == "__main__":
    main()
