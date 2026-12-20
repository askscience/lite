#!/usr/bin/env python3
"""Detaches the Rust core of a LiteAura plugin and sets it up as a Lite app.

    scripts/port-plugin.py PLUGIN_DIR [--lite DIR] [--force-core] [--test]

PLUGIN_DIR is a plugin folder of the LiteAura repository (e.g. ~/shiny/plugins/
calculator). The plugin itself is only read, never changed.

What it does, for plugin <name>:

1. The core. Every Rust file of the plugin's src/ that does not depend on the
   LiteAura host (shiny-plugin-sdk, axum, sqlx, tokio, async-trait), and whose
   own `crate::` modules are core too, is copied to apps/<name>/core/src/. The
   host-free SDK parts (errors, util, odt, ods, odp) are taken from lite-compat
   instead: their paths are rewritten to lite_compat. They
   become the crate lite-<name>-core, with only the dependencies they use, and keep
   their tests. The host files (routes, plugin glue, agent tools, main) stay behind.
   LiteAura's own library crates the core uses (shiny-dsp, say) are copied to
   crates/<crate> with the crates they use; one that needs the host keeps the
   modules using it behind.
2. Translations. web/i18n/*.json are copied as they are to apps/<name>/i18n/: Lite
   reads LiteAura's catalogs with the same keys (lite_ui::i18n).
3. The app. data/lite-<name>.desktop (names and comments in every language from the
   catalogs), data/lite-<name>.svg (the plugin's icon), and, the first time only,
   a Cargo.toml and a src/main.rs that opens an empty window, for the interface to
   be written with lite-ui.
4. PORTING.md. What is left to port by hand: the host files, the HTTP routes the old
   interface called, the database tables and the agent tools.
5. The workspace. apps/<name> and apps/<name>/core are added to Cargo.toml, and
   the dependencies this adds to Cargo.lock get the versions in LiteAura's own
   Cargo.lock (those it builds and tests with); what Lite already used is kept.
   LiteAura's [patch.crates-io] forks are copied for the packages Lite now uses.

Running it again refreshes the core, the copied crates, the catalogs, the icon and
PORTING.md. Core and crate files edited in Lite since the last run are kept (a note is printed) unless
--force-core is given; the app's own code is never overwritten. --test runs the
core's tests at the end.
"""

import argparse
import hashlib
import os
import json
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

HOST_CRATES = {"shiny_plugin_sdk", "axum", "sqlx", "tokio", "async_trait", "tower", "tower_http", "hyper"}
# Dependencies a core never takes from the plugin's Cargo.toml.
HOST_DEPS = {"shiny-plugin-sdk", "axum", "sqlx", "tokio", "async-trait", "tower", "tower-http", "hyper"}
LANG_ORDER = ["en", "it"]
# Parts of shiny_plugin_sdk with no host behind them, provided by lite-compat.
LIGHT = r"(?:errors|util|odt|ods|odp|odp_spec|AppError|DbValue|db::Value)\b"
OFFICE = re.compile(r"\blite_compat::(?:odt|ods|odp|odp_spec)\b|\blite_compat::\{[^}]*\b(?:odt|ods|odp|odp_spec)::")


def to_compat(text: str) -> str:
    """Points the host-free SDK paths at lite-compat."""
    text = re.sub(rf"\bshiny_plugin_sdk::(?={LIGHT})", "lite_compat::", text)

    def group(m):
        items = [i.strip() for i in m.group(1).split(",") if i.strip()]
        if items and all(re.match(LIGHT, i) for i in items):
            return "lite_compat::{" + m.group(1) + "}"
        return m.group(0)
    return re.sub(r"\bshiny_plugin_sdk::\{([^{}]*)\}", group, text)


def rust_files(src: Path):
    return sorted(p for p in src.rglob("*.rs") if p.is_file())


def module_of(src: Path, f: Path) -> str:
    """Top-level module a file belongs to: src/eval.rs -> eval, src/tools/mod.rs -> tools."""
    rel = f.relative_to(src)
    return rel.parts[0].removesuffix(".rs")


def uses_host(text: str, host_crates=HOST_CRATES) -> bool:
    code = strip_comments(text)
    return any(re.search(rf"\b{c}\s*::", code) or re.search(rf"\buse\s+{c}\b", code) or re.search(rf"#\[{c}::", code)
               for c in host_crates)


def strip_comments(text: str) -> str:
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    return re.sub(r"//[^\n]*", "", text)


def crate_refs(text: str):
    """Top-level modules named through `crate::` (and `super::` at the top level)."""
    code = strip_comments(text)
    refs = set(re.findall(r"\bcrate::(\w+)", code))
    for group in re.findall(r"\bcrate::\{([^}]*)\}", code):
        refs.update(w.split("::")[0].strip() for w in group.split(",") if w.strip())
    return refs


def external_crates(text: str):
    """External crates a file names (`foo::` at the start of a path, `use foo`)."""
    code = strip_comments(text)
    names = set(re.findall(r"(?:^|[^:\w])([a-z_][a-z0-9_]*)::", code))
    names |= set(re.findall(r"\buse\s+([a-z_][a-z0-9_]*)", code))
    skip = {"crate", "self", "super", "std", "core", "alloc"}
    return {n for n in names if n not in skip}


def file_hash(p: Path) -> str:
    return hashlib.sha256(p.read_bytes()).hexdigest()


def classify(src: Path, host_crates=HOST_CRATES):
    files = {f: to_compat(f.read_text(encoding="utf-8")) for f in rust_files(src)}
    modules = {}
    for f, text in files.items():
        modules.setdefault(module_of(src, f), []).append(f)
    entry = {"lib", "main"}
    host = {m for m, fs in modules.items() if m in entry or any(uses_host(files[f], host_crates) for f in fs)}
    # A module that needs a host module is host too, until nothing changes.
    changed = True
    while changed:
        changed = False
        for m, fs in modules.items():
            if m in host:
                continue
            refs = set().union(*(crate_refs(files[f]) for f in fs))
            if refs & host or refs - set(modules):
                host.add(m)
                changed = True
    core = sorted(set(modules) - host)
    return files, modules, core, sorted(host)


def plugin_deps(cargo: dict):
    deps = dict(cargo.get("dependencies", {}))
    return {k: v for k, v in deps.items() if k not in HOST_DEPS}


def dep_line(name: str, spec, crates_rel: str = "") -> str:
    """One dependency line. A local path dependency (one of LiteAura's own crates)
    points at its copy under `crates/`, `crates_rel` being the way there."""
    if isinstance(spec, str):
        return f'{name} = "{spec}"'
    parts = [f'path = "{crates_rel}crates/{name}"'] if "path" in spec and crates_rel else []
    for k, v in spec.items():
        if k == "path":
            continue
        if isinstance(v, bool):
            parts.append(f"{k} = {'true' if v else 'false'}")
        elif isinstance(v, list):
            parts.append(f"{k} = [{', '.join(json.dumps(x) for x in v)}]")
        else:
            parts.append(f"{k} = {json.dumps(v)}")
    return f"{name} = {{ {', '.join(parts)} }}"


def local_crate(base: Path, spec):
    """The folder of a path dependency, or None."""
    if isinstance(spec, dict) and "path" in spec:
        return (base / spec["path"]).resolve()
    return None


def host_bound(folder: Path, seen=None) -> bool:
    """Whether a local crate, or one it uses, needs the LiteAura host."""
    seen = seen if seen is not None else set()
    if folder in seen:
        return False
    seen.add(folder)
    deps = tomllib.loads((folder / "Cargo.toml").read_text(encoding="utf-8")).get("dependencies", {})
    if set(deps) & HOST_DEPS:
        return True
    return any(host_bound(d, seen) for d in (local_crate(folder, s) for s in deps.values()) if d)


VENDOR_SKIP = {"target", ".git", "node_modules"}


def vendor_crate(folder: Path, lite: Path, ws_package: dict, state: dict, kept: list) -> list:
    """Copies one of LiteAura's library crates to `crates/<name>` (and the local
    crates it uses), so the app builds without a LiteAura checkout. A file edited in
    Lite since the last copy is kept. Returns the workspace members it added."""
    name = folder.name
    dst = lite / "crates" / name
    members = [f"crates/{name}"]
    recorded = state.setdefault("crates", {})
    cargo = tomllib.loads((folder / "Cargo.toml").read_text(encoding="utf-8"))
    for f in sorted(folder.rglob("*")):
        rel = f.relative_to(folder)
        if not f.is_file() or rel.parts[0] in VENDOR_SKIP or rel.name == "Cargo.toml" and len(rel.parts) == 1:
            continue
        out = dst / rel
        key = f"{name}/{rel}"
        if out.exists() and recorded.get(key) not in (None, file_hash(out)) and out.read_bytes() != f.read_bytes():
            kept.append(f"crates/{key}")
            continue
        out.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(f, out)
        recorded[key] = file_hash(out)
    # Cargo.toml: workspace-inherited fields resolved, path dependencies vendored too.
    text = (folder / "Cargo.toml").read_text(encoding="utf-8")
    for k, v in ws_package.items():
        text = re.sub(rf"^{k}\.workspace\s*=\s*true\s*$", f"{k} = {json.dumps(v)}", text, flags=re.M)
    for dep, spec in cargo.get("dependencies", {}).items():
        sub = local_crate(folder, spec)
        if sub:
            text = re.sub(rf'(^{re.escape(dep)}\s*=\s*\{{[^}}\n]*path\s*=\s*")[^"]*(")', rf"\g<1>../{sub.name}\2", text, flags=re.M)
            members += vendor_crate(sub, lite, ws_package, state, kept)
    text = "# Copied from LiteAura by scripts/port-plugin.py.\n" + text
    (dst / "Cargo.toml").write_text(text, encoding="utf-8")
    return members


INCLUDE = re.compile(r'(include_(?:str|bytes)!\(\s*")([^"]+)("\s*\))')


def copy_includes(text: str, src_file: Path, dst_file: Path, core: Path, liteaura: Path) -> str:
    """Copies the files a core file embeds with include_str!/include_bytes! to
    core/assets/ (their path under LiteAura's tree) and points the macro there."""
    def one(m):
        target = (src_file.parent / m.group(2)).resolve()
        if not target.is_file():
            return m.group(0)
        try:
            rel = target.relative_to(liteaura)
        except ValueError:
            rel = Path(target.name)
        out = core / "assets" / rel
        out.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(target, out)
        return m.group(1) + os.path.relpath(out, dst_file.parent) + m.group(3)
    return INCLUDE.sub(one, text)


def lib_name(dep: str, spec, lock_versions: dict) -> str:
    """The name code uses for a dependency: its [lib] name when the registry copy
    has one (kamadak-exif is `exif`), else the package name with underscores."""
    pkg = spec.get("package", dep) if isinstance(spec, dict) else dep
    if isinstance(spec, dict) and "package" in spec:
        return dep.replace("-", "_")
    for ver in lock_versions.get(pkg, []):
        for reg in Path.home().glob(f".cargo/registry/src/*/{pkg}-{ver}/Cargo.toml"):
            lib = tomllib.loads(reg.read_text(encoding="utf-8")).get("lib", {}).get("name")
            if lib:
                return lib.replace("-", "_")
    return dep.replace("-", "_")


def load_catalogs(plugin: Path):
    out = {}
    for f in sorted((plugin / "web" / "i18n").glob("*.json")):
        try:
            out[f.stem] = json.loads(f.read_text(encoding="utf-8"))
        except json.JSONDecodeError as e:
            print(f"warning: {f} is not valid JSON ({e})", file=sys.stderr)
    return out


def first_key(cat: dict, keys):
    for k in keys:
        if isinstance(cat.get(k), str) and cat[k].strip():
            return cat[k]
    return None


def desktop_entry(name: str, manifest: dict, catalogs: dict) -> str:
    name_keys = [f"plugin.{name}.meta.name", f"plugin.{name}.widget.{name}.name", f"plugin.{name}.title",
                 f"plugin.{name}.name", f"plugin.{name}.window.title"]
    comment_keys = [f"plugin.{name}.meta.summary"]
    en = catalogs.get("en", {})
    title = first_key(en, name_keys) or name.replace("_", " ").title()
    comment = first_key(en, comment_keys) or manifest.get("summary") or manifest.get("description", "")
    lines = ["[Desktop Entry]", "Type=Application", f"Name={title}"]
    langs = sorted(catalogs, key=lambda c: (LANG_ORDER.index(c) if c in LANG_ORDER else 99, c))
    for code in langs:
        if code == "en":
            continue
        v = first_key(catalogs[code], name_keys)
        if v and v != title:
            lines.append(f"Name[{code}]={v}")
    lines.append(f"Comment={comment}")
    for code in langs:
        if code == "en":
            continue
        v = first_key(catalogs[code], comment_keys)
        if v and v != comment:
            lines.append(f"Comment[{code}]={v}")
    category = manifest.get("category", "Utility")
    cats = {"Office": "Office;", "Multimedia": "AudioVideo;", "Graphics": "Graphics;", "Games": "Game;",
            "Internet": "Network;", "System": "System;", "Utilities": "Utility;", "Education": "Education;",
            "Development": "Development;"}.get(category, "Utility;")
    lines += [f"Exec=lite-{name}", f"Icon=lite-{name}", f"Categories={cats}", f"StartupWMClass=lite-{name}", ""]
    return "\n".join(lines)


def routes(plugin: Path):
    out = []
    for f in rust_files(plugin / "src"):
        for m in re.finditer(r'RouteSpec::(get|post|put|patch|delete)\(\s*"([^"]+)"\s*,\s*"([^"]+)"', f.read_text(encoding="utf-8")):
            out.append((m.group(1).upper(), m.group(2), m.group(3)))
    return out


def tables(plugin: Path):
    out = []
    for f in sorted((plugin / "migrations").glob("*.sql")) if (plugin / "migrations").is_dir() else []:
        for m in re.finditer(r"CREATE\s+(?:VIRTUAL\s+)?TABLE\s+(?:IF\s+NOT\s+EXISTS\s+)?(\w+)", f.read_text(encoding="utf-8"), re.I):
            out.append((m.group(1), f.name))
    return out


def tools(plugin: Path):
    out = []
    for f in rust_files(plugin / "src"):
        out += re.findall(r'fn name\(&self\)\s*->\s*&(?:\'static\s+)?str\s*\{\s*"([^"]+)"', f.read_text(encoding="utf-8"))
    return sorted(set(out))


def web_keys(plugin: Path, name: str):
    keys = set()
    for f in (plugin / "web").rglob("*.js"):
        keys |= set(re.findall(rf"['\"`](plugin\.{name}\.[\w.]+)['\"`]", f.read_text(encoding="utf-8", errors="ignore")))
    return keys


def lock_packages(lock: Path):
    """(name, version) of every package in a Cargo.lock."""
    if not lock.exists():
        return set()
    data = tomllib.loads(lock.read_text(encoding="utf-8"))
    return {(p["name"], p["version"]) for p in data.get("package", [])}


def pin_like_liteaura(lite: Path, liteaura_lock: Path, before: set):
    """Gives the packages this port added to Lite's Cargo.lock the versions LiteAura
    builds with (known to work together); packages Lite already had are left alone."""
    shiny = {}
    for name, ver in lock_packages(liteaura_lock):
        shiny.setdefault(name, set()).add(ver)
    pinned = []
    for _ in range(3):
        subprocess.run(["cargo", "metadata", "-q", "--format-version", "1"], cwd=lite, stdout=subprocess.DEVNULL)
        changed = add_patches(lite, liteaura_lock.parent / "Cargo.toml")
        if changed:
            subprocess.run(["cargo", "metadata", "-q", "--format-version", "1"], cwd=lite, stdout=subprocess.DEVNULL)
        for name, ver in sorted(lock_packages(lite / "Cargo.lock") - before):
            want = shiny.get(name)
            if not want or len(want) != 1 or ver in want:
                continue
            target = next(iter(want))
            r = subprocess.run(["cargo", "update", "-q", "-p", f"{name}@{ver}", "--precise", target], cwd=lite,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            if r.returncode == 0:
                pinned.append(f"{name} {ver} -> {target}")
                changed = True
        if not changed:
            break
    return pinned


def add_patches(lite: Path, liteaura_toml: Path) -> bool:
    """Copies LiteAura's [patch.crates-io] entries (forks it builds with) for the
    packages Lite's Cargo.lock now holds. Local path patches are left out."""
    if not liteaura_toml.exists():
        return False
    patches = tomllib.loads(liteaura_toml.read_text(encoding="utf-8")).get("patch", {}).get("crates-io", {})
    names = {n for n, _ in lock_packages(lite / "Cargo.lock")}
    cargo = lite / "Cargo.toml"
    text = cargo.read_text(encoding="utf-8")
    have = tomllib.loads(text).get("patch", {}).get("crates-io", {})
    lines = [dep_line(n, spec) for n, spec in sorted(patches.items())
             if n in names and n not in have and isinstance(spec, dict) and "path" not in spec]
    if not lines:
        return False
    if "[patch.crates-io]" not in text:
        text = text.rstrip() + "\n\n# Forks LiteAura builds with, for the cores ported from it\n# (copied by scripts/port-plugin.py).\n[patch.crates-io]\n"
        text += "\n".join(lines) + "\n"
    else:
        i = text.index("[patch.crates-io]") + len("[patch.crates-io]\n")
        text = text[:i] + "\n".join(lines) + "\n" + text[i:]
    cargo.write_text(text, encoding="utf-8")
    return True


def add_members(lite: Path, members):
    cargo = lite / "Cargo.toml"
    text = cargo.read_text(encoding="utf-8")
    m = re.search(r"members\s*=\s*\[(.*?)\]", text, re.S)
    present = set(re.findall(r'"([^"]+)"', m.group(1)))
    new = [x for x in members if x not in present]
    if not new:
        return
    body = m.group(1).rstrip()
    if not body.endswith(","):
        body += ","
    body += "".join(f'\n    "{x}",' for x in new) + "\n"
    cargo.write_text(text[:m.start(1)] + body + text[m.end(1):], encoding="utf-8")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("plugin", type=Path)
    ap.add_argument("--lite", type=Path, default=Path(__file__).resolve().parent.parent)
    ap.add_argument("--force-core", action="store_true", help="overwrite core files edited in Lite")
    ap.add_argument("--test", action="store_true", help="run the core's tests afterwards")
    a = ap.parse_args()

    plugin = a.plugin.resolve()
    manifest = tomllib.loads((plugin / "plugin.toml").read_text(encoding="utf-8"))
    pcargo = tomllib.loads((plugin / "Cargo.toml").read_text(encoding="utf-8"))
    name = manifest["name"]
    crate = name.replace("-", "_")
    app = a.lite / "apps" / name
    core = app / "core"
    state_file = app / ".port.json"
    state = json.loads(state_file.read_text()) if state_file.exists() else {"core": {}}

    # 1. The core.
    src = plugin / "src"
    local = {k: local_crate(plugin, v) for k, v in plugin_deps(pcargo).items() if local_crate(plugin, v)}
    bound = {k.replace("-", "_") for k, d in local.items() if host_bound(d)}
    files, modules, core_mods, host_mods = classify(src, HOST_CRATES | bound)
    (core / "src").mkdir(parents=True, exist_ok=True)
    kept, copied = [], []
    used = set()
    for m in core_mods:
        for f in modules[m]:
            rel = f.relative_to(src)
            dst = core / "src" / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            used |= external_crates(files[f])
            text = copy_includes(files[f], f, dst, core, plugin.parent.parent)
            if dst.exists() and not a.force_core and state["core"].get(str(rel)) not in (None, file_hash(dst)):
                if dst.read_text(encoding="utf-8") != text:
                    kept.append(str(rel))
                    continue
            dst.write_text(text, encoding="utf-8")
            state["core"][str(rel)] = file_hash(dst)
            copied.append(str(rel))
    deps = plugin_deps(pcargo)
    lock_versions = {}
    for n, v in lock_packages(plugin.parent.parent / "Cargo.lock"):
        lock_versions.setdefault(n, []).append(v)
    core_deps = {k: v for k, v in deps.items() if lib_name(k, v, lock_versions) in used}
    dev = {k: v for k, v in pcargo.get("dev-dependencies", {}).items() if k not in HOST_DEPS}
    core_dev = {k: v for k, v in dev.items() if k not in core_deps and lib_name(k, v, lock_versions) in used}
    liteaura_root = plugin.parent.parent
    ws_package = {}
    if (liteaura_root / "Cargo.toml").exists():
        ws_package = tomllib.loads((liteaura_root / "Cargo.toml").read_text(encoding="utf-8")).get("workspace", {}).get("package", {})
    vendored = []
    for k in list(core_deps) + list(core_dev):
        if k in local:
            vendored += vendor_crate(local[k], a.lite, ws_package, state, kept)
    compat = None
    if "lite_compat" in used:
        core_text = "".join(files[f] for m in core_mods for f in modules[m])
        feats = (["office"] if OFFICE.search(core_text) else []) + (["http"] if "reqwest" in used else [])
        compat = 'lite-compat = { path = "../../../compat", version = "0.1.0"' + (
            f", features = [{', '.join(json.dumps(x) for x in feats)}]" if feats else "") + " }"
    version = manifest.get("version", "0.1.0")
    doc = manifest.get("description", "")
    lib = [f"//! The core of {name}: the plugin's logic without the LiteAura host, used by",
           f"//! the lite-{name} app. Detached from LiteAura's plugins/{name} by",
           "//! scripts/port-plugin.py; this copy is now Lite's own.", ""]
    lib += [f"pub mod {m};" for m in core_mods]
    (core / "src" / "lib.rs").write_text("\n".join(lib) + "\n", encoding="utf-8")
    core_toml = [
        "[package]", f'name = "lite-{name}-core"', f'version = "{version}"', 'edition = "2021"',
        f"description = {json.dumps('Core of lite-' + name + ': ' + doc)}", 'license = "GPL-3.0-only"', "",
        "[lib]", f'name = "lite_{crate}_core"', 'path = "src/lib.rs"', "", "[dependencies]",
    ] + [dep_line(k, v, "../../../") for k, v in sorted(core_deps.items())] + ([compat] if compat else [])
    if core_dev:
        core_toml += ["", "[dev-dependencies]"] + [dep_line(k, v, "../../../") for k, v in sorted(core_dev.items())]
    (core / "Cargo.toml").write_text("\n".join(core_toml) + "\n", encoding="utf-8")

    # 2. Translations, as they are.
    catalogs = load_catalogs(plugin)
    i18n = app / "i18n"
    i18n.mkdir(parents=True, exist_ok=True)
    for f in sorted((plugin / "web" / "i18n").glob("*.json")):
        shutil.copyfile(f, i18n / f.name)

    # 3. The app: desktop entry and icon always, code only the first time.
    data = app / "data"
    data.mkdir(parents=True, exist_ok=True)
    (data / f"lite-{name}.desktop").write_text(desktop_entry(name, manifest, catalogs), encoding="utf-8")
    icon = plugin / "web" / "icon.svg"
    if icon.exists():
        shutil.copyfile(icon, data / f"lite-{name}.svg")
    if not (app / "Cargo.toml").exists():
        (app / "Cargo.toml").write_text("\n".join([
            "[package]", f'name = "lite-{name}"', f'version = "{version}"', 'edition = "2021"',
            f"description = {json.dumps(doc)}", 'license = "GPL-3.0-only"', "",
            "[[bin]]", f'name = "lite-{name}"', 'path = "src/main.rs"', "",
            "[dependencies]",
            'lite-ui = { path = "../../ui", version = "0.1.0" }',
            'lite-core = { path = "../../core", version = "0.1.0" }',
            f'lite-{name}-core = {{ path = "core", version = "{version}" }}', "",
        ]), encoding="utf-8")
    if not (app / "src" / "main.rs").exists():
        (app / "src").mkdir(parents=True, exist_ok=True)
        title_key = next((k for k in [f"plugin.{name}.meta.name", f"plugin.{name}.widget.{name}.name"]
                          if k in catalogs.get("en", {})), None)
        title = f'i18n::t("{title_key}").to_string()' if title_key else f'"{name.title()}".to_string()'
        (app / "src" / "main.rs").write_text(f'''//! lite-{name}: {doc}
//!
//! Set up by scripts/port-plugin.py; the interface is written with lite-ui.

use lite_ui::app::{{self, App, Cx, Id, WindowSpec}};
use lite_ui::{{i18n, Canvas}};

struct Main;

impl App for Main {{
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {{
        cv.fill(lite_ui::theme::current().color("palette.panel"));
    }}
}}

fn main() {{
    lite_core::theme::init();
    i18n::load("lite-{name}", include_str!("../i18n/en.json"));
    app::run("lite-{name}", |cx: &mut Cx<Main>| {{
        cx.open_window(WindowSpec {{ app_id: "lite-{name}", title: {title}, size: (420, 560), min_size: (300, 360) }});
        Main
    }});
}}
''', encoding="utf-8")
    if not (app / "README.md").exists():
        (app / "README.md").write_text(f"# lite-{name}\n\n{doc}\n\nPorted from LiteAura's `{name}` plugin: see PORTING.md.\n", encoding="utf-8")

    # 4. What is left to port.
    en = catalogs.get("en", {})
    used_keys = web_keys(plugin, name)
    md = [f"# Porting {name} from LiteAura", "",
          f"Generated by `scripts/port-plugin.py` from LiteAura's `plugins/{name}` (version {version}).",
          "Run it again to refresh this file, the core and the catalogs.", "",
          "## Core (detached)", "",
          f"Crate `lite-{name}-core` in `core/`: " + (", ".join(f"`{m}`" for m in core_mods) or "nothing yet") + ".",
          "Dependencies: " + (", ".join(f"`{d}`" for d in sorted(core_deps)) or "none") + ".", "",
          "## Left in LiteAura (host code)", "",
          "These modules use the LiteAura host (HTTP routes, database, agent) and were not copied;",
          "what they do has to be done in the app, on local files instead of the server.", ""]
    md += [f"- `{m}`: " + ", ".join(f"`{f.relative_to(src)}`" for f in modules[m]) for m in host_mods]
    r = routes(plugin)
    if r:
        md += ["", "### Routes the old interface called", "", "| Method | Path | Handler |", "|---|---|---|"]
        md += [f"| {m} | `{p}` | `{h}` |" for m, p, h in r]
    t = tables(plugin)
    if t:
        md += ["", "### Database tables", "", "Lite keeps data in files under `~/.local/share/lite/`.", ""]
        md += [f"- `{n}` ({f})" for n, f in t]
    tl = tools(plugin)
    if tl:
        md += ["", "### Agent tools", "", "Not ported (Lite has no agent host yet): " + ", ".join(f"`{x}`" for x in tl) + "."]
    md += ["", "## Translations", "",
           f"{len(catalogs)} catalogs, {len(en)} English keys, copied to `i18n/` and read with `lite_ui::i18n`",
           "under the same keys. "
           + (f"{len(used_keys & set(en))} keys are used by the old web interface." if used_keys else ""), ""]
    (app / "PORTING.md").write_text("\n".join(md), encoding="utf-8")

    state_file.write_text(json.dumps(state, indent=1, sort_keys=True) + "\n", encoding="utf-8")

    # 5. The workspace, with the new dependencies at LiteAura's versions.
    before = lock_packages(a.lite / "Cargo.lock")
    add_members(a.lite, list(dict.fromkeys(vendored)) + [f"apps/{name}", f"apps/{name}/core"])
    liteaura_lock = plugin.parent.parent / "Cargo.lock"
    pinned = pin_like_liteaura(a.lite, liteaura_lock, before) if liteaura_lock.exists() else []

    print(f"lite-{name}: core {', '.join(core_mods) or '(none)'}; left in LiteAura: {', '.join(host_mods)}")
    print(f"  {len(copied)} core files copied, {len(catalogs)} catalogs, {len(r)} routes, {len(t)} tables, {len(tl)} tools to port")
    if pinned:
        print(f"  {len(pinned)} new dependencies set to LiteAura's versions")
    if vendored:
        print(f"  LiteAura crates copied: {', '.join(dict.fromkeys(m.split('/')[1] for m in vendored))}")
    for k in kept:
        where = k if k.startswith("crates/") else f"core/src/{k}"
        print(f"  kept {where}: edited in Lite (--force-core overwrites core files)")
    if a.test:
        rc = subprocess.call(["cargo", "test", "-q", "-p", f"lite-{name}-core"], cwd=a.lite)
        sys.exit(rc)


if __name__ == "__main__":
    main()
