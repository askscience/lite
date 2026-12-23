#!/usr/bin/env python3
"""AppStream data for Lite's packages: metainfo per package and the catalogue.

    scripts/release/appstream.py metainfo PACKAGE      > lite-x.metainfo.xml
    scripts/release/appstream.py catalog DIR

`metainfo` writes the component of one app package (lite-<folder> for an app
under apps/); scripts/package.sh ships it in /usr/share/metainfo, where every
software centre reads it. `catalog` writes DIR/lite.xml.gz, the AppStream
collection of every app package, and copies the screenshots to DIR/media/;
scripts/release/site.sh puts DIR at appstream/ in the package site, where
lite-store fetches it to show Lite's apps before they are installed
(docs/store.md).

What a component holds, and where it comes from:

  name, summary   data/<package>.desktop (Name, Comment and their [lang] forms),
                  else Cargo.toml's description
  description     i18n/<lang>.json, keys plugin.<x>.meta.summary and
                  plugin.<x>.meta.description (the ported apps), every language
  categories      the desktop file's Categories
  screenshots     store/screenshots/*.png|jpg, in name order (the first is the default)
  release         Cargo.toml's version; its notes from store/changes.json
                  ({"version": ..., "changes": {lang: [line, ...]}}) when the
                  versions match
  Lite::icon      the desktop file's X-Lite-Icon (the icon library's name)
  Lite::tier      packages.toml `tier` (minimal, mid, strong, gpu; default
                  minimal): the weakest machine that runs the app (lite-hw)
  memory          packages.toml `memory` (MiB), as <requires><memory>

Only the standard library: it runs in the release jobs and on any build machine.
"""

import datetime
import gzip
import json
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path
from xml.sax.saxutils import escape, quoteattr

ROOT = Path(__file__).resolve().parents[2]
BASE = "https://askscience.github.io/lite-packages"
MEDIA = f"{BASE}/appstream/media"
TIERS = ("minimal", "mid", "strong", "gpu")


def die(msg):
    print(f"error: {msg}", file=sys.stderr)
    sys.exit(1)


def toml_field(path, key):
    m = re.search(rf'^{key}\s*=\s*"(.*)"', path.read_text(), re.M)
    return m.group(1) if m else None


def desktop(path):
    """The [Desktop Entry] keys of a desktop file, `Name[it]` kept as is."""
    out, section = {}, None
    for line in path.read_text().splitlines():
        line = line.strip()
        if line.startswith("["):
            section = line
        elif section == "[Desktop Entry]" and "=" in line and not line.startswith("#"):
            k, v = line.split("=", 1)
            out[k.strip()] = v.strip()
    return out


def localized(entry, key):
    """{lang or None: value} of a desktop key."""
    out = {}
    for k, v in entry.items():
        if k == key:
            out[None] = v
        elif k.startswith(key + "[") and k.endswith("]"):
            out[k[len(key) + 1:-1]] = v
    return out


def meta(folder):
    """{lang: (summary, description)} from the app's i18n catalogs."""
    out = {}
    for f in sorted((folder / "i18n").glob("*.json")):
        try:
            d = json.loads(f.read_text())
        except (OSError, ValueError):
            continue
        s = next((v for k, v in d.items() if re.fullmatch(r"plugin\.[^.]+\.meta\.summary", k)), None)
        t = next((v for k, v in d.items() if re.fullmatch(r"plugin\.[^.]+\.meta\.description", k)), None)
        if s or t:
            out[f.stem] = (s, t)
    return out


def release_date(folder):
    """The day of the app's last commit; today where git is missing or does not
    trust the tree (a build container)."""
    try:
        r = subprocess.run(["git", "-C", str(ROOT), "log", "-1", "--format=%cs", "--", str(folder / "Cargo.toml")],
                           capture_output=True, text=True)
        day = r.stdout.strip()
    except OSError:
        day = ""
    return day or datetime.date.today().isoformat()


def component(pkg, spec):
    """The <component> of one app package, as text, and the files it shows: each with the
    name it is published under."""
    folder = ROOT / "apps" / pkg.removeprefix("lite-")
    cargo = folder / "Cargo.toml"
    if not cargo.is_file():
        die(f"{pkg}: no {cargo}")
    version = toml_field(cargo, "version")
    cargo_desc = toml_field(cargo, "description") or pkg
    files = sorted((folder / "data").glob("*.desktop"))
    entry = desktop(files[0]) if files else {}
    visible = bool(entry) and entry.get("NoDisplay", "false") != "true"
    names = localized(entry, "Name") or {None: cargo_desc.split(":")[0]}
    comments = localized(entry, "Comment")
    texts = meta(folder)
    p = spec.get(pkg, {})
    tier = p.get("tier", "minimal")
    if tier not in TIERS:
        die(f"{pkg}: tier {tier!r} is not one of {', '.join(TIERS)}")

    def summary_of(lang):
        c = texts[lang][0] if lang in texts and texts[lang][0] else comments.get(lang)
        # Comments read "Name: what it does"; the summary is the second half.
        return plain(c) if c else None

    x = [f'  <component type="{"desktop-application" if visible else "generic"}">',
         f"    <id>{pkg}</id>", f"    <pkgname>{pkg}</pkgname>"]
    for lang, v in sorted(names.items(), key=lambda kv: kv[0] or ""):
        x.append(f"    <name{lang_attr(lang)}>{escape(v)}</name>")
    base = summary_of("en") or summary_of(None) or plain(cargo_desc)
    x.append(f"    <summary>{escape(base)}</summary>")
    for lang in sorted(set(texts) | {k for k in comments if k}):
        s = summary_of(lang)
        if lang != "en" and s and s != base:
            x.append(f"    <summary{lang_attr(lang)}>{escape(s)}</summary>")
    descs = {lang: t[1] for lang, t in texts.items() if t[1]}
    x.append("    <description>")
    x.append(f"      <p>{escape(descs.get('en') or plain(cargo_desc) + '.')}</p>")
    for lang in sorted(descs):
        if lang != "en":
            x.append(f"      <p{lang_attr(lang)}>{escape(descs[lang])}</p>")
    x.append("    </description>")
    x.append("    <project_license>GPL-3.0-only</project_license>")
    x.append("    <developer id=\"io.github.askscience\"><name>Lite</name></developer>")
    x.append(f"    <url type=\"homepage\">{BASE}/</url>")
    cats = [c for c in entry.get("Categories", "").split(";") if c]
    if cats:
        x.append("    <categories>" + "".join(f"<category>{escape(c)}</category>" for c in cats) + "</categories>")
    kws = [k for k in entry.get("Keywords", "").split(";") if k]
    if kws:
        x.append("    <keywords>" + "".join(f"<keyword>{escape(k)}</keyword>" for k in kws) + "</keywords>")
    shots = sorted(f for f in (folder / "store/screenshots").glob("*") if f.suffix.lower() in (".png", ".jpg", ".jpeg"))
    files_out = [(f, f.name) for f in shots]
    if shots:
        x.append("    <screenshots>")
        for i, f in enumerate(shots):
            kind = ' type="default"' if i == 0 else ""
            x.append(f'      <screenshot{kind}><image type="source">{MEDIA}/{pkg}/{escape(f.name)}</image></screenshot>')
        x.append("    </screenshots>")
    # An app without a glyph in the icon library shows its own drawing.
    icon = folder / f"data/{pkg}.svg"
    if icon.is_file() and not entry.get("X-Lite-Icon"):
        x.append(f'    <icon type="remote" width="64" height="64">{MEDIA}/{pkg}/icon.svg</icon>')
        files_out.append((icon, "icon.svg"))
    x.append("    <releases>")
    notes = []
    changes = folder / "store/changes.json"
    if changes.is_file():
        c = json.loads(changes.read_text())
        if c.get("version") == version:
            notes = sorted(c.get("changes", {}).items())
    x.append(f'      <release version="{version}" date="{release_date(folder)}"' + (">" if notes else "/>"))
    if notes:
        x.append("        <description>")
        for lang, lines in notes:
            la = lang_attr(None if lang == "en" else lang)
            x.append("          <ul>" + "".join(f"<li{la}>{escape(line)}</li>" for line in lines) + "</ul>")
        x.append("        </description>")
        x.append("      </release>")
    x.append("    </releases>")
    if "memory" in p:
        x.append(f"    <requires><memory>{int(p['memory'])}</memory></requires>")
    if visible:
        x.append(f'    <launchable type="desktop-id">{files[0].name}</launchable>')
    x.append(f"    <provides><binary>{pkg}</binary></provides>")
    custom = [("Lite::tier", tier)]
    if entry.get("X-Lite-Icon"):
        custom.insert(0, ("Lite::icon", entry["X-Lite-Icon"]))
    x.append("    <custom>" + "".join(f"<value key={quoteattr(k)}>{escape(v)}</value>" for k, v in custom) + "</custom>")
    x.append("  </component>")
    return "\n".join(x), files_out


def plain(text):
    """"Notes: write down notes" -> "Write down notes" (the name prefix dropped)."""
    t = re.split(r"\s?: ", text, maxsplit=1)[-1].strip()
    return t[:1].upper() + t[1:]


def lang_attr(lang):
    return f' xml:lang="{lang}"' if lang else ""


def app_packages():
    return sorted(f"lite-{p.parent.name}" for p in (ROOT / "apps").glob("*/Cargo.toml"))


def main():
    if len(sys.argv) != 3 or sys.argv[1] not in ("metainfo", "catalog"):
        die(__doc__.split("\n\n")[1].strip())
    spec = tomllib.loads((ROOT / "packaging/packages.toml").read_text()).get("package", {})
    if sys.argv[1] == "metainfo":
        text, _ = component(sys.argv[2], spec)
        # A metainfo file is one component, without the collection around it.
        body = "\n".join(line[2:] for line in text.splitlines())
        sys.stdout.write('<?xml version="1.0" encoding="UTF-8"?>\n'
                         '<!-- Written by scripts/release/appstream.py -->\n'
                         + body.replace("<id>", '<metadata_license>CC0-1.0</metadata_license>\n  <id>', 1) + "\n")
        return
    out = Path(sys.argv[2])
    media = out / "media"
    if media.exists():
        shutil.rmtree(media)
    parts = []
    for pkg in (p for p in app_packages() if not spec.get(p, {}).get("hold")):
        text, files = component(pkg, spec)
        parts.append(text)
        for f, name in files:
            (media / pkg).mkdir(parents=True, exist_ok=True)
            shutil.copyfile(f, media / pkg / name)
    xml = ('<?xml version="1.0" encoding="UTF-8"?>\n'
           f'<components version="0.16" origin="lite">\n' + "\n".join(parts) + "\n</components>\n")
    out.mkdir(parents=True, exist_ok=True)
    with gzip.GzipFile(out / "lite.xml.gz", "wb", mtime=0) as f:
        f.write(xml.encode())
    print(f"appstream: {len(parts)} components in {out / 'lite.xml.gz'}")


if __name__ == "__main__":
    main()
