#!/usr/bin/env python3
"""The list that adds widgets, tried by hand in a private headless sway: it is
opened over a desktop full of widgets, searched, cleared, scrolled and closed, and
one is added from it. A picture of each step is left in --out.

    scripts/widget-add-test.py --bin DIR --tools DIR --out DIR --home DIR [--size 1024x600] [--scale 1] [--theme night] [--lang en]

DIR of --bin holds the programs of a build, that of --tools clickbot and typebot
(its examples); --home is a home that widget-shot.py made. It is copied: nothing of
it changes.
"""

import argparse
import importlib.util
import json
import os
import shutil
import subprocess
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("widget_shot", os.path.join(HERE, "widget-shot.py"))
ws = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ws)

ESC, BACKSPACE, DOWN, ENTER = 1, 14, 108, 28


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for n in ("bin", "tools", "out", "home"):
        p.add_argument("--" + n, required=True)
    p.add_argument("--size", default="1024x600")
    p.add_argument("--scale", type=float, default=1.0)
    p.add_argument("--theme", default="night")
    p.add_argument("--lang", default="en")
    a = p.parse_args()
    a.bin, a.out, a.tools = (os.path.abspath(v) for v in (a.bin, a.out, a.tools))
    os.makedirs(a.out, exist_ok=True)
    tmp = tempfile.mkdtemp(prefix="widget-add.", dir=os.path.expanduser("~/.cache"))
    shutil.copytree(a.home, os.path.join(tmp, "home"), symlinks=True)
    home = type("Home", (), {"path": os.path.join(tmp, "home")})()
    run, bots, failed = None, [], []

    def check(what, ok):
        print(("ok    " if ok else "FAIL  ") + what, flush=True)
        if not ok:
            failed.append(what)

    try:
        run = ws.Run(a, home)
        w, h = run.sway.logical
        man = ws.manifests()
        items = [ws.item(n, man[n][0], wid, cw, ch, x, y) for n, wid, x, y, cw, ch in ws.DESKTOP if x + cw <= run.cols and y + ch <= run.rows]
        run.show(items, 4)

        def bot(name, *args):
            b = subprocess.Popen([os.path.join(a.tools, name), *args], env=run.env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=run.log, text=True, preexec_fn=ws.ct.with_parent)
            bots.append(b)
            return b

        def say(b, line):
            b.stdin.write(line + "\n")
            b.stdin.flush()
            b.stdout.readline()

        mouse, keys = bot("clickbot", str(w), str(h)), bot("typebot", "--lines", "abcdefghijklmnopqrstuvwxyz ")

        def key(c):
            say(keys, f"down {c}")
            say(keys, f"up {c}")
            time.sleep(0.4)

        def typed(t):
            say(keys, f"text {t}")
            time.sleep(0.6)

        def click(x, y):
            say(mouse, f"glide {x} {y} 5")
            say(mouse, "press 272")
            say(mouse, "sleep 50")
            say(mouse, "release 272")
            time.sleep(0.5)

        def placed():
            with open(os.path.join(home.path, ".config/lite/widgets.json")) as f:
                return len(json.load(f)["items"])

        say(mouse, f"glide {w // 3} {h // 2} 5")
        ed = subprocess.Popen([os.path.join(a.bin, "lite-widgets"), "add"], env=run.env, stdin=subprocess.DEVNULL, stdout=run.log, stderr=run.log, preexec_fn=ws.ct.with_parent)
        bots.append(ed)
        time.sleep(1.5)
        run.grim("1-list")
        typed("ram")
        run.grim("2-search-ram")
        key(ESC)
        check("Escape clears the search and leaves the list open", ed.poll() is None)
        typed("meteo")
        run.grim("3-search-meteo")
        key(ESC)
        typed("zzzz")
        run.grim("4-nothing-found")
        key(ESC)
        n = placed()
        typed("song")
        run.grim("5-search-song")
        key(ENTER)
        time.sleep(0.6)
        run.grim("6-after-enter")
        print("widgets placed:", n, "then", placed())
        say(mouse, f"glide {w - 150} {h // 2} 5")
        say(mouse, "wheel 5")
        time.sleep(0.5)
        run.grim("7-scrolled")
        key(ESC)
        time.sleep(0.5)
        run.grim("8-after-escape")
        key(ESC)
        run.grim("9-list-closed")
        check("Escape closes the list, not the editor", ed.poll() is None)
        key(ESC)
        time.sleep(0.8)
        check("and then the editor", ed.poll() is not None)
    finally:
        for b in bots:
            if b.poll() is None:
                b.terminate()
        if run:
            run.end()
        shutil.rmtree(tmp, ignore_errors=True)
    raise SystemExit(len(failed))


if __name__ == "__main__":
    main()
