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
   catalogs, X-Lite-Icon=apps/<name> when the icon library has that glyph),
   data/lite-<name>.svg (the plugin's icon), and, the first time only,
   a Cargo.toml and a src/main.rs that opens an empty window, for the interface to
   be written with lite-ui.
4. The MCP server's starting point (docs/mcp.md). mcp/skill.md, the plugin's skill
   text (refreshed every run); and, the first time only, mcp/instructions.md (the
   skill's first paragraph, to be trimmed by hand), src/mcp.rs listing every
   agent tool with a "not ported yet" handler, the `--mcp` hook in main.rs and a
   tests/mcp.rs. The desktop entry carries X-Lite-MCP=--mcp. A plugin with no
   agent tools gets none of this.
5. PORTING.md. What is left to port by hand: the host files, the HTTP routes the old
   interface called, the database tables and, as a checklist, the agent tools
   (names, aliases, doc fragments) and the MCP wiring.
6. The workspace. apps/<name> and apps/<name>/core are added to Cargo.toml, and
   the dependencies this adds to Cargo.lock get the versions in LiteAura's own
   Cargo.lock (those it builds and tests with); what Lite already used is kept.
   LiteAura's [patch.crates-io] forks are copied for the packages Lite now uses.

Running it again refreshes the core, the copied crates, the catalogs, the icon and
PORTING.md. Core and crate files edited in Lite since the last run are kept (a note is printed) unless
--force-core is given; the app's own code (src/, mcp/instructions.md, tests/mcp.rs) is never overwritten. --test runs the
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

HOST_CRATES = {"shiny_plugin_sdk", "axum", "sqlx", "async_trait", "tower", "tower_http", "hyper"}
# Dependencies a core never takes from the plugin's Cargo.toml.
HOST_DEPS = {"shiny-plugin-sdk", "axum", "sqlx", "async-trait", "tower", "tower-http", "hyper"}
LANG_ORDER = ["en", "it"]
# Parts of shiny_plugin_sdk with no host behind them, provided by lite-compat.
LIGHT = r"(?:errors|util|db|Db|odt|ods|odp|odp_spec|AppError|DbValue|services::is_family_child|services::percent_encode)\b"
DB = re.compile(r"\blite_compat::(?:db\b|Db\b|\{[^}]*\bDb\b)")
OFFICE = re.compile(r"\blite_compat::(?:odt|ods|odp|odp_spec)\b|\blite_compat::\{[^}]*\b(?:odt|ods|odp|odp_spec)::")


def to_compat(text: str) -> str:
    """Points the host-free SDK paths at lite-compat."""
    # The SDK root re-exports the slide model of its .odp codec.
    text = re.sub(r"\bshiny_plugin_sdk::Slide\b", "lite_compat::odp::Slide", text)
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


def block_end(text: str, open_brace: int) -> int:
    """Index just past the `}` closing the `{` at `open_brace` (strings, chars and
    comments skipped)."""
    depth, i, n = 0, open_brace, len(text)
    while i < n:
        c = text[i]
        if text.startswith("//", i):
            i = text.find("\n", i)
            i = n if i < 0 else i
            continue
        if text.startswith("/*", i):
            i = text.find("*/", i + 2)
            i = n if i < 0 else i + 2
            continue
        if c == '"':
            i += 1
            while i < n and text[i] != '"':
                i += 2 if text[i] == "\\" else 1
        elif c == "r" and re.match(r'r#*"', text[i:i + 8]) and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
            hashes = re.match(r'r(#*)"', text[i:]).group(1)
            end = text.find('"' + hashes, i + len(hashes) + 2)
            i = n if end < 0 else end + len(hashes)
        elif c == "'" and re.match(r"'(?:\\.|[^\\'])'", text[i:i + 4]):
            i = text.find("'", i + 2) if text[i + 1] != "\\" else text.find("'", i + 3)
        elif c == "{":
            depth += 1
        elif c == "}":
            depth -= 1
            if depth == 0:
                return i + 1
        i += 1
    return n


TEST_MOD = re.compile(r"#\[cfg\(test\)\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{")


def test_spans(text: str):
    """(start, end) of every `#[cfg(test)] mod ... { }` block."""
    return [(m.start(), block_end(text, m.end() - 1)) for m in TEST_MOD.finditer(text)]


def without_tests(text: str) -> str:
    out, last = [], 0
    for a, b in test_spans(text):
        out.append(text[last:a])
        last = b
    out.append(text[last:])
    return "".join(out)


TEST_FN = re.compile(r"((?:[ \t]*(?:#\[[^\n]*\]|///[^\n]*)[ \t]*\n)*)([ \t]*)(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+(\w+)[^{;]*\{")


def drop_tests(text: str, bad) -> tuple:
    """Removes, inside test modules, the functions whose body `bad(body)` rejects.
    Returns the new text and the names removed."""
    dropped = []
    for a, b in reversed(test_spans(text)):
        block = text[a:b]
        inner_start = block.index("{") + 1
        # A helper module inside the tests (a mock server) that needs the host goes
        # first, and with it every test that names it.
        gone_mods = []
        for m in reversed(list(re.finditer(r"^\s*(?:pub\s+)?mod\s+(\w+)\s*\{", block[inner_start:], re.M))):
            x = inner_start + m.start()
            y = block_end(block, inner_start + m.end() - 1)
            if bad(block[x:y]):
                block = block[:x] + block[y:]
                gone_mods.append(m.group(1))
                dropped.append(m.group(1))
        reject = bad if not gone_mods else (lambda body, bad=bad, mods=tuple(gone_mods): bad(body) or any(re.search(rf"\b{n}::", body) for n in mods))
        pos, pieces, last = inner_start, [], 0
        while True:
            m = TEST_FN.search(block, pos)
            if not m or m.start() >= len(block) - 1:
                break
            end = block_end(block, m.end() - 1)
            if reject(block[m.start():end]):
                pieces.append((m.start(), end))
                dropped.append(m.group(3))
            pos = end
        for x, y in reversed(pieces):
            block = block[:x] + block[y:]
        text = text[:a] + block + text[b:]
    return text, dropped


# Host modules that only feed side channels (desktop search index, announcements):
# a stand-in may also return an empty value for them, since the core only passes
# their results back into the same module.
SIDE_CHANNELS = {"search", "announcer", "notify", "hooks", "index"}
# Return types whose Default is an honest "nothing": empty list, no value, false, zero.
EMPTY_RETURN = re.compile(r"^(Vec<.*>|Option<.*>|String|bool|usize|u32|u64|i32|i64|HashMap<.*>|HashSet<.*>|BTreeMap<.*>)$")


def unit_fns(text: str, with_empty_returns: bool = False) -> dict:
    """`pub fn name(params)` with no return type, at the top level of a module:
    name -> (generics, parameter list, return type or ""). With `with_empty_returns`
    a function returning a type whose Default means "nothing" (EMPTY_RETURN) counts too."""
    out = {}
    body = without_tests(text)
    for m in re.finditer(r"^pub(?:\(crate\))?\s+fn\s+(\w+)\s*(<[^>]*>)?\s*\(", body, re.M):
        start = m.end() - 1
        depth, i = 0, start
        while i < len(body):
            if body[i] == "(":
                depth += 1
            elif body[i] == ")":
                depth -= 1
                if depth == 0:
                    break
            i += 1
        params = body[start + 1:i]
        rest = body[i + 1:i + 400].lstrip()
        head = rest.split("{", 1)[0]
        where = " ".join(head[head.index("where"):].split()) if re.search(r"\bwhere\b", head) else ""
        if rest.startswith("{") or rest.startswith("where"):
            out[m.group(1)] = (m.group(2) or "", params, "", where)
        elif with_empty_returns and rest.startswith("->"):
            ret = re.split(r"\{|\bwhere\b", rest[2:], maxsplit=1)[0].strip()
            if EMPTY_RETURN.match(ret):
                out[m.group(1)] = (m.group(2) or "", params, ret, where)
    return out


def host_item_refs(text: str, module: str):
    """Items of `crate::<module>` a text names."""
    code = strip_comments(text)
    names = set(re.findall(rf"\bcrate::{module}::(\w+)", code))
    for group in re.findall(rf"\bcrate::{module}::\{{([^}}]*)\}}", code):
        names.update(w.strip().split(" ")[0] for w in group.split(",") if w.strip())
    names |= set(re.findall(rf"(?<![:\w]){module}::(\w+)", code)) if re.search(rf"\buse\s+crate::{module}\s*;", code) else set()
    return names


TOP_FN = re.compile(r"^(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+(\w+)[^{;]*\{", re.M)


def trim_host_fns(text: str, host_crates) -> tuple:
    """A module copied in part: drops the top-level functions that use the host
    (and those calling them), with their doc comments and attributes, and the
    `use` lines of host crates. Returns the new text and the names dropped."""
    body = without_tests(text)
    spans = {}
    for m in TOP_FN.finditer(body):
        a = m.start()
        # Doc comments and attributes right above belong to the function.
        while True:
            prev = body.rfind("\n", 0, a - 1) + 1 if a > 0 else 0
            line = body[prev:a].strip()
            if a > 0 and (line.startswith("///") or line.startswith("#[")):
                a = prev
            else:
                break
        spans[m.group(1)] = (a, block_end(body, m.end() - 1))
    bad = {n for n, (a, b) in spans.items() if uses_host(body[a:b], host_crates)}
    grown = True
    while grown:
        grown = False
        for n, (a, b) in spans.items():
            if n not in bad and any(re.search(rf"(?<![\w:.]){x}\s*\(", body[a:b]) for x in bad):
                bad.add(n)
                grown = True
    if not bad:
        return text, []
    out = text
    for a, b in sorted((spans[n] for n in bad), reverse=True):
        start = text.find(body[a:b])
        if start >= 0:
            out = out[:start] + out[start + (b - a):]
    imported = set()
    for c in host_crates:
        for u in re.findall(rf"^use\s+{c}\b([^;]*);", out, flags=re.M | re.S):
            parts = re.sub(r"\s+", "", u).replace("{", ",").replace("}", ",").split(",")
            for p in parts:
                last = p.split("::")[-1]
                if " as " in p:
                    last = p.split(" as ")[-1]
                if last == "self":
                    last = p.split("::")[-2] if "::" in p else ""
                if re.fullmatch(r"\w+", last or ""):
                    imported.add(last)
        out = re.sub(rf"^use\s+{c}\b[^;]*;[ \t]*\n", "", out, flags=re.M | re.S)
    # Something still naming what those lines imported (a type, `host::`), or still
    # calling a dropped function (from a method), keeps the module whole.
    rest = strip_comments(without_tests(out))
    if any(re.search(rf"(?<![\w:]){re.escape(n)}\b", rest) for n in imported) \
            or any(re.search(rf"(?<![\w.]){n}\s*\(", rest) for n in bad):
        return text, []
    return out, sorted(bad)


def classify(src: Path, host_crates=HOST_CRATES):
    """Splits a plugin's modules into core and host. Tests are left out of the
    decision (a test that needs the host is dropped from the copy instead), and a
    host module the core only calls for side effects with no result (desktop
    search hooks, a scheduler wake-up) becomes an empty stub in the core."""
    files = {f: to_compat(f.read_text(encoding="utf-8")) for f in rust_files(src)}
    modules = {}
    for f, text in files.items():
        modules.setdefault(module_of(src, f), []).append(f)
    entry = {"lib", "main", "plugin", "routes", "tools"}
    # A one-file module that needs the host only in some functions is copied without them.
    partial = {}
    for m, fs in modules.items():
        if m in entry or len(fs) != 1 or not uses_host(without_tests(files[fs[0]]), host_crates):
            continue
        text, dropped = trim_host_fns(files[fs[0]], host_crates)
        # Only callers that may join the core matter; host code stays in LiteAura anyway.
        callers = [t for f2, t in files.items() if f2 != fs[0]
                   and module_of(src, f2) not in entry and not uses_host(without_tests(t), host_crates)
                   and any(re.search(rf"\b{m}::{n}\b", t) for n in dropped)]
        if dropped and not uses_host(without_tests(text), host_crates) and not callers:
            files[fs[0]] = text
            partial[m] = dropped
    code = {f: without_tests(t) for f, t in files.items()}
    host = {m for m, fs in modules.items() if m in entry or any(uses_host(code[f], host_crates) for f in fs)}
    stubs = {}
    changed = True
    while changed:
        changed = False
        for m, fs in modules.items():
            if m in host:
                continue
            refs = set().union(*(crate_refs(code[f]) for f in fs))
            for h in sorted(refs & host):
                if h in entry or len(modules.get(h, [])) != 1:
                    continue
                fns = unit_fns(files[modules[h][0]], h in SIDE_CHANNELS)
                wanted = set().union(*(host_item_refs(code[f], h) for f in fs))
                if wanted and wanted <= set(fns):
                    stubs.setdefault(h, set()).update(wanted)
            if (refs & host) - set(stubs) or refs - set(modules):
                host.add(m)
                changed = True
    core = sorted(set(modules) - host)
    used_stubs = {h: names for h, names in stubs.items()
                  if any(h in crate_refs(code[f]) for m in core for f in modules[m])}
    partial = {m: d for m, d in partial.items() if m in core}
    return files, modules, core, sorted(host), used_stubs, partial


def stub_module(text: str, names, module: str = "") -> str:
    """An empty stand-in for a host module: the named functions, doing nothing
    (returning an empty value for side-channel modules)."""
    fns = unit_fns(text, module in SIDE_CHANNELS)
    uses = [l for l in without_tests(text).splitlines() if re.match(r"use\s+(crate|lite_compat|std|serde_json|chrono)\b", l)]
    out = ["//! Stand-in for LiteAura's host module of the same name: the core calls it for",
           "//! side effects the Lite app does not have yet (scripts/port-plugin.py).",
           "#![allow(unused_imports, unused_variables, dead_code)]", ""] + uses + [""]
    for n in sorted(names):
        generics, params, ret, where = fns[n]
        sig = f"pub fn {n}{generics}({' '.join(params.split())})"
        sig += f" -> {ret}" if ret else ""
        sig += f" {where}" if where else ""
        out.append(f"{sig} {{ Default::default() }}" if ret else f"{sig} {{}}")
    return "\n".join(out) + "\n"


def plugin_deps(cargo: dict):
    """The plugin's dependencies a core may take: the plain ones and those of a
    `[target.'cfg(...)']` section that holds on Linux (Lite runs nowhere else)."""
    deps = dict(cargo.get("dependencies", {}))
    for cfg, section in cargo.get("target", {}).items():
        if re.search(r"linux|unix", cfg) and not re.search(r"not\s*\(\s*(target_os\s*=\s*\"linux\"|unix)", cfg):
            deps.update(section.get("dependencies", {}))
    return {k: v for k, v in deps.items() if k not in HOST_DEPS}


def with_tokio_test(spec, text: str):
    """tokio as a core takes it: `#[tokio::test]` / `#[tokio::main]` need the
    `macros` and `rt` features, which the plugin got from the host workspace."""
    if not re.search(r"tokio::(test|main)", text):
        return spec
    spec = {"version": spec} if isinstance(spec, str) else dict(spec)
    feats = list(spec.get("features", []))
    for f in ("macros", "rt"):
        if f not in feats and "full" not in feats:
            feats.append(f)
    spec["features"] = feats
    return spec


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


def copy_includes(text: str, src_file: Path, dst_file: Path, core: Path, plugin: Path) -> str:
    """Copies the files a core file embeds with include_str!/include_bytes! and
    points the macro at the copy: a file of the plugin keeps its place under core/
    (migrations/001_init.sql), one elsewhere in LiteAura goes to core/assets/."""
    liteaura = plugin.parent.parent

    def one(m):
        target = (src_file.parent / m.group(2)).resolve()
        if not target.is_file():
            return m.group(0)
        if target.is_relative_to(plugin):
            out = core / target.relative_to(plugin)
        elif target.is_relative_to(liteaura):
            out = core / "assets" / target.relative_to(liteaura)
        else:
            out = core / "assets" / target.name
        out.parent.mkdir(parents=True, exist_ok=True)
        if out.resolve() != target:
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


def widget_manifest(plugin: Path, name: str, catalogs: dict):
    """LiteAura's widgets.json for the app, with `app` and each widget's name and
    description in every language of the catalogs
    (`plugin.<name>.widget.<id>.name`, `.description`). None without widgets."""
    f = plugin / "web" / "widgets.json"
    if not f.exists():
        return None
    src = json.loads(f.read_text(encoding="utf-8"))
    out = []
    for w in src.get("widgets", []):
        w = dict(w)
        names, descs = {}, {}
        for lang, cat in sorted(catalogs.items()):
            n = cat.get(f"plugin.{name}.widget.{w['id']}.name")
            d = cat.get(f"plugin.{name}.widget.{w['id']}.description")
            if n and lang != "en":
                names[lang] = n
            if d and lang != "en":
                descs[lang] = d
            if lang == "en":
                w["name"] = n or w.get("name", "")
                w["description"] = d or w.get("description", "")
        w["names"], w["descriptions"] = names, descs
        out.append(w)
    return {"app": f"lite-{name}", "widgets": out} if out else None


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


def library_icon(lite: Path, name: str):
    """The app's identity glyph in the icon library (icons/, docs/icons.md), as
    LiteAura's pluginIcon.js picks it: `apps/<plugin>` when the catalog has it."""
    try:
        index = json.loads((lite / "icons" / "base" / "index.json").read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    wanted = f"apps/{name}"
    return wanted if any(wanted in names for names in index.get("names", {}).values()) else None


def desktop_entry(name: str, manifest: dict, catalogs: dict, lib_icon=None, mcp=True) -> str:
    name_keys = [f"plugin.{name}.meta.name", f"plugin.{name}.widget.{name}.name", f"plugin.{name}.title",
                 f"plugin.{name}.name", f"plugin.{name}.window.title", f"settings.section.{name}"]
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
    lines += [f"Exec=lite-{name}", f"Icon=lite-{name}"]
    # The library glyph wins where Lite draws the icon (dock, launcher, settings);
    # Icon= stays for everything else.
    if lib_icon:
        lines.append(f"X-Lite-Icon={lib_icon}")
    # A ported app with agent tools serves them over MCP (docs/mcp.md).
    lines += [f"Categories={cats}", f"StartupWMClass=lite-{name}"] + (["X-Lite-MCP=--mcp"] if mcp else []) + [""]
    return "\n".join(lines)


def routes(plugin: Path):
    out = []
    for f in rust_files(plugin / "src"):
        for m in re.finditer(r'RouteSpec::(get|post|put|patch|delete)\(\s*"([^"]+)"\s*,\s*"([^"]+)"', f.read_text(encoding="utf-8")):
            out.append((m.group(1).upper(), m.group(2), m.group(3)))
    return out


def handler_calls(plugin: Path, core_mods) -> dict:
    """For each function of the host files, the core functions it calls, directly
    or through other host functions (`store::create_task`, `input::TaskInput::from_json`)."""
    fns, imported = {}, {}
    core = set(core_mods)
    for f in rust_files(plugin / "src"):
        if module_of(plugin / "src", f) in core:
            continue
        text = strip_comments(f.read_text(encoding="utf-8"))
        for m in re.finditer(r"\buse\s+crate::(\w+)::(?:\{([^}]*)\}|(\w+))", text):
            if m.group(1) in core:
                for n in (m.group(2) or m.group(3)).split(","):
                    n = n.strip().split(" as ")[-1].strip()
                    if n and n != "self":
                        imported[n] = m.group(1)
        for m in re.finditer(r"\bfn\s+(\w+)\s*(?:<[^>]*>)?\s*\([^{;]*\{", text):
            fns.setdefault(m.group(1), text[m.end() - 1:block_end(text, m.end() - 1)])
        # Route tables written as a match: `"state" => route(ctx, |..| state_json(..)),`
        arms = list(re.finditer(r'^\s*"(\w+)"\s*=>', text, re.M))
        for k, m in enumerate(arms):
            end = arms[k + 1].start() if k + 1 < len(arms) else text.find("\n}", m.end())
            fns.setdefault(m.group(1), text[m.end():end if end > 0 else m.end() + 400])
    mods = "|".join(map(re.escape, sorted(core))) or "^$"

    def direct(body):
        calls = [f"{a}::{b}" for a, b in re.findall(rf"(?<![\w:])(?:crate::)?({mods})::(\w+(?:::\w+)?)\s*(?:::<[^>]*>)?\(", body)]
        for n, mod in imported.items():
            for m in re.finditer(rf"(?<![\w:.]){re.escape(n)}(::\w+)?\s*\(", body):
                calls.append(f"{mod}::{n}{m.group(1) or ''}")
        return calls

    out = {}
    for name in fns:
        seen, todo, calls = {name}, [name], []
        while todo:
            body = fns[todo.pop()]
            calls += direct(body)
            for callee in re.findall(r"(?<![\w:.])(\w+)\s*\(", body):
                if callee in fns and callee not in seen:
                    seen.add(callee)
                    todo.append(callee)
        if calls:
            out[name] = list(dict.fromkeys(calls))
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


def rust_str(text: str, i: int):
    """The Rust string literal starting at `i` ("..." or r#"..."#), decoded, and
    the index past it; None when there is none."""
    m = re.match(r'r(#*)"', text[i:])
    if m:
        end = text.find('"' + m.group(1), i + m.end())
        return (text[i + m.end():end], end + 1 + len(m.group(1))) if end >= 0 else None
    if i >= len(text) or text[i] != '"':
        return None
    out, i = [], i + 1
    while i < len(text) and text[i] != '"':
        c = text[i]
        if c == "\\" and i + 1 < len(text):
            e = text[i + 1]
            if e == "\n":  # line continuation: the newline and the indentation go
                i += 2
                while i < len(text) and text[i] in " \t\r\n":
                    i += 1
                continue
            u = re.match(r"u\{([0-9a-fA-F]+)\}", text[i + 1:])
            if u:
                out.append(chr(int(u.group(1), 16)))
                i += 1 + u.end()
                continue
            out.append({"n": "\n", "t": "\t", "r": "\r", "0": "\0"}.get(e, e))
            i += 2
            continue
        out.append(c)
        i += 1
    return "".join(out), i + 1


def tool_specs(plugin: Path):
    """The plugin's agent tools: name, aliases, step label and doc fragment, read
    from each `impl Tool for X { ... }` block."""
    specs = {}
    for f in rust_files(plugin / "src"):
        text = without_tests(f.read_text(encoding="utf-8"))
        for m in re.finditer(r"impl\s+(?:[\w:]+::)?Tool\s+for\s+\w+\s*\{", text):
            body = text[m.end() - 1:block_end(text, m.end() - 1)]
            n = re.search(r'fn name\(&self\)\s*->\s*&(?:\'static\s+)?str\s*\{\s*"([^"]+)"', body)
            if not n:
                continue
            spec = {"name": n.group(1), "aliases": [], "step": "", "doc": "", "file": str(f.relative_to(plugin))}
            a = re.search(r"fn aliases\(&self\)[^{]*\{\s*&\[(.*?)\]", body, re.S)
            if a:
                spec["aliases"] = re.findall(r'"([^"]+)"', a.group(1))
            st = re.search(r'fn step_label\(&self\)[^{]*\{\s*"([^"]*)"', body)
            if st:
                spec["step"] = st.group(1)
            d = re.search(r"fn doc_fragment\(&self\)[^{]*\{", body)
            if d:
                q = re.search(r'r#*"|"', body[d.end():])
                lit = rust_str(body, d.end() + q.start()) if q else None
                if lit:
                    spec["doc"] = lit[0].strip()
            specs.setdefault(spec["name"], spec)
    return [specs[k] for k in sorted(specs)]


def plain_doc(doc: str) -> str:
    """A doc fragment on one line, without its leading dash; LiteAura's dashes
    between clauses become colons and semicolons."""
    d = re.sub(r"^-\s*", "", " ".join(doc.split()))
    d = re.sub(r"^(`[^`]+`)\s+\u2014\s+", r"\1: ", d)
    return d.replace(" \u2014 ", "; ")


def doc_summary(name: str, doc: str) -> str:
    """The first sentence of a doc fragment, without the leading dash and tool name."""
    d = re.sub(r"^-?\s*`[^`]+`\s*(?:—|-|:)\s*", "", doc.strip())
    d = re.split(r"(?<=[.!?])\s|\s(?:params|Params):", d, maxsplit=1)[0].strip()
    return d or name.replace("_", " ")


def skill_text(plugin: Path, manifest: dict) -> str:
    """The plugin's skill markdown (every file of its skills folder)."""
    folder = plugin / manifest.get("skills_dir", "skills")
    files = sorted(folder.glob("*.md")) if folder.is_dir() else []
    return "\n\n".join(f.read_text(encoding="utf-8").strip() for f in files)


def skill_intro(skill: str) -> str:
    """The skill's first paragraph after its title, as plain text: the starting
    point of the server's instructions."""
    paras = [p.strip() for p in re.split(r"\n\s*\n", skill) if p.strip()]
    for p in paras:
        if p.startswith("#"):
            continue
        return re.sub(r"\*\*|`", "", " ".join(p.split()))
    return ""


def rust_lit(s: str) -> str:
    return json.dumps(s, ensure_ascii=False)


def mcp_skeleton(name: str, title: str, specs) -> str:
    """src/mcp.rs for a new port: every LiteAura tool listed, none ported yet."""
    items = []
    for t in specs:
        lines = []
        doc = plain_doc(t["doc"])
        for chunk in re.findall(r".{1,96}(?:\s|$)", doc) if doc else []:
            lines.append(f"        // {chunk.rstrip()}")
        if lines:
            lines.insert(0, "        // LiteAura's doc fragment:")
        lines.append(f'        Tool::new({rust_lit(t["name"])}, not_ported)')
        lines.append(f'            .description({rust_lit(doc_summary(t["name"], t["doc"]))})')
        if t["aliases"]:
            lines.append("            .aliases(&[" + ", ".join(rust_lit(x) for x in t["aliases"]) + "])")
        lines.append('            .schema(json!({ "type": "object", "properties": {} })),')
        items.append("\n".join(lines))
    body = "\n".join(items)
    return f'''//! `lite-{name} --mcp`: {title}'s tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md).
//!
//! Set up by scripts/port-plugin.py from LiteAura's agent tools; never
//! overwritten. Port each tool: the same name, parameters and result JSON, on
//! the core and the files the window uses; a real JSON Schema; read_only(),
//! destructive() (deletes, LiteAura's approval-gated tools) or idempotent();
//! refresh() after a change. PORTING.md ticks each tool off.

use lite_mcp::{{ServerInfo, Tool, ToolError}};
use serde_json::{{json, Value}};

const APP: &str = "lite-{name}";
const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {{
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title({rust_lit(title)});
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {{
        Ok(()) => 0,
        Err(e) => {{
            eprintln!("{{APP}}: mcp: {{e}}");
            1
        }}
    }}
}}

/// After a change: the window and its widgets read their data again.
#[allow(dead_code)]
fn refresh() {{
    lite_core::bus::send(APP, "refresh");
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}}

pub fn tools() -> Vec<Tool> {{
    vec![
{body}
    ]
}}

fn not_ported(_: &Value) -> Result<Value, ToolError> {{
    Err(ToolError::new("not ported yet"))
}}
'''


def mcp_test_skeleton(name: str, specs) -> str:
    names = ", ".join(rust_lit(t["name"]) for t in specs)
    return f'''//! `lite-{name} --mcp` through its real stdio server, in a private home.
//! Set up by scripts/port-plugin.py: add a test per tool as it is ported.

use lite_mcp::testing::{{Sandbox, TIMEOUT}};

const BIN: &str = env!("CARGO_BIN_EXE_lite-{name}");

#[test]
fn lists_liteauras_tools() {{
    let sb = Sandbox::new("{name}");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-{name}");
    let tools = c.list_tools(TIMEOUT).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, [{names}]);
}}
'''


def mcp_checklist(app: Path, name: str, specs) -> list:
    """PORTING.md's MCP section: one box per LiteAura tool, ticked when src/mcp.rs
    names it and not on the skeleton's `not_ported` handler; plus the wiring."""
    mcp_rs = app / "src" / "mcp.rs"
    code = mcp_rs.read_text(encoding="utf-8") if mcp_rs.exists() else ""
    main_rs = app / "src" / "main.rs"
    main = main_rs.read_text(encoding="utf-8") if main_rs.exists() else ""
    cargo = (app / "Cargo.toml").read_text(encoding="utf-8") if (app / "Cargo.toml").exists() else ""
    desktop = app / "data" / f"lite-{name}.desktop"

    def ported(tool: str) -> bool:
        # Registered (through Tool::new or a helper of the app) and not on the
        # skeleton's placeholder handler.
        name = re.escape(tool)
        return bool(re.search(rf'"{name}"', code)) and not re.search(rf'"{name}"\s*,\s*not_ported\b', code)

    box = lambda ok: "[x]" if ok else "[ ]"
    md = ["", "## MCP server", "",
          f"`lite-{name} --mcp` serves the plugin's agent tools over MCP ([docs/mcp.md](../../docs/mcp.md)).",
          "LiteAura's skill text is in `mcp/skill.md` (refreshed on every run); `mcp/instructions.md`",
          "is the server's own short version, written by hand from it.", "",
          f"- {box('mod mcp' in main and 'lite_mcp::FLAG' in main)} `--mcp` hook first thing in `main()` (before any Wayland, theme or i18n work)",
          f"- {box('lite-mcp' in cargo)} `lite-mcp` in Cargo.toml",
          f"- {box(desktop.exists() and 'X-Lite-MCP=' in desktop.read_text(encoding='utf-8'))} `X-Lite-MCP=--mcp` in the desktop entry",
          f"- {box((app / 'tests' / 'mcp.rs').exists())} `tests/mcp.rs`: each tool through the real server", ""]
    if specs:
        md += ["### Tools", "", "Ticked when `src/mcp.rs` registers the tool with a real handler.", ""]
        for t in specs:
            al = f" (aliases: {', '.join(f'`{x}`' for x in t['aliases'])})" if t["aliases"] else ""
            md.append(f"- {box(ported(t['name']))} `{t['name']}`{al}")
            if t["doc"]:
                md.append("  " + plain_doc(t["doc"]))
    return md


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
    files, modules, core_mods, host_mods, stubs, partial = classify(src, HOST_CRATES | bound)
    (core / "src").mkdir(parents=True, exist_ok=True)
    kept, copied = [], []
    used = set()
    gone = set(host_mods) - set(stubs)
    host_crates = HOST_CRATES | bound

    def needs_host(body: str) -> bool:
        return bool(crate_refs(body) & gone) or uses_host(body, host_crates) \
            or any(not host_item_refs(body, h) <= stubs[h] for h in stubs)

    dropped_tests = []
    for h, names in sorted(stubs.items()):
        rel = modules[h][0].relative_to(src)
        dst = core / "src" / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_text(stub_module(files[modules[h][0]], names, h), encoding="utf-8")
        state["core"][str(rel)] = file_hash(dst)
    for m in core_mods:
        for f in modules[m]:
            rel = f.relative_to(src)
            dst = core / "src" / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            gone_fns = partial.get(m, [])
            text, dropped = drop_tests(files[f], lambda body, g=gone_fns: needs_host(body)
                                       or any(re.search(rf"(?<![\w.]){n}\s*\(", body) for n in g))
            dropped_tests += [f"{m}::{t}" for t in dropped]
            used |= external_crates(text)
            text = copy_includes(text, f, dst, core, plugin)
            if dst.exists() and not a.force_core and state["core"].get(str(rel)) not in (None, file_hash(dst)):
                if dst.read_text(encoding="utf-8") != text:
                    kept.append(str(rel))
                    continue
            dst.write_text(text, encoding="utf-8")
            state["core"][str(rel)] = file_hash(dst)
            copied.append(str(rel))
    # Files an earlier run put in the core that are no longer part of it go, unless edited by hand.
    now = {str(f.relative_to(src)) for m in core_mods for f in modules[m]}
    now |= {str(modules[h][0].relative_to(src)) for h in stubs}
    for rel, h in list(state["core"].items()):
        dst = core / "src" / rel
        if rel in now or "/" in rel and rel.split("/")[0] in ("assets", "migrations"):
            continue
        if not dst.exists():
            del state["core"][rel]
        elif file_hash(dst) == h and rel.endswith(".rs"):
            dst.unlink()
            del state["core"][rel]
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
    all_core = "".join(files[f] for m in core_mods for f in modules[m])
    for table in (core_deps, core_dev):
        if "tokio" in table:
            table["tokio"] = with_tokio_test(table["tokio"], all_core)
    compat = None
    if "lite_compat" in used:
        core_text = "".join(files[f] for m in core_mods for f in modules[m]) \
            + "".join(stub_module(files[modules[h][0]], n, h) for h, n in stubs.items())
        feats = (["office"] if OFFICE.search(core_text) else []) + (["http"] if "reqwest" in used else []) \
            + (["db"] if DB.search(core_text) else [])
        compat = 'lite-compat = { path = "../../../compat", version = "0.1.0"' + (
            f", features = [{', '.join(json.dumps(x) for x in feats)}]" if feats else "") + " }"
    version = manifest.get("version", "0.1.0")
    doc = manifest.get("description", "")
    lib = [f"//! The core of {name}: the plugin's logic without the LiteAura host, used by",
           f"//! the lite-{name} app. Detached from LiteAura's plugins/{name} by",
           "//! scripts/port-plugin.py; this copy is now Lite's own.", ""]
    lib += [f"pub mod {m};" for m in sorted(core_mods + list(stubs))]
    # The plugin's SQL migrations, for lite_compat::Db::migrate.
    migrations = sorted((plugin / "migrations").glob("*.sql")) if compat and '"db"' in compat else []
    if migrations:
        (core / "migrations").mkdir(exist_ok=True)
        for f in migrations:
            shutil.copyfile(f, core / "migrations" / f.name)
        lib += ["", "/// The plugin's database migrations, in order: `db.migrate(MIGRATIONS)`.",
                "pub const MIGRATIONS: &[(&str, &str)] = &["]
        lib += [f'    ("{f.stem}", include_str!("../migrations/{f.name}")),' for f in migrations]
        lib += ["];"]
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
        # LiteAura's messages win; keys added in Lite (not in LiteAura) are kept.
        out = i18n / f.name
        theirs = json.loads(f.read_text(encoding="utf-8"))
        mine = json.loads(out.read_text(encoding="utf-8")) if out.exists() else {}
        extra = {k: v for k, v in mine.items() if k not in theirs}
        if extra:
            out.write_text(json.dumps({**theirs, **extra}, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        else:
            shutil.copyfile(f, out)

    # 3. The app: desktop entry and icon always, code only the first time.
    data = app / "data"
    data.mkdir(parents=True, exist_ok=True)
    widgets = widget_manifest(plugin, name, catalogs)
    if widgets:
        (data / "widgets.json").write_text(json.dumps(widgets, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    # With the keys added in Lite: a name LiteAura has only outside the plugin.
    app_catalogs = {f.stem: json.loads(f.read_text(encoding="utf-8")) for f in sorted(i18n.glob("*.json"))}
    specs = tool_specs(plugin)
    has_tools = bool(specs or tools(plugin))
    (data / f"lite-{name}.desktop").write_text(desktop_entry(name, manifest, app_catalogs, library_icon(a.lite, name), has_tools), encoding="utf-8")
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
            f'lite-{name}-core = {{ path = "core", version = "{version}" }}',
        ] + (['lite-mcp = { path = "../../mcp", version = "0.1.0" }', 'serde_json = "1"'] if has_tools else []) + (['lite-compat = { path = "../../compat", version = "0.1.0", features = ["db"] }'] if migrations else []) + [
            "",
        ]), encoding="utf-8")
    if not (app / "src" / "main.rs").exists():
        (app / "src").mkdir(parents=True, exist_ok=True)
        title_key = next((k for k in [f"plugin.{name}.meta.name", f"plugin.{name}.widget.{name}.name"]
                          if k in catalogs.get("en", {})), None)
        title = f'i18n::t("{title_key}").to_string()' if title_key else f'"{name.title()}".to_string()'
        db_use = f"use lite_compat::Db;\nuse lite_{crate}_core::MIGRATIONS;\n" if migrations else ""
        db_field = "    db: Db,\n" if migrations else ""
        db_open = (f'''    let path = lite_core::paths::data_dir("{name}").join("{name}.db");
    let db = Db::open_file(&path).unwrap_or_else(|e| {{
        eprintln!("lite-{name}: {{}}: {{e}}", path.display());
        std::process::exit(1);
    }});
    if let Err(e) = db.migrate(MIGRATIONS) {{
        eprintln!("lite-{name}: migrations: {{e}}");
    }}
''' if migrations else "")
        mcp_mod = "mod mcp;\n\n" if has_tools else ""
        mcp_hook = f'''    // `lite-{name} --mcp`: the MCP server on stdin/stdout, no window.
    if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {{
        std::process::exit(mcp::run());
    }}
''' if has_tools else ""
        (app / "src" / "main.rs").write_text(f'''//! lite-{name}: {doc}
//!
//! Set up by scripts/port-plugin.py; the interface is written with lite-ui.

{mcp_mod}{db_use}use lite_ui::app::{{self, App, Cx, Id, WindowSpec}};
use lite_ui::{{i18n, Canvas}};

/// The one user of a Lite desktop, where LiteAura's code takes a user id.
#[allow(dead_code)]
const USER: &str = "local";

struct Main {{
{db_field}}}

impl App for Main {{
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {{
        cv.fill(lite_ui::theme::current().color("palette.panel"));
    }}
}}

fn main() {{
{mcp_hook}    lite_core::theme::init();
    i18n::load("lite-{name}", include_str!("../i18n/en.json"));
{db_open}    app::run("lite-{name}", |cx: &mut Cx<Main>| {{
        cx.open_window(WindowSpec {{ app_id: "lite-{name}", title: {title}, size: (420, 560), min_size: (300, 360) }});
        Main {{ {"db" if migrations else ""} }}
    }});
}}
''', encoding="utf-8")
    # The MCP server's starting point: LiteAura's skill and tools. Hand-written
    # files (instructions.md, src/mcp.rs, tests/mcp.rs) are made once, never overwritten.
    if has_tools:
        skill = skill_text(plugin, manifest)
        (app / "mcp").mkdir(exist_ok=True)
        if skill:
            (app / "mcp" / "skill.md").write_text(skill + "\n", encoding="utf-8")
        if not (app / "mcp" / "instructions.md").exists():
            intro = skill_intro(skill) or f"{name.replace('_', ' ').title()}: {doc}"
            (app / "mcp" / "instructions.md").write_text(intro + "\n", encoding="utf-8")
        app_title = first_key(catalogs.get("en", {}), [f"plugin.{name}.meta.name", f"plugin.{name}.widget.{name}.name"]) \
            or name.replace("_", " ").title()
        if not (app / "src" / "mcp.rs").exists():
            (app / "src").mkdir(parents=True, exist_ok=True)
            (app / "src" / "mcp.rs").write_text(mcp_skeleton(name, app_title, specs), encoding="utf-8")
        if not (app / "tests" / "mcp.rs").exists():
            (app / "tests").mkdir(parents=True, exist_ok=True)
            (app / "tests" / "mcp.rs").write_text(mcp_test_skeleton(name, specs), encoding="utf-8")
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
          "Dependencies: " + (", ".join(f"`{d}`" for d in sorted(core_deps)) or "none") + ".", ""]
    if migrations:
        md += ["Database: SQLite through `lite_compat::Db`; open it with `Db::open_file` and run",
               "`db.migrate(MIGRATIONS)` (" + ", ".join(f"`{f.name}`" for f in migrations) + ").", ""]
    if stubs:
        md += ["Stand-ins (empty functions in place of host modules the core calls): "
               + "; ".join(f"`{h}` ({', '.join(sorted(n))})" for h, n in sorted(stubs.items())) + ".", ""]
    if partial:
        md += ["Copied in part (these functions use the host and stay in LiteAura): "
               + "; ".join(f"`{m}` without {', '.join(f'`{n}`' for n in d)}" for m, d in sorted(partial.items())) + ".", ""]
    if dropped_tests:
        md += ["Tests left behind (they need the host): " + ", ".join(f"`{t}`" for t in dropped_tests) + ".", ""]
    md += ["## Left in LiteAura (host code)", "",
          "These modules use the LiteAura host (HTTP routes, database, agent) and were not copied;",
          "what they do has to be done in the app, on local files instead of the server.", ""]
    md += [f"- `{m}`: " + ", ".join(f"`{f.relative_to(src)}`" for f in modules[m]) for m in host_mods]
    r = routes(plugin)
    if r:
        calls = handler_calls(plugin, core_mods)
        md += ["", "### Routes the old interface called", "",
               "The app calls the core functions directly, as the handler did.", "",
               "| Method | Path | Handler | Core calls |", "|---|---|---|---|"]
        md += [f"| {m} | `{p}` | `{h}` | " + ", ".join(f"`{c}`" for c in calls.get(h, [])) + " |" for m, p, h in r]
    t = tables(plugin)
    if t:
        where = (f"Kept in SQLite at `~/.local/share/lite/{name}/{name}.db` (the migrations above)." if migrations
                 else "Lite keeps data in files under `~/.local/share/lite/`.")
        md += ["", "### Database tables", "", where, ""]
        md += [f"- `{n}` ({f})" for n, f in t]
    tl = [t["name"] for t in specs] or tools(plugin)
    md += mcp_checklist(app, name, specs) if has_tools else ["", "## MCP server", "", "None: the plugin has no agent tools."]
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
    done = sum(1 for line in md if re.match(r"- \[x\] `", line) and any(line.startswith(f"- [x] `{x}`") for x in tl))
    print(f"  {len(copied)} core files copied, {len(catalogs)} catalogs, {len(r)} routes, {len(t)} tables, "
          f"{len(tl)} agent tools ({done} served over MCP)")
    if pinned:
        print(f"  {len(pinned)} new dependencies set to LiteAura's versions")
    if vendored:
        print(f"  LiteAura crates copied: {', '.join(dict.fromkeys(m.split('/')[1] for m in vendored))}")
    if stubs:
        print(f"  stand-ins for host modules: {', '.join(sorted(stubs))}")
    if partial:
        print("  copied in part: " + "; ".join(f"{m} (without {', '.join(d)})" for m, d in sorted(partial.items())))
    if dropped_tests:
        print(f"  {len(dropped_tests)} tests left behind (they need the host)")
    for k in kept:
        where = k if k.startswith("crates/") else f"core/src/{k}"
        print(f"  kept {where}: edited in Lite (--force-core overwrites core files)")
    if a.test:
        rc = subprocess.call(["cargo", "test", "-q", "-p", f"lite-{name}-core"], cwd=a.lite)
        sys.exit(rc)


if __name__ == "__main__":
    main()
