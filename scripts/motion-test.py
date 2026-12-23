#!/usr/bin/env python3
"""Looks at lite-ui's motion (ui/src/motion.rs) in a private headless sway.

    scripts/motion-test.py --bin DIR [--compositor sway|swayfx] [--size 1024x600]
                           [--scale 1] [--light] [--level simple|rich|off]
                           [--app lite-settings [ARG...]] [--out DIR] [--strip]
                           STEP...

Steps, in the app's window (logical pixels from the card's corner):

    NAME=X,Y        clicks there; the motion is the step called NAME
    NAME=key:K      types with wtype -k K (Escape, Return, ...)
    move:X,Y        only moves the pointer
    text:WORDS      types with wtype
    wait:MS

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
import time

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("click_test", os.path.join(HERE, "click-test.py"))
ct = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ct)
TICK = os.sysconf("SC_CLK_TCK")


def cpu(pid):
    with open(f"/proc/{pid}/stat") as f:
        v = f.read().rsplit(")", 1)[1].split()
    return (int(v[11]) + int(v[12])) * 1000 / TICK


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
    sway = ct.Sway(fx, scale, size, "output * bg #31465f solid_color")
    proc = bot = None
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
        os.environ["LITE_UI_TRACE"] = "1"
        if a.level:
            os.environ["LITE_UI_MOTION"] = a.level
        proc, log, env = ct.start_app(sway, a.app, fx, a.args.split())
        if a.clickbot:
            ct.BIN = os.path.dirname(os.path.dirname(os.path.abspath(a.clickbot)))
        bot = ct.Bot(sway.env, sway.logical)
        time.sleep(1.5 if not a.strip else 3)
        shot = lambda n: subprocess.run(["grim", "-t", "ppm", n], env=sway.env, check=True)
        c0 = cpu(proc.pid)
        time.sleep(2)
        print(f"idle: {cpu(proc.pid) - c0:.0f} ms of CPU in 2 s")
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
            if not key:
                x, y = (ox + float(what.split(",")[0]), oy + float(what.split(",")[1]))
                bot.do(f"move {x} {y}")
                time.sleep(0.3 if not a.strip else 1.2)
            n0, c0, s0 = len(log.lines()), cpu(proc.pid), cpu(sway.proc.pid)
            frames = []
            if a.strip:
                shot(f"{sway.dir}/f0.ppm")
                frames.append(f"{sway.dir}/f0.ppm")
            act = ["wtype", "-k", what[4:]] if key else None
            if act:
                subprocess.run(act, env=sway.env, check=True)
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
                  f"CPU app {cpu(proc.pid) - c0:.0f} sway {cpu(sway.proc.pid) - s0:.0f} ms, motion {motion}")
        for l in log.lines():
            if "panicked" in l:
                raise SystemExit(l)
    finally:
        if bot:
            bot.stop()
        if proc:
            proc.terminate()
            proc.wait(3)
        sway.stop()


def strip(frames, out, full):
    """The frames side by side, cut to the area that changed."""
    from PIL import Image, ImageChops

    pics = [Image.open(f).convert("RGB") for f in frames]
    box = None
    for p in pics[1:]:
        b = ImageChops.difference(pics[0], p).getbbox()
        if b:
            box = b if box is None else (min(box[0], b[0]), min(box[1], b[1]), max(box[2], b[2]), max(box[3], b[3]))
    if box is None:
        print("  nothing changed")
        return
    m = 12
    box = (0, 0, *pics[0].size) if full else (max(0, box[0] - m), max(0, box[1] - m), min(pics[0].width, box[2] + m), min(pics[0].height, box[3] + m))
    pics = [p.crop(box) for p in pics]
    w, h = pics[0].size
    cols = max(1, min(len(pics), 2400 // (w + 6)))
    rows = -(-len(pics) // cols)
    sheet = Image.new("RGB", (cols * (w + 6), rows * (h + 6)), (255, 0, 255))
    for i, p in enumerate(pics):
        sheet.paste(p, ((i % cols) * (w + 6), (i // cols) * (h + 6)))
    sheet.save(out)


if __name__ == "__main__":
    main()
