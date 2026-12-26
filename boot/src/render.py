#!/usr/bin/env python3
"""Draws every image of the boot menu (grub/) and of the splash (plymouth/), and the menu's fonts.
Run by render.sh in a container that has Chromium, Pillow and grub-mkfont.

    render.py OUT WALLPAPER.png

The mark is Lite's logo alone, with no words. The results are kept in the repository: building
the package needs none of this."""

import re
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image

HERE = Path(__file__).resolve().parent
OUT, WALLPAPER = Path(sys.argv[1]), Path(sys.argv[2])
GRUB, PLY = OUT / "grub", OUT / "plymouth"
ROBOTO = "/usr/share/fonts/truetype/roboto/unhinted/RobotoTTF"
MONO = "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"
WORK = Path(tempfile.mkdtemp())


def sheet(tiles, css="", script=""):
    """Draws tiles [(width, height, html)] in one picture with a clear background; returns them cut out."""
    x = y = row = width = 0
    places, body = [], []
    for w, h, html in tiles:
        if x + w > 3600:
            x, y, row = 0, y + row + 2, 0
        places.append((x, y, x + w, y + h))
        body.append(f'<div class=t style="left:{x}px;top:{y}px;width:{w}px;height:{h}px">{html}</div>')
        x, row = x + w + 2, max(row, h)
        width = max(width, x)
    page, shot = WORK / "p.html", WORK / "p.png"
    page.write_text(f"""<!doctype html><meta charset=utf-8><style>
*{{box-sizing:border-box;margin:0}}html,body{{background:transparent;overflow:hidden;font-family:Roboto}}
.t{{position:absolute;overflow:hidden}}{css}</style>{''.join(body)}<script>{script}</script>""")
    subprocess.run(["chromium", "--headless", "--no-sandbox", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=1",
                    "--default-background-color=00000000", f"--window-size={width},{y + row + 100}", f"--screenshot={shot}", f"file://{page}"],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    whole = Image.open(shot).convert("RGBA")
    return [whole.crop(p) for p in places]


def save(img, path):
    path.parent.mkdir(parents=True, exist_ok=True)
    img.save(path, optimize=True)


# ---- Lite's logo ----
VW, VH = 1186, 1706
SHAPE = f'<path d="{re.search(chr(32) + "d=" + chr(34) + "([^" + chr(34) + "]+)", (HERE / "logo.svg").read_text())[1]}" transform="translate(0,1706) scale(0.1,-0.1)"/>'


def mark(height, attrs):
    return f'<svg viewBox="0 0 {VW} {VH}" style="height:{height}px;width:{height * VW / VH}px;overflow:visible;{attrs}">{SHAPE}</svg>'


# ---- the icons of the entries: GRUB takes the first --class of an entry that has one here ----
def system(name):
    return f'<svg viewBox="0 0 24 24"><path fill="currentColor" d="{re.search(r" d=.([^\"]+)", (HERE / "icons" / f"{name}.svg").read_text())[1]}"/></svg>'


def line(body):
    return f'<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">{body}</svg>'


ICONS = {
    "lite": mark(24, "fill:currentColor"),
    "windows": '<svg viewBox="0 0 24 24"><path fill="currentColor" d="M3 3h8.5v8.5H3zM12.5 3H21v8.5h-8.5zM3 12.5h8.5V21H3zM12.5 12.5H21V21h-8.5z"/></svg>',
    **{k: system(v) for k, v in {"apple": "apple", "debian": "debian", "ubuntu": "ubuntu", "fedora": "fedora", "arch": "archlinux", "opensuse": "opensuse",
                                 "manjaro": "manjaro", "linuxmint": "linuxmint", "pop": "popos", "gnu-linux": "linux"}.items()},
    "efi": line('<rect x="6" y="6" width="12" height="12" rx="2"/><path d="M9 2v4M15 2v4M9 18v4M15 18v4M2 9h4M2 15h4M18 9h4M18 15h4"/>'),
    "recovery": line('<rect x="3" y="4" width="18" height="13" rx="2"/><path d="M8 21h8M12 17v4"/>'),
}


def grub():
    if WALLPAPER.is_file():
        Image.open(WALLPAPER).convert("RGB").resize((1920, 1080)).save(GRUB / "background.jpg", quality=93, subsampling=0, progressive=False)
    brand = f'<div style="position:absolute;left:4px;top:15px">{mark(300, "fill:#fff")}</div>'
    names = list(ICONS)
    made = sheet([(520, 330, brand)] + [(44, 44, f'<div class=i>{ICONS[n]}</div>') for n in names],
                 ".i{position:absolute;inset:0;border-radius:12px;background:rgba(255,255,255,.08);display:grid;place-items:center;color:#e8edf7}.i svg{width:22px!important;height:22px!important}")
    save(made[0], GRUB / "brand.png")
    for n, img in zip(names, made[1:]):
        save(img, GRUB / "icons" / f"{n}.png")
    # The chosen row: a rounded box in the nine pieces GRUB stretches; every other row has an
    # empty box of the same size, so nothing moves with the choice.
    r = 16
    box, = sheet([(2 * r + 2, 2 * r + 2, f'<div style="position:absolute;inset:0;border-radius:{r}px;background:rgba(168,199,250,.16)"></div>')])
    cut = {"nw": (0, 0), "n": (1, 0), "ne": (2, 0), "w": (0, 1), "c": (1, 1), "e": (2, 1), "sw": (0, 2), "s": (1, 2), "se": (2, 2)}
    at = [(0, r), (r, r + 2), (r + 2, 2 * r + 2)]
    for k, (i, j) in cut.items():
        piece = box.crop((at[i][0], at[j][0], at[i][1], at[j][1]))
        save(piece, GRUB / f"select_{k}.png")
        save(Image.new("RGBA", piece.size), GRUB / f"item_{k}.png")
    # The countdown: a thin bar. GRUB makes it at least a line of text tall, so its box has
    # empty borders 13 px high around a middle of 2 px.
    save(Image.new("RGBA", (4, 2), (255, 255, 255, 36)), GRUB / "bar_c.png")
    for k in cut:
        if k != "c":
            save(Image.new("RGBA", (1, 2 if k in "we" else 13)), GRUB / f"bar_{k}.png")
    save(Image.new("RGBA", (4, 2), (168, 199, 250, 255)), GRUB / "barfill_c.png")
    save(Image.new("RGBA", (4, 4), (255, 255, 255, 20)), GRUB / "scroll_c.png")
    save(Image.new("RGBA", (4, 4), (255, 255, 255, 90)), GRUB / "thumb_c.png")
    # Latin, Greek, Cyrillic, punctuation, arrows: the entries' names are in the system's language.
    for src, size, name in ((f"{ROBOTO}/Roboto-Regular.ttf", 24, "roboto-24.pf2"), (MONO, 16, "mono-16.pf2")):
        subprocess.run(["grub-mkfont", "-s", str(size), "-r", "0x20-0x7e,0xa0-0x24f,0x370-0x52f,0x2010-0x2027,0x2039-0x203a,0x2190-0x2193", "-o", str(GRUB / name), src], check=True)


FRAMES = 60


def plymouth():
    """Black, and a line that runs around the mark without ever closing it. The script plugin draws in
    software and every changed sprite costs a redraw of its area: only the line changes, in a frame as
    large as the mark. The loop has no beginning, so a quick start and a slow one both look finished."""
    h = 190
    w, pad = round(h * VW / VH), 44
    tile = (f'<svg viewBox="0 0 {VW} {VH}" style="position:absolute;left:{pad}px;top:{pad}px;width:{w}px;height:{h}px;overflow:visible"><g class=g filter="url(#f)"></g></svg>')
    defs = (f'<svg width=0 height=0 style="position:absolute"><defs><linearGradient id=c gradientUnits="userSpaceOnUse" x1=0 y1=0 x2={VW} y2={VH}>'
            '<stop offset=0 stop-color="#ffffff"/><stop offset=1 stop-color="#8fb6ff"/></linearGradient>'
            f'<filter id=f x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="{VH / 45}" result=b />'
            '<feComponentTransfer in=b result=h><feFuncA type=linear slope=.7 /></feComponentTransfer><feMerge><feMergeNode in=h /><feMergeNode in=SourceGraphic /></feMerge></filter></defs></svg>')
    script = """
const NS='http://www.w3.org/2000/svg', shape=%r, F=%d, W=%f;
const box=document.createElementNS(NS,'svg'); box.innerHTML=shape; document.body.appendChild(box);
// every outline by itself: each has its own stretch of line, all with one lap in a loop
const outlines=[...box.querySelectorAll('path')].flatMap(p=>p.getAttribute('d').split(/(?=M)/).map(d=>({d,t:p.getAttribute('transform')})));
for(const o of outlines){const p=document.createElementNS(NS,'path');p.setAttribute('d',o.d);box.appendChild(p);o.l=p.getTotalLength();}
document.querySelectorAll('.g').forEach((g,i)=>{
  for(const o of outlines) for(let k=0,n=30;k<n;k++){
    // nested strokes from the head back, each longer and faint: together a smooth tail
    const l=o.l*.5*(k+1)/n, p=document.createElementNS(NS,'path');
    p.setAttribute('d',o.d); p.setAttribute('transform',o.t); p.setAttribute('fill','none'); p.setAttribute('stroke','#dfe9ff');
    p.setAttribute('stroke-width',W/Math.abs(+o.t.match(/scale\\(([\\d.]+)/)[1])); p.setAttribute('stroke-linecap','round'); p.setAttribute('stroke-linejoin','round'); p.setAttribute('opacity','.1');
    p.style.strokeDasharray=l+' '+(o.l-l); p.style.strokeDashoffset=String(-(((i/F)*o.l-l)%%o.l+o.l)%%o.l);
    g.appendChild(p);
  }
});
box.remove();""" % (SHAPE, FRAMES, VH / 40)
    size = (w + 2 * pad, h + 2 * pad)
    made = sheet([(*size, (defs if i == 0 else "") + tile) for i in range(FRAMES)], script=script)
    for i, img in enumerate(made):
        save(img, PLY / f"line-{i}.png")
    field, bullet, lock = sheet([
        (320, 48, '<div style="position:absolute;inset:0;border-radius:24px;background:rgba(255,255,255,.07);border:1px solid rgba(143,182,255,.55)"></div>'),
        (10, 10, '<svg width=10 height=10 style="display:block"><circle cx=5 cy=5 r=4 fill="#eef0f6"/></svg>'),
        (28, 28, f'<div style="color:#c9d3e6;width:28px;height:28px">{line(chr(60) + "rect x=5 y=11 width=14 height=10 rx=2 />" + chr(60) + "path d=" + chr(34) + "M8 11V8a4 4 0 0 1 8 0v3" + chr(34) + "/>")}</div>')])
    save(field, PLY / "field.png")
    save(bullet, PLY / "bullet.png")
    save(lock, PLY / "lock.png")


for d in (GRUB, PLY):
    d.mkdir(parents=True, exist_ok=True)
grub()
plymouth()
