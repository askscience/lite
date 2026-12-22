#!/usr/bin/env python3
"""Types with lite-keyboard into real programs, in a private headless sway.

    scripts/keyboard-test.py [--size 1024x600] [--scale 1] [--compositor sway|swayfx]
                             [--shots DIR] [--build release|debug] [--words DIR]

Starts its own headless sway with a private HOME (scripts/click-test.py's
helpers), clicks the keys with a virtual mouse and reads what the programs got:
foot (a terminal: no suggestions), a GTK entry and password field (text-input:
opens by itself, corrects, learns; needs python3-gi and GTK 3), lite-editor
(no text-input). The dictionary is made from the core's Italian word list
unless --words names a folder with it.fst. Exit status 1 when a check fails.
"""

import argparse
import importlib.util
import json
import os
import re
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
spec = importlib.util.spec_from_file_location("clicktest", os.path.join(ROOT, "scripts/click-test.py"))
ct = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ct)

GTK = """
import sys, gi
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk
w = Gtk.Window(title='entry')
b = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
def out(tag):
    def f(e, *a):
        print(tag, repr(e.get_text()), flush=True)
    return f
for tag, kind in (('text', None), ('password', Gtk.InputPurpose.PASSWORD)):
    e = Gtk.Entry()
    if kind is not None:
        e.set_input_purpose(kind); e.set_visibility(False)
    e.connect('changed', out(tag))
    b.pack_start(e, False, False, 8)
btn = Gtk.Button(label='x'); b.pack_start(btn, False, False, 8)
w.add(b); w.show_all(); btn.grab_focus(); Gtk.main()
"""


class Test:
    def __init__(self, a):
        w, h = map(int, a.size.split("x"))
        self.fx = a.compositor == "swayfx"
        self.sway = ct.Sway(self.fx, a.scale, (w, h))
        self.bin = os.path.join(ct.TARGET, a.build)
        ct.BIN = self.bin
        self.w, self.h = self.sway.logical
        self.home = os.path.join(self.sway.dir, "home")
        os.makedirs(self.home)
        self.env = dict(self.sway.env, HOME=self.home, LITE_UI_TRACE_INPUT="1", LITE_LANG="it", PATH=self.bin + ":" + os.environ["PATH"])
        for k in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "DBUS_SESSION_BUS_ADDRESS", "LITE_COMPOSITOR", "GTK_IM_MODULE"):
            self.env.pop(k, None)
        if self.fx:
            self.env["LITE_COMPOSITOR"] = "swayfx"
        self.words = a.words
        if self.words:
            self.env["LITE_KEYBOARD_WORDS_DIR"] = self.words
        self.shots = a.shots
        self.procs = []
        self.bot = ct.Bot(self.sway.env, (self.w, self.h))
        self.log = os.path.join(self.sway.dir, "keyboard.log")
        self.failed = 0

    def run(self, *args, out=None):
        f = open(out, "w") if out else subprocess.DEVNULL
        p = subprocess.Popen(args, env=self.env, stdout=f, stderr=open(self.log, "a") if "lite-keyboard" in args[0] else subprocess.DEVNULL, stdin=subprocess.DEVNULL)
        self.procs.append(p)
        return p

    def ctl(self, cmd):
        subprocess.run([os.path.join(self.bin, "lite-keyboard"), cmd], env=self.env, timeout=10)
        time.sleep(0.6)

    def prefs(self, **kw):
        d = os.path.join(self.home, ".config/lite")
        os.makedirs(d, exist_ok=True)
        with open(os.path.join(d, "keyboard.json"), "w") as f:
            json.dump(kw, f)

    def bar(self):
        """The keyboard on the screen (bottom center), as it says it is."""
        r = None
        with open(self.log, errors="replace") as f:
            for l in f:
                if m := re.search(r"input: shown ([\d.]+) (\d+)", l):
                    r = (float(m[1]), int(m[2]))
                elif "input: hidden" in l:
                    r = None
        if r:
            w, h = r
            return {"extent": {"x": (self.w - w) / 2, "y": self.h - h, "width": w, "height": h}}

    def keys(self):
        """The last layout the keyboard printed: name -> center on its surface."""
        out, last = {}, None
        with open(self.log, errors="replace") as f:
            for l in f:
                m = re.search(r"input: key (.+) ([\d.]+) ([\d.]+)$", l.strip())
                if m:
                    name = re.sub(r'^Char\("(.*)"\)$', r"\1", m[1])
                    if name in ("Slot(0)", "Tool(Fullscreen)") and last not in ("Slot(2)",):
                        out = {}
                    out[name] = (float(m[2]), float(m[3]))
                    last = name
        return out

    def at(self, key):
        e = self.bar()["extent"]
        x, y = self.keys()[key]
        return e["x"] + x, e["y"] + y

    def tap(self, *keys, hold=30):
        for k in keys:
            self.bot.do("click %.1f %.1f %d" % (*self.at(k), hold))
            if k in ("Symbols", "Lang"):
                time.sleep(0.3)  # the keys move
        time.sleep(0.25)

    def shot(self, name):
        if self.shots:
            os.makedirs(self.shots, exist_ok=True)
            subprocess.run(["grim", os.path.join(self.shots, name + ".png")], env=self.sway.env)

    def check(self, what, ok, got=""):
        print(("ok    " if ok else "FAIL  ") + what + ("" if ok else f": {got!r}"))
        self.failed += not ok

    def stop(self):
        self.bot.stop()
        for p in self.procs:
            p.terminate()
        for p in self.procs:
            try:
                p.wait(3)
            except subprocess.TimeoutExpired:
                p.kill()
        self.sway.stop()


def cpu(pid):
    with open(f"/proc/{pid}/stat") as f:
        v = f.read().rsplit(")", 1)[1].split()
    return int(v[11]) + int(v[12])


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--size", default="1024x600")
    a.add_argument("--scale", type=float, default=1)
    a.add_argument("--compositor", default="sway")
    a.add_argument("--shots")
    a.add_argument("--build", default="release")
    a.add_argument("--words")
    t = Test(a.parse_args())
    try:
        checks(t)
    finally:
        t.stop()
    sys.exit(1 if t.failed else 0)


def checks(t):
    typed = os.path.join(t.sway.dir, "typed")
    read = lambda: open(typed).read()

    # Off in the settings: a daemon leaves at once.
    t.prefs(enabled=False, auto_downloaded=["it"])
    d = t.run(os.path.join(t.bin, "lite-keyboard"), "--daemon")
    time.sleep(1)
    t.check("off: the daemon leaves", d.poll() == 0, d.poll())

    # On: it waits, idle.
    t.prefs(enabled=True, auto_downloaded=["it"])
    kb = t.run(os.path.join(t.bin, "lite-keyboard"), "--daemon")
    time.sleep(1)
    t.check("on: hidden until a text field takes the focus or it is asked for", kb.poll() is None and t.bar() is None)
    before = cpu(kb.pid)
    time.sleep(3)
    t.check("hidden: no CPU", cpu(kb.pid) == before, cpu(kb.pid) - before)

    foot = t.run("foot", "sh", "-c", f"cat > {typed}")
    time.sleep(1.5)
    t.check("a terminal opens it by itself", t.bar() is not None)
    t.ctl("close")
    tiled = lambda: t.sway.window("foot")["rect"]
    full = tiled()["height"]
    t.ctl("open")
    e = t.bar()["extent"]
    t.check("a tiled window makes room", tiled()["height"] == full - e["height"], (tiled()["height"], full))
    t.check("the terminal keeps the focus", t.sway.window("foot")["focused"])
    time.sleep(1)
    before = cpu(kb.pid)
    time.sleep(3)
    t.check("shown: no CPU", cpu(kb.pid) == before, cpu(kb.pid) - before)
    t.shot("open")

    t.tap("c", "i", "a", "o", "Space", "Shift", "è", "Shift", "ù", "Symbols", "1", "$", "?", "@", "Symbols", "Enter")
    t.check("letters, capitals, signs, Enter", read() == "ciao ÈÙ1$?@\n", read())
    # A long press opens the accents; sliding picks one.
    x, y = t.at("e")
    t.bot.do(f"move {x} {y}")
    t.bot.do("press")
    time.sleep(0.6)
    t.shot("accents")
    t.bot.do(f"glide {x + 40} {y - 30} 5")
    t.bot.do("release")
    time.sleep(0.2)
    t.tap("a", "Backspace", "b", "Enter")
    t.check("accents behind a long press, Backspace", read().endswith("\néb\n"), read())
    t.bot.do("press")  # where Enter is: nothing repeats
    t.bot.do("release")
    # The other layouts: English, then back; Greek from the settings.
    t.prefs(enabled=True, auto_downloaded=["it"], layouts=["el", "uk", "ar"], layout="el")
    subprocess.run([sys.executable, "-c", "import socket,sys;socket.socket(socket.AF_UNIX,socket.SOCK_DGRAM).sendto(b'reload',sys.argv[1])", os.path.join(t.sway.dir, "lite/lite-keyboard.sock")])
    time.sleep(0.5)
    t.tap("Shift", "γ", "ε", "ι", "α", "Enter")
    t.check("Greek", read().endswith("\nΓεια\n"), read())
    t.shot("greek")
    t.tap("Lang")
    t.tap("Shift", "ї", "ж", "Enter")
    t.check("Ukrainian", read().endswith("\nЇж\n"), read())
    t.tap("Lang")
    t.shot("arabic")
    t.tap("س", "لا", "م", "Enter")
    t.check("Arabic", read().endswith("\nسلام\n"), read())
    t.tap("Tool(Hide)")
    time.sleep(0.6)
    t.check("the hide key hides it, windows get their room back", t.bar() is None and tiled()["height"] == full, tiled()["height"])
    foot.terminate()

    prefs = lambda **kw: (t.prefs(enabled=True, auto_downloaded=["it"], **kw), subprocess.run([sys.executable, "-c", "import socket,sys;socket.socket(socket.AF_UNIX,socket.SOCK_DGRAM).sendto(b'reload',sys.argv[1])", os.path.join(t.sway.dir, "lite/lite-keyboard.sock")]))
    prefs()
    out = os.path.join(t.sway.dir, "gtk")
    gtk = t.run(sys.executable, "-c", GTK, out=out)
    time.sleep(2.5)
    if gtk.poll() is None:
        fields(t, out)
        gtk.terminate()
        time.sleep(0.5)
    else:
        print("skip  no GTK 3 for Python")

    # A floating Lite window comes up out of the way, and goes back.
    t.sway.msg('for_window [app_id="^lite-"] floating enable, border none')
    ed = t.run(os.path.join(t.bin, "lite-editor"))
    time.sleep(2.5)
    w0 = t.sway.window("lite-editor")["rect"]
    t.ctl("open")
    w1, e = t.sway.window("lite-editor")["rect"], t.bar()["extent"]
    t.shot("editor")
    t.check("a floating window is lifted", w1["y"] + w1["height"] <= e["y"], (w1, e))
    t.ctl("close")
    w2 = t.sway.window("lite-editor")["rect"]
    t.check("and put back", w2 == w0, (w0, w2))
    ed.terminate()

    t.ctl("settings")
    time.sleep(0.5)
    t.shot("settings")
    t.check("the settings window opens", t.sway.window("lite-keyboard") is not None)
    before = cpu(kb.pid)
    time.sleep(2)
    t.check("settings: no CPU", cpu(kb.pid) == before)
    with open(f"/proc/{kb.pid}/status") as f:
        print("      " + ", ".join(" ".join(l.split()) for l in f if l.startswith(("VmRSS", "RssAnon"))))


def fields(t, out):
    last = lambda tag: ([l.split(" ", 1)[1].strip()[1:-1] for l in open(out) if l.startswith(tag)] or [""])[-1]
    win = lambda: next(iter(walk(json.loads(t.sway.msg("-t", "get_tree", "-r")), lambda n: n.get("name") == "entry")))["rect"]
    r = win()
    entry = (r["x"] + 100, r["y"] + 24)
    t.check("a button has the focus: still hidden", t.bar() is None)
    t.bot.do("click %d %d 40" % entry)
    time.sleep(1)
    t.check("a text field opens it", t.bar() is not None)
    if t.bar() is None:
        return
    t.tap(*"grazei")
    time.sleep(0.3)
    t.shot("fix")
    t.tap("Space")
    t.check("space corrects", last("text") == "grazie ", last("text"))
    t.tap("Backspace")
    t.check("Backspace takes it back", last("text") == "grazei", last("text"))
    t.tap("Space")
    t.check("and it is not corrected again", last("text") == "grazei ", last("text"))
    t.tap(*"perch")
    time.sleep(0.3)
    t.tap("Slot(1)")
    t.check("a suggestion replaces the word", last("text") == "grazei perché ", last("text"))
    x, y = t.at("Backspace")
    t.bot.do(f"move {x} {y}")
    t.bot.do("press")
    time.sleep(1.2)
    t.bot.do("release")
    time.sleep(0.2)
    t.check("holding Backspace keeps deleting", len(last("text")) < 6, last("text"))
    t.bot.do("click %d %d 40" % (entry[0], entry[1] + 48))
    time.sleep(0.6)
    t.tap(*"segreto", "Space", *"grazei")
    t.shot("password")
    t.tap("Space")
    t.check("a password is typed as it is", last("password") == "segreto grazei ", last("password"))
    t.bot.do("click %d %d 40" % (entry[0], entry[1] + 96))
    time.sleep(1.2)
    t.check("no field: it closes by itself", t.bar() is None)
    learned = os.path.join(t.home, ".local/share/lite/keyboard/learned/it.txt")
    text = open(learned).read() if os.path.exists(learned) else ""
    t.check("words are learned, the password is not", "perché" in text and "segreto" not in text, text)


def walk(n, want):
    if want(n):
        yield n
    for c in n.get("nodes", []) + n.get("floating_nodes", []):
        yield from walk(c, want)


if __name__ == "__main__":
    main()
