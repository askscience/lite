#!/usr/bin/env python3
"""Looks at lite-ui's motion (ui/src/motion.rs) in a private headless sway.

    scripts/motion-test.py --bin DIR [--compositor sway|swayfx] [--size 1024x600]
                           [--scale 1] [--light] [--level simple|rich|off]
                           [--app lite-settings [ARG...]] [--out DIR] [--strip]
                           STEP...

Steps, in the app's window (logical pixels from the card's corner):

    NAME=X,Y        clicks there; the motion is the step called NAME
    NAME=key:CODE   presses a key by its evdev code (1 is Escape, 28 Enter, 15 Tab)
    move:X,Y        only moves the pointer
    text:WORDS      types with wtype
    wait:MS
    NAME=shot       a picture of the screen, OUT/NAME.png

For each named step it prints what the app traced (LITE_UI_TRACE=1): frames of the
motion, its time, paint and upload times and the gaps between frames (p50, p95), and
the CPU time the app and the compositor used. With --strip the theme's motion runs
eight times slower and pictures taken meanwhile are laid side by side in
OUT/NAME.png, cut to what changed. Never touches the live session, makes no sound.
"""

import argparse
import importlib.util
import json
import os
import re
import subprocess
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("click_test", os.path.join(HERE, "click-test.py"))
ct = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ct)


def cpu(pid):
    """CPU time of all its threads so far, in ms."""
    total = 0
    for t in os.listdir(f"/proc/{pid}/task"):
        try:
            with open(f"/proc/{pid}/task/{t}/schedstat") as f:
                total += int(f.read().split()[0])
        except OSError:
            pass
    return total / 1e6


def pct(v, p):
    v = sorted(v)
    return v[min(len(v) - 1, int(len(v) * p))] if v else 0.0


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--bin", required=True)
    ap.add_argument("--clickbot", default="")
    ap.add_argument("--compositor", choices=["sway", "swayfx"], default="sway")
    ap.add_argument("--size", default="1024x600")
    ap.add_argument("--scale", type=float, default=1.0)
    ap.add_argument("--light", action="store_true")
    ap.add_argument("--level", default="")
    ap.add_argument("--app", default="lite-settings")
    ap.add_argument("--args", default="")
    ap.add_argument("--tell", default="", help="a message sent to the app once it runs (open appearance)")
    ap.add_argument("--home", default="", help="files copied into the private home")
    ap.add_argument("--out", default="/var/tmp/lite-motion")
    ap.add_argument("--strip", action="store_true")
    ap.add_argument("--theme", default="{}", help="more of theme.json")
    ap.add_argument("--full", action="store_true", help="strips of the whole window")
    ap.add_argument("steps", nargs="*")
    a = ap.parse_args()
    ct.BIN = os.path.abspath(a.bin)
    fx = a.compositor == "swayfx"
    scale = int(a.scale) if a.scale == int(a.scale) else a.scale
    size = tuple(int(v) for v in a.size.split("x"))
    os.makedirs(a.out, exist_ok=True)
    os.environ["LITE_UI_TRACE"] = "1"
    if a.level:
        os.environ["LITE_UI_MOTION"] = a.level
    sway = ct.Sway(fx, scale, size, "output * bg #31465f solid_color")
    proc = bot = keys = None
    try:
        conf = os.path.join(sway.dir, "home/.config/lite")
        os.makedirs(conf)
        if a.home:
            subprocess.run(["cp", "-a", a.home + "/.", os.path.join(sway.dir, "home")], check=True)
        theme = json.loads(a.theme)
        if a.light:
            theme["extends"] = "light"
        if a.strip:
            theme.setdefault("style", {})["animation_speed"] = 0.125
        with open(os.path.join(conf, "theme.json"), "w") as f:
            json.dump(theme, f)
        if a.tell:
            # A program that waits for a message to show its window.
            def ask():
                time.sleep(1)
                subprocess.run([os.path.join(os.path.abspath(a.bin), a.app), *a.tell.split()], env=sway.env)

            threading.Thread(target=ask, daemon=True).start()
        proc, log, env = ct.start_app(sway, a.app, fx, a.args.split())
        if a.clickbot:
            ct.BIN = os.path.dirname(os.path.dirname(os.path.abspath(a.clickbot)))
        bot = ct.Bot(sway.env, sway.logical)
        keys = ct.Bot.__new__(ct.Bot)
        keys.p = subprocess.Popen([os.path.join(ct.BIN, "examples", "typebot"), "--lines", "a"], env=sway.env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        time.sleep(1.5 if not a.strip else 3)
        shot = lambda n: subprocess.run(["grim", "-t", "ppm", n], env=sway.env, check=True)
        c0 = cpu(proc.pid)
        time.sleep(2)
        print(f"idle: {cpu(proc.pid) - c0:.2f} ms of CPU in 2 s")
        for step in a.steps:
            ox, oy = ct.card_origin(sway, a.app, log)
            if step.startswith("wait:"):
                time.sleep(int(step[5:]) / 1000)
                continue
            if step.startswith("move:"):
                x, y = (float(v) for v in step[5:].split(","))
                bot.do(f"move {ox + x} {oy + y}")
                time.sleep(0.4)
                continue
            if step.startswith("text:"):
                subprocess.run(["wtype", step[5:]], env=sway.env, check=True)
                time.sleep(0.5)
                continue
            name, what = step.split("=", 1)
            key = what.startswith("key:")
            if what == "shot":
                subprocess.run(["grim", os.path.join(a.out, name + ".png")], env=sway.env, check=True)
                continue
            if not key:
                x, y = (ox + float(what.split(",")[0]), oy + float(what.split(",")[1]))
                bot.do(f"move {x} {y}")
                time.sleep(0.3 if not a.strip else 1.2)
            n0, c0, s0 = len(log.lines()), cpu(proc.pid), cpu(sway.proc.pid)
            frames = []
            if a.strip:
                shot(f"{sway.dir}/f0.ppm")
                frames.append(f"{sway.dir}/f0.ppm")
            if key:
                keys.do(f"down {what[4:]}")
                keys.do(f"up {what[4:]}")
            else:
                bot.do("press")
                bot.do("release")
            if a.strip:
                t0 = time.time()
                for i in range(1, 9):
                    shot(f"{sway.dir}/f{i}.ppm")
                    frames.append(f"{sway.dir}/f{i}.ppm")
                    time.sleep(max(0, t0 + i * 0.19 - time.time()))
                time.sleep(0.8)
                shot(f"{sway.dir}/f9.ppm")
                frames.append(f"{sway.dir}/f9.ppm")
                strip(frames, os.path.join(a.out, name + ".png"), a.full)
            else:
                time.sleep(0.9)
            lines = log.lines()[n0:]
            paint, up, gap = [], [], []
            for l in lines:
                g = re.search(r"paint ([\d.]+) ms, upload \d+ px ([\d.]+) ms .*gap ([\d.]+) ms", l)
                if g:
                    p, u, w = (float(v) for v in g.groups())
                    paint.append(p + u)
                    if w < 200:
                        gap.append(w)
            motion = "; ".join(re.sub(r"^lite-ui: motion ", "", l) for l in lines if "lite-ui: motion" in l) or "-"
            print(f"{name}: {len(paint)} frames, work p50 {pct(paint, .5):.1f} p95 {pct(paint, .95):.1f} ms, gap p50 {pct(gap, .5):.1f} p95 {pct(gap, .95):.1f} ms, "
                  f"CPU app {cpu(proc.pid) - c0:.1f} sway {cpu(sway.proc.pid) - s0:.1f} ms, motion {motion}")
        for l in log.lines():
            if "panicked" in l:
                raise SystemExit(l)
    finally:
        if bot:
            bot.stop()
            keys.stop()
        if proc:
            proc.terminate()
            proc.wait(3)
        sway.stop()


def strip(frames, out, full):
    """The frames side by side, cut to the area that changed."""
    def read(f):
        with open(f, "rb") as h:
            kind, size, most = h.readline(), h.readline(), h.readline()
            w, h2 = (int(v) for v in size.split())
            assert kind.strip() == b"P6" and most.strip() == b"255"
            return w, h2, h.read()

    w, h, first = read(frames[0])
    x0, y0, x1, y1 = w, h, 0, 0
    for f in frames[1:]:
        px = read(f)[2]
        for y in range(h):
            a, b = first[y * w * 3:(y + 1) * w * 3], px[y * w * 3:(y + 1) * w * 3]
            if a == b:
                continue
            y0, y1 = min(y0, y), max(y1, y + 1)
            # The ends of what differs, by halving.
            lo, hi = 0, w
            while hi - lo > 1:
                m = (lo + hi) // 2
                lo, hi = (lo, m) if a[:m * 3] != b[:m * 3] else (m, hi)
            x0 = min(x0, lo)
            lo, hi = 0, w
            while hi - lo > 1:
                m = (lo + hi) // 2
                lo, hi = (m, hi) if a[m * 3:] != b[m * 3:] else (lo, m)
            x1 = max(x1, hi)
    if x1 <= x0:
        print("  nothing changed")
        return
    m = 12
    x0, y0, x1, y1 = (0, 0, w, h) if full else (max(0, x0 - m), max(0, y0 - m), min(w, x1 + m), min(h, y1 + m))
    cols = max(1, min(len(frames), 2400 // (x1 - x0 + 6)))
    subprocess.run(["montage", *frames, "-crop", f"{x1 - x0}x{y1 - y0}+{x0}+{y0}", "+repage", "-geometry", "+3+3", "-background", "magenta", "-tile", f"{cols}x", out], check=True)


if __name__ == "__main__":
    main()
