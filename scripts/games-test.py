#!/usr/bin/env python3
"""Plays the two games in a private headless sway and says what did not work.

    scripts/games-test.py --archives DIR --shots DIR [--hardware [--card intel|amd]]
                          [happywalk] [oorbit] [notices] [measure]

DIR holds the archives of packaging/games/build.sh (the `deb` ones are used). It
needs sway, grim, ffmpeg, lite-capture and the examples typebot and clickbot in
$CARGO_TARGET_DIR/release:

    cargo build --release -p lite-ui --example typebot --example clickbot -p lite-capture

What it does:

  notices    each game without a driver, and with a driver that draws on the
             processor: the window that says so
  happywalk  the character's keys with real key codes, a recording with C, one
             case from the client to the verdict against a model server of its own,
             the panels at text size 1.4
  measure    20 seconds of each in the street and over the planet: frame rate,
             processor, panels painted; Happy Walk also with Bevy's own threads
  oorbit     a new planet is chosen and drawn

By default the processor draws (Mesa's lavapipe and llvmpipe, a few frames a
second), so it runs anywhere; the places clicked are those of the window Happy
Walk opens at 1280x800. With --hardware the graphics card draws: it loads the
computer, and it never belongs in a session somebody uses.

Never touches the live session: its own runtime folder and HOME, no sound.
"""

import argparse
import glob
import http.server
import importlib.util
import json
import os
import re
import subprocess
import sys
import tarfile
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("click_test", os.path.join(HERE, "click-test.py"))
ct = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ct)

LAVAPIPE = glob.glob("/usr/share/vulkan/icd.d/lvp_icd*.json")
FAILED = []
SEED = "2026"
TOWN = "Borgo Pastello"
# evdev key codes
W, A, S, D, SHIFT, C, UP = 17, 30, 31, 32, 42, 46, 103


def check(name, ok, more=""):
    print(("ok    " if ok else "FAIL  ") + name + (f"  ({more})" if more else ""), flush=True)
    if not ok:
        FAILED.append(name)
    return ok


def until(what, seconds, every=0.2):
    end = time.time() + seconds
    while time.time() < end:
        r = what()
        if r:
            return r
        time.sleep(every)
    return None


class Model:
    """A model server that keeps what it is asked. The culprit's part says so."""

    def __init__(self):
        self.asked = asked = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def answer(self, value):
                body = json.dumps(value).encode()
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_POST(self):
                b = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                asked.append(b)
                said = "Ero al parco con un amico, può chiederglielo."
                if b.get("response_format"):
                    said = json.dumps({"action": "", "say": said})
                self.answer({"choices": [{"message": {"content": said}, "finish_reason": "stop"}]})

            def do_GET(self):
                self.answer({"data": [{"id": "test"}]})

            def log_message(self, *_):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.url = f"http://127.0.0.1:{self.server.server_port}/v1"

    def parts(self):
        return [b["messages"][0]["content"] for b in self.asked]


class Keys:
    """A keyboard that stays plugged in and sends evdev codes."""

    def __init__(self, env, chars):
        self.p = subprocess.Popen([os.path.join(ct.BIN, "examples", "typebot"), "--lines", chars], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def do(self, line):
        self.p.stdin.write(line + "\n")
        self.p.stdin.flush()
        self.p.stdout.readline()

    def press(self, key):
        self.do(f"down {key}")
        time.sleep(0.6)
        self.do(f"up {key}")

    def stop(self):
        self.p.stdin.close()
        self.p.wait(3)


class Play:
    """A game in a sway of its own."""

    def __init__(self, a, name, size=(1280, 800), theme=None, **env):
        self.a, self.name = a, name
        self.sway = ct.Sway(False, 1, size)
        self.home = os.path.join(self.sway.dir, "home")
        conf = os.path.join(self.home, ".config/lite")
        os.makedirs(conf)
        if theme:
            with open(os.path.join(conf, "theme.json"), "w") as f:
                json.dump(theme, f)
        stub = os.path.join(self.sway.dir, "stub")
        os.makedirs(stub)
        with open(os.path.join(stub, "lite-voice"), "w") as f:
            f.write("#!/bin/sh\nexit 0\n")
        os.chmod(os.path.join(stub, "lite-voice"), 0o755)
        self.stub = stub
        self.env = dict(
            self.sway.env,
            HOME=self.home,
            PATH=stub + ":" + os.environ["PATH"],
            LITE_LANG="it",
            LITE_AUDIO="null",
            LITE_AUDIO_IN="null",
            LITE_I18N_DIR=os.path.join(a.root, "usr/share/lite/i18n"),
            LITE_OORBIT_ENGINE=os.path.join(a.root, "usr/lib/lite/oorbit"),
            LITE_OORBIT_ARGS="--audio-driver Dummy",
            LITE_HAPPYWALK_LOG="1",
            LITE_HAPPYWALK_SEED=SEED,
        )
        for k in ("DISPLAY", "PULSE_SERVER", "DBUS_SESSION_BUS_ADDRESS", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"):
            self.env.pop(k, None)
        if not a.hardware:
            self.env.update(LITE_GAME_SOFTWARE="1", LIBGL_ALWAYS_SOFTWARE="1", VK_DRIVER_FILES=":".join(LAVAPIPE))
        self.env.update(env)
        for k in [k for k, v in self.env.items() if v is None]:
            del self.env[k]
        self.log = os.path.join(a.shots, f"{name}{'-large' if theme else ''}.log")
        self.p = self.keys = None
        self.bot = ct.Bot(self.env, self.sway.logical)

    def start(self, chars=""):
        # Before the game, so that it finds a keyboard.
        self.keys = Keys(self.env, chars or "a")
        program = os.path.join(self.a.root, "usr/bin", self.name)
        self.p = subprocess.Popen([program], env=self.env, stdout=open(self.log, "w"), stderr=subprocess.STDOUT, preexec_fn=ct.with_parent)
        return self.window()

    def window(self, seconds=60):
        w = until(lambda: self.sway.window(self.name), seconds)
        self.at = (w["rect"]["x"], w["rect"]["y"]) if w else (0, 0)
        return w

    def lines(self):
        with open(self.log, errors="replace") as f:
            return f.read().splitlines()

    def click(self, x, y):
        self.bot.do(f"click {self.at[0] + x} {self.at[1] + y} 250")
        time.sleep(0.6)

    def shot(self, name):
        subprocess.run(["grim", os.path.join(self.a.shots, name + ".png")], env=self.env)

    def stop(self):
        if self.p and self.p.poll() is None:
            self.sway.msg(f'[app_id="{self.name}"]', "kill")
            try:
                self.p.wait(15)
            except subprocess.TimeoutExpired:
                self.p.kill()
        for b in (self.keys, self.bot):
            if b:
                try:
                    b.stop()
                except (OSError, subprocess.TimeoutExpired):
                    b.p.kill()
        self.sway.stop()

    # Happy Walk's log

    def state(self, after=0):
        """The newest line about the character, `after` that many of them."""
        found = [l for l in self.lines() if " at {" in l]
        return (json.loads(found[-1].split(", at ")[1]), len(found)) if len(found) > after else None

    def fresh(self, lines=1):
        """The state once `lines` more have been written."""
        now = self.state()
        s = until(lambda: self.state(now[1] + lines - 1 if now else 0), 60 + 30 * lines)
        return s[0] if s else {}

    def case(self):
        found = [l for l in self.lines() if l.startswith("case: ")]
        return found[-1] if found else ""


    def button(self, name):
        """Where a button of the notebook is now: `Go(0)`, `Accuse(1)`."""
        for l in reversed(self.lines()):
            if l.startswith("buttons Notebook: "):
                found = re.search(re.escape(name) + r" (-?\d+) (-?\d+)", l)
                return (int(found[1]), int(found[2])) if found else None
        return None


def notices(a):
    none = dict(VK_DRIVER_FILES="/nonexistent", __EGL_VENDOR_LIBRARY_DIRS="/nonexistent", LITE_GAME_SOFTWARE=None)
    slow = dict(VK_DRIVER_FILES=":".join(LAVAPIPE), LIBGL_ALWAYS_SOFTWARE="1", LITE_GAME_SOFTWARE=None)
    for game in ("lite-happywalk", "lite-oorbit"):
        for what, env in (("none", none), ("slow", slow)):
            p = Play(a, game, (1000, 700), **env)
            p.start()
            small = lambda: (w := p.sway.window(game)) and 400 < w["rect"]["width"] < 600 and w
            check(f"{game}: the message, driver {what}", until(small, 60))
            time.sleep(1)
            p.shot(f"notice-{game}-{what}")
            p.stop()


def happywalk(a):
    model = Model()
    p = Play(a, "lite-happywalk")
    with open(os.path.join(p.home, ".config/lite/ai.json"), "w") as f:
        json.dump({"provider": "openai", "openai_base_url": model.url, "openai_model": "test"}, f)
    p.env["LITE_AI_CONFIG"] = f.name
    # The town's name is the town: always the same case.
    data = os.path.join(p.home, ".local/share/lite/happywalk")
    os.makedirs(data)
    with open(os.path.join(data, "save.json"), "w") as f:
        json.dump({"happywalk.city": TOWN, "lite.liteaura": True}, f)
    try:
        if not check("the window", p.start("Dove eri stanotte?")) or not check("it draws", p.fresh()):
            return
        p.shot("hw-wardrobe")
        p.click(1152, 718)
        check("the client's office", until(lambda: 'room "office"' in p.case(), 60), p.case())
        check("the client tells the case", until(lambda: model.asked, 60))
        time.sleep(3)
        p.shot("hw-office")
        p.click(505, 565)
        if not check("out in the town", until(lambda: 'room "town"' in p.case(), 60), p.case()):
            p.shot("hw-stuck")
            return
        p.fresh()
        p.shot("hw-town")
        walking(p)
        clip(p)
        solve(p, model)
    finally:
        p.stop()
    large(a)


def leave(p):
    """Out of a room: a tap on its doormat, which moves with the character."""
    for at in ((507, 556), (450, 608), (440, 684), (505, 565)) * 3:
        if 'room "town"' in p.case():
            return True
        p.click(*at)
        until(lambda: 'room "town"' in p.case(), 10)
    return 'room "town"' in p.case()


def walking(p):
    def go(keys):
        # A door on the way was gone through.
        leave(p)
        a = p.fresh(2)
        for k in keys:
            p.keys.do(f"down {k}")
        mid = p.fresh(2)
        for k in keys:
            p.keys.do(f"up {k}")
        b = p.fresh(2)
        moved = ((a["x"] - b["x"]) ** 2 + (a["z"] - b["z"]) ** 2) ** 0.5
        return moved, b["facing"] - a["facing"], mid["pace"], b["walking"]

    for name, keys in (("W", [W]), ("S", [S]), ("up arrow", [UP]), ("shift and W", [SHIFT, W])):
        moved, _, pace, after = go(keys)
        check(f"{name} walks", moved > 0.5 and not after, f"{moved:.1f} m, {pace}")
        if SHIFT in keys:
            check("shift runs", pace == "Run")
    left, right = go([A])[1], go([D])[1]
    check("A and D turn", left > 0.1 and right < -0.1, f"{left:.1f}, {right:.1f}")


def clip(p):
    live = os.path.join(p.sway.dir, "lite/capture.live")
    videos = lambda: [f for f in glob.glob(p.home + "/**/*.mp4", recursive=True) if os.path.getsize(f)]
    # Not installed: a note that offers its page.
    p.keys.press(C)
    time.sleep(4)
    p.shot("hw-clip-missing")
    check("no recorder, nothing begins", not os.path.exists(live))
    # Installed while the game runs.
    os.symlink(os.path.join(ct.BIN, "lite-capture"), os.path.join(p.stub, "lite-capture"))
    time.sleep(6)
    p.keys.press(C)
    time.sleep(1.5)
    p.shot("hw-clip-begins")
    if not check("C begins a recording", until(lambda: os.path.exists(live), 40)):
        return
    p.keys.do(f"down {W}")
    time.sleep(8)
    p.keys.do(f"up {W}")
    p.keys.press(C)
    check("C ends it", until(lambda: not os.path.exists(live), 40))
    time.sleep(2)
    p.shot("hw-clip-done")
    found = until(videos, 40)
    if check("a video is there", found):
        said = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "stream=width,height:format=duration", "-of", "json", found[0]], capture_output=True, text=True).stdout
        v = json.loads(said or "{}")
        s = (v.get("streams") or [{}])[0]
        check("of the game's window, as long as it ran", s.get("width") == 1200 and float(v["format"]["duration"]) > 5, f"{s.get('width')}x{s.get('height')}, {v.get('format', {}).get('duration')} s")
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-sseof", "-1", "-i", found[0], "-frames:v", "1", os.path.join(p.a.shots, "hw-clip-frame.png")])


def solve(p, model):
    culprit = None
    for s in range(3):
        if not check("back in the street", leave(p), p.case()):
            return
        before = len(model.asked)
        go = until(lambda: p.button(f"Go({s})"), 20)
        if not check(f"the way to suspect {s} is offered", go):
            continue
        # At the few frames a second a runner without a card draws, the walk can stop at a
        # corner: the way is asked for again, as a person would, and the line says how often.
        for asked in range(1, 4):
            p.click(*go)
            inside = until(lambda: 'room "town"' not in p.case(), 200)
            go = inside or until(lambda: p.button(f"Go({s})"), 20)
            if inside or not go:
                break
        check(f"through suspect {s}'s door", inside, f"asked {asked} times, {p.case()} {p.fresh()}")
        there = lambda: re.search(rf'with "{s}"', p.case())
        # A tap on who stands to the left of the counter, or in the middle at home.
        time.sleep(1)
        for at in ((262, 345), (440, 330), (560, 330)):
            p.click(*at)
            arrived = until(there, 25)
            if arrived:
                break
        p.shot(f"hw-suspect-{s}")
        if not check(f"up to suspect {s}", arrived, p.case() + f" {p.fresh()}"):
            continue
        p.click(600, 716)
        p.keys.do("text Dove eri stanotte?")
        time.sleep(1.5)
        p.keys.do("enter")
        check(f"suspect {s} answers", until(lambda: len(model.asked) > before, 60))
        time.sleep(4)
        p.shot(f"hw-chat-{s}")
        if any("You did it" in part for part in model.parts()[before:]):
            culprit = s
            break
    if not check("the culprit is one of them", culprit is not None):
        return
    p.click(400, 200)  # the keys go back to the game
    p.shot("hw-accuse")
    p.click(*p.button(f"Accuse({culprit})"))
    solved = until(lambda: '"solved"' in p.case(), 60)
    time.sleep(4)
    p.shot("hw-verdict")
    save = {}
    try:
        with open(os.path.join(p.home, ".local/share/lite/happywalk/save.json")) as f:
            save = json.load(f).get("happywalk.progress", {})
    except OSError:
        pass
    check("the case is solved and kept", solved and (save.get("solved") == 1 if isinstance(save, dict) else '"solved":1' in str(save)), f"{p.case()} {save}")


def large(a):
    """The panels with larger text: looked at in the pictures."""
    p = Play(a, "lite-happywalk", theme={"style.text_scale": 1.4})
    try:
        if check("text size 1.4 draws", p.start() and p.fresh()):
            p.shot("hw-large-wardrobe")
            for dy in (30, 30, 30):
                p.bot.do(f"move {p.at[0] + 1000} {p.at[1] + 400}")
                p.bot.do(f"wheel {dy}")
            time.sleep(1.5)
            p.shot("hw-large-wardrobe-end")
            p.click(1152, 718)
            until(lambda: 'room "office"' in p.case(), 60)
            time.sleep(8)
            p.shot("hw-large-office")
            p.click(505, 565)
            until(lambda: 'room "town"' in p.case(), 60)
            p.fresh()
            p.shot("hw-large-town")
    finally:
        p.stop()


def cpu(pid):
    """Seconds of processor time of a program and its children."""
    total = 0
    for f in glob.glob("/proc/[0-9]*/stat"):
        try:
            with open(f) as s:
                v = s.read().rsplit(")", 1)[1].split()
        except OSError:
            continue
        if int(f.split("/")[2]) == pid or int(v[1]) == pid:
            total += int(v[11]) + int(v[12])
    return total / os.sysconf("SC_CLK_TCK")


def measure(a):
    def run(name, what, ready, line, **env):
        p = Play(a, name, **env)
        if name == "lite-happywalk":
            data = os.path.join(p.home, ".local/share/lite/happywalk")
            os.makedirs(data)
            with open(os.path.join(data, "save.json"), "w") as f:
                json.dump({"happywalk.city": TOWN, "happywalk.look": {}, "lite.liteaura": True}, f)
        try:
            p.start()
            ready(p)
            time.sleep(6)
            seen, t, c = len(p.lines()), time.time(), cpu(p.p.pid)
            time.sleep(20)
            c = (cpu(p.p.pid) - c) / (time.time() - t)
            found = [m for l in p.lines()[seen:] if (m := re.search(line, l))]
            rates = [float(m[1]) for m in found]
            more = f", panels painted {sum(int(m[2]) for m in found)}" if name == "lite-happywalk" else ""
            card = next((l for l in p.lines() if l.startswith("card: ") or "OpenGL API" in l), "")
            check(f"{name}, {what}", rates, f"{min(rates, default=0)} to {max(rates, default=0)} frames/s, {c * 100:.0f}% of a core{more}; {card}")
            p.shot(f"measure-{name}-{what.replace(' ', '-')}")
        finally:
            p.stop()

    walk = r"^([\d.]+) frames/s, .*?(\d+) panels painted"
    for what, threads in (("its threads", ""), ("Bevy's threads", "0")):
        run("lite-happywalk", what, lambda p: p.fresh(3), walk, LITE_HAPPYWALK_TEST="place:3.5:12:0", LITE_HAPPYWALK_THREADS=threads)

    def found_planet(p):
        until(lambda: [l for l in p.lines() if "primitives" in l][2:], 60)
        p.click(480, 247)
        until(lambda: [l for l in p.lines() if re.search(r"primitives [1-9]", l)], 60)

    run("lite-oorbit", "a new planet", found_planet, r"primitives [1-9].* fps (\d+)", OORBIT_QUERY="stats")


def oorbit(a):
    p = Play(a, "lite-oorbit", OORBIT_QUERY="stats")
    try:
        check("Oorbit's window", p.start())
        stats = until(lambda: [l for l in p.lines() if "primitives" in l][2:], 120)
        check("Oorbit draws", stats, stats[-1] if stats else "")
        p.shot("oo-choice")
        p.click(480, 247)  # the temperate planet
        drawn = lambda: [l for l in p.lines() if re.search(r"primitives [1-9]", l)]
        check("a planet begins", until(drawn, 120), (drawn() or [""])[-1])
        time.sleep(20)
        p.shot("oo-planet")
        check("no script error", not [l for l in p.lines() if "SCRIPT ERROR" in l])
    finally:
        p.stop()


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--archives", required=True)
    ap.add_argument("--shots", required=True)
    ap.add_argument("--hardware", action="store_true")
    ap.add_argument("--card", choices=["intel", "amd"])
    ap.add_argument("what", nargs="*", default=["notices", "oorbit", "happywalk"])
    a = ap.parse_args()
    a.shots = os.path.abspath(a.shots)
    if a.hardware:
        os.environ["LITE_TEST_RENDERER"] = "gles2"
        node = ct.render_node("i915") or ct.render_node("xe") or ct.render_node("amdgpu")
        if node:
            os.environ["WLR_RENDER_DRM_DEVICE"] = node
    if a.card:
        os.environ["WGPU_ADAPTER_NAME"] = {"intel": "Intel", "amd": "AMD"}[a.card]
        os.environ["DRI_PRIME"] = {"intel": "0", "amd": "1"}[a.card]
    os.makedirs(a.shots, exist_ok=True)
    a.root = os.path.join(a.shots, ".root")
    for f in glob.glob(os.path.join(a.archives, "*-deb.tar.gz")):
        with tarfile.open(f) as t:
            t.extractall(a.root, filter="data")
    for w in a.what:
        print(f"== {w}", flush=True)
        {"notices": notices, "happywalk": happywalk, "oorbit": oorbit, "measure": measure}[w](a)
    print(f"{len(FAILED)} failed" + "".join(f"\n  {f}" for f in FAILED))
    sys.exit(1 if FAILED else 0)


if __name__ == "__main__":
    main()
