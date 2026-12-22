#!/usr/bin/env python3
"""Lists the functions in apps/ that look like a control of their own.

Controls live in lite-ui (docs/lite-ui.md, "Controls"); an app places them and
paints its content. This prints each app function that takes a `Canvas` and
paints with the primitives a control is made of, in one of these ways:

  name    named after a control (`icon_btn`, `select`, `paint_chip`), and it
          draws shapes or icons itself instead of calling lite-ui's control
  button  a hover highlight or a filled shape with an icon centered on it:
          `button::IconButton`, or `widget::disc` in a desktop widget
  field   the border of a field: `field::frame`, `menu::Select`
  accent  the ground of a main button: `button::Button`, `IconButton::accent`
  nav     a selection fill or a hover on one rectangle: `data::nav_row`,
          `data::nav_icon`, `tabs::section`
  empty   an icon with a centered line under it: `feedback::Empty`,
          `widget::empty`

Many are right: a photo's badges, the keys of a calculator are the app's
content. One that was looked at goes in REVIEWED with the reason, and is no
longer listed.

    scripts/check-controls.py [--check] [paths...]     (default: apps/*/src)

--check exits with 1 when something is listed.
"""

import glob
import os
import re
import sys

NAME = re.compile(r"(^|_)(button|btn|select|dropdown|combo|chip|chips|pill|badge|toggle|switch|slider|checkbox|radio|field|empty|spinner|progress|tooltip|segmented|stepper|avatar|chevron|toast|tool)(_|$)")
FN = re.compile(r"^(\s*)(?:pub(?:\([a-z ]+\))? )?fn (\w+)")
SHAPE = re.compile(r"\b(fill_rrect|fill_circle|highlight)\(")
ICON = re.compile(r"\bicon::draw\(|\bicons::(?!IconFn)\w+\(|\bdraw_icon\(")


# Looked at: (file, function, kind) is content of the app's own, and why.
REVIEWED = {
    ("apps/bar/src/main.rs", "paint", "button"): "the bar's own buttons, with its theme keys",
    ("apps/calculator/src/main.rs", "paint_key", "accent"): "a calculator key",
    ("apps/calendar/src/panel.rs", "paint_body", "button"): "a check box in the calendar's color",
    ("apps/capture/src/main.rs", "paint_window", "button"): "a warning banner",
    ("apps/capture/src/widget.rs", "paint_surf", "button"): "the placeholder of a thumbnail",
    ("apps/editor/src/view.rs", "paint_empty", "name"): "lite-ui's Empty, then the recent files",
    ("apps/files/src/view.rs", "paint_header", "button"): "the folder name of a narrow window",
    ("apps/files/src/view.rs", "paint_grid", "nav"): "a folder tile",
    ("apps/files/src/view.rs", "paint_look", "empty"): "over the dark ground of a preview",
    ("apps/mail/src/rail.rs", "paint_rail", "button"): "the pill at the end of the folders",
    ("apps/mail/src/reader.rs", "paint_reader", "button"): "a banner and the attachments",
    ("apps/music/src/bar.rs", "paint_progress", "name"): "places lite-ui's progress and slider",
    ("apps/music/src/view.rs", "paint_blocks", "empty"): "the number of a song's row",
    ("apps/music/src/widget.rs", "ic_radio", "name"): "an icon",
    ("apps/music/src/widget.rs", "art", "button"): "the placeholder of a cover",
    ("apps/music/src/widget.rs", "paint_progress_line", "name"): "a progress in the ink of the cover under it",
    ("apps/notes/src/main.rs", "paint_note", "button"): "the color shown in a toolbar button",
    ("apps/pdf/src/view.rs", "paint_empty", "name"): "lite-ui's Empty, then the recent files",
    ("apps/photos/src/view.rs", "paint_grid", "button"): "badges on a photo",
    ("apps/photos/src/view.rs", "paint_albums", "button"): "an album's cover",
    ("apps/polkit-agent/src/dialog.rs", "paint_all", "button"): "the emblem of the dialog",
    ("apps/settings/src/pages.rs", "paint_desktop", "button"): "the mark on a pinned app",
    ("apps/store/src/view.rs", "paint_app", "button"): "the placeholder of a screenshot",
    ("apps/studio/src/paint.rs", "paint_field", "name"): "lite-ui's field, or its text at rest",
    ("apps/studio/src/paint.rs", "paint_cell", "button"): "a clip of the session grid",
    ("apps/tasks/src/main.rs", "paint_detail", "button"): "a switch row with an icon before its label",
    ("apps/terminal/src/widget.rs", "paint_surf", "button"): "a command's tile",
    ("apps/videos/src/player.rs", "paint", "empty"): "an error over the picture",
    ("apps/videos/src/widget.rs", "paint_surf", "button"): "the placeholder of a cover",
}


def functions(lines):
    """(first line, name, lines) of each function; one inside another counts in both."""
    for i, l in enumerate(lines):
        m = FN.match(l)
        if not m:
            continue
        for j in range(i, len(lines)):
            if lines[j].rstrip() == m[1] + "}" or (j == i and l.rstrip().endswith("}")):
                yield i, m[2], lines[i:j + 1]
                break


def centered(shape, icon):
    """Whether the icon stands in the middle of the shape."""
    s, i = shape.strip(), icon.strip()
    if "fill_circle" in s:
        a = re.search(r"fill_circle\(cv, ([^,]+), ([^,]+),", s)
        return bool(a) and f"{a[1]}, {a[2]}," in i
    a = re.search(r"\(cv, \*?(\w+)(?:\.0)?,", s)
    if not a:
        return False
    r = re.escape(a[1])
    return bool(re.search(rf"\b{r}\.0 \+ (?:{r}\.2 / 2\.0|1\d\.0), ", i))


def scan(path):
    lines = open(path).read().split("\n")
    out = []
    for at, name, body in functions(lines):
        head = " ".join(body[:12]).split("{")[0]
        if "Canvas" not in head and "self.cv" not in " ".join(body):
            continue
        text = "\n".join(body)
        why = []
        if NAME.search(name) and (SHAPE.search(text) or ICON.search(text)) and len(body) < 60:
            why.append((at, "name"))
        for i, l in enumerate(body):
            if SHAPE.search(l):
                near = [k for k in body[i + 1:i + 5] if ICON.search(k)]
                if near and centered(l, near[0]):
                    why.append((at + i, "button"))
            if re.search(r'"control\.field_(border|focus)"', l):
                why.append((at + i, "field"))
            if '"control.button_hover"' in l:
                why.append((at + i, "accent"))
            if re.search(r"fill_rrect\(.*(selected_fill\(\)|\"control\.row_selected\")", l) and "highlight(" in " ".join(body[i:i + 5]):
                why.append((at + i, "nav"))
            if ICON.search(l) and re.search(r"draw_center\(", " ".join(body[i + 1:i + 3])):
                why.append((at + i, "empty"))
        seen = set()
        for line, kind in why:
            if (path, name, kind) in REVIEWED:
                continue
            if kind not in seen or kind == "button":
                seen.add(kind)
                out.append((line + 1, kind, name))
    return out


def files(args):
    for a in args or sorted(glob.glob("apps/*/src")):
        yield from [a] if a.endswith(".rs") else sorted(glob.glob(a + "/**/*.rs", recursive=True))


def main():
    os.chdir(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    args = sys.argv[1:]
    check = "--check" in args
    n = 0
    for f in files([a for a in args if a != "--check"]):
        for line, kind, name in scan(f):
            print(f"{f}:{line}: {kind:<6} {name}")
            n += 1
    print(f"{n} place(s) to review", file=sys.stderr)
    return 1 if check and n else 0


if __name__ == "__main__":
    sys.exit(main())
