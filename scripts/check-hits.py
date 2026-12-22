#!/usr/bin/env python3
"""Lists the places where a paint may lose clickable areas, for review.

The runtime paints only damaged areas, one paint call each, and most apps
rebuild their hit list on every call (docs/lite-ui.md, "Hit lists and partial
paints"). A part skipped with `cv.visible(..)` or drawn inside
`canvas::clipped` (which skips its closure when the damage misses it) must push
its hits before the skip, or put the last paint's back with
`geom::keep_hits`. This prints every skip followed by a hit push in the same
block, and every `clipped` closure that pushes hits; a site that already keeps
its hits (`keep_hits`, a `ran` flag, a push before the skip) is fine.

    scripts/check-hits.py [paths...]     (default: apps/*/src and ui/src)
"""

import glob
import re
import sys

PUSH = re.compile(r"\b\w*hits\w*\.push\(|\bout\.push\(\(|push\(\(.*Hit|[(,] *(&mut )?(self\.|p\.|s\.|f\.)?\w*hits\w*[),]")


def files(args):
    if args:
        for a in args:
            yield from glob.glob(a + "/**/*.rs", recursive=True) if not a.endswith(".rs") else [a]
    else:
        yield from sorted(set(glob.glob("apps/*/src/**/*.rs", recursive=True) + glob.glob("ui/src/**/*.rs", recursive=True)))


def indent(l):
    return len(l) - len(l.lstrip())


def scan(f):
    lines = open(f).read().split("\n")
    out = []
    for i, l in enumerate(lines):
        if "fn visible" in l or "fn clipped" in l:
            continue
        if "visible(" in l:
            ind = indent(l)
            neg = re.search(r"!\s*[\w.]*visible\(", l)
            near = " ".join(lines[i:i + 4])
            if neg and re.search(r"\breturn\b|\bcontinue\b", near):
                if "keep_hits" in near:
                    continue
                for j in range(i + 1, min(len(lines), i + 200)):
                    lj = lines[j]
                    if lj.strip().startswith("}") and indent(lj) < ind:
                        break
                    # A push inside the skip itself, before it returns, is fine.
                    if indent(lj) > ind and PUSH.search(lj):
                        continue
                    if PUSH.search(lj):
                        out.append((i + 1, j + 1, "skip, then pushes"))
                        break
            elif not neg and re.search(r"\bif\b.*visible\(", l):
                depth, end = 0, None
                for j in range(i, min(len(lines), i + 300)):
                    depth += lines[j].count("{") - lines[j].count("}")
                    if depth == 0:
                        end = j
                        break
                if end is None or re.search(r"keep_hits|prev_\w*hits", " ".join(lines[i:end + 2])):
                    continue
                for j in range(i + 1, end):
                    if PUSH.search(lines[j]):
                        out.append((i + 1, j + 1, "pushes only when visible"))
                        break
        if re.search(r"\bclipped\(cv", l):
            depth = 0
            for j in range(i, min(len(lines), i + 200)):
                depth += lines[j].count("{") - lines[j].count("}") + lines[j].count("(") - lines[j].count(")")
                if j > i and PUSH.search(lines[j]):
                    before = " ".join(lines[max(0, i - 40):i + 3])
                    if "ran = true" not in before and "keep_hits" not in before:
                        out.append((i + 1, j + 1, "clipped closure pushes"))
                    break
                if depth <= 0 and j > i:
                    break
    return out


def main():
    n = 0
    for f in files(sys.argv[1:]):
        for a, b, what in scan(f):
            print(f"{f}:{a}: {what} (line {b})")
            n += 1
    print(f"{n} place(s) to review", file=sys.stderr)


if __name__ == "__main__":
    main()
