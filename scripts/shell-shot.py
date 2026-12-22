#!/usr/bin/env python3
"""Screenshots of the shell (wallpaper, bar, dock, a window, a menu) in a
private headless sway, to check how shadows and blur look.

    scripts/shell-shot.py [--compositor sway|swayfx] [--scale 2] [--out DIR]
                          [--click X,Y ...]

Plain sway runs on pixman, SwayFX on the GPU's render node (gles2), as in
scripts/click-test.py. Starts lite-background, lite-bar, lite-dock and
lite-calculator, shows the dock (the pointer rests on it), shoots
`shell.png`, then clicks each --click point (logical px; a bar menu, say) and
shoots `click-N.png`. Binaries from $CARGO_TARGET_DIR/release.
"""

import argparse
import importlib.util
import os
import subprocess
import time

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("click_test", os.path.join(HERE, "click-test.py"))
ct = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ct)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--compositor", choices=["sway", "swayfx"], default="swayfx")
    ap.add_argument("--scale", type=float, default=2.0)
    ap.add_argument("--size", default="")
    ap.add_argument("--out", default="/var/tmp/lite-shell-shot")
    ap.add_argument("--click", action="append", default=[])
    ap.add_argument("--conf", default="", help="extra lines for the compositor's config (try a setting)")
    a = ap.parse_args()
    fx = a.compositor == "swayfx"
    scale = int(a.scale) if a.scale == int(a.scale) else a.scale
    size = tuple(int(v) for v in (a.size or ("3072x1920" if scale == 2 else "1024x600")).split("x"))
    os.makedirs(a.out, exist_ok=True)
    sway = ct.Sway(fx, scale, size, a.conf.replace("\\n", "\n"))
    procs = []
    try:
        home = os.path.join(sway.dir, "home")
        os.makedirs(home, exist_ok=True)
        env = dict(sway.env, HOME=home, LITE_UI_RESERVE_TOP="30")
        for k in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "DBUS_SESSION_BUS_ADDRESS"):
            env.pop(k, None)
        if fx:
            env["LITE_COMPOSITOR"] = "swayfx"
        else:
            env.pop("LITE_COMPOSITOR", None)
        for name in ("lite-background", "lite-bar", "lite-dock", "lite-calculator"):
            log = open(os.path.join(a.out, f"{name}.log"), "w")
            procs.append(subprocess.Popen([os.path.join(ct.BIN, name)], env=env, stdout=log, stderr=log, stdin=subprocess.DEVNULL))
            time.sleep(0.6)
        time.sleep(1.5)
        lw, lh = sway.logical
        bot = ct.Bot(sway.env, sway.logical)
        try:
            # The pointer on the dock keeps it shown.
            bot.do("move %d %d" % (lw // 2, lh - 20))
            time.sleep(1.0)
            shot = lambda n: subprocess.run(["grim", os.path.join(a.out, n)], env=sway.env, check=True)
            shot("shell.png")
            for i, c in enumerate(a.click):
                x, y = (float(v) for v in c.split(","))
                bot.do("click %.1f %.1f 40" % (x, y))
                time.sleep(1.0)
                shot(f"click-{i + 1}.png")
        finally:
            bot.stop()
        print(a.out)
    finally:
        for p in procs:
            p.terminate()
        sway.stop()


if __name__ == "__main__":
    main()
