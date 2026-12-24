#!/usr/bin/env python3
"""Opens and saves files other programs made, and says what is missing afterwards.

    scripts/office-corpus.py APP FILE_OR_DIR... [-o OUT] [-j N] [-t SECONDS] [-m MEMORY] [--resume]

APP is word, calc or impress. Each file goes through the app's ignored `corpus` test
in a process of its own with a memory limit (systemd-run): opened, saved as it is, saved
after a small edit, both read again. The saved copies are then compared with the
original here, on the XML, without the app's own reader: text, tables, pictures, notes,
comments, tracked changes, styles... What went missing without the app naming it before
the save is a silent loss. The files are data: run this with python3 -I.
"""

import argparse
import collections
import concurrent.futures
import hashlib
import json
import os
import re
import subprocess
import sys
import zipfile
from pathlib import Path
from xml.etree import ElementTree as ET

LITE = Path(__file__).resolve().parent.parent
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", Path.home() / ".cache/lite-main-target"))
MAX_PART = 64 << 20


def local(tag):
    return tag.rsplit("}", 1)[-1] if isinstance(tag, str) else ""


def attr(e, name):
    for k, v in e.attrib.items():
        if local(k) == name:
            return v
    return None


def parts(path):
    """Name -> bytes, bounded."""
    out, left = {}, 4 * MAX_PART
    with zipfile.ZipFile(path) as z:
        for i in z.infolist():
            if i.file_size > MAX_PART or left < i.file_size:
                raise ValueError("too large")
            left -= i.file_size
            with z.open(i) as e:
                e._expected_crc = None  # a wrong checksum does not keep the app from reading it
                out[i.filename] = e.read()
    return out


def xml(data):
    if b"<!ENTITY" in data:
        raise ValueError("entities")
    data = re.sub(rb"<!DOCTYPE[^>\[]*>", b"", data, count=1)
    if b"<!DOCTYPE" in data[:2000]:
        raise ValueError("doctype")
    try:
        return ET.fromstring(data)
    except ET.ParseError:
        # Damaged in the original: it has to stay byte for byte.
        return ET.Element("damaged", {"bytes": hashlib.sha256(data).hexdigest()})


def walk(e, skip=()):
    """The elements in order, without those named in `skip` and mc:Fallback."""
    stack = [e]
    while stack:
        n = stack.pop()
        t = local(n.tag)
        if t in skip or t == "Fallback":
            continue
        yield n, t
        stack.extend(reversed(list(n)))


def squeeze(s):
    return re.sub(r"\s+", "", s)


# What is counted, and the names of `Lost` that tell the user about it.
TELLS = {
    "text": {"Text"}, "headers": {"Headers"}, "notes text": {"Notes"}, "comments text": {"Comments"},
    "tables": {"Text", "Formatting"}, "pictures": {"Pictures"}, "drawings": {"Drawings", "Pictures"}, "charts": {"Charts"},
    "insertions": {"Changes"}, "deletions": {"Changes"}, "notes": {"Notes"}, "comments": {"Comments"},
    "lists": {"Formatting"}, "fields": {"Fields"}, "links": {"Fields"}, "bookmarks": {"Fields"}, "math": {"Formulas"},
    "macros": {"Macros"}, "tab stops": {"Formatting"}, "styles": {"Formatting"}, "sections": {"Formatting"},
    "columns": {"Formatting"}, "breaks": {"Formatting"}, "borders": {"Formatting"}, "shading": {"Formatting"},
    "bold": {"Formatting"}, "italic": {"Formatting"}, "underline": {"Formatting"}, "colors": {"Formatting"}, "sizes": {"Formatting"}, "fonts": {"Formatting"},
    "align": {"Formatting"}, "indents": {"Formatting"},
    "merged cells": {"Formatting", "Text"},
}


def docx(p):
    c = collections.Counter()
    t = collections.defaultdict(str)
    for name, data in p.items():
        base = name.rsplit("/", 1)[-1]
        if name.endswith("vbaProject.bin"):
            c["macros"] += 1
        if re.search(r"/charts/chart\d*\.xml$", name) or "/embeddings/" in name:
            c["charts"] += 1
        if not name.startswith("word/") or not name.endswith(".xml") or "/" in name[5:]:
            continue
        kind = re.match(r"(document|header|footer|footnotes|endnotes|comments)\d*\.xml$", base)
        if not kind:
            continue
        kind = kind[1]
        where = {"document": "text", "header": "headers", "footer": "headers", "footnotes": "notes text", "endnotes": "notes text", "comments": "comments text"}[kind]
        for e, n in walk(xml(data)):
            if n == "t":
                t[where] += e.text or ""
            if kind != "document":
                continue
            v = attr(e, "val")
            off = v in ("0", "false", "none", "nil")
            if n == "tbl": c["tables"] += 1
            elif n in ("blip", "imagedata"): c["pictures"] += 1
            elif n in ("wsp", "shape", "rect", "oval", "line", "roundrect", "textbox", "wgp", "group"): c["drawings"] += 1
            elif n == "ins" and list(e): c["insertions"] += 1
            elif n == "del" and list(e): c["deletions"] += 1
            elif n in ("footnoteReference", "endnoteReference"): c["notes"] += 1
            elif n == "commentReference": c["comments"] += 1
            elif n == "numPr": c["lists"] += 1
            elif n in ("fldSimple",): c["fields"] += 1
            elif n == "fldChar" and attr(e, "fldCharType") == "begin": c["fields"] += 1
            elif n == "hyperlink": c["links"] += 1
            elif n == "bookmarkStart" and attr(e, "name") != "_GoBack": c["bookmarks"] += 1
            elif n == "oMath": c["math"] += 1
            elif n == "sectPr": c["sections"] += 1
            elif n == "cols" and int(attr(e, "num") or 1) > 1: c["columns"] += 1
            elif n == "tab" and v and v != "clear": c["tab stops"] += 1
            elif n == "pStyle": c["styles"] += 1
            elif n == "pBdr": c["borders"] += 1
            elif n in ("gridSpan", "vMerge"): c["merged cells"] += 1
            elif n == "br" and attr(e, "type") in ("page", "column"): c["breaks"] += 1
            elif n == "p":
                # Alignment counts for paragraphs with text.
                pr = next((x for x in e if local(x.tag) == "pPr"), None)
                if any(k == "t" and x.text for x, k in walk(e, ("txbxContent",))):
                    for x in pr if pr is not None else ():
                        k = local(x.tag)
                        if k == "jc" and attr(x, "val") not in ("left", "start"): c["align"] += 1
                        if k == "ind" and any((v or "0") != "0" for v in x.attrib.values()): c["indents"] += 1
            elif n == "r":
                # Runs merge and split: the letters under a property count.
                size = sum(len((x.text or "").strip()) for x in e if local(x.tag) in ("t", "delText"))
                pr = next((x for x in e if local(x.tag) == "rPr"), None)
                for x in pr if pr is not None and size else ():
                    k, v = local(x.tag), attr(x, "val")
                    if v in ("0", "false", "none", "nil", "auto"):
                        continue
                    name = {"b": "bold", "i": "italic", "u": "underline", "color": "colors", "sz": "sizes", "shd": "shading", "rStyle": "styles"}.get(k)
                    if k == "rFonts" and attr(x, "ascii"): name = "fonts"
                    if name: c[name] += size
    return c, {k: squeeze(v) for k, v in t.items()}


def odt(p):
    c = collections.Counter()
    t = collections.defaultdict(str)
    names = {}
    for part in ("styles.xml", "content.xml"):
        for e, n in walk(xml(p.get(part, b"<x/>"))):
            if n in ("style", "default-style"):
                names[(part, attr(e, "name"))] = e
                names.setdefault(attr(e, "name"), (part, e))
    for name in p:
        if name.startswith("Basic/") and name.endswith(".xml") and "script-l" not in name:
            c["macros"] += 1
    root = xml(p["content.xml"])
    body = next((e for e, n in walk(root) if n == "text" and "office" in e.tag), root)
    auto = {attr(e, "name"): e for e, n in walk(root) if n == "style"}

    def named(s):
        """The named style behind an automatic one."""
        seen = 0
        while s in auto and seen < 9:
            s, seen = attr(auto[s], "parent-style-name"), seen + 1
        return s

    def props(s):
        e = auto.get(s)
        return [x for x, _ in walk(e)] if e is not None else []

    def texts(e, where):
        """The text, tracked deletions, notes and comments apart."""
        n = local(e.tag)
        if n in ("tracked-changes", "script", "event-listeners", "tag"):
            return
        if n == "note":
            where = "notes text"
        elif n == "annotation":
            where = "comments text"
        if e.text and n not in ("text", "table", "table-row", "list", "list-item", "section", "frame"):
            t[where] += e.text
        for x in e:
            texts(x, where)
            if x.tail and n not in ("text", "table", "table-row", "list", "list-item", "section", "frame"):
                t[where] += x.tail

    sys.setrecursionlimit(20000)
    texts(body, "text")
    if "styles.xml" in p:
        for e, n in walk(xml(p["styles.xml"])):
            if n.startswith(("header", "footer")) and "style" in e.tag and not n.endswith("properties") and not n.endswith("style"):
                texts(e, "headers")
    for e, n in walk(body):
        if n == "table": c["tables"] += 1
        elif n == "image": c["pictures"] += 1
        elif n in ("custom-shape", "line", "path", "polygon", "polyline", "ellipse", "circle", "rect", "connector", "text-box", "control"): c["drawings"] += 1
        elif n in ("object", "object-ole"): c["charts"] += 1
        elif n == "changed-region": c["insertions" if any(k == "insertion" for _, k in walk(e)) else "deletions"] += 1
        elif n == "note": c["notes"] += 1
        elif n == "annotation": c["comments"] += 1
        elif n == "list-item": c["lists"] += 1
        elif n == "a": c["links"] += 1
        elif n in ("bookmark", "bookmark-start"): c["bookmarks"] += 1
        elif n in ("date", "time", "user-field-get", "variable-set", "variable-get", "sequence", "bookmark-ref", "reference-ref", "table-of-content", "alphabetical-index", "bibliography", "page-number", "page-count", "author-name", "file-name", "title", "subject", "expression", "database-display", "conditional-text", "hidden-text", "placeholder", "sender-lastname", "chapter"): c["fields"] += 1
        elif n == "section": c["sections"] += 1
        elif n == "covered-table-cell": c["merged cells"] += 1
        if n in ("p", "h", "span"):
            s = attr(e, "style-name")
            if s:
                name = named(s)
                if name and name not in ("Standard", "Text_20_body", "Default_20_Paragraph_20_Font"):
                    c["styles"] += 1
                for x in props(s):
                    if local(x.tag) == "tab-stop": c["tab stops"] += 1
                    if attr(x, "font-weight") == "bold": c["bold"] += 1
                    if attr(x, "font-style") == "italic": c["italic"] += 1
                    if attr(x, "text-underline-style") not in (None, "none"): c["underline"] += 1
                    if attr(x, "color"): c["colors"] += 1
                    if attr(x, "font-size"): c["sizes"] += 1
                    if attr(x, "font-family") or attr(x, "font-name"): c["fonts"] += 1
                    if attr(x, "text-align") not in (None, "start", "left"): c["align"] += 1
                    if attr(x, "break-before") == "page": c["breaks"] += 1
                    if (attr(x, "border") or attr(x, "border-top") or attr(x, "border-bottom") or "none") != "none": c["borders"] += 1
                    if attr(x, "background-color") not in (None, "transparent"): c["shading"] += 1
                    if local(x.tag) == "columns" and int(attr(x, "column-count") or 1) > 1: c["columns"] += 1
    return c, {k: squeeze(v) for k, v in t.items()}


def census(p):
    """Every element with its attributes' names, by part kind: nothing may go missing."""
    c = collections.Counter()
    for name, data in p.items():
        if name.endswith("/") or not data.strip():
            continue
        if not name.endswith((".xml", ".rels")):
            c["part " + name.rsplit(".", 1)[-1]] += 1
            continue
        part = re.sub(r"\d+", "", name.rsplit("/", 1)[-1])
        for e, n in walk(xml(data)):
            c[part, n] += 1
            for k in e.attrib:
                c[part, n + "@" + local(k)] += 1
    return {(k if isinstance(k, str) else " ".join(k)): v for k, v in c.items()}


READERS = {".docx": docx, ".odt": odt}


def missing(old, new, edited):
    """What `new` has less of than `old`."""
    (oc, ot), (nc, nt) = old, new
    out = {}
    for k, v in ot.items():
        have = nt.get(k, "")
        if edited:
            have = have.replace("Litecorpus", "", 1)
        if v and v != have:
            a, b = collections.Counter(v), collections.Counter(have)
            gone = sum((a - b).values())
            if gone:
                out[k] = gone
    for k, v in oc.items():
        if nc.get(k, 0) < v:
            out[k] = v - nc.get(k, 0)
    return out


def one(exe, app, f, out, secs, mem):
    d = out / re.sub(r"[^\w.-]", "_", f.parent.name + "_" + f.name)
    d.mkdir(parents=True, exist_ok=True)
    res = d / "result.json"
    res.unlink(missing_ok=True)
    env = {**os.environ, "LITE_CORPUS_FILE": str(f), "LITE_CORPUS_OUT": str(d), "HOME": str(out / "home"), "LITE_AUDIO": "null", "RUST_BACKTRACE": "1", "RUST_MIN_STACK": "67108864"}
    r = {"file": f.parent.name + "/" + f.name}
    cmd = ["systemd-run", "--user", "--scope", "-q", "-p", f"MemoryMax={mem}", "-p", "MemorySwapMax=0", "timeout", str(secs), exe, "--ignored", "--exact", "doc::tests::corpus", "--nocapture"]
    p = subprocess.run(cmd, env=env, capture_output=True, text=True, errors="replace")
    if not res.exists():
        why = {124: "timeout", 137: "killed (memory)"}.get(p.returncode)
        log = p.stdout + p.stderr
        m = re.search(r"panicked at ([^\n]*)\n([^\n]*)", log)
        r["crash"] = why or (f"{m[1]} {m[2]}" if m else log[-300:])
        (d / "log").write_text(log)
        return r
    r.update(json.loads(res.read_text()))
    r["notes"] = [l for l in (p.stdout + p.stderr).splitlines() if l.startswith("splice:")]
    if "refused" in r or "damaged" in r:
        return r
    if "edits" in r:
        try:
            was = census(parts(f))
            for how, e in r["edits"].items():
                n = d / f"e-{how}{f.suffix}"
                if n.exists():
                    now = census(parts(n))
                    e["gone"] = {k: v - now.get(k, 0) for k, v in was.items() if now.get(k, 0) < v}
                    if not e["gone"]:
                        n.unlink()  # a corpus has thousands of these copies
        except Exception as x:
            r["check"] = f"{type(x).__name__}: {x}"
        return r
    try:
        copy = next(d.glob("same.*"), None)
        if copy is None:
            return r  # only converted
        kind = copy.suffix
        read = READERS[kind]
        old = read(parts(f))
        for how in ("same", "edit"):
            m = missing(old, read(parts(d / f"{how}{kind}")), how == "edit")
            r[how + " missing"] = m
            r[how + " silent"] = {k: v for k, v in m.items() if not TELLS[k] & set(r["lost"])}
        r["gained"] = [k for k in r["lost"]]
    except Exception as e:  # a broken file the app could open
        r["check"] = f"{type(e).__name__}: {e}"
    return r


def kept(resume, exe, app, f, out, secs, mem):
    """What `one` says, written down for each file, so that a run stopped half way goes on
    with --resume."""
    d = out / re.sub(r"[^\w.-]", "_", f.parent.name + "_" + f.name)
    done = d / "report.json"
    if resume and done.exists():
        return json.loads(done.read_text())
    done.unlink(missing_ok=True)
    r = one(exe, app, f, out, secs, mem)
    part = d / "report.part"
    part.write_text(json.dumps(r))
    part.replace(done)
    return r


# What an edit takes away by its nature.
TAKES = {
    "word": re.compile(r"xml r$|xml r(Pr|Fonts|Style)|xml (t|b|i|sz|szCs|lang|color|bCs|iCs|proofErr|lastRenderedPageBreak|u|noProof)\\b"),
    "delete": re.compile("document.xml"),
    "join": re.compile("document.xml (p|pPr|pStyle|jc|spacing|ind|rPr|keepNext|keepLines|rFonts|sz|szCs|b|bCs|lang|tabs|tab|numPr|ilvl|numId|i|iCs|color|contextualSpacing|widowControl|outlineLvl|autoSpaceDE|autoSpaceDN|adjustRightInd|pBdr|bottom|top|left|right|shd|suppressAutoHyphens|u|rStyle|highlight|caps|vertAlign|snapToGrid|kern|textAlignment|pageBreakBefore|bidi|cs|rtl|overflowPunct|suppressLineNumbers|kinsoku|wordWrap)\\b"),
    "style": re.compile("document.xml (pStyle|outlineLvl)"),
}


# What a workbook keeps for speed only, or for the sheet that was shown.
HINTS = re.compile(r"xml row@spans|workbookView@(firstSheet|activeTab)|sheetView@tabSelected|col@bestFit|xml c@t$|xml v$|xml f$|\\[Content_Types\\].xml Override|workbook.xml.rels Relationship|part xml|calcChain|style:style style:name")


def edits(rs):
    """The report of a run with LITE_CORPUS_EDITS."""
    names = list(dict.fromkeys(n for r in rs for n in r.get("edits", {})))
    print(f"{len(rs)} files, {sum('edits' in r for r in rs)} edited, {sum('refused' in r for r in rs)} refused, {sum('crash' in r for r in rs)} crashed")
    for r in rs:
        if "crash" in r:
            print("  CRASH", r["file"], r["crash"][:200])
        if "check" in r:
            print("  CHECK", r["file"], r["check"][:200])
    why = collections.Counter(re.sub(r"\d+", "#", l.split(", more")[0]) for r in rs for l in r.get("notes", []))
    for l, n in why.most_common(12):
        print(f"  {n:4} {l[:150]}", [r["file"] for r in rs if any(re.sub(r"\d+", "#", k.split(", more")[0]) == l for k in r.get("notes", []))][:4])
    print(f"{'edit':<9} files  anew broken  text  runs paras  lossy")
    for n in names:
        es = [(r["file"], r["edits"][n]) for r in rs if n in r.get("edits", {})]
        bad = lambda k: [f for f, e in es if k in e and not e[k]]
        gone = {}
        for f, e in es:
            g = {k: v for k, v in e.get("gone", {}).items() if not (n in TAKES and TAKES[n].search(k)) and not HINTS.search(k)}
            if g:
                gone[f] = g
        new = [(f, e["anew"]) for f, e in es if "anew" in e]
        broken = [(f, e["broken"]) for f, e in es if "broken" in e]
        print(f"{n:<9} {len(es):5} {len(new):5} {len(broken):6} {len(bad('text')):5} {len(bad('runs')):5} {len(bad('paras')):5} {len(gone):6}")
        for l, v in (("anew", new), ("broken", broken), ("text", bad("text")), ("runs", bad("runs")), ("paras", bad("paras")), ("gone", list(gone.items()))):
            for x in v[:SHOW]:
                print("      ", l, str(x)[:300])


SHOW = int(os.environ.get("SHOW", 3))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("app", choices=["word", "calc", "impress"])
    ap.add_argument("files", nargs="+", type=Path)
    ap.add_argument("-o", "--out", type=Path, default=Path("/var/tmp/lite-corpus-out"))
    ap.add_argument("-j", "--jobs", type=int, default=4)
    ap.add_argument("-t", "--seconds", type=int, default=60)
    ap.add_argument("-m", "--memory", default="1G")
    ap.add_argument("--exe", help="the app's test binary (default: the newest one built)")
    ap.add_argument("--resume", action="store_true", help="keep what a stopped run into the same OUT has found")
    a = ap.parse_args()
    exe = a.exe or str(max((p for p in (TARGET / "debug/deps").glob(f"lite_{a.app}-*") if p.suffix == ""), key=lambda p: p.stat().st_mtime))
    files = sorted(f for x in a.files for f in (x.rglob("*") if x.is_dir() else [x]) if f.is_file())
    with concurrent.futures.ThreadPoolExecutor(a.jobs) as ex:
        rs = list(ex.map(lambda f: kept(a.resume, exe, a.app, f, a.out.resolve(), a.seconds, a.memory), files))
    a.out.joinpath("report.json").write_text(json.dumps(rs, indent=1))
    for r in rs:
        if "damaged" in r:
            print("  DAMAGED", r["file"], {k: v for k, v in r.items() if k not in ("file", "notes")})
        elif "refused" in r:
            print("  REFUSED", r["file"], r["refused"][:160])
    rs = [r for r in rs if "damaged" not in r]
    if any("edits" in r for r in rs):
        return edits(rs)
    ok = [r for r in rs if "crash" not in r and "refused" not in r]
    print(f"{len(rs)} files: {len(ok)} opened and saved, {sum('refused' in r for r in rs)} refused, {sum('crash' in r for r in rs)} crashed")
    for r in rs:
        if "crash" in r:
            print("  CRASH", r["file"], r["crash"][:200])
    print(f"{sum(not r.get('same', True) or not r.get('edit', True) for r in ok)} read back with other text")
    warned = [r for r in ok if r.get("lost")]
    print(f"{len(warned)} warned before saving, {sum(bool(r.get('same missing')) for r in ok)} lose something, {sum(bool(r.get('same silent') or r.get('edit silent')) for r in ok)} silently")
    tally = collections.Counter(k for r in ok for k in set(r.get("same silent", {})) | set(r.get("edit silent", {})))
    for k, n in tally.most_common():
        eg = [r["file"] for r in ok if k in r.get("same silent", {}) or k in r.get("edit silent", {})][:4]
        print(f"  silent {k}: {n} files, as {', '.join(eg)}")
    if ok:
        print("slowest open:", max((r["open_ms"], r["file"]) for r in ok))


main()
