#!/usr/bin/env python3
"""Counts how many clicks a Lite app acts on, in a private headless sway.

    scripts/click-test.py [--compositor sway|swayfx] [--scale 1|1.5|2]
                          [--app calculator|music|capture|recorder|screenshot]
                          [--rounds N]

Starts its own headless sway (plain sway on pixman, or SwayFX on the GPU's
render node with gles2), runs the app with LITE_UI_TRACE_INPUT=1 and a private
HOME, and clicks with a virtual mouse (ui/examples/clickbot.rs, the
compositor's real seat through zwlr_virtual_pointer_v1) in several ways: slow
and quick clicks, touchpad taps with no motion before them, clicks while a
hover fade is running, clicks right after the window took focus. It then
counts the clicks the app reports as acted (`lite-ui input: acted ...`) and
prints `registered/injected` for each pattern. Exit status 1 when one is lost.
Capture, Recorder and Screenshot report their targets themselves (`debug
hits`, lite_ui::hitmap); Recorder and Screenshot need a library to click:
LITE_CLICK_FIXTURES names a home whose files are copied into the private one.

Never touches the live session: its own runtime dir, no real input devices.
The app binaries come from $CARGO_TARGET_DIR (default ~/.cache/lite-main-target)
/release; build them first:
    cargo build --release -p lite-ui --example clickbot -p lite-calculator -p lite-music
"""

import argparse
import ctypes
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TARGET = os.environ.get("CARGO_TARGET_DIR", os.path.expanduser("~/.cache/lite-main-target"))
BIN = os.path.join(TARGET, "release")
SWAYFX = "/usr/lib/lite/swayfx/bin/sway"


def render_node(driver):
    for d in sorted(os.listdir("/dev/dri")):
        if not d.startswith("renderD"):
            continue
        try:
            with open(f"/sys/class/drm/{d}/device/uevent") as f:
                if f"DRIVER={driver}" in f.read():
                    return f"/dev/dri/{d}"
        except OSError:
            pass
    return None


def with_parent():
    """For preexec_fn: the child ends with this process, also when it is killed."""
    ctypes.CDLL(None).prctl(1, signal.SIGTERM, 0, 0, 0)  # PR_SET_PDEATHSIG


class Sway:
    def __init__(self, fx, scale, size, extra=""):
        self.dir = tempfile.mkdtemp(prefix="sway-test.")
        os.chmod(self.dir, 0o700)
        w, h = size
        conf = [
            "xwayland disable",
            "default_border none",
            "default_floating_border none",
            'for_window [app_id="^lite-"] border none, floating enable',
            f"output * scale {scale} mode {w}x{h}",
        ]
        if fx:
            with open(os.path.join(ROOT, "session/sway-swayfx.conf")) as f:
                conf.append(f.read())
        if extra:
            conf.append(extra)
        with open(os.path.join(self.dir, "sway.conf"), "w") as f:
            f.write("\n".join(conf) + "\n")
        env = dict(os.environ, XDG_RUNTIME_DIR=self.dir, WLR_BACKENDS="headless", WLR_LIBINPUT_NO_DEVICES="1")
        env.pop("WAYLAND_DISPLAY", None)
        env.pop("SWAYSOCK", None)
        if fx:
            env["WLR_RENDERER"] = "gles2"
            node = render_node("i915") or render_node("amdgpu")
            if node:
                env["WLR_RENDER_DRM_DEVICE"] = node
        else:
            # games-test.py --hardware: a card's buffers need a card's renderer.
            env["WLR_RENDERER"] = os.environ.get("LITE_TEST_RENDERER", "pixman")
        self.log = open(os.path.join(self.dir, "sway.log"), "w")
        self.proc = subprocess.Popen([SWAYFX if fx else "sway", "-c", os.path.join(self.dir, "sway.conf")], env=env, stdout=self.log, stderr=self.log, stdin=subprocess.DEVNULL, start_new_session=True, preexec_fn=with_parent)
        for _ in range(100):
            socks = [s for s in os.listdir(self.dir) if s.startswith("sway-ipc.")]
            if socks and os.path.exists(os.path.join(self.dir, "wayland-1")):
                break
            time.sleep(0.1)
        else:
            raise SystemExit(f"sway did not start: {self.dir}/sway.log")
        self.env = dict(env, WAYLAND_DISPLAY=os.path.join(self.dir, "wayland-1"), SWAYSOCK=os.path.join(self.dir, socks[0]))
        self.logical = (round(w / scale), round(h / scale))

    def msg(self, *args):
        return subprocess.run(["swaymsg", *args], env=self.env, capture_output=True, text=True).stdout

    def window(self, app_id):
        def walk(n):
            if n.get("app_id") == app_id:
                return n
            for c in n.get("nodes", []) + n.get("floating_nodes", []):
                r = walk(c)
                if r:
                    return r
            return None

        return walk(json.loads(self.msg("-t", "get_tree", "-r")))

    def stop(self):
        self.proc.terminate()
        try:
            self.proc.wait(3)
        except subprocess.TimeoutExpired:
            self.proc.kill()
        shutil.rmtree(self.dir, ignore_errors=True)


class Bot:
    def __init__(self, env, extent):
        self.p = subprocess.Popen([os.path.join(BIN, "examples", "clickbot"), str(extent[0]), str(extent[1])], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def do(self, line):
        self.p.stdin.write(line + "\n")
        self.p.stdin.flush()
        self.p.stdout.readline()

    def stop(self):
        self.p.stdin.close()
        self.p.wait(3)


class AppLog:
    def __init__(self, path):
        self.path = path

    def lines(self):
        with open(self.path, errors="replace") as f:
            return f.read().splitlines()

    def acted(self, kind="acted"):
        return sum(1 for l in self.lines() if "lite-ui input: " + kind in l)

    def margin(self):
        m = None
        for l in self.lines():
            g = re.search(r"window \d+ card (\d+)x(\d+) margin (\d+)", l)
            if g:
                m = tuple(int(x) for x in g.groups())
        return m


def start_app(sway, name, fx, args=()):
    home = os.path.join(sway.dir, "home")
    os.makedirs(home, exist_ok=True)
    # No sound, ever: a null sink and a stub lite-voice first on the PATH.
    stub = os.path.join(sway.dir, "stub")
    os.makedirs(stub, exist_ok=True)
    with open(os.path.join(stub, "lite-voice"), "w") as f:
        f.write("#!/bin/sh\nexit 0\n")
    os.chmod(os.path.join(stub, "lite-voice"), 0o755)
    env = dict(sway.env, HOME=home, LITE_UI_TRACE_INPUT="1", LITE_AUDIO="null", LITE_AUDIO_IN="null", PATH=stub + ":" + os.environ.get("PATH", ""))
    for k in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "DBUS_SESSION_BUS_ADDRESS"):
        env.pop(k, None)
    if fx:
        env["LITE_COMPOSITOR"] = "swayfx"
    else:
        env.pop("LITE_COMPOSITOR", None)
    log = os.path.join(sway.dir, f"{name}.log")
    proc = subprocess.Popen([os.path.join(BIN, name), *args], env=env, stdout=subprocess.DEVNULL, stderr=open(log, "w"), stdin=subprocess.DEVNULL)
    for _ in range(100):
        w = sway.window(name)
        if w and AppLog(log).margin():
            break
        time.sleep(0.1)
    else:
        raise SystemExit(f"{name} did not open a window: {log}")
    time.sleep(0.5)
    return proc, AppLog(log), env


def card_origin(sway, name, log):
    r = sway.window(name)["rect"]
    _, _, m = log.margin()
    return r["x"] + m, r["y"] + m


def patterns(bot, targets, rounds, away, prep=lambda: None):
    """Clicks on `targets` (screen points) in several ways; yields (name, count).
    `prep` runs before each click (puts the app back where the targets are)."""
    real_do = bot.do

    def do(line):
        if line.startswith(("click", "tap", "press")):
            prep()
        real_do(line)

    bot.do = do
    # Slow clicks: a glide in, a 90 ms press.
    for i in range(rounds):
        bot.do("click %.1f %.1f 90" % targets[i % len(targets)])
    yield "slow", rounds
    # Quick clicks: 15 ms presses, 40 ms apart.
    for i in range(rounds):
        bot.do("click %.1f %.1f 15" % targets[i % len(targets)])
        bot.do("sleep 40")
    yield "quick", rounds
    # Touchpad taps: a jump and a click in the same frame, no motion between.
    for i in range(rounds):
        bot.do("tap %.1f %.1f" % targets[i % len(targets)])
        bot.do("sleep 30")
    yield "tap", rounds
    # Clicks while the hover fade of the last target still runs (it fades out
    # over a few frames) and the new one fades in.
    for i in range(rounds):
        bot.do("move %.1f %.1f" % targets[(i + 1) % len(targets)])
        bot.do("sleep 20")
        bot.do("click %.1f %.1f 30" % targets[i % len(targets)])
    yield "during-fade", rounds
    # Clicks that come in from outside the window (enter, then press at once).
    for i in range(rounds):
        bot.do("move %.1f %.1f" % away)
        bot.do("sleep 20")
        bot.do("tap %.1f %.1f" % targets[i % len(targets)])
        bot.do("sleep 30")
    yield "from-outside", rounds
    # A slight drag during the click (a hand on a touchpad): 6 px sideways.
    for i in range(rounds):
        x, y = targets[i % len(targets)]
        bot.do("move %.1f %.1f" % (x - 3, y))
        bot.do("press")
        bot.do("glide %.1f %.1f 3" % (x + 3, y))
        bot.do("release")
        bot.do("sleep 30")
    yield "wobble", rounds
    bot.do = real_do


def run_pattern_counts(bot, log, targets, rounds, away, settle=0.25, prep=lambda: None, kind="acted"):
    results = []
    before = log.acted(kind)
    for name, n in patterns(bot, targets, rounds, away, prep):
        time.sleep(settle)
        now = log.acted(kind)
        results.append((name, now - before, n))
        before = now
    return results


def calculator(sway, fx, rounds):
    proc, log, _ = start_app(sway, "lite-calculator", fx)
    try:
        cw, ch, _ = log.margin()
        ox, oy = card_origin(sway, "lite-calculator", log)
        # Keypad layout (apps/calculator/src/main.rs, basic mode).
        pad = (12.0, 46.0 + 96.0 + 10.0)
        pw, ph = cw - 24.0, max(ch - 12.0 - pad[1], 120.0)
        kw, kh = (pw - 4 * 7.0) / 5, max((ph - 4 * 7.0) / 5, 30.0)

        def key(ri, ci):
            return (ox + pad[0] + ci * (kw + 7) + kw / 2, oy + pad[1] + ri * (kh + 7) + kh / 2)

        # Digits only: 1 2 3 4 5 6 7 8 9 (a click on none of them acts on nothing).
        targets = [key(3, 0), key(3, 1), key(3, 2), key(2, 0), key(2, 1), key(2, 2), key(1, 0), key(1, 1), key(1, 2)]
        bot = Bot(sway.env, sway.logical)
        away = (ox - 40 if ox > 60 else ox + cw + 40, oy + ch / 2)
        try:
            bot.do("move %.1f %.1f" % away)
            res = run_pattern_counts(bot, log, targets, rounds, away)
            # The header stands for a title bar: clicks there leave the window
            # where it is, a drag moves it.
            hx, hy = ox + cw / 2 - 30, oy + 23
            before = sway.window("lite-calculator")["rect"]
            for _ in range(5):
                bot.do("click %.1f %.1f 60" % (hx, hy))
            time.sleep(0.3)
            still = sway.window("lite-calculator")["rect"]
            res.append(("header-click-stays", int(still == before), 1))
            bot.do("move %.1f %.1f" % (hx, hy))
            bot.do("press")
            bot.do("glide %.1f %.1f 12" % (hx + 80, hy + 40))
            bot.do("release")
            time.sleep(0.3)
            moved = sway.window("lite-calculator")["rect"]
            # It lags by the few pixels the pointer moved before the move started.
            dx, dy = moved["x"] - before["x"], moved["y"] - before["y"]
            print(f"header drag of 80,40 moved the window {dx},{dy}")
            res.append(("header-drag-moves", int(abs(dx - 80) <= 12 and abs(dy - 40) <= 12), 1))
        finally:
            bot.stop()
        return res, log
    finally:
        proc.terminate()


def music(sway, fx, rounds, chips=False):
    """The section tabs in the bar, or (`chips`) the chips on Home, put back
    on Home before each click (a chip may open another section)."""
    proc, log, env = start_app(sway, "lite-music", fx)
    try:
        ox, oy = card_origin(sway, "lite-music", log)
        send = lambda *a: subprocess.run([os.path.join(BIN, "lite-music"), *a], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        send("debug", "hits")
        time.sleep(0.3)
        found = []
        what = "Chip" if chips else "Section"
        for l in log.lines():
            g = re.search(what + r"\((\d+)(?:, (\d+))?\) ([\d.]+) ([\d.]+) ([\d.]+) ([\d.]+)", l)
            if g and l.startswith("lite-music hit"):
                b, i, x, y, w, h = g.groups()
                found.append(((int(b), int(i or 0)), ox + float(x) + float(w) / 2, oy + float(y) + float(h) / 2))
        if not found:
            raise SystemExit(f"lite-music shows no {what}: {log.path}")
        targets = [(x, y) for _, x, y in sorted(set(found))]
        cw, ch, _ = log.margin()
        bot = Bot(sway.env, sway.logical)
        away = (ox - 40 if ox > 60 else ox + cw + 40, oy + ch / 2)

        def home():
            send("debug", "section", "home")
            time.sleep(0.15)

        try:
            bot.do("move %.1f %.1f" % away)
            if chips:
                res = run_pattern_counts(bot, log, targets, rounds, away, settle=0.4, prep=home, kind="acted chip")
            else:
                res = run_pattern_counts(bot, log, targets, rounds, away, settle=0.4)
        finally:
            bot.stop()
        return res, log
    finally:
        proc.terminate()


def app_hits(sway, log, env, name):
    """The targets `name` reports (`debug hits`, lite_ui::hitmap): {target: center}."""
    ox, oy = card_origin(sway, name, log)
    subprocess.run([os.path.join(BIN, name), "debug", "hits"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(0.4)
    found = {}
    for l in log.lines():
        g = re.match(r"^" + re.escape(name) + r" hit (.+) (-?[\d.]+) (-?[\d.]+) ([\d.]+) ([\d.]+)$", l)
        if g:
            k, x, y, w, h = g.groups()
            found[k] = (ox + float(x) + float(w) / 2, oy + float(y) + float(h) / 2)
    return found


def ported(sway, fx, rounds, app):
    """lite-screenshot, lite-recorder or lite-capture: clicks on targets that act
    without leaving the window (a list row, the editor's tools, the source and
    sound toggles, the player's skip buttons)."""
    name = "lite-" + app
    home = os.path.join(sway.dir, "home")
    # A home with a recording and a screenshot in the libraries
    # (LITE_CLICK_FIXTURES, a copy of a test home).
    fixtures = os.environ.get("LITE_CLICK_FIXTURES")
    if app in ("recorder", "screenshot"):
        if not fixtures:
            raise SystemExit(f"{name} needs LITE_CLICK_FIXTURES: a home with a {app} library")
        shutil.copytree(fixtures, home, dirs_exist_ok=True)
    proc, log, env = start_app(sway, name, fx)
    try:
        hits = app_hits(sway, log, env, name)
        if app in ("recorder", "screenshot"):
            # Open the first item, then ask again: the editor or player shows.
            row = next((v for k, v in hits.items() if k.startswith("Row(")), None)
            if not row:
                raise SystemExit(f"{name} lists nothing: {log.path}")
            bot = Bot(sway.env, sway.logical)
            bot.do("click %.1f %.1f 60" % row)
            bot.stop()
            time.sleep(0.6)
            hits = app_hits(sway, log, env, name)
        want = {
            "capture": ["Screen", "Window", "Region", "Mic", "Desktop", "Cursor"],
            "recorder": ["Row(0)", "Back10", "Fwd10"],
            "screenshot": ["Row(0)"],
        }[app]
        targets = [hits[k] for k in want if k in hits]
        if app == "screenshot":
            targets += [v for k, v in hits.items() if k.startswith("Ed(Tool")]
        if len(targets) < 2:
            raise SystemExit(f"{name}: too few targets in {sorted(hits)}: {log.path}")
        print(f"{name} targets: {len(targets)} of {sorted(hits)}")
        cw, ch, _ = log.margin()
        ox, oy = card_origin(sway, name, log)
        bot = Bot(sway.env, sway.logical)
        away = (ox - 40 if ox > 60 else ox + cw + 40, oy + ch / 2)
        try:
            bot.do("move %.1f %.1f" % away)
            res = run_pattern_counts(bot, log, targets, rounds, away, settle=0.4)
        finally:
            bot.stop()
        return res, log
    finally:
        proc.terminate()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--compositor", choices=["sway", "swayfx"], default="sway")
    ap.add_argument("--scale", type=float, default=1.0)
    ap.add_argument("--app", choices=["calculator", "music", "music-chips", "screenshot", "recorder", "capture"], default="calculator")
    ap.add_argument("--rounds", type=int, default=30)
    ap.add_argument("--size", default="1920x1080")
    ap.add_argument("--keep-log", action="store_true")
    a = ap.parse_args()
    fx = a.compositor == "swayfx"
    if fx and not os.path.exists(SWAYFX):
        raise SystemExit(f"no SwayFX at {SWAYFX}")
    size = tuple(int(v) for v in a.size.split("x"))
    scale = int(a.scale) if a.scale == int(a.scale) else a.scale
    sway = Sway(fx, scale, size)
    lost = False
    try:
        if a.app == "calculator":
            res, log = calculator(sway, fx, a.rounds)
        elif a.app in ("screenshot", "recorder", "capture"):
            res, log = ported(sway, fx, a.rounds, a.app)
        else:
            res, log = music(sway, fx, a.rounds, chips=a.app == "music-chips")
        total = (0, 0)
        for name, got, n in res:
            print(f"{a.app} {a.compositor} scale {scale} {name}: {got}/{n}")
            total = (total[0] + got, total[1] + n)
            lost |= got != n
        print(f"{a.app} {a.compositor} scale {scale} total: {total[0]}/{total[1]}")
        if a.keep_log:
            dst = f"/var/tmp/click-test-{a.app}-{a.compositor}-{scale}.log"
            shutil.copy(log.path, dst)
            print("log:", dst)
    finally:
        sway.stop()
    sys.exit(1 if lost else 0)


if __name__ == "__main__":
    main()
