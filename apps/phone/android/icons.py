#!/usr/bin/env python3
"""Makes the app's drawables from Lite's icons (icons/base/ui): icons.py"""
import re, pathlib
import xml.etree.ElementTree as ET
here = pathlib.Path(__file__).parent
src, out = here / "../../../icons/base/ui", here / "app/src/main/res/drawable"
NAMES = {"send": "send", "lock": "lock", "mic": "mic", "image": "image", "plus": "plus", "stop": "stop", "check": "check", "close": "close", "arrow-left": "back", "history": "history", "play": "play", "pause": "pause",
         "monitor": "monitor", "download": "download", "upload": "upload", "file": "file", "trash": "trash", "puzzle": "puzzle", "shield": "shield",
         "settings": "settings", "bell": "bell", "volume": "volume", "music": "music", "clipboard": "clipboard"}
# Not among Lite's: drawn the same way.
OWN = {
    "previous": '<svg viewBox="0 0 24 24" fill="none" stroke-width="1.5"><polygon points="19 5 9 12 19 19"/><path d="M5 5v14"/></svg>',
    "next": '<svg viewBox="0 0 24 24" fill="none" stroke-width="1.5"><polygon points="5 5 15 12 5 19"/><path d="M19 5v14"/></svg>',
    "phone": '<svg viewBox="0 0 24 24" fill="none" stroke-width="1.5"><rect x="7" y="2.5" width="10" height="19" rx="2.5"/><path d="M11 18.5h2"/></svg>',
    "camera": '<svg viewBox="0 0 24 24" fill="none" stroke-width="1.5"><path d="M4 7.5h3.5L9 5h6l1.5 2.5H20A1.5 1.5 0 0 1 21.500 9v9.500A1.500 1.500 0 0 1 20 20H4a1.500 1.500 0 0 1-1.500-1.500V9A1.500 1.500 0 0 1 4 7.500z"/><path d="M12 9.500a4 4 0 1 0 0 8a4 4 0 1 0 0-8z"/></svg>',
    "chat": '<svg viewBox="0 0 24 24" fill="none" stroke-width="1.5"><path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"/></svg>',
}

def path(e):
    g = lambda k: float(e.get(k, 0))
    tag = e.tag.split("}")[-1]
    if tag == "path": return e.get("d")
    if tag == "line": return f"M{g('x1')},{g('y1')}L{g('x2')},{g('y2')}"
    if tag in ("polygon", "polyline"):
        n = re.findall(r"[-\d.]+", e.get("points"))
        return "M" + "L".join(f"{a},{b}" for a, b in zip(n[::2], n[1::2])) + ("z" if tag == "polygon" else "")
    if tag == "circle":
        r = g("r"); return f"M{g('cx')-r},{g('cy')}a{r},{r} 0 1 0 {2*r},0a{r},{r} 0 1 0 {-2*r},0z"
    if tag == "rect":
        x, y, w, h, r = g("x"), g("y"), g("width"), g("height"), g("rx")
        a = lambda dx, dy: f"a{r},{r} 0 0 1 {dx},{dy}"
        return f"M{x+r},{y}h{w-2*r}{a(r,r)}v{h-2*r}{a(-r,r)}h{-(w-2*r)}{a(-r,-r)}v{-(h-2*r)}{a(r,-r)}z"

def write(name, svg):
    root = ET.fromstring(svg)
    _, _, w, h = root.get("viewBox").split()
    line = root.get("fill") == "none"
    how = f'android:strokeColor="#FFFFFF" android:strokeWidth="{root.get("stroke-width", "1.5")}" android:strokeLineCap="round" android:strokeLineJoin="round"' if line else 'android:fillColor="#FFFFFF"'
    body = "".join(f'    <path {how} android:pathData="{path(e)}" />\n' for e in root.iter() if path(e))
    (out / f"ic_{name}.xml").write_text(f'<?xml version="1.0" encoding="utf-8"?>\n<vector xmlns:android="http://schemas.android.com/apk/res/android" android:width="24dp" android:height="24dp" android:viewportWidth="{w}" android:viewportHeight="{h}">\n{body}</vector>\n')

for a, b in NAMES.items(): write(b, (src / f"{a}.svg").read_text())
for a, s in OWN.items(): write(a, s)
