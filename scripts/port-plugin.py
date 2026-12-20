#!/usr/bin/env python3
"""Detaches the Rust core of a LiteAura plugin and sets it up as a Lite app.

    scripts/port-plugin.py PLUGIN_DIR [--lite DIR] [--force-core] [--test]

PLUGIN_DIR is a plugin folder of the LiteAura repository (e.g. ~/shiny/plugins/
calculator). The plugin itself is only read, never changed.

What it does, for plugin <name>:

1. The core. Every Rust file of the plugin's src/ that does not depend on the
   LiteAura host (shiny-plugin-sdk, axum, sqlx, tokio, async-trait), and whose
   own `crate::` modules are core too, is copied to apps/<name>/core/src/. They
   become the crate lite-<name>-core, with only the dependencies they use, and keep
   their tests. The host files (routes, plugin glue, agent tools, main) stay behind.
2. Translations. web/i18n/*.json are copied as they are to apps/<name>/i18n/: Lite
   reads LiteAura's catalogs with the same keys (lite_ui::i18n).
3. The app. data/lite-<name>.desktop (names and comments in every language from the
   catalogs), data/lite-<name>.svg (the plugin's icon), and, the first time only,
   a Cargo.toml and a src/main.rs that opens an empty window, for the interface to
   be written with lite-ui.
4. PORTING.md. What is left to port by hand: the host files, the HTTP routes the old
   interface called, the database tables and the agent tools.
5. The workspace. apps/<name> and apps/<name>/core are added to Cargo.toml.

Running it again refreshes the core, the catalogs, the icon and PORTING.md. Core
files edited in Lite since the last run are kept (a note is printed) unless
--force-core is given; the app's own code is never overwritten. --test runs the
core's tests at the end.
"""

import argparse
import hashlib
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


def rust_files(src: Path):
    return sorted(p for p in src.rglob("*.rs") if p.is_file())


def module_of(src: Path, f: Path) -> str:
    """Top-level module a file belongs to: src/eval.rs -> eval, src/tools/mod.rs -> tools."""
    rel = f.relative_to(src)
    return rel.parts[0].removesuffix(".rs")


def uses_host(text: str) -> bool:
    code = strip_comments(text)
    return any(re.search(rf"\b{c}\s*::", code) or re.search(rf"\buse\s+{c}\b", code) or re.search(rf"#\[{c}::", code)
               for c in HOST_CRATES)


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


def classify(src: Path):
    files = {f: f.read_text(encoding="utf-8") for f in rust_files(src)}
    modules = {}
    for f, text in files.items():
        modules.setdefault(module_of(src, f), []).append(f)
    entry = {"lib", "main"}
    host = {m for m, fs in modules.items() if m in entry or any(uses_host(files[f]) for f in fs)}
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


def dep_line(name: str, spec) -> str:
    if isinstance(spec, str):
        return f'{name} = "{spec}"'
    parts = []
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
    files, modules, core_mods, host_mods = classify(src)
    (core / "src").mkdir(parents=True, exist_ok=True)
    kept, copied = [], []
    used = set()
    for m in core_mods:
        for f in modules[m]:
            rel = f.relative_to(src)
            dst = core / "src" / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            used |= external_crates(files[f])
            if dst.exists() and not a.force_core and state["core"].get(str(rel)) not in (None, file_hash(dst)):
                if dst.read_bytes() != f.read_bytes():
                    kept.append(str(rel))
                    continue
            shutil.copyfile(f, dst)
            state["core"][str(rel)] = file_hash(dst)
            copied.append(str(rel))
    deps = plugin_deps(pcargo)
    core_deps = {k: v for k, v in deps.items() if k.replace("-", "_") in used}
    version = manifest.get("version", "0.1.0")
    doc = manifest.get("description", "")
    lib = [f"//! The core of {name}: the plugin's logic without the LiteAura host, used by",
           f"//! the lite-{name} app. Detached from LiteAura's plugins/{name} by",
           "//! scripts/port-plugin.py; this copy is now Lite's own.", ""]
    lib += [f"pub mod {m};" for m in core_mods]
    (core / "src" / "lib.rs").write_text("\n".join(lib) + "\n", encoding="utf-8")
    core_toml = [
        "[package]", f'name = "lite-{name}-core"', f'version = "{version}"', 'edition = "2021"',
        f"description = {json.dumps('Core of lite-' + name + ': ' + doc)}", 'license = "MIT"', "",
        "[lib]", f'name = "lite_{crate}_core"', 'path = "src/lib.rs"', "", "[dependencies]",
    ] + [dep_line(k, v) for k, v in sorted(core_deps.items())]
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
            f"description = {json.dumps(doc)}", 'license = "MIT"', "",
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

    # 5. The workspace.
    add_members(a.lite, [f"apps/{name}", f"apps/{name}/core"])

    print(f"lite-{name}: core {', '.join(core_mods) or '(none)'}; left in LiteAura: {', '.join(host_mods)}")
    print(f"  {len(copied)} core files copied, {len(catalogs)} catalogs, {len(r)} routes, {len(t)} tables, {len(tl)} tools to port")
    for k in kept:
        print(f"  kept core/src/{k}: edited in Lite (--force-core overwrites it)")
    if a.test:
        rc = subprocess.call(["cargo", "test", "-q", "-p", f"lite-{name}-core"], cwd=a.lite)
        sys.exit(rc)


if __name__ == "__main__":
    main()
