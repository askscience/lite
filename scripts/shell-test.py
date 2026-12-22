#!/usr/bin/env python3
"""The shell's panels in a private headless sway: the overview, the clipboard's
history, the launcher, the power menu's question, the desktop's menu, the sound and
light keys' card, Settings. A picture of each is left in --out.

    scripts/shell-test.py --bin DIR [--size 1024x600] [--scale 1] [--out DIR] [PART...]

DIR holds the programs of a build (the artifacts of the check workflow, see
docs/development.md). Its own runtime folder, home and D-Bus: nothing reaches the
session it is started from, nothing plays, no program is killed by name.
"""

import argparse
import importlib.util
import json
import os
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("click_test", os.path.join(HERE, "click-test.py"))
ct = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ct)
PARTS = ["overview", "clipboard", "launcher", "power", "desktop", "keys", "settings"]


PACTL = r"""#!/bin/sh
case "$1 $2" in
"info ") echo "Server Name: PulseAudio (test)"; echo "Default Sink: out"; echo "Default Source: in" ;;
"list sinks") printf 'Sink #1\n\tState: IDLE\n\tName: out\n\tDescription: Speaker\n\tMute: %s\n\tVolume: mono: 0 / %s%% / 0 dB\n' "$(cat @/mute)" "$(cat @/vol)" ;;
"list sources") printf 'Source #1\n\tState: IDLE\n\tName: in\n\tDescription: Microphone\n\tMute: no\n\tVolume: mono: 0 / 40%% / 0 dB\n' ;;
"set-sink-volume "*) echo "${3%\%}" > @/vol ;;
"set-sink-mute "*) [ "$3" = 1 ] && echo yes > @/mute || echo no > @/mute ;;
"subscribe "*) exec sleep 1000 ;;
*) exit 1 ;;
esac
"""


class Shell:
    def __init__(self, a):
        self.bin, self.out = os.path.abspath(a.bin), a.out
        os.makedirs(self.out, exist_ok=True)
        size = tuple(int(v) for v in a.size.split("x"))
        self.sway = ct.Sway(False, a.scale, size, extra="seat seat0 fallback true\nfocus_follows_mouse no")
        self.w, self.h = self.sway.logical
        run = self.sway.dir
        self.home = os.path.join(run, "home")
        os.makedirs(os.path.join(self.home, ".config/lite"))
        stub = os.path.join(run, "stub")
        os.makedirs(stub)
        for name in ("lite-voice", "amixer", "systemctl", "loginctl", "doas", "sudo"):
            # No sound, no power action: whatever is asked, nothing happens.
            with open(os.path.join(stub, name), "w") as f:
                f.write(f'#!/bin/sh\necho "{name} $*" >> "{run}/stub.log"\nexit 1\n')
            os.chmod(os.path.join(stub, name), 0o755)
        # A sound server and lights of the test's own: nothing of the machine changes.
        with open(os.path.join(stub, "pactl"), "w") as f:
            f.write(PACTL.replace("@", run))
        os.chmod(os.path.join(stub, "pactl"), 0o755)
        for f, v in {"vol": "60", "mute": "no", "class/backlight/panel/brightness": "50", "class/backlight/panel/max_brightness": "100", "class/leds/x::kbd_backlight/brightness": "1", "class/leds/x::kbd_backlight/max_brightness": "3"}.items():
            os.makedirs(os.path.dirname(os.path.join(run, f)), exist_ok=True)
            with open(os.path.join(run, f), "w") as o:
                o.write(v)
        self.env = dict(self.sway.env, HOME=self.home, LITE_AUDIO="null", LITE_AUDIO_IN="null", LITE_LANG="en", PULSE_SERVER="none", LITE_SYS_CLASS=os.path.join(run, "class"), PATH=f"{stub}:{self.bin}:{os.environ['PATH']}")
        for k in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_SESSION_ID", "LITE_COMPOSITOR"):
            self.env.pop(k, None)
        self.log = open(os.path.join(self.out, "shell.log"), "w")
        self.procs = []
        self.failed = 0
        for kind, var in (("session", "DBUS_SESSION_BUS_ADDRESS"), ("system", "DBUS_SYSTEM_BUS_ADDRESS")):
            p = subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--print-address=1", f"--address=unix:path={run}/{kind}.bus"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, preexec_fn=ct.with_parent)
            self.procs.append(p)
            self.env[var] = p.stdout.readline().strip()
        for k in ("WAYLAND_DISPLAY", "SWAYSOCK", "XDG_RUNTIME_DIR"):
            assert self.env[k].startswith(run), k
        self.mouse = self.pipe("examples/clickbot", str(self.w), str(self.h))
        self.keys = self.pipe("examples/typebot", "--lines", "abcdefghijklmnopqrstuvwxyz0123456789 ")

    def pipe(self, name, *args):
        p = subprocess.Popen([os.path.join(self.bin, name), *args], env=self.env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.log, text=True, preexec_fn=ct.with_parent)
        self.procs.append(p)
        return p

    def start(self, name, *args):
        p = subprocess.Popen([os.path.join(self.bin, name), *args], env=self.env, stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log, preexec_fn=ct.with_parent)
        self.procs.append(p)
        return p

    def tell(self, name, *args):
        return subprocess.run([os.path.join(self.bin, name), *args], env=self.env, stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log, timeout=10).returncode

    def say(self, p, line):
        p.stdin.write(line + "\n")
        p.stdin.flush()
        p.stdout.readline()

    def click(self, x, y, button=272):
        self.say(self.mouse, f"glide {x} {y} 5")
        self.say(self.mouse, f"press {button}")
        self.say(self.mouse, "sleep 50")
        self.say(self.mouse, f"release {button}")
        time.sleep(0.35)

    def key(self, *codes):
        for c in codes:
            self.say(self.keys, f"down {c}")
        for c in reversed(codes):
            self.say(self.keys, f"up {c}")
        time.sleep(0.3)

    def type(self, text):
        self.say(self.keys, f"text {text}")
        time.sleep(0.4)

    def shot(self, name):
        subprocess.run(["grim", os.path.join(self.out, name + ".png")], env=self.env, check=False)

    def windows(self):
        """app_id -> (workspace, focused)"""
        found = {}

        def walk(n, ws):
            ws = n["name"] if n.get("type") == "workspace" else ws
            if n.get("app_id"):
                found[n["app_id"]] = (ws, n["focused"])
            for c in n.get("nodes", []) + n.get("floating_nodes", []):
                walk(c, ws)

        walk(json.loads(self.sway.msg("-t", "get_tree", "-r")), None)
        return found

    def until(self, f, limit=5.0):
        end = time.time() + limit
        while time.time() < end:
            if f():
                return True
            time.sleep(0.05)
        return False

    def check(self, what, ok):
        self.failed += not ok
        print(("ok      " if ok else "FAILED  ") + what, flush=True)

    def cost(self, name, p, seconds=5):
        def ticks():
            with open(f"/proc/{p.pid}/stat") as f:
                s = f.read().rsplit(")", 1)[1].split()
            return int(s[11]) + int(s[12])

        with open(f"/proc/{p.pid}/smaps_rollup") as f:
            mem = {l.split(":")[0]: int(l.split()[1]) for l in f if l.startswith(("Pss:", "Rss:", "Anonymous:"))}
        t = ticks()
        time.sleep(seconds)
        self.check(f"{name}: nothing to do, no CPU ({ticks() - t} ticks in {seconds} s; {mem['Pss']} kB PSS, {mem['Anonymous']} kB of its own)", ticks() - t <= 1)

    def end(self):
        for p in reversed(self.procs):
            if p.poll() is None:
                p.terminate()
        for p in self.procs:
            try:
                p.wait(3)
            except subprocess.TimeoutExpired:
                p.kill()
        self.sway.stop()


def apps(s):
    """Three windows on two workspaces."""
    for ws, name in (("1", "lite-calculator"), ("1", "lite-notes"), ("2", "lite-calendar")):
        if name in s.windows():
            continue
        s.sway.msg(f"workspace {ws}")
        s.start(name)
        s.check(f"{name} is open", s.until(lambda: name in s.windows()))
        time.sleep(0.6)
    s.sway.msg("workspace 1")
    time.sleep(0.3)


def overview(s):
    apps(s)
    p = s.start("lite-overview")
    time.sleep(0.5)
    s.tell("lite-overview", "open")
    time.sleep(1)
    s.shot("overview")
    s.type("calen")
    s.shot("overview-search")
    s.key(28)
    s.check("typing and Enter go to the window found", s.until(lambda: s.windows()["lite-calendar"] == ("2", True)))
    s.tell("lite-overview", "open")
    time.sleep(0.8)
    s.key(106)
    s.shot("overview-second-workspace")
    s.key(29, 4)
    s.check("Ctrl+3 sends the chosen window to workspace 3", s.until(lambda: "3" in [w for w, _ in s.windows().values()]))
    time.sleep(0.5)
    s.shot("overview-moved")
    s.key(1)
    time.sleep(0.5)
    s.shot("overview-closed")
    s.tell("lite-overview", "open")
    time.sleep(0.8)
    n = len(s.windows())
    s.key(111)
    s.check("Delete closes the chosen window", s.until(lambda: len(s.windows()) == n - 1))
    s.key(1)
    s.cost("the overview, closed", p)


def clipboard(s):
    p = s.start("lite-clipboard")
    time.sleep(0.6)

    def copy(*args, data=None):
        c = subprocess.Popen(["wl-copy", "--foreground", *args], env=s.env, stdin=subprocess.PIPE, stdout=s.log, stderr=s.log, preexec_fn=ct.with_parent)
        s.procs.append(c)
        c.stdin.write(data)
        c.stdin.close()
        time.sleep(0.5)
        return c

    def paste():
        return subprocess.run(["wl-paste", "-n"], env=s.env, capture_output=True, timeout=5).stdout

    first = copy(data=b"the first words copied")
    copy(data=b"https://example.org/a/long/address")
    copy("--type", "x-kde-passwordManagerHint", data=b"secret")
    picture = os.path.join(s.out, "copied.png")
    subprocess.run(["grim", "-g", "0,0 400x240", picture], env=s.env, check=True)
    with open(picture, "rb") as f:
        last = copy("--type", "image/png", data=f.read())
    os.remove(picture)
    s.tell("lite-clipboard", "toggle")
    time.sleep(1)
    s.shot("clipboard")
    s.type("first")
    s.shot("clipboard-search")
    s.key(28)
    time.sleep(0.5)
    s.check("Enter copies what was found", paste() == b"the first words copied")
    s.check("the program that copied it is long gone", first.poll() is not None or first.terminate() is None)
    s.check("and the copy is still there", paste() == b"the first words copied")
    last.terminate()
    s.tell("lite-clipboard", "clear")
    time.sleep(0.4)
    s.tell("lite-clipboard", "open")
    time.sleep(0.6)
    s.shot("clipboard-cleared")
    s.key(1)
    s.cost("the clipboard's history, closed", p)
    c = copy(data=b"one that its program takes along")
    c.terminate()
    s.check("a copy outlives its program", s.until(lambda: paste() == b"one that its program takes along"))


def launcher(s):
    apps(s)
    p = s.start("lite-launcher")
    time.sleep(0.5)
    # Entries of its own: the installed ones differ from machine to machine.
    d = os.path.join(s.home, ".local/share/applications")
    os.makedirs(d, exist_ok=True)
    for i, name in enumerate(["calculator", "notes", "calendar"] + [f"test{i}" for i in range(40)]):
        with open(os.path.join(d, f"lite-{name}.desktop"), "w") as f:
            f.write(f"[Desktop Entry]\nType=Application\nName={name.capitalize()}\nExec=lite-{name}\nIcon=lite-{name}\n")
    s.tell("lite-launcher", "open")
    time.sleep(0.8)
    s.shot("launcher")
    for _ in range(12):
        s.key(108)
    s.shot("launcher-down")
    s.key(1)
    s.tell("lite-launcher", "open")
    time.sleep(0.5)
    s.type("calendar")
    s.shot("launcher-search")
    s.key(28)
    s.check("a running app's window comes forward", s.until(lambda: s.windows()["lite-calendar"][1]))
    s.check("without a second copy", sum(n == "lite-calendar" for n in s.windows()) == 1)
    before = s.windows()
    s.sway.msg("workspace 1")
    s.tell("lite-overview", "next")
    time.sleep(0.3)
    a = [n for n, w in s.windows().items() if w[1]]
    s.tell("lite-overview", "next")
    time.sleep(0.3)
    b = [n for n, w in s.windows().items() if w[1]]
    s.check(f"Alt+Tab goes round the windows ({a} {b})", len(before) > 2 and a != b)
    s.cost("the launcher, closed", p)


def power(s):
    p = s.start("lite-power")
    time.sleep(0.5)
    s.tell("lite-power", "open")
    time.sleep(0.8)
    s.shot("power")
    s.key(103)
    s.key(28)
    s.shot("power-question")
    s.key(1)
    s.shot("power-no")
    with open(os.path.join(s.sway.dir, "stub.log"), "a+") as f:
        f.seek(0)
        s.check("nothing was run", "poweroff" not in f.read())
    s.key(1)
    s.cost("the power menu, closed", p)


def desktop(s):
    for w in list(s.windows()):
        s.sway.msg(f'[app_id="{w}"] kill')
    p = s.start("lite-background")
    time.sleep(0.8)
    s.click(300, 200, 273)
    s.shot("desktop-menu")
    s.click(900, 560)
    s.shot("desktop")
    # A picture as the wallpaper.
    pic = os.path.join(s.sway.dir, "picture.ppm")
    subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=2400x1200", "-frames:v", "1", pic[:-3] + "png"], check=True)
    s.check("a picture becomes the wallpaper", s.tell("lite-background", "picture", pic[:-3] + "png") == 0)
    time.sleep(1)
    s.shot("desktop-picture")
    s.check("a file that is no picture is refused", s.tell("lite-background", "picture", "/etc/hostname") != 0)
    s.cost("the background", p)


def keys(s):
    p = s.start("lite-quick")
    time.sleep(0.5)
    for what in (("volume", "up"), ("volume", "mute"), ("brightness", "down"), ("keyboard", "up")):
        s.tell("lite-quick", *what)
        time.sleep(0.25)
        s.shot("keys-" + "-".join(what))
    read = lambda f: open(os.path.join(s.sway.dir, f)).read().strip()
    s.check(f"the keys change the sound and the lights ({read('vol')} {read('mute')} {read('class/backlight/panel/brightness')} {read('class/leds/x::kbd_backlight/brightness')})", read("vol") == "65" and read("mute") == "yes" and int(read("class/backlight/panel/brightness")) < 50 and int(read("class/leds/x::kbd_backlight/brightness")) > 1)
    time.sleep(2.5)
    s.shot("keys-gone")
    for menu in ("battery", "calendar", "network", "bluetooth"):
        s.tell("lite-quick", "open", menu)
        time.sleep(1)
        s.shot("menu-" + menu)
        s.key(1)
    s.cost("the menus, closed", p)


def settings(s):
    s.start("lite-settings")
    time.sleep(0.6)
    for cat in ("desktop", "display", "language", "appearance"):
        s.tell("lite-settings", "open", cat)
        time.sleep(0.9)
        s.shot(f"settings-{cat}")
        for i in range(1, 6 if cat != "language" else 1):
            s.tell("lite-settings", "debug", "scroll", "380")
            time.sleep(0.5)
            s.shot(f"settings-{cat}-{i}")
    s.tell("lite-settings", "background")
    time.sleep(0.9)
    s.shot("settings-background")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", required=True)
    ap.add_argument("--out", default="/var/tmp/lite-shell-test")
    ap.add_argument("--size", default="1024x600")
    ap.add_argument("--scale", type=float, default=1)
    ap.add_argument("parts", nargs="*", choices=PARTS + [[]])
    a = ap.parse_args()
    s = Shell(a)
    try:
        for p in a.parts or PARTS:
            print(f"-- {p}", flush=True)
            globals()[p](s)
    finally:
        s.end()
    print(f"{s.failed} failed; pictures in {s.out}")
    sys.exit(1 if s.failed else 0)


if __name__ == "__main__":
    main()
