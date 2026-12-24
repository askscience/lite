#!/usr/bin/env python3
"""Files of Lite's Word, Calc and Impress, read by other programs.

    scripts/office-readers.py --bin DIR [--corpus DIR] [--each N] [--ooxml DLL] [-o OUT]

The three programs in DIR write files through their MCP servers, in a home of their own:
new ones, ones of other programs with a small edit, and ones converted to the other
format. The files of other programs are made here by python-docx, openpyxl, python-pptx
and LibreOffice, and taken from --corpus (N of each kind). LibreOffice then turns every
file into a PDF and into flat ODF, where its text, sheets, slides, formulas, pictures,
charts, notes and comments are compared with those of the original as LibreOffice reads
that. --ooxml names the built scripts/ooxml-check: what the schemas of Office call wrong,
beyond what the original already had.

Runs on GitHub with [readers] in a commit message (.github/workflows/check.yml). The
files are data: run this with python3 -I. Exit code 1 when a file is refused or
something is missing.
"""

import argparse
import collections
import concurrent.futures
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
from pathlib import Path
from xml.etree import ElementTree as ET

APPS = {
    "word": ("lite-word", "doc", ["docx", "odt"]),
    "calc": ("lite-calc", "calc", ["xlsx", "ods"]),
    "impress": ("lite-impress", "slide", ["pptx", "odp"]),
}
FLAT = {"docx": "fodt", "odt": "fodt", "xlsx": "fods", "ods": "fods", "pptx": "fodp", "odp": "fodp"}
APP_OF = {e: a for a, v in APPS.items() for e in v[2]}
MARK = "Zqedited"


class Server:
    """`lite-<app> --mcp` in a home of its own."""

    def __init__(self, exe, root):
        self.exe, self.root, self.n, self.p = exe, root, 0, None
        self.home = root / "home"
        for d in ("home/Documents", "data", "config", "cache", "run/lite"):
            (root / d).mkdir(parents=True, exist_ok=True)

    def start(self):
        r = self.root
        env = {"HOME": str(self.home), "XDG_DATA_HOME": str(r / "data"), "XDG_CONFIG_HOME": str(r / "config"), "XDG_CACHE_HOME": str(r / "cache"),
               "XDG_RUNTIME_DIR": str(r / "run"), "LANG": "C", "TZ": "UTC", "PATH": os.environ["PATH"], "LITE_AUDIO": "null"}
        self.p = subprocess.Popen([self.exe, "--mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=env, text=True)
        self.ask("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "readers", "version": "1"}})
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")

    def ask(self, method, params, secs=180):
        self.n += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params}) + "\n")
        self.p.stdin.flush()
        timer = threading.Timer(secs, self.p.kill)
        timer.start()
        try:
            while line := self.p.stdout.readline():
                m = json.loads(line)
                if m.get("id") == self.n:
                    return m
        finally:
            timer.cancel()
        raise RuntimeError(f"stopped (code {self.p.wait()})")

    def call(self, tool, **a):
        if self.p is None or self.p.poll() is not None:
            self.start()
        m = self.ask("tools/call", {"name": tool, "arguments": a})
        text = "".join(c.get("text", "") for c in m.get("result", {}).get("content", []))
        if "error" in m or m["result"].get("isError"):
            raise ValueError(text or str(m.get("error")))
        return json.loads(text)

    def stop(self):
        if self.p and self.p.poll() is None:
            self.p.stdin.close()
            self.p.wait(20)


# ---------- What LibreOffice sees ----------

def office(kind, file, out):
    """`file` as `kind`, or None when LibreOffice makes nothing of it."""
    with tempfile.TemporaryDirectory() as profile:
        cmd = ["soffice", f"-env:UserInstallation=file://{profile}", "--headless", "--norestore", "--convert-to", kind, "--outdir", str(out), str(file)]
        try:
            subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=240)
        except subprocess.TimeoutExpired:
            return None
    made = out / f"{file.stem}.{kind.split(':')[0]}"
    return made if made.exists() and made.stat().st_size else None


def local(e):
    return e.tag.rsplit("}", 1)[-1] if isinstance(e.tag, str) else ""


def attr(e, name, default=""):
    return next((v for k, v in e.attrib.items() if k.rsplit("}", 1)[-1] == name), default)


def letters(e):
    """The text of an element without that of comments, notes and what is in frames."""
    out = [e.text or ""]
    for c in e:
        if local(c) not in ("annotation", "note", "frame", "binary-data", *FIELDS):
            out += [" " if local(c) in ("s", "tab", "line-break") else "", letters(c)]
        out.append(c.tail or "")
    return "".join(out)


VOLATILE = re.compile(r"\b(NOW|TODAY|RAND|RANDBETWEEN|RANDARRAY|CELL|INFO)\(", re.I)
# Text that says another thing at every reading.
FIELDS = {"date", "time", "date-time", "sheet-name", "title", "page-number", "page-count", "file-name", "modification-date", "modification-time", "creation-date", "print-date"}

# What the words of `left_out` are about here.
TOLD = {
    "charts": ("charts and objects", "pictures", "drawings"),
    "drawings": ("drawings", "pictures"),
    "pictures": ("pictures",),
    "formulas": ("charts and objects", "formulas", "values"),
    "comments": ("comments",),
    "notes": ("footnotes", "notes"),
    "headers": ("headers and footers",),
    "text": ("text", "cells"),
}
DRAWN = {"custom-shape", "rect", "ellipse", "circle", "line", "path", "polygon", "polyline", "connector", "text-box"}


def look(flat):
    """What is in a flat ODF file: counters by kind."""
    seen = collections.defaultdict(collections.Counter)
    root = ET.parse(flat).getroot()
    body = next(e for e in root if local(e) == "body")

    def add(what, e, times=1):
        for w in letters(e).split():
            seen[what][w] += times

    def walk(e, where):
        t = local(e)
        if t in FIELDS or t == "tracked-changes":
            return
        if t == "table" and where == "sheets":
            # The cells of another file that LibreOffice keeps a copy of.
            if attr(e, "name").startswith("'file:"):
                return
            seen["sheets"][attr(e, "name")] += 1
            where = "cells"
        elif t == "page" and where == "slides":
            seen["slides"]["slides"] += 1
            where = "text"
        elif t == "table-cell" and where == "cells":
            f, n = attr(e, "formula"), min(int(attr(e, "number-columns-repeated", "1")), 300)
            if f:
                seen["formulas"][re.sub(r"\s", "", f)] += n
                if not VOLATILE.search(f):
                    seen["values"][f"{re.sub(r'\s', '', f)} = {attr(e, 'value', letters(e)).strip()[:12]}"] += n
            for c in e:
                if local(c) == "p" and not f:
                    add("cells", c, n)
                elif local(c) != "p":
                    walk(c, "drawn")
            return
        elif t in DRAWN and flat.suffix == ".fodt":
            seen["drawings"]["drawings"] += 1
        elif t == "annotation":
            seen["comments"]["comments"] += 1
            return
        elif t == "notes":
            where = "notes"
        elif t == "note":
            seen["footnotes"]["footnotes"] += 1
        elif t == "object":
            seen["charts and objects"]["objects"] += 1
            return
        elif t == "image":
            seen["pictures"]["pictures"] += 1
            return
        elif t in ("p", "h"):
            add(where, e)
        elif t in ("binary-data", "note-citation") or t == "frame" and attr(e, "class") in ("page-number", "date-time", "header", "footer"):
            return
        for c in e:
            walk(c, where)

    for e in body:
        walk(e, {"spreadsheet": "sheets", "presentation": "slides"}.get(local(e), "text"))
    if flat.suffix == ".fodt":
        for m in (e for e in root if local(e) == "master-styles"):
            for e in m.iter():
                if local(e) in ("header", "footer"):
                    add("headers and footers", e)
    # An object has a picture of itself beside it.
    return seen


class Reader:
    def __init__(self, out):
        self.out, self.n, self.lock = out, 0, threading.Lock()

    def read(self, file):
        with self.lock:
            self.n += 1
            d = self.out / "read" / str(self.n)
        d.mkdir(parents=True)
        flat = office(FLAT[file.suffix[1:]], file, d)
        if not flat:
            return None, None
        pdf = office("pdf", file, d)
        try:
            seen = look(flat)
        except (ET.ParseError, StopIteration) as e:
            return None, f"flat ODF: {e}"
        flat.unlink()
        pages = 0
        if pdf:
            info = subprocess.run(["pdfinfo", str(pdf)], capture_output=True, text=True).stdout
            pages = int((re.search(r"Pages:\s+(\d+)", info) or [0, 0])[1])
            pdf.unlink()
        return seen, pages


# ---------- Files of other programs ----------

def foreign(d):
    """Files by python-docx, openpyxl and python-pptx, with some of everything."""
    import docx
    import openpyxl
    from openpyxl.chart import BarChart, LineChart, Reference
    from openpyxl.comments import Comment
    from openpyxl.formatting.rule import ColorScaleRule
    from openpyxl.styles import Font, PatternFill
    from openpyxl.worksheet.datavalidation import DataValidation
    from openpyxl.worksheet.table import Table
    from PIL import Image
    from pptx import Presentation
    from pptx.chart.data import CategoryChartData
    from pptx.enum.chart import XL_CHART_TYPE
    from pptx.util import Inches

    png = d / "picture.png"
    Image.new("RGB", (160, 90), (30, 110, 180)).save(png)

    w = docx.Document()
    w.add_heading("Quarterly report", 0)
    p = w.add_paragraph("Plain and ")
    p.add_run("bold").bold = True
    p.add_run(" and ")
    p.add_run("italic").italic = True
    for s in ("first point", "second point"):
        w.add_paragraph(s, style="List Bullet")
    w.add_paragraph("numbered one", style="List Number")
    t = w.add_table(3, 3)
    t.style = "Table Grid"
    for r in range(3):
        for c in range(3):
            t.cell(r, c).text = f"cell{r}{c}"
    t.cell(2, 0).merge(t.cell(2, 1))
    w.add_picture(str(png), width=docx.shared.Inches(2))
    w.sections[0].header.paragraphs[0].text = "Header words"
    w.sections[0].footer.paragraphs[0].text = "Footer words"
    w.add_section().orientation = docx.enum.section.WD_ORIENT.LANDSCAPE
    w.add_paragraph("Another section")
    w.save(d / "python-docx.docx")

    b = openpyxl.Workbook()
    s = b.active
    s.title = "Costs"
    s.append(["Item", "Price", "Count", "Total"])
    for i, n in enumerate(("Rice", "Tea", "Salt", "Oil"), 2):
        s.append([n, i * 1.5, i, f"=B{i}*C{i}"])
    s["A1"].font = Font(bold=True, color="FF0000")
    s["B2"].fill = PatternFill("solid", fgColor="FFEEAA")
    s["B3"].number_format = "#,##0.00 €"
    s["A3"].comment = Comment("Green one", "Somebody")
    s["A8"].hyperlink = "https://example.org/"
    s["A8"].value = "A link"
    s.merge_cells("A10:C10")
    s["A10"] = "Merged cells"
    s.conditional_formatting.add("B2:B5", ColorScaleRule(start_type="min", start_color="FFFFFF", end_type="max", end_color="00FF00"))
    v = DataValidation(type="list", formula1='"yes,no"')
    s.add_data_validation(v)
    v.add("E2:E5")
    s.freeze_panes = "A2"
    s.add_image(openpyxl.drawing.image.Image(str(png)), "G2")
    for k, (kind, at) in enumerate(((BarChart, "G10"), (LineChart, "G28"))):
        c = kind()
        c.title = f"Chart {k}"
        c.add_data(Reference(s, min_col=2, min_row=1, max_row=5), titles_from_data=True)
        c.set_categories(Reference(s, min_col=1, min_row=2, max_row=5))
        s.add_chart(c, at)
    o = b.create_sheet("Other's sheet")
    o["A1"] = "='Costs'!D2+SUM(Costs!B2:B5)"
    o["A3"], o["B3"] = "Name", "Value"
    o["A4"], o["B4"] = "x", 1
    o.add_table(Table(displayName="Pairs", ref="A3:B4"))
    b.create_sheet("Hidden").sheet_state = "hidden"
    b["Hidden"]["A1"] = "Unseen"
    b.save(d / "openpyxl.xlsx")

    p = Presentation()
    s = p.slides.add_slide(p.slide_layouts[0])
    s.shapes.title.text, s.placeholders[1].text = "The title", "and the subtitle"
    s = p.slides.add_slide(p.slide_layouts[1])
    s.shapes.title.text = "Points"
    s.placeholders[1].text_frame.text = "alpha"
    q = s.placeholders[1].text_frame.add_paragraph()
    q.text, q.level = "beta", 1
    s.notes_slide.notes_text_frame.text = "Spoken words"
    s = p.slides.add_slide(p.slide_layouts[5])
    s.shapes.title.text = "Table and picture"
    t = s.shapes.add_table(2, 2, Inches(1), Inches(2), Inches(4), Inches(1)).table
    for r in range(2):
        for c in range(2):
            t.cell(r, c).text = f"field{r}{c}"
    s.shapes.add_picture(str(png), Inches(6), Inches(2))
    s = p.slides.add_slide(p.slide_layouts[6])
    data = CategoryChartData()
    data.categories = ["East", "West"]
    data.add_series("Sales", (3.5, 2.5))
    s.shapes.add_chart(XL_CHART_TYPE.COLUMN_CLUSTERED, Inches(1), Inches(1), Inches(5), Inches(4), data)
    g = s.shapes.add_group_shape()
    g.shapes.add_textbox(Inches(7), Inches(1), Inches(2), Inches(1)).text_frame.text = "grouped words"
    p.save(d / "python-pptx.pptx")
    made = [d / "python-docx.docx", d / "openpyxl.xlsx", d / "python-pptx.pptx"]
    # The same out of LibreOffice, in both formats.
    for f in list(made):
        own, other = APPS[APP_OF[f.suffix[1:]]][2]
        lo = d / f"libreoffice-{own}{f.suffix}"
        shutil.copy(f, lo)
        for kind in (other, own):
            to = d / f"to-{kind}"
            to.mkdir(exist_ok=True)
            if m := office(kind, lo, to):
                made.append(m)
    return made


def chosen(corpus, each):
    """The same `each` files of every kind at every run, from small to large."""
    out = []
    for ext in FLAT:
        found = sorted(p for p in corpus.rglob(f"*.{ext}") if 1500 < p.stat().st_size < 1_500_000)
        found.sort(key=lambda p: (p.stat().st_size, p.name))
        step = max(1, len(found) // each) if each else 1
        out += found[::step][:each] if each else found
    return out


# ---------- Files of Lite ----------

NEW_WORD = """# Trip

We leave *Monday* at **nine**.[^1]

[^1]: Local time.

- socks
- maps
  - paper ones

1. first
2. second

> A quoted line

| What | Price |
|---|---|
| Bus | 12 |
| Train | 40 |

## Last part

Some `code` and a [link](https://example.org/).
"""


def new_files(servers, png):
    """(file, words it has, counts it has) of documents made from nothing."""
    out = []
    w, c, i = servers["word"], servers["calc"], servers["impress"]
    for name, template in (("Trip", "blank"), ("Letter", "report")):
        v = w.call("doc_create", title=name, content=NEW_WORD, template=template)
        shutil.copy(png, w.home / "sea.png")
        w.call("doc_insert_image", doc_id=v["doc_id"], path="sea.png", caption="The sea", width=50)
        w.call("doc_comment", doc_id=v["doc_id"], anchor="maps", text="Paper ones?")
        w.call("doc_footnote", doc_id=v["doc_id"], after="socks", text="Wool", kind="endnote")
        if name == "Letter":
            w.call("doc_design", doc_id=v["doc_id"], template="classic", cover=True, toc=True, author="Somebody")
        words = "Monday socks maps paper first second quoted Bus 12 Train 40 code link.".split()
        counts = {"text": words, "footnotes": 2, "comments": 1, "pictures": 1}
        out.append((Path(v["doc_id"]), counts))
        for f in ("docx", "odt"):
            out.append((Path(w.call("doc_export", doc_id=v["doc_id"], format=f)["path"]), counts))

    broken = {"H1": "=SUM(B2:", "H2": "=1+*2", "H3": "=Nowhere!A1", "H4": "=SUM()", "H5": "=LEN(\"" + "x" * 300 + "\")"}
    v = c.call("calc_create", title="Budget", sheets=[
        {"name": "Budget", "cells": {"A1": "Item", "B1": "Cost", "A2": "Rent", "B2": 700, "A3": "Food", "B3": "250.5", "A4": "Sum", "B4": "=SUM(B2:B3)", "C2": "10%", "D2": "2026-12-23", "E2": "TRUE", "F2": "=IF(B2>500,\"dear\",\"cheap\")",
                                     "G1": "=SORT(A2:A3)", "F3": "=XLOOKUP(\"Food\",A2:A3,B2:B3)", "F4": "=nobody(1)+1", "F5": "=1/0", "F6": "=TEXTJOIN(\"-\",TRUE,A2:A3)"}},
        {"name": "Notes & more", "cells": {"A1": "=Budget!B4*2", "A2": "Words with <signs> & \"quotes\""}},
    ])
    s = v["sheet_id"]
    c.call("calc_format", sheet_id=s, range="A1:B1", bold=True, fill="#ffeeaa", border="all")
    c.call("calc_format", sheet_id=s, range="B2:B4", number_format="currency", currency_symbol="€")
    c.call("calc_chart", sheet_id=s, range="A1:B3", type="pie", title="Costs", anchor="D8")
    c.call("calc_chart", sheet_id=s, range="A1:B3", type="column", title="Bars", anchor="D25")
    c.call("calc_filter", sheet_id=s, range="A1:B3", column="B", condition=">100")
    c.call("calc_freeze", sheet_id=s, rows=1)
    counts = {"cells": "Item Cost Rent Food Sum <signs>".split(), "sheets": ["Budget", "Notes & more"], "charts and objects": 2}
    out.append((Path(s), counts))
    for f in ("xlsx", "ods"):
        out.append((Path(c.call("calc_export", sheet_id=s, format=f)["path"]), counts))
    # Formulas no program can read: as text in .xlsx, where Excel calls the file damaged.
    v = c.call("calc_create", title="Broken", cells={"A1": "Fine", "B1": "=1+1", **broken})
    x = Path(c.call("calc_export", sheet_id=v["sheet_id"], format="xlsx")["path"])
    out.append((x, {"cells": ["Fine", "=SUM(B2:", "=1+*2", "=Nowhere!A1", "=SUM()"], "formulas": ["of:=1+1"]}))
    c.call("calc_write", sheet_id=str(x), cells={"J1": "=2*(3", "J2": "=2*3"})
    out.append((x, {"cells": ["Fine", "=2*(3"], "formulas": ["of:=2*3"]}))

    v = i.call("slide_create", title="Trip", theme="ocean", slides=[
        {"layout": "title", "title": "Trip north", "subtitle": "in spring", "transition": "fade"},
        {"title": "Days", "bullets": ["Sea", "Hills"], "reveal": "bullets", "notes": "Slowly", "transition": "push"},
        {"layout": "two-column", "title": "Both", "columns": [["left1", "left2"], ["right1"]]},
        {"layout": "quote", "body": "Said once", "attribution": "Somebody"},
        {"layout": "section", "title": "Part two"},
    ])
    d = v["deck_id"]
    shutil.copy(png, i.home / "sea.png")
    i.call("slide_image", deck_id=d, index=1, path="sea.png", placement="right")
    i.call("slide_table", deck_id=d, title="Costs", rows=[["Item", "Cost"], ["Train", "40"]])
    i.call("slide_shape", deck_id=d, index=5, shape="ellipse", text="Cheap")
    i.call("slide_shape", deck_id=d, index=5, shape="arrow", x=10, y=10, w=20, h=20)
    counts = {"text": "Trip north spring Days Sea Hills left1 right1 once Somebody two Train 40 Cheap".split(), "notes": ["Slowly"], "slides": 6}
    out.append((Path(d), counts))
    for f in ("pptx", "odp"):
        out.append((Path(i.call("slide_export", deck_id=d, format=f)["path"]), counts))
    return out


def edited(app, srv, file):
    """`file`, in the server's home, with a small change saved into it."""
    if app == "word":
        srv.call("doc_append", doc_id=str(file), content=f"{MARK} words")
    elif app == "calc":
        srv.call("calc_write", sheet_id=str(file), cells={"AB60": MARK, "AB61": "=1+2"})
    else:
        srv.call("slide_shape", deck_id=str(file), index=0, shape="text", text=MARK)


# ---------- The comparison ----------

def missing(want, got):
    """What `got` has not of `want`, both as `look` gives them."""
    out = {}
    for what, a in want.items():
        b = got.get(what, collections.Counter())
        # Every page style repeats them.
        lost = collections.Counter({k: 1 for k in a if k not in b}) if what == "headers and footers" else a - b
        some = lambda c: [f"{k} x{n}" if n > 1 else k for k, n in c.most_common(8)] + ([f"... {len(c)} in all"] if len(c) > 8 else [])
        if lost:
            out[what] = some(lost) + (["INSTEAD OF WHICH", *some(b - a)] if b - a else []) + ([f"(of {sum(a.values())})"] if len(a) == 1 else [])
    return out


def expected(counts, seen):
    out = {}
    for what, v in counts.items():
        got = seen.get(what, collections.Counter())
        if isinstance(v, int):
            if sum(got.values()) < v:
                out[what] = [f"{sum(got.values())} of {v}"]
        elif lost := [w for w in v if w not in got]:
            out[what] = lost
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", type=Path, required=True)
    ap.add_argument("--corpus", type=Path)
    ap.add_argument("--each", type=int, default=25)
    ap.add_argument("--ooxml", type=Path)
    ap.add_argument("-j", "--jobs", type=int, default=4)
    ap.add_argument("-o", "--out", type=Path, default=Path("readers-out"))
    a = ap.parse_args()
    out = a.out.resolve()
    shutil.rmtree(out, ignore_errors=True)
    (out / "own").mkdir(parents=True)
    servers = {app: Server(str((a.bin / v[0]).resolve()), out / f"home-{app}") for app, v in APPS.items()}

    # (kind, file, original or None, counts or None)
    files, notes = [], []
    # What the app itself says a converted file leaves out.
    told = {}
    print("Writing files", flush=True)
    others = foreign(out / "own")
    for k, (f, counts) in enumerate(new_files(servers, out / "own/picture.png")):
        to = out / "new" / f"{k:02}-{f.name}"
        to.parent.mkdir(exist_ok=True)
        shutil.copy(f, to)
        files.append(("new", to, None, counts))
    if a.corpus:
        others += chosen(a.corpus, a.each)
    for k, f in enumerate(others):
        ext = f.suffix[1:].lower()
        app = APP_OF[ext]
        srv, _, forms = servers[app], *APPS[app][1:]
        tool = APPS[app][1]
        mine = srv.home / "Documents" / f"{k:03}-{f.name}"
        orig = out / "original" / mine.name
        orig.parent.mkdir(exist_ok=True)
        shutil.copy(f, orig)
        shutil.copy(f, mine)
        ident = {"word": "doc_id", "calc": "sheet_id", "impress": "deck_id"}[app]
        other = forms[1] if ext == forms[0] else forms[0]
        try:
            v = srv.call(f"{tool}_export", **{ident: str(mine)}, format=other)
            made = Path(v["path"])
            to = out / "converted" / f"{mine.stem}.{other}"
            to.parent.mkdir(exist_ok=True)
            shutil.move(made, to)
            told[to] = v.get("left_out", [])
            files.append(("converted", to, orig, None))
        except (ValueError, RuntimeError) as e:
            notes.append(f"{mine.name}: not converted: {e}")
        try:
            edited(app, srv, mine)
            to = out / "edited" / mine.name
            to.parent.mkdir(exist_ok=True)
            shutil.copy(mine, to)
            files.append(("edited", to, orig, None))
        except (ValueError, RuntimeError) as e:
            notes.append(f"{mine.name}: not edited: {e}")
    for s in servers.values():
        s.stop()

    print(f"Reading {len(files)} files", flush=True)
    r = Reader(out)
    todo = list({f for _, f, _, _ in files} | {o for _, _, o, _ in files if o})
    with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
        read = dict(zip(todo, pool.map(r.read, todo)))

    wrong = {}
    checked = 0
    if a.ooxml:
        them = [str(f) for f in todo if f.suffix in (".docx", ".xlsx", ".pptx")]
        for i in range(0, len(them), 40):
            ran = subprocess.run(["dotnet", str(a.ooxml), *them[i:i + 40]], capture_output=True, text=True)
            if ran.returncode:
                sys.exit(f"ooxml-check: {ran.stderr[-2000:]}")
            for line in ran.stdout.splitlines():
                v = json.loads(line)
                wrong[Path(v["file"])] = v
                checked += 1

    bad, report, named_only = 0, [], []
    tally = collections.Counter()
    for kind, f, orig, counts in sorted(files, key=lambda x: (x[0], x[1].name)):
        seen, pages = read[f]
        was = read[orig][0] if orig else None
        name = f"{kind}/{f.name}"
        tally[kind] += 1
        if orig and was is None:
            tally["originals LibreOffice does not read"] += 1
            continue
        found = {}
        if seen is None:
            found["refused by LibreOffice"] = [str(pages or "")]
        else:
            found = missing(was, seen) if orig else expected(counts, seen)
            if kind == "edited" and not any(MARK in w for c in seen.values() for w in c):
                found["the edit"] = [MARK]
            slides = sum(seen.get("slides", {}).values())
            if not pages:
                found["pages in the PDF"] = ["none"]
            elif slides and pages < slides and kind == "new":
                found["pages in the PDF"] = [f"{pages} of {slides}"]
        v = wrong.get(f, {})
        if "refused" in v:
            if not orig or "refused" not in wrong.get(orig, {}) or kind == "converted":
                found["refused by the Open XML SDK"] = [v["refused"][:200]]
        elif errors := v.get("errors"):
            plain = lambda e: re.sub(r"\[\d+\]|\d+", "", e)
            had = collections.Counter(map(plain, wrong.get(orig, {}).get("errors", []))) if orig else collections.Counter()
            fresh = [e for e in errors if had[plain(e)] == 0]
            if fresh:
                found["against the schema"] = fresh[:6] + ([f"... {len(fresh)} in all"] if len(fresh) > 6 else [])
        if named := told.get(f):
            said = {k for n in named for k in TOLD.get(n, ())}
            if given := [k for k in found if k in said]:
                named_only.append(f"{name}: the app says it leaves out {', '.join(named)}: " + "; ".join(f"{k}: {' | '.join(found.pop(k))}"[:300] for k in given))
        if found:
            bad += 1
            report.append(f"{name}")
            report += [f"    {k}: {' | '.join(v)}"[:1800] for k, v in found.items()]
    text = "\n".join([", ".join(f"{v} {k}" for k, v in tally.items()) + f", {checked} held against the schemas", f"{bad} with something to say", "", *report, "", "Left out, and the app says so before it saves:", *named_only, "", "Not written by the apps:", *notes])
    (out / "report.txt").write_text(text + "\n")
    print(text)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
