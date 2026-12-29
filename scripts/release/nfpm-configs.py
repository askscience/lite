#!/usr/bin/env python3
"""Writes one nfpm config per Lite package, for deb, rpm and apk at once.

    scripts/release/nfpm-configs.py [--dist DIR] [--out DIR] [--format FMT] [--unsigned]

Reads packaging/packages.toml (names, dependencies per distribution) and the
archives scripts/package.sh made in DIR (default dist/, built with -p /usr).
Each archive is unpacked to OUT/stage/<name>/ and OUT/<name>.yaml lists its
files, with the dependencies of each format under `overrides`. OUT/packages.tsv
lists name, version, release and arch of every package, for the scripts that
run nfpm (scripts/release/build-repo.sh).

The configs name the signing keys through environment variables, expanded by
nfpm: LITE_RPM_KEY_FILE (armored OpenPGP key) and LITE_APK_KEY_FILE (PEM RSA
key). --unsigned leaves the signatures out (local tests).

Packages built once per distribution (PER_FORMAT: lite-swayfx, from
packaging/swayfx/build.sh; lite-browser, from packaging/browser/build.sh; the
games lite-happywalk and lite-oorbit, from packaging/games/build.sh) are
written only with --format: their archive is
DIR/<name>-<version>-<format>.tar.gz, their dependencies the lines of
DIR/<name>-<version>-<format>.depends (names that format resolves). A package
whose packages.toml entry has `formats` exists in those only.

An `iso = true` package goes in the live image only: lite-desktop does not bring
it. A `server = true` package runs without a desktop: lite-desktop does not bring it, it
gets none of the defaults, and packaging/service-*.sh restart and stop its service.
"""

import argparse
import datetime
import json
import os
import re
import subprocess
import sys
import tarfile
import textwrap
import tomllib
from pathlib import Path

import changes

ROOT = Path(__file__).resolve().parents[2]
FORMATS = ("deb", "rpm", "apk")
MAINTAINER = "Lite <askscience@users.noreply.github.com>"
HOMEPAGE = "https://askscience.github.io/lite-packages/"
# Directories that belong to Lite (owned by its packages, so rpm removes them).
OWN_DIRS = ("/usr/share/lite", "/usr/lib/lite", "/etc/lite", "/usr/share/doc/lite-", "/usr/share/licenses/lite-")


def die(msg):
    print(f"error: {msg}", file=sys.stderr)
    sys.exit(1)


def toml_field(path, key):
    """The first `key = "value"` of a TOML file (the package section comes first)."""
    m = re.search(rf'^{key}\s*=\s*"(.*)"', path.read_text(), re.M)
    return m.group(1) if m else None


# Built per distribution, not by scripts/package.sh: package name -> license.
PER_FORMAT = {"lite-swayfx": "MIT", "lite-browser": "GPL-3.0-only",
              "lite-happywalk": "GPL-3.0-only", "lite-oorbit": "GPL-3.0-only"}
# The build script, where it is not packaging/<name>/build.sh.
BUILT_BY = {"lite-happywalk": "games", "lite-oorbit": "games"}

# Programs outside apps/: package name -> source folder.
EXTRA_PROGRAMS = {"lite-voice": "voice"}
# Packages of plain files: package name -> source folder, which holds VERSION.toml.
# No archive of their own: files of the source, or only the names of other packages.
BARE = ["lite-archive-keyring", "lite-core", "lite-desktop"]
PLAIN = {"lite-session": "session", "lite-icons": "icons", "lite-boot": "boot", "lite-t2": "t2", "lite-experimental": "experimental"}
# The shared library the apps load: machine code, but no program.
LIBRARY = "lite-ui"


def source_of(name):
    """(version, description) of a package, from its source files."""
    if name in EXTRA_PROGRAMS:
        cargo = ROOT / EXTRA_PROGRAMS[name] / "Cargo.toml"
        return toml_field(cargo, "version"), toml_field(cargo, "description")
    if name in PLAIN:
        return toml_field(ROOT / PLAIN[name] / "VERSION.toml", "version"), None
    if name == LIBRARY:
        return toml_field(ROOT / "ui/Cargo.toml", "version"), toml_field(ROOT / "ui/Cargo.toml", "description")
    cargo = ROOT / "apps" / name.removeprefix("lite-") / "Cargo.toml"
    if not cargo.is_file():
        return None, None
    return toml_field(cargo, "version"), toml_field(cargo, "description")


def app_packages():
    # An app built per distribution (lite-browser) is not in the static archives.
    return sorted(n for n in (f"lite-{p.parent.name}" for p in (ROOT / "apps").glob("*/Cargo.toml")) if n not in PER_FORMAT)


def long_description(pkg, fallback):
    """The extended description: the app's own words in English, else `fallback`."""
    where = changes.folder(pkg)
    en = where / "i18n/en.json" if where else None
    if en and en.is_file():
        for k, v in json.loads(en.read_text()).items():
            if re.fullmatch(r"plugin\.[^.]+\.meta\.description", k):
                return changes.extended(v)
    return changes.extended(fallback)


def papers(cfg, pkg, version, release, licence, out, day):
    """What deb and rpm policy ask of every package: its changelog and, for deb, its copyright."""
    found = changes.releases(pkg, version, day)
    log = []
    for i, r in enumerate(found):
        # Two releases of one day need two times: policy wants every entry newer than the last.
        minute = sum(older["date"] == r["date"] for older in found[i + 1:])
        log.append({"semver": f"{r['version']}-{release if r['version'] == version else 1}", "date": f"{r['date']}T12:{minute:02}:00Z",
                    "packager": MAINTAINER, "deb": {"urgency": "medium", "distributions": ["lite"]},
                    # Debian's changelog lines stay under 80 columns, their rest indented.
                    "changes": [{"note": textwrap.fill(line, 74, subsequent_indent="    ")} for line in r["changes"]["en"]]})
    (out / f"{pkg}.changelog.yaml").write_text(json.dumps(log, indent=1) + "\n")
    cfg["changelog"] = str(out / f"{pkg}.changelog.yaml")
    text = ("Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/\n"
            "Upstream-Name: Lite\nSource: https://github.com/askscience/lite\n\n"
            f"Files: *\nCopyright: 2026 askscience\nLicense: {licence}\n"
            + (" On Debian systems the full text is in /usr/share/common-licenses/GPL-3.\n" if licence.startswith("GPL")
               else f" The full text is in /usr/share/licenses/{pkg}/.\n"))
    (out / f"{pkg}.copyright").write_text(text)
    cfg["contents"] = cfg["contents"] + [{"src": str(out / f"{pkg}.copyright"), "dst": f"/usr/share/doc/{pkg}/copyright",
                                          "packager": "deb", "file_info": {"mode": 0o644}}]


def resolve(names, fmt, system, everything):
    out = []
    for n in names:
        if n == "@all":
            out += everything
        elif n.startswith("lite-"):
            out.append(n)
        elif n in system:
            out += system[n].get(fmt, [])
        else:
            die(f"unknown dependency {n!r} in packaging/packages.toml")
    return list(dict.fromkeys(out))


def contents_of(archive, stage):
    """nfpm contents for every file and symlink of an archive, unpacked to stage."""
    stage.mkdir(parents=True, exist_ok=True)
    items = []
    with tarfile.open(archive) as tar:
        tar.extractall(stage, filter="data")
        for m in tar.getmembers():
            dst = "/" + m.name.lstrip("./")
            if dst == "/":
                continue
            if m.isdir():
                if dst.startswith(OWN_DIRS):
                    items.append({"dst": dst, "type": "dir", "file_info": {"mode": 0o755}})
            elif m.issym():
                items.append({"src": m.linkname, "dst": dst, "type": "symlink"})
            elif m.isfile():
                item = {"src": str(stage / m.name), "dst": dst, "file_info": {"mode": m.mode & 0o7777}}
                if dst.startswith("/usr/share/doc/"):
                    items += [item | {"packager": "rpm", "type": "doc"}, item | {"packager": "deb"}, item | {"packager": "apk"}]
                    continue
                if dst.startswith("/etc/init.d/"):
                    # OpenRC is Alpine's.
                    item["packager"] = "apk"
                elif dst.startswith("/etc/"):
                    item["type"] = "config|noreplace"
                if dst.startswith("/usr/lib/systemd/"):
                    items += [item | {"packager": f} for f in ("deb", "rpm")]
                else:
                    items.append(item)
    return items


def per_format(name, fmt, p, dist, out, mtime, unsigned):
    """The nfpm config of a package built for one distribution; its packages.tsv row."""
    matches = sorted(dist.glob(f"{name}-*-{fmt}.tar.gz"))
    if len(matches) != 1:
        die(f"{dist}/{name}-<version>-{fmt}.tar.gz: {len(matches)} found, want 1 (packaging/{BUILT_BY.get(name, name.removeprefix('lite-'))}/build.sh)")
    archive = matches[0]
    version = archive.name[len(name) + 1:-len(f"-{fmt}.tar.gz")]
    deps_file = archive.with_name(archive.name.removesuffix(".tar.gz") + ".depends")
    if not deps_file.is_file():
        die(f"{deps_file} missing")
    depends = [l.strip() for l in deps_file.read_text().splitlines() if l.strip()]
    contents = contents_of(archive, out / "stage" / name)
    release = int(p.get("release", 1))
    summary = changes.synopsis(p.get("summary") or name)
    cfg = {
        "name": name,
        "arch": "amd64",
        "platform": "linux",
        "version": version,
        "release": str(release),
        "section": "x11",
        "priority": "optional",
        "maintainer": MAINTAINER,
        "vendor": "Lite",
        "homepage": HOMEPAGE,
        "license": PER_FORMAT[name],
        "description": summary + "\n" + long_description(name, p.get("summary") or name),
        "mtime": mtime,
        "contents": contents,
        "overrides": {fmt: {"depends": depends}},
        "rpm": {"summary": summary, "group": "User Interface/Desktops"},
    }
    if not unsigned:
        cfg["rpm"]["signature"] = {"key_file": "${LITE_RPM_KEY_FILE}"}
        cfg["apk"] = {"signature": {"key_file": "${LITE_APK_KEY_FILE}", "key_name": "lite-packages.rsa.pub"}}
    papers(cfg, name, version, release, PER_FORMAT[name], out, mtime[:10])
    (out / f"{name}.yaml").write_text(json.dumps(cfg, indent=1) + "\n")
    return f"{name}\t{version}\t{release}\tamd64"


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--dist", default=str(ROOT / "dist"))
    ap.add_argument("--out", default=str(ROOT / "dist/nfpm"))
    ap.add_argument("--format", choices=FORMATS, help="also the per-distribution packages of this format")
    ap.add_argument("--unsigned", action="store_true")
    ap.add_argument("--only", nargs="+", metavar="NAME", help="these packages alone (their archives are enough)")
    ap.add_argument("--release", type=int, help="the packaging revision of lite-desktop, instead of packages.toml's")
    ap.add_argument("--cpu", choices=["atom"], help="packages built for this processor: they refuse to install on one that cannot run them")
    args = ap.parse_args()
    dist, out = Path(args.dist), Path(args.out)
    out.mkdir(parents=True, exist_ok=True)

    spec = tomllib.loads((ROOT / "packaging/packages.toml").read_text())
    system, defaults, pkgs = spec["system"], spec.get("defaults", {}), spec["package"]
    apps = [a for a in app_packages() if not pkgs.get(a, {}).get("hold") or a in (args.only or [])]
    extras = sorted(EXTRA_PROGRAMS)
    unknown = set(pkgs) - set(app_packages()) - set(extras) - set(PER_FORMAT) - {LIBRARY, *PLAIN, *BARE}
    if unknown:
        die(f"packages.toml names packages that do not exist: {', '.join(sorted(unknown))}")
    everything = apps + extras + [LIBRARY, *PLAIN]
    # Experimental packages only when they are named, and in no list of the others.
    everything = [n for n in everything if not pkgs.get(n, {}).get("experimental") or n in (args.only or [])]
    desktop = [n for n in everything if not any(pkgs.get(n, {}).get(k) for k in ("server", "iso", "experimental"))]

    epoch = os.environ.get("SOURCE_DATE_EPOCH") or subprocess.run(
        ["git", "-C", str(ROOT), "log", "-1", "--format=%ct"], capture_output=True, text=True
    ).stdout.strip() or "0"
    mtime = datetime.datetime.fromtimestamp(int(epoch), datetime.UTC).strftime("%Y-%m-%dT%H:%M:%SZ")

    rows = []
    names = args.only or everything + BARE
    for name in (n for n in names if n not in PER_FORMAT):
        p = pkgs.get(name, {})
        if p.get("formats") and args.format not in p["formats"]:
            continue
        version, desc = source_of(name)
        version = p.get("version", version)
        if not version:
            die(f"no version for {name}")
        about = p.get("summary") or desc or name
        summary = changes.synopsis(about)
        contents = []
        if name in everything:
            matches = sorted(dist.glob(f"{name}-{version}-*.tar.gz"))
            if not matches:
                die(f"{dist}/{name}-{version}-<arch>.tar.gz missing (run scripts/package.sh -p /usr)")
            contents = contents_of(matches[0], out / "stage" / name)
            if not any(c["dst"].startswith("/usr/bin/") or c["dst"].startswith("/usr/sbin/") for c in contents) \
                    and (name in apps or name in extras):
                die(f"{name}: no program in the archive")
            if any(c["dst"].startswith("/usr/local/") for c in contents):
                die(f"{name}: the archive is for /usr/local; build with scripts/package.sh -p /usr")
        for f in p.get("files", []):
            src = ROOT / f["src"]
            if not src.is_file():
                die(f"{name}: missing {f['src']}")
            contents.append({"src": str(src), "dst": f["dst"], "packager": f["format"], "file_info": {"mode": 0o644}})
        if name in BARE:
            contents.append({"src": str(ROOT / "LICENSE"), "dst": f"/usr/share/licenses/{name}/LICENSE", "file_info": {"mode": 0o644}})

        # Machine code only in the app packages; the rest is the same on any CPU.
        arch = "amd64" if name in apps or name in extras or name in (LIBRARY, "lite-experimental") else "all"
        release = int(p.get("release", 1))
        if name == "lite-desktop" and args.release:
            release = args.release
        # What every app needs (fonts, icons), then what this one adds: an app that names
        # its own dependencies still draws text.
        rel = {k: (defaults.get(k, []) if name in apps and not p.get("server") and not p.get("iso") else []) + p.get(k, []) for k in ("depends", "recommends", "suggests")}
        # The shared library by what the program was built against: a library that
        # changed under an app is never installed beside it.
        abi = next((Path(c["src"]).read_text().strip() for c in contents
                    if c["dst"] in (f"/usr/share/lite/ui/built-against/{name}", "/usr/share/lite/ui/abi") and "src" in c), None)
        overrides = {}
        for fmt in FORMATS:
            o = {k: resolve(v, fmt, system, desktop) for k, v in rel.items()}
            if abi and name != LIBRARY:
                o["depends"] = list(dict.fromkeys(o["depends"] + [LIBRARY, f"lite-ui-abi-{abi}"]))
            if fmt == "apk":  # no weak dependencies in apk
                o = {"depends": o["depends"]}
            overrides[fmt] = {k: v for k, v in o.items() if v}

        cfg = {
            "name": name,
            "arch": arch,
            "platform": "linux",
            "version": version,
            "release": str(release),
            "section": "x11",
            "priority": "optional",
            "maintainer": MAINTAINER,
            "vendor": "Lite",
            "homepage": HOMEPAGE,
            "license": "GPL-3.0-only",
            "description": summary + "\n" + long_description(name, about),
            "mtime": mtime,
            "contents": contents,
            "overrides": overrides,
            "rpm": {"summary": summary, "group": "User Interface/Desktops"},
        }
        if name == LIBRARY:
            if not abi:
                die(f"{name}: the archive names no compatibility id")
            cfg["provides"] = [f"lite-ui-abi-{abi}"]
        if not args.unsigned:
            cfg["rpm"]["signature"] = {"key_file": "${LITE_RPM_KEY_FILE}"}
            cfg["apk"] = {"signature": {"key_file": "${LITE_APK_KEY_FILE}", "key_name": "lite-packages.rsa.pub"}}
        if args.cpu and arch == "amd64":
            cfg["scripts"] = {"preinstall": str(ROOT / f"packaging/cpu-{args.cpu}.sh")}
        if p.get("postinstall"):
            cfg.setdefault("scripts", {})["postinstall"] = str(ROOT / p["postinstall"])
        if p.get("server"):
            cfg["section"] = "net"
            cfg["rpm"]["group"] = "System Environment/Daemons"
            for when in ("postinstall", "preremove"):
                script = out / f"{name}.{when}.sh"
                script.write_text((ROOT / f"packaging/service-{when}.sh").read_text().replace("@SERVICE@", name))
                cfg.setdefault("scripts", {})[when] = str(script)
        papers(cfg, name, version, release, "GPL-3.0-only", out, mtime[:10])
        # JSON is valid YAML: no YAML library needed.
        (out / f"{name}.yaml").write_text(json.dumps(cfg, indent=1) + "\n")
        rows.append(f"{name}\t{version}\t{release}\t{arch}")
    for name in sorted(PER_FORMAT) if args.format else []:
        if args.format not in pkgs.get(name, {}).get("formats", FORMATS) or (args.only and name not in args.only):
            continue
        rows.append(per_format(name, args.format, pkgs.get(name, {}), dist, out, mtime, args.unsigned))
    # For the repositories' own metadata (build-repo.sh), where software centres read it.
    subprocess.run([sys.executable, str(ROOT / "scripts/release/appstream.py"), "repo", str(out / "appstream")], check=True)
    (out / "packages.tsv").write_text("".join(r + "\n" for r in rows))
    print(f"{len(rows)} nfpm configs in {out}")


if __name__ == "__main__":
    main()
