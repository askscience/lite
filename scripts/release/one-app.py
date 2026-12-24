#!/usr/bin/env python3
"""Says what a single app release publishes, from its tag.

    scripts/release/one-app.py lite-studio-v0.2.6

Prints `app=` and `version=` for the workflow. Only an app built by scripts/package.sh
can go alone, and the tag must name the version its source has.
"""

import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PER_DISTRO = {"lite-browser", "lite-happywalk", "lite-oorbit"}


def main():
    m = re.fullmatch(r"(lite-[a-z0-9-]+)-v(\d+\.\d+\.\d+)", sys.argv[1] if len(sys.argv) == 2 else "")
    if not m:
        sys.exit("a tag like lite-studio-v0.2.6, please")
    app, version = m.groups()
    cargo = ROOT / "apps" / app.removeprefix("lite-") / "Cargo.toml"
    if app in PER_DISTRO or not cargo.is_file():
        sys.exit(f"{app} cannot be published alone: release all of Lite")
    packages = tomllib.loads((ROOT / "packaging/packages.toml").read_text())["package"]
    if packages.get(app, {}).get("hold"):
        sys.exit(f"{app} is on hold in packaging/packages.toml")
    found = tomllib.loads(cargo.read_text())["package"]["version"]
    if found != version:
        sys.exit(f"the tag says {version}, {cargo.relative_to(ROOT)} says {found}")
    print(f"app={app}\nversion={version}")


if __name__ == "__main__":
    main()
