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
import socket
import struct
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("click_test", os.path.join(HERE, "click-test.py"))
ct = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ct)
PARTS = ["overview", "clipboard", "launcher", "power", "desktop", "moving", "theme", "keys", "settings"]


PACTL = r"""#!/bin/sh
case "$1 $2" in
"info ") echo "Server Name: PulseAudio (test)"; echo "Default Sink: out"; echo "Default Source: in" ;;
"list sinks") printf 'Sink #1\n\tState: IDLE\n\tName: out\n\tDescription: Speaker\n\tMute: %s\n\tVolume: mono: 0 / %s%% / 0 dB\n' "$(cat @/mute)" "$(cat @/vol)" ;;
"list sources") printf 'Source #1\n\tState: IDLE\n\tName: in\n\tDescription: Microphone\n\tMute: no\n\tVolume: mono: 0 / 40%% / 0 dB\n' ;;
"set-sink-volume "*) echo "${3%\%}" > @/vol ;;
"set-sink-mute "*) [ "$3" = 1 ] && echo yes > @/mute || echo no > @/mute ;;
"list sink-inputs") printf 'Sink Input #7\n\tMute: no\n\tVolume: mono: 0 / %s%% / 0 dB\n\tProperties:\n\t\tapplication.name = "Player"\n' "$(cat @/app)" ;;
"set-sink-input-volume "*) echo "${3%\%}" > @/app ;;
"subscribe "*) exec sleep 1000 ;;
*) exit 1 ;;
esac
"""


class Manager:
    """A password manager: it offers one text in several types, one of which says that
    it is secret. wl-copy cannot offer two types, so this speaks the protocol
    (zwlr_data_control_manager_v1) itself."""

    def __init__(self, path, text, *types):
        self.text, self.asked = text, []
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect(path)
        self.send(1, 1, struct.pack("<I", 2))  # wl_display.get_registry -> 2
        self.send(1, 0, struct.pack("<I", 3))  # wl_display.sync -> 3
        self.names, self.fds, self.data, self.synced = {}, [], b"", False
        while not self.synced:
            self.read()
        for name, new in (("wl_seat", 4), ("zwlr_data_control_manager_v1", 5)):
            self.send(2, 0, struct.pack("<I", self.names[name]) + self.string(name) + struct.pack("<II", 1, new))
        self.send(5, 0, struct.pack("<I", 6))  # create_data_source -> 6
        for t in types:
            self.send(6, 0, self.string(t))
        self.send(5, 1, struct.pack("<II", 7, 4))  # get_data_device -> 7
        self.send(7, 0, struct.pack("<I", 6))  # set_selection
        threading.Thread(target=self.serve, daemon=True).start()

    def string(self, s):
        b = s.encode() + b"\0"
        return struct.pack("<I", len(b)) + b + b"\0" * (-len(b) % 4)

    def send(self, obj, op, args):
        self.s.sendall(struct.pack("<II", obj, (8 + len(args)) << 16 | op) + args)

    def read(self):
        data, fds, _, _ = socket.recv_fds(self.s, 65536, 16)
        if not data:
            raise EOFError
        self.data += data
        self.fds += fds
        while len(self.data) >= 8:
            obj, word = struct.unpack("<II", self.data[:8])
            size, op = word >> 16, word & 0xFFFF
            if len(self.data) < size:
                break
            args, self.data = self.data[8:size], self.data[size:]
            if obj == 2 and op == 0:  # wl_registry.global
                name, n = struct.unpack("<II", args[:8])
                self.names[args[8 : 7 + n].decode()] = name
            elif obj == 3:
                self.synced = True
            elif obj == 6 and op == 0:  # send(type, fd)
                n = struct.unpack("<I", args[:4])[0]
                self.asked.append(args[4 : 3 + n].decode())
                fd = self.fds.pop(0)
                os.write(fd, self.text)
                os.close(fd)

    def serve(self):
        try:
            while True:
                self.read()
        except (EOFError, OSError):
            pass


class Shell:
    def __init__(self, a):
        self.bin, self.out = os.path.abspath(a.bin), a.out
        os.makedirs(self.out, exist_ok=True)
        size = tuple(int(v) for v in a.size.split("x"))
        self.sway = ct.Sway(False, a.scale, size, extra="seat seat0 fallback true\nfocus_follows_mouse no\noutput * scale_filter linear")
        self.w, self.h = self.sway.logical
        self.scale = a.scale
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
        for f, v in {"vol": "60", "app": "80", "mute": "no", "class/backlight/panel/brightness": "50", "class/backlight/panel/max_brightness": "100", "class/leds/x::kbd_backlight/brightness": "1", "class/leds/x::kbd_backlight/max_brightness": "3"}.items():
            os.makedirs(os.path.dirname(os.path.join(run, f)), exist_ok=True)
            with open(os.path.join(run, f), "w") as o:
                o.write(v)
        self.env = dict(self.sway.env, HOME=self.home, LITE_AUDIO="null", LITE_AUDIO_IN="null", LITE_LANG="en", PULSE_SERVER="none", LITE_SYS_CLASS=os.path.join(run, "class"), PATH=f"{stub}:{self.bin}:{os.environ['PATH']}")
        for k in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_SESSION_ID", "LITE_COMPOSITOR"):
            self.env.pop(k, None)
        self.log = open(os.path.join(self.out, "shell.log"), "w")
        self.procs = []
        self.failed = 0
        # Panels tell the bar when they open and close: until it runs, this listens for it.
        self.panels = set()
        os.makedirs(os.path.join(run, "lite"), exist_ok=True)
        self.bar = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
        self.bar.bind(os.path.join(run, "lite/lite-bar.sock"))
        threading.Thread(target=self.hear, args=(self.bar,), daemon=True).start()
        for kind, var in (("session", "DBUS_SESSION_BUS_ADDRESS"), ("system", "DBUS_SYSTEM_BUS_ADDRESS")):
            p = subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--print-address=1", f"--address=unix:path={run}/{kind}.bus"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, preexec_fn=ct.with_parent)
            self.procs.append(p)
            self.env[var] = p.stdout.readline().strip()
        for k in ("WAYLAND_DISPLAY", "SWAYSOCK", "XDG_RUNTIME_DIR"):
            assert self.env[k].startswith(run), k
        self.mouse = self.pipe("examples/clickbot", str(self.w), str(self.h))
        self.keys = self.pipe("examples/typebot", "--lines", "abcdefghijklmnopqrstuvwxyz0123456789 ")

    def hear(self, bar):
        while True:
            word, _, name = bar.recv(4096).decode().partition(" ")
            if word == "opened":
                self.panels.add(name)
            elif word == "closed":
                self.panels.discard(name)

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

    def drag(self, x, y, to_x, to_y, shot=None):
        self.say(self.mouse, f"glide {x} {y} 5")
        self.say(self.mouse, "press 272")
        self.say(self.mouse, f"glide {(x + to_x) / 2} {(y + to_y) / 2} 12")
        self.say(self.mouse, f"glide {to_x} {to_y} 12")
        time.sleep(0.2)
        if shot:
            self.shot(shot)
        self.say(self.mouse, "release 272")
        time.sleep(0.6)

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

        # Not smaps_rollup: the clipboard's memory is closed to other programs.
        with open(f"/proc/{p.pid}/status") as f:
            mem = {l.split(":")[0]: int(l.split()[1]) for l in f if l.startswith(("VmRSS:", "RssAnon:"))}
        t = ticks()
        time.sleep(seconds)
        self.check(f"{name}: nothing to do, no CPU ({ticks() - t} ticks in {seconds} s; {mem['VmRSS']} kB resident, {mem['RssAnon']} kB of its own)", ticks() - t <= 1)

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


def desks(s):
    """The workspaces' numbers, and the one shown."""
    ws = json.loads(s.sway.msg("-t", "get_workspaces", "-r"))
    return [w["num"] for w in ws], next(w["num"] for w in ws if w["focused"])


def minis(s, n, more=True):
    """The middles of the workspaces' miniatures and of the "+" (apps/overview/src/plan.rs)."""
    w, h = s.w, s.h - 30
    small, pad = h < 700, min(28, w * 0.03)
    count, gap = n + more, 12 if small else 18
    mh = min(max(h * (0.125 if n > 1 else 0.08), 40), 170)
    mw = min(mh * s.w / s.h, (w - 2 * pad - (count - 1) * gap) / count)
    mh = mw * s.h / s.w
    y = 30 + h - (6 if small else 14) - 24 - mh / 2
    x0 = (w - count * mw - (count - 1) * gap) / 2
    return [(x0 + i * (mw + gap) + mw / 2, y) for i in range(count)], mw / 2 + gap / 2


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
    s.sway.msg("workspace 1")
    s.tell("lite-overview", "open")
    time.sleep(0.8)
    s.key(109)
    s.check("Page Down goes to the next workspace", s.until(lambda: desks(s)[1] == 2))
    s.shot("overview-second-workspace")
    s.key(106)
    s.key(29, 4)
    s.check("Ctrl+3 sends the chosen window to workspace 3", s.until(lambda: s.windows()["lite-calendar"][0] == "3"))
    time.sleep(0.5)
    s.shot("overview-moved")
    s.key(1)
    s.check("Esc closes it", s.until(lambda: not layers(s)))
    s.shot("overview-closed")
    # With the mouse: a window onto a miniature, between two, onto the "+".
    s.sway.msg("workspace 3")
    s.tell("lite-overview", "open")
    time.sleep(0.8)
    nums = desks(s)[0]
    at, half = minis(s, len(nums))
    mid = (s.w / 2, s.h * 0.45)
    s.drag(*mid, *at[nums.index(1)], "overview-drag")
    s.check("a window dragged to another workspace goes there", s.until(lambda: {w for w, _ in s.windows().values()} == {"1"}))
    s.shot("overview-dragged")
    s.key(1)
    s.sway.msg("[app_id=lite-calendar] move container to workspace 2, workspace 2")
    s.tell("lite-overview", "open")
    time.sleep(0.8)
    at, half = minis(s, 2)
    s.drag(*mid, at[0][0] + half, at[0][1], "overview-drag-between")
    s.check(f"dragged between two it gets a workspace there {s.windows()}", s.until(lambda: s.windows()["lite-calendar"][0] == "2"))
    s.key(1)
    s.sway.msg("workspace 1")
    s.tell("lite-overview", "open")
    time.sleep(0.8)
    nums = desks(s)[0]
    at, _ = minis(s, len(nums))
    s.drag(*mid, *at[-1])
    s.check("dragged to the plus it opens a new one", s.until(lambda: len({w for w, _ in s.windows().values()}) == 3))
    s.shot("overview-dragged-new")
    # The row has one more now.
    nums = desks(s)[0]
    at, _ = minis(s, len(nums))
    s.click(*at[1])
    s.check("a click on a miniature goes there", s.until(lambda: desks(s)[1] == nums[1] and not layers(s)))
    s.tell("lite-overview", "open")
    time.sleep(0.8)
    n = len(s.windows())
    s.key(111)
    s.check("Delete closes the chosen window", s.until(lambda: len(s.windows()) == n - 1))
    s.shot("overview-empty")
    s.key(1)
    s.until(lambda: not layers(s))
    s.cost("the overview, closed", p)


def layers(s):
    """Whether the overview has a surface on the screen."""
    return any(l["namespace"] == "lite-overview" for o in json.loads(s.sway.msg("-t", "get_outputs", "-r")) for l in o.get("layer_shell_surfaces", []))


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
    secret = Manager(os.path.join(s.env["XDG_RUNTIME_DIR"], s.env["WAYLAND_DISPLAY"]), b"hunter2", "text/plain;charset=utf-8", "text/plain", "x-kde-passwordManagerHint")
    time.sleep(0.5)
    s.check(f"what a password manager marks as secret is not even read {secret.asked}", not secret.asked)
    s.check("but it can be pasted", paste() == b"hunter2")
    picture = os.path.join(s.out, "copied.png")
    subprocess.run(["grim", "-g", "0,0 400x240", picture], env=s.env, check=True)
    with open(picture, "rb") as f:
        last = copy("--type", "image/png", data=f.read())
    os.remove(picture)
    s.tell("lite-clipboard", "toggle")
    time.sleep(1)
    s.shot("clipboard")
    s.type("hunter")
    s.shot("clipboard-no-secret")
    for _ in "hunter":
        s.key(14)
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


def choices(s, d):
    """Every way to choose an app: each of them leaves a file where it was started."""
    ran = lambda i: os.path.join(s.sway.dir, f"ran{i}")
    for i in range(40):
        with open(os.path.join(d, f"lite-test{i}.desktop"), "w") as f:
            f.write(f"[Desktop Entry]\nType=Application\nName=Test{i}\nExec=touch {ran(i)}\n")
    shown = lambda: "lite-launcher" in s.panels
    shut = lambda: s.until(lambda: not shown())
    # The first result: under the search, at the left.
    found = (s.w / 2 - min(s.w - 64, 1080) / 2 + 40, 130 if s.h <= 680 else 230)

    def search(text):
        s.tell("lite-launcher", "open")
        s.check(f"it opens for {text!r}", s.until(shown))
        time.sleep(0.4)
        s.type(text)

    search("test1")
    s.key(106)
    s.key(28)
    s.check("an arrow, then Enter: the second result", s.until(lambda: os.path.exists(ran(10))) and not os.path.exists(ran(1)) and shut())
    search("test27")
    s.click(*found)
    s.check("a click starts what is under the pointer", s.until(lambda: os.path.exists(ran(27))) and shut())
    search("test33")
    s.click(*found, button=274)
    s.check("the middle button too", s.until(lambda: os.path.exists(ran(33))) and shut())
    search("test35")
    s.click(*found, button=273)
    conf = os.path.join(s.home, ".config/lite/settings.conf")
    s.check("the right button pins it", s.until(lambda: os.path.exists(conf) and "lite-test35" in open(conf).read()) and not os.path.exists(ran(35)))
    s.shot("launcher-pinned")
    s.click(s.w / 2, s.h - 12)
    s.check("a click beside it all closes", shut())
    search("nothing like this")
    s.shot("launcher-nothing")
    s.key(28)
    s.check("Enter without a result does nothing", shown())
    s.key(1)
    s.check("Esc closes", shut())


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
    # Settings and files, under the apps.
    os.makedirs(os.path.join(s.home, "Documents/Trips"), exist_ok=True)
    for f in ("Documents/Trips/calendar-of-the-trip.txt", "scaled-drawing.txt"):
        open(os.path.join(s.home, f), "w").close()
    s.tell("lite-launcher", "open")
    time.sleep(0.5)
    s.type("calendar")
    time.sleep(0.6)
    s.shot("launcher-file")
    for _ in "calendar":
        s.key(14)
    s.type("scale")
    time.sleep(0.6)
    s.shot("launcher-setting")
    s.key(28)
    s.check("Enter on a setting opens Settings", s.until(lambda: "lite-settings" in s.windows()))
    time.sleep(0.8)
    s.shot("launcher-setting-opened")
    choices(s, d)
    s.sway.msg('[app_id="lite-settings"] kill')
    time.sleep(0.3)
    before = s.windows()
    # The overview's part leaves them on several workspaces.
    for w in before:
        s.sway.msg(f'[app_id="{w}"] move container to workspace 1')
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
    active = lambda: next(w["name"] for w in json.loads(s.sway.msg("-t", "get_workspaces", "-r")) if w["focused"])
    names = lambda: [w["name"] for w in json.loads(s.sway.msg("-t", "get_workspaces", "-r"))]
    # A window on each of two workspaces: an empty one is gone as soon as it is left.
    s.sway.msg("workspace 1")
    s.start("lite-clock")
    s.until(lambda: "lite-clock" in s.windows())
    s.sway.msg('[app_id="lite-clock"] floating enable, resize set 240 200, move position 20 330')
    s.sway.msg("workspace 2")
    s.start("lite-calculator")
    s.until(lambda: "lite-calculator" in s.windows())
    s.sway.msg("workspace 1")
    time.sleep(0.4)
    # Rows from the pointer down: 6 px, the title 24, rows of 32, lines of 9.
    row = lambda y, n, lines: y + 6 + 24 + 32 * n + 16 + 9 * lines
    s.click(300, 100, 273)
    s.shot("desktop-menu")
    s.say(s.mouse, f"glide 380 {row(100, 2, 1)} 8")
    time.sleep(0.4)
    s.shot("desktop-menu-workspaces")
    # Across the row first: on the way down another row would close the submenu.
    s.say(s.mouse, f"glide 560 {row(100, 2, 1)} 8")
    s.click(560, row(100, 2, 1) + 32)
    s.check("Switch to workspace goes there", s.until(lambda: active() == "2"))
    s.sway.msg('[app_id="lite-calculator"] move position 60 60')
    # Layout: the bar tiles the windows, and lets them go.
    os.remove(os.path.join(s.sway.dir, "lite/lite-bar.sock"))
    s.start("lite-bar")
    time.sleep(1)
    floats = lambda: [w for w in json.loads(s.sway.msg("-t", "get_tree", "-r"))["nodes"][-1]["nodes"] if w["name"] == "2"][0]["floating_nodes"]
    s.sway.msg("workspace 2")
    s.click(s.w * 0.7, 100, 273)
    s.say(s.mouse, f"glide {s.w * 0.7 + 60} {row(100, 3, 1)} 8")
    time.sleep(0.4)
    s.shot("desktop-menu-layout")
    s.key(1)
    s.sway.msg("workspace 3")
    before = len(floats())
    s.click(300, 100, 273)
    s.say(s.mouse, f"glide 380 {row(100, 3, 1)} 8")
    time.sleep(0.3)
    s.click(560, row(100, 3, 1))
    s.check("Layout, Tiling tiles the windows", before == 1 and s.until(lambda: not floats()))
    s.click(300, 100, 273)
    s.say(s.mouse, f"glide 380 {row(100, 3, 1)} 8")
    time.sleep(0.4)
    s.shot("desktop-menu-layout-tiling")
    s.click(560, row(100, 3, 1) + 32)
    s.check("Layout, Windows lets them float again", s.until(lambda: len(floats()) == 1))
    s.sway.msg("workspace 2")
    time.sleep(0.3)
    # Edges: the menu stays whole, its submenu goes to the other side.
    for name, x, y in (("right", s.w - 6, s.h / 2), ("bottom", s.w * 0.7, s.h - 6), ("corner", s.w - 4, s.h - 4)):
        s.click(x, y, 273)
        s.shot(f"desktop-menu-{name}")
        if name == "right":
            s.say(s.mouse, f"glide {s.w - 100} {min(row(s.h / 2, 2, 1), s.h - 8 - 6 - 32 - 9 - 16)} 8")
            time.sleep(0.4)
            s.shot("desktop-menu-right-workspaces")
        s.key(1)
        s.shot(f"desktop-menu-{name}-esc")
    # Layout, where the bar tiles (`lite-bar tiling`): its two rows change the setting.
    if b"lite-bar tiling on" in open(os.path.join(s.bin, "lite-bar"), "rb").read():
        # On an empty workspace: a tile would cover the desktop.
        s.sway.msg("workspace 3")
        s.tell("lite-bar", "tiling", "on")
        saved = lambda: next(l.split("=")[1].strip(' "\n') for l in open(os.path.join(s.home, ".config/lite/settings.conf")) if l.split("=")[0].strip() == "windows")
        for n, what in ((1, "windows"), (0, "tiling")):
            s.click(s.w * 0.7, 100, 273)
            s.say(s.mouse, f"glide {s.w * 0.7 + 60} {row(100, 3, 1)} 8")
            time.sleep(0.4)
            s.shot(f"desktop-menu-layout-{what}")
            s.say(s.mouse, f"glide {s.w * 0.7 - 60} {row(100, 3, 1)} 8")
            s.click(s.w * 0.7 - 60, row(100, 3 + n, 1))
            s.check(f"Layout sets {what}", s.until(lambda: saved() == what))
        s.tell("lite-bar", "tiling", "off")
        s.sway.msg("workspace 2")
        s.until(lambda: len(floats()) == 1)
    s.click(s.w * 0.7, 100, 273)
    s.click(s.w * 0.7 + 60, row(100, 1, 0))
    s.check("Remove workspace moves its window next door and goes there", s.until(lambda: names() == ["1"] and s.windows()["lite-calculator"][0] == "1"))
    s.click(s.w * 0.7, 100, 273)
    s.shot("desktop-menu-single")
    s.click(s.w * 0.7 + 60, row(100, 0, 0))
    s.check("New workspace makes one", s.until(lambda: active() == "2"))
    s.click(300, 100, 273)
    s.click(900, 560)
    s.shot("desktop")
    # A window that fills another screen: the way out is offered here.
    s.sway.msg("workspace 1")
    s.sway.msg("create_output")
    time.sleep(0.6)
    s.sway.msg('[app_id="lite-calculator"] move container to output HEADLESS-2, focus, fullscreen enable')
    s.sway.msg("focus output HEADLESS-1")
    time.sleep(0.5)
    s.click(300, 100, 273)
    s.shot("desktop-menu-fullscreen")
    s.click(380, row(100, 0, 0))
    time.sleep(0.4)
    def full(n):
        return n.get("app_id") == "lite-calculator" and n["fullscreen_mode"] or any(full(c) for c in n["nodes"] + n["floating_nodes"])

    s.check("Exit full screen gives the window back", not full(json.loads(s.sway.msg("-t", "get_tree", "-r"))))
    s.sway.msg("output HEADLESS-2 unplug")
    time.sleep(0.5)
    # A picture as the wallpaper.
    pic = os.path.join(s.sway.dir, "picture.ppm")
    subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=2400x1200", "-frames:v", "1", pic[:-3] + "png"], check=True)
    s.check("a picture becomes the wallpaper", s.tell("lite-background", "picture", pic[:-3] + "png") == 0)
    time.sleep(1)
    s.shot("desktop-picture")
    s.check("a file that is no picture is refused", s.tell("lite-background", "picture", "/etc/hostname") != 0)
    s.cost("the background", p)


def moving(s):
    """An animated GIF as the background: it moves while it can be seen, and costs
    nothing while it cannot."""
    for w in list(s.windows()):
        s.sway.msg(f'[app_id="{w}"] kill')
    s.sway.msg("workspace 9")
    # Two minutes without input are a long test.
    s.env["LITE_WALLPAPER_IDLE"] = "12"
    p = s.start("lite-background")
    time.sleep(0.8)
    conf = os.path.join(s.home, ".config/lite")
    films = lambda: [f for f in os.listdir(conf) if f.endswith(".film")]

    def gif(name, lavfi, seconds):
        to = os.path.join(s.sway.dir, name)
        subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-t", str(seconds), "-i", lavfi, "-filter_complex", "split[a][b];[a]palettegen[p];[b][p]paletteuse", to], check=True)
        return to

    def choose(f):
        t = time.time()
        code = subprocess.run([os.path.join(s.bin, "lite-background"), "picture", f], env=s.env, stdout=s.log, stderr=s.log, timeout=600).returncode
        kept = [os.path.getsize(os.path.join(conf, f)) // 1024 for f in films()]
        print(f"        {os.path.basename(f)}: {os.path.getsize(f) // 1024} kB, a film of {kept} kB in {time.time() - t:.1f} s")
        return code == 0

    def ticks(pid):
        with open(f"/proc/{pid}/stat") as f:
            v = f.read().rsplit(")", 1)[1].split()
        return int(v[11]) + int(v[12])

    def used(seconds=4):
        """Of one core, in percent: the background and the compositor."""
        a = [ticks(p.pid), ticks(s.sway.proc.pid)]
        time.sleep(seconds)
        return [(ticks(q) - b) / seconds for q, b in zip((p.pid, s.sway.proc.pid), a)]

    def look():
        """What the desktop shows now."""
        return subprocess.run(["grim", "-t", "ppm", "-"], env=s.env, capture_output=True, check=True).stdout

    def moves():
        a = look()
        time.sleep(0.7)
        return look() != a

    def wake():
        s.say(s.mouse, f"glide {s.w / 2 + time.time() % 7} {s.h / 2} 3")

    def rests(what):
        time.sleep(0.6)
        t = used(3)
        s.check(f"{what}: it rests ({t[0]:.1f}% of a core)", t[0] <= 0.4)

    a = gif("small.gif", "color=c=0x203040:s=480x270:r=20[a];color=c=orange:s=60x60:r=20[b];[a][b]overlay=x='mod(t*90,400)':y=100", 4)
    s.check("a GIF becomes the background", choose(a) and len(films()) == 1)
    time.sleep(0.5)
    s.check("it moves", moves())
    s.shot("moving")
    wake()
    t = used()
    s.check(f"a square that wanders: {t[0]:.1f}% of a core, sway {t[1]:.1f}%", t[0] < 10)
    with open(f"/proc/{p.pid}/status") as f:
        print("        " + ", ".join(" ".join(l.split()) for l in f if l.startswith(("VmRSS:", "RssAnon:", "RssShmem:"))))
    # Two cores keep the still when more than 3.5 million pixels change in a second, five
    # times a second at the least (plans in picture.rs): on a large screen a part moves.
    part = min(1, 3.3e6 / 5 / (s.w * s.h * s.scale ** 2))
    busy = f"testsrc2=size=960x{round(540 * part / 2) * 2}:rate=25"
    b = gif("busy.gif", busy if part == 1 else f"color=c=0x203040:s=960x540:r=25[a];{busy}[b];[a][b]overlay=y=40", 4)
    s.check("another one takes its place", choose(b) and len(films()) == 1)
    time.sleep(0.5)
    s.check("it moves too", moves())
    s.shot("moving-busy")
    wake()
    t = used()
    s.check(f"960 x 540, {part:.0%} of it new 25 times a second: {t[0]:.1f}% of a core, sway {t[1]:.1f}%", t[0] < 40)
    with open(f"/proc/{p.pid}/status") as f:
        print("        " + ", ".join(" ".join(l.split()) for l in f if l.startswith(("VmRSS:", "RssAnon:", "RssShmem:"))))
    s.start("lite-calculator")
    s.until(lambda: "lite-calculator" in s.windows())
    s.sway.msg('[app_id="lite-calculator"] floating enable')
    time.sleep(0.6)
    wake()
    s.check("with a window over a part of it, it moves", moves())
    s.sway.msg('[app_id="lite-calculator"] floating disable')
    wake()
    rests("a tile fills the screen")
    s.sway.msg('[app_id="lite-calculator"] floating enable')
    time.sleep(0.6)
    wake()
    s.check("the tile floats again: it goes on", moves())
    s.sway.msg(f'[app_id="lite-calculator"] resize set {round(s.w)} {round(s.h)}, move absolute position 0 0')
    time.sleep(2.5)
    wake()
    s.check("a floating window grows over the screen: it rests", not moves())
    t = used()
    s.check(f"and looks again now and then: {t[0]:.1f}% of a core", t[0] <= 0.6)
    s.sway.msg('[app_id="lite-calculator"] resize set 300 400')
    time.sleep(2.5)
    wake()
    s.check("it shrinks: it goes on", moves())
    s.sway.msg('[app_id="lite-calculator"] fullscreen enable')
    wake()
    rests("a fullscreen window")
    s.sway.msg("workspace 8")
    time.sleep(0.6)
    wake()
    s.check("another workspace: it goes on", moves())
    s.sway.msg("output * power off")
    rests("the screen is off")
    s.sway.msg("output * power on")
    time.sleep(0.6)
    wake()
    s.check("the screen is on: it goes on", moves())
    time.sleep(12)
    rests("nobody there")
    wake()
    time.sleep(0.4)
    s.check("somebody is back: it goes on", moves())
    s.sway.msg("create_output")
    time.sleep(1)
    wake()
    s.check("a second screen shows it", moves())
    s.shot("moving-two-screens")
    second = [o["name"] for o in json.loads(s.sway.msg("-t", "get_outputs", "-r"))][-1]
    s.sway.msg(f"output {second} unplug")
    time.sleep(0.6)
    wake()
    s.check("and may go", p.poll() is None and moves())
    s.start("lite-settings")
    time.sleep(0.8)
    s.tell("lite-settings", "background")
    time.sleep(1)
    s.shot("moving-settings")
    s.sway.msg('[app_id="lite-settings"] kill')
    c = os.path.join(conf, "settings.conf")
    with open(c) as f:
        text = f.read()
    with open(c, "w") as f:
        f.write(text.replace("wallpaper_moves=1", "wallpaper_moves=0"))
    s.tell("lite-background", "reload")
    time.sleep(0.6)
    wake()
    # A busy machine takes a moment to read the settings again.
    s.check("Animated off: the still", any(not moves() for _ in range(4)))
    s.cost("the still", p)


def theme(s):
    """The theme editor: its sections scroll, wide and narrow, at the largest text."""
    p = s.start("lite-theme", "open")
    time.sleep(1)
    s.shot("theme")
    s.say(s.mouse, f"glide {s.w / 2 - min(s.w - 48, 780) / 2 + 80} {s.h - 80} 5")
    for _ in range(3):
        s.say(s.mouse, "wheel 200")
        time.sleep(0.4)
    s.shot("theme-scrolled")
    s.key(1)
    time.sleep(0.5)
    s.cost("the theme editor, closed", p)
    # Narrow: one pane at a time, and all of it by keyboard.
    s.sway.msg(f"output HEADLESS-1 mode --custom {round(640 * s.scale)}x{round(600 * s.scale)}")
    time.sleep(0.6)
    s.tell("lite-theme", "open")
    time.sleep(0.8)
    s.shot("theme-narrow")
    s.key(15)
    s.key(15)
    for _ in range(11):
        s.key(108)
    s.shot("theme-narrow-down")
    s.key(28)
    time.sleep(0.6)
    s.shot("theme-narrow-section")
    s.key(1)
    time.sleep(0.6)
    s.shot("theme-narrow-back")
    s.key(1)
    # The size the other parts count on.
    s.sway.msg(f"output HEADLESS-1 mode --custom {round(s.w * s.scale)}x{round(s.h * s.scale)}")
    time.sleep(0.6)


def keys(s):
    p = s.start("lite-quick")
    time.sleep(0.5)
    for what in (("volume", "up"), ("volume", "mute"), ("brightness", "down"), ("keyboard", "up")):
        s.tell("lite-quick", *what)
        time.sleep(0.25)
        s.shot("keys-" + "-".join(what))
    def read(f):
        # Whoever writes it empties it first: a moment later there is something.
        for _ in range(20):
            text = open(os.path.join(s.sway.dir, f)).read().strip()
            if text:
                break
            time.sleep(0.05)
        return text

    light = lambda f: int(read(f"class/{f}/brightness") or 0)
    done = s.until(lambda: read("vol") == "65" and read("mute") == "yes" and light("backlight/panel") < 50 and light("leds/x::kbd_backlight") > 1)
    s.check(f"the keys change the sound and the lights ({read('vol')} {read('mute')} {light('backlight/panel')} {light('leds/x::kbd_backlight')})", done)
    time.sleep(2.5)
    s.shot("keys-gone")
    for menu in ("sound", "battery", "calendar", "network", "bluetooth"):
        s.tell("lite-quick", "open", menu)
        time.sleep(1)
        s.shot("menu-" + menu)
        s.key(1)
    # The sound menu under a button in the middle of the bar, 340 or 348 wide.
    s.tell("lite-quick", "open sound %d 40" % (s.w / 2 - 20))
    time.sleep(0.8)
    left = s.w / 2 - 174
    s.click(left + 80, 200)
    low = int(read("vol"))
    s.drag(left + 80, 200, left + 200, 200)
    s.check(f"its slider moves, and is heard again ({low} {read('vol')} {read('mute')})", 0 < low < int(read("vol")) and read("mute") == "no")
    s.click(left + 348 - 41, 86)
    s.check("the round button mutes", s.until(lambda: read("mute") == "yes"))
    s.click(s.w - 20, s.h - 20)
    s.check("a click beside it closes", s.until(lambda: "lite-quick" not in s.panels))
    s.cost("the menus, closed", p)


def settings(s):
    # Without a word it waits unseen, as the session starts it.
    s.start("lite-settings", "open")
    # A word sent before the window is there would open one of its own, and wait with it.
    s.check("settings opens", s.until(lambda: s.sway.window("lite-settings"), 20))
    time.sleep(0.6)
    for cat in ("home", "desktop", "display", "sound", "network", "assistant", "tools", "language", "appearance"):
        s.tell("lite-settings", "open", cat)
        time.sleep(0.9)
        s.shot(f"settings-{cat}")
        for i in range(1, {"appearance": 5, "display": 3, "assistant": 3}.get(cat, 1)):
            s.tell("lite-settings", "debug", "scroll", "380")
            time.sleep(0.5)
            s.shot(f"settings-{cat}-{i}")
        if cat == "home":
            # The Overview's volume: the middle card's slider, under its figure.
            r = s.sway.window("lite-settings")["rect"]
            vol = lambda: int(open(os.path.join(s.sway.dir, "vol")).read())
            s.click(r["x"] + r["width"] * 0.6, r["y"] + 355)
            s.check(f"the Overview's slider sets the volume ({vol()})", s.until(lambda: vol() > 70))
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
