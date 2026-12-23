#!/usr/bin/env python3
"""Drives lite-capture's window in a private headless sway and looks at what comes out.

    CARGO_TARGET_DIR=... scripts/capture-test.py [--scale S] [--size WxH] [--shots DIR]
                                                 [--only STEP,...] [--keep]

Needs the release binaries of lite-capture and lite-notifications, the examples
clickbot and typebot, sway, grim and ffmpeg. Nothing of the user's is touched:
its own compositor, home and runtime folder; the webcam is a drawn picture
(LITE_CAPTURE_CAMERA=test); the sound comes from stubs of pactl, parec and
ffmpeg's pulse input first on the PATH, and nothing plays.

Steps: window (preview, meters, sources), webcam, idle (CPU), record (file,
events, the window meanwhile), region, live (a stream to an ffmpeg listening on
127.0.0.1, never a platform), edit (the video editor, from a file to its export).
With --shots each step leaves pictures of the screen to look at.
"""

import argparse
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
spec = importlib.util.spec_from_file_location("click_test", os.path.join(ROOT, "scripts/click-test.py"))
ct = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ct)

APP = "lite-capture"
PACTL = """#!/bin/sh
case "$*" in
  get-default-source) echo test.mic ;;
  get-default-sink) echo test.out ;;
  *) echo '[{"name":"test.mic","description":"Test microphone"},{"name":"test.usb","description":"USB headset"},{"name":"test.out.monitor","description":"Monitor of speakers"}]' ;;
esac
"""
# A tone that comes and goes, at the pace of a real device.
PAREC = """#!/usr/bin/python3 -I
import math, struct, sys, time
n = 0
while True:
    amp = 9000 * (1 + math.sin(n / 9)) if "mic" in " ".join(sys.argv) else 5000
    block = b"".join(struct.pack("<h", int(amp * math.sin(i * 0.35))) for i in range(320))
    sys.stdout.buffer.write(block)
    sys.stdout.buffer.flush()
    n += 1
    time.sleep(0.04)
"""
# A pulse input becomes a generated tone.
FFMPEG = """#!/usr/bin/python3 -I
import os, sys
a, out = sys.argv[1:], []
i = 0
while i < len(a):
    if a[i] == "-f" and i + 1 < len(a) and a[i + 1] == "pulse":
        j = a.index("-i", i)
        out += ["-re", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"]
        i = j + 2
    else:
        out.append(a[i])
        i += 1
os.execv("%s", ["ffmpeg"] + out)
"""

failures = []


def check(what, ok, more=""):
    print(("ok    " if ok else "FAIL  ") + what + (f": {more}" if more else ""), flush=True)
    if not ok:
        failures.append(what)


def cpu(pid):
    """Seconds of CPU a process used so far."""
    with open(f"/proc/{pid}/stat") as f:
        v = f.read().rsplit(")", 1)[1].split()
    return (int(v[11]) + int(v[12])) / os.sysconf("SC_CLK_TCK")


class Capture:
    def __init__(self, a):
        self.a = a
        self.sway = ct.Sway(False, a.scale, a.size, extra="output * bg #28445c solid_color")
        d = self.sway.dir
        self.home, stub = os.path.join(d, "home"), os.path.join(d, "stub")
        for p in (self.home, stub, os.path.join(d, "pulse")):
            os.makedirs(p)
        open(os.path.join(d, "pulse/native"), "w").close()
        for name, text in (("lite-voice", "#!/bin/sh\nexit 0\n"), ("notify-send", "#!/bin/sh\nexit 0\n"), ("xdg-open", "#!/bin/sh\nexit 0\n"), ("pactl", PACTL), ("parec", PAREC), ("ffmpeg", FFMPEG % shutil.which("ffmpeg"))):
            with open(os.path.join(stub, name), "w") as f:
                f.write(text)
            os.chmod(os.path.join(stub, name), 0o755)
        self.videos = os.path.join(self.home, "rec")
        self.env = dict(self.sway.env, HOME=self.home, PATH=stub + ":" + os.environ.get("PATH", ""), LITE_AUDIO="null", LITE_AUDIO_IN="null", LITE_CAPTURE_CAMERA="test", LITE_CAPTURE_DIR=self.videos, LITE_CAPTURE_ENCODER="x264", LITE_UI_TRACE_INPUT="1")
        for k in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "DBUS_SESSION_BUS_ADDRESS", "PULSE_SERVER"):
            self.env.pop(k, None)
        self.procs = []
        self.log = ct.AppLog(os.path.join(d, "capture.log"))
        self.app = None
        self.bot = ct.Bot(self.sway.env, self.sway.logical)
        self.shots = 0

    def run(self, name, *args, log=None):
        out = open(log, "a") if log else subprocess.DEVNULL
        p = subprocess.Popen([os.path.join(ct.BIN, name), *args], env=self.env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=out)
        self.procs.append(p)
        return p

    def open(self, *args):
        self.app = self.run(APP, *args, log=self.log.path)

    def send(self, *args):
        subprocess.run([os.path.join(ct.BIN, APP), *args], env=self.env, stdin=subprocess.DEVNULL, timeout=20)

    def until(self, f, seconds=10):
        end = time.time() + seconds
        while time.time() < end:
            v = f()
            if v:
                return v
            time.sleep(0.1)
        return None

    def window(self):
        return self.sway.window(APP)

    def hits(self):
        """Where each control is, in screen points."""
        with open(self.log.path, "a") as f:
            f.write("--\n")
        found = ct.app_hits(self.sway, self.log, self.env, APP)
        # Only what this answer says, not the ones before.
        last = "\n".join(self.log.lines()).rsplit("\n--\n", 1)[-1]
        return {k: v for k, v in found.items() if f" hit {k} " in last}

    def click(self, key):
        h = self.hits()
        if key not in h:
            raise SystemExit(f"no {key} in {sorted(h)}")
        self.bot.do("click %.1f %.1f 60" % h[key])
        time.sleep(0.5)

    def keys(self, lines):
        chars = "".join(sorted(set("".join(l[5:] for l in lines if l.startswith("text "))))) or "a"
        p = subprocess.Popen([os.path.join(ct.BIN, "examples", "typebot"), "--lines", chars], env=self.sway.env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        # The compositor takes a moment to give a new keyboard the focus.
        time.sleep(0.4)
        for l in lines:
            print(l, file=p.stdin, flush=True)
            p.stdout.readline()
            time.sleep(0.03)
        time.sleep(0.2)
        p.stdin.close()
        p.wait(5)
        time.sleep(0.2)

    def shot(self, name):
        if not self.a.shots:
            return
        os.makedirs(self.a.shots, exist_ok=True)
        self.shots += 1
        subprocess.run(["grim", os.path.join(self.a.shots, f"{self.shots:02}-{name}.png")], env=self.sway.env, check=True)

    def live(self):
        try:
            with open(os.path.join(self.sway.dir, "lite/capture.live")) as f:
                return json.load(f)
        except (OSError, ValueError):
            return None

    def bubble(self):
        try:
            with open(os.path.join(self.home, ".local/share/lite/capture/settings.json")) as f:
                return json.load(f)["camera"]
        except (OSError, ValueError, KeyError):
            return False

    def files(self):
        return sorted(f for f in os.listdir(self.videos) if f.endswith(".mp4")) if os.path.isdir(self.videos) else []

    def tool(self, name, /, **args):
        """Calls a tool of the app's own MCP server."""
        say = [{"id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "capture-test", "version": "1"}}}, {"method": "notifications/initialized"}, {"id": 2, "method": "tools/call", "params": {"name": name, "arguments": args}}]
        p = subprocess.Popen([os.path.join(ct.BIN, APP), "--mcp"], env=self.env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        try:
            for m in say:
                print(json.dumps(dict(m, jsonrpc="2.0")), file=p.stdin, flush=True)
            for line in p.stdout:
                m = json.loads(line)
                if m.get("id") == 2:
                    return m.get("result") or m
        finally:
            p.stdin.close()
            p.wait(10)

    def children(self):
        out = subprocess.run(["ps", "-o", "pid=,comm=", "--ppid", str(self.app.pid)], capture_output=True, text=True).stdout
        return [l.split(None, 1) for l in out.splitlines()]

    def stop(self):
        self.bot.stop()
        for p in self.procs:
            if p.poll() is None:
                p.terminate()
        for p in self.procs:
            try:
                p.wait(3)
            except subprocess.TimeoutExpired:
                p.kill()
        if self.a.keep:
            print("kept", self.sway.dir)
            self.sway.proc.terminate()
        else:
            self.sway.stop()


def probe(path, what):
    o = subprocess.run(["ffprobe", "-v", "error", "-show_entries", what, "-of", "json", path], capture_output=True, text=True).stdout
    return json.loads(o or "{}")


def step_window(c):
    c.open()
    check("the window opens", bool(c.until(lambda: c.window() and c.log.margin())))
    time.sleep(2.5)
    c.shot("window")
    h = c.hits()
    check("the choices are there", all(k in h for k in ("Screen", "Window", "Region", "Cursor", "Webcam", "Record")), ", ".join(sorted(h)))

    # The side panel after the wheel is the one a new painting of it shows.
    x, y = h["Cursor"]
    c.bot.do(f"move {x} {y}")
    for _ in range(4):
        c.bot.do("wheel 60")
    c.bot.do("move 2 2")
    time.sleep(1)
    panel = lambda: subprocess.run(["grim", "-t", "ppm", "-g", f"{round(x) - 120},{round(y) - 60} 240x360", "-"], env=c.sway.env, capture_output=True).stdout
    seen = panel()
    c.shot("scrolled")
    for k in ("ViewLibrary", "ViewRecord"):
        c.click(k)
    c.bot.do("move 2 2")
    time.sleep(1)
    check("the wheel leaves the panel whole", bool(seen) and seen == panel())
    c.bot.do(f"move {x} {y}")
    for _ in range(4):
        c.bot.do("wheel -60")
    time.sleep(0.5)


def step_meters(c):
    for k in ("Mic", "Desktop"):
        c.click(k)
    time.sleep(1.5)
    c.shot("meters")
    check("each sound input has a meter", len(c.children()) == 2, str(c.children()))
    if "MicDevice" in c.hits():
        c.click("MicDevice")
        c.shot("devices")
        c.keys(["down 1", "up 1"])
    c.click("ViewLibrary")
    time.sleep(0.6)
    c.shot("library")
    check("the library listens to nothing", not c.children(), str(c.children()))
    c.click("ViewRecord")


def step_webcam(c):
    if c.children():
        for k in ("Mic", "Desktop"):
            c.click(k)
    c.click("Webcam")
    time.sleep(2.5)
    c.shot("webcam")
    with open(os.path.join(c.home, ".local/share/lite/capture/settings.json")) as f:
        s = json.load(f)
    check("the webcam is on", s["camera"] is True, json.dumps(s["bubble"]))


def step_idle(c):
    c.bot.do("move 2 2")
    time.sleep(3)
    a = cpu(c.app.pid)
    time.sleep(10)
    print(f"      with the webcam: {(cpu(c.app.pid) - a) * 10:.1f}% of a core")
    c.click("Webcam")
    c.bot.do("move 2 2")
    # The picture of the window inside its own picture takes a few rounds to settle.
    time.sleep(10)
    a = cpu(c.app.pid)
    time.sleep(10)
    used = (cpu(c.app.pid) - a) * 10
    check("a still screen costs nothing", used < 0.5, f"{used:.2f}% of a core")
    c.sway.msg("workspace", "2")
    time.sleep(4)
    a = cpu(c.app.pid)
    time.sleep(10)
    used = (cpu(c.app.pid) - a) * 10
    check("nor does a hidden window", used < 0.3, f"{used:.2f}% of a core")
    c.sway.msg("workspace", "1")
    time.sleep(1)


def step_record(c):
    before = len(c.files())
    if c.bubble():
        # It covers the switches below its own.
        c.click("Webcam")
    for k in ("Mic", "Desktop", "Webcam"):
        c.click(k)
    time.sleep(1)
    c.click("Record")
    v = c.until(lambda: (c.live() or {}).get("state") == "recording" and c.live())
    check("it records", bool(v), json.dumps(v))
    time.sleep(1.5)
    c.send("open")
    time.sleep(2)
    c.shot("recording")
    c.send("marker", "here")
    c.send("controls")
    time.sleep(0.5)
    c.shot("controls")
    c.send("pause")
    check("it pauses", bool(c.until(lambda: (c.live() or {}).get("state") == "paused")))
    c.shot("paused")
    c.send("pause")
    time.sleep(1.5)
    c.send("stop")
    check("it saves", bool(c.until(lambda: len(c.files()) == before + 1 and not c.live(), 30)))
    time.sleep(1)
    c.shot("saved")
    if not c.files():
        return
    path = os.path.join(c.videos, c.files()[-1])
    kinds = [s["codec_type"] for s in probe(path, "stream=codec_type")["streams"]]
    check("a picture, a mix and both sounds", kinds == ["video", "audio", "audio", "audio"], str(kinds))
    with open(os.path.join(c.videos, "." + c.files()[-1] + ".capture.json")) as f:
        meta = json.load(f)
    check("the sidecar has the marker and the webcam", [m["label"] for m in meta["markers"]] == ["here"] and meta["camera"] is True)
    if c.a.shots:
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-ss", "2", "-i", path, "-frames:v", "1", os.path.join(c.a.shots, "frame.png")], check=True)


def step_region(c):
    c.click("ViewRecord")
    c.click("Region")
    time.sleep(0.8)
    w, h = c.sway.logical
    c.bot.do("move %d %d" % (w * 0.2, h * 0.2))
    c.bot.do("press")
    c.bot.do("glide %d %d 10" % (w * 0.7, h * 0.6))
    c.bot.do("release")
    time.sleep(0.5)
    c.shot("region")
    # The bar is at the bottom, "Use this area" at its right end: Enter does the same.
    subprocess.run([os.path.join(ct.BIN, "examples", "typebot"), "", "enter"], env=c.sway.env, timeout=10)
    check("the region is taken", bool(c.until(c.window)))
    time.sleep(1.5)
    c.shot("region-chosen")


def step_live(c):
    """A stream to an ffmpeg that listens on this computer: never a platform."""
    c.click("ViewRecord")
    if c.bubble():
        # It stands over the form's fields.
        if "Webcam" in c.hits():
            c.click("Webcam")
    c.click("DestAdd") if "DestAdd" in c.hits() else c.bot.do("move 2 2")
    if "Form(Field(1))" not in c.hits():
        # The group is below the fold: turn the wheel over the side panel.
        x, y = c.hits()["Cursor"]
        c.bot.do(f"move {x} {y}")
        for _ in range(40):
            c.bot.do("wheel 60")
        time.sleep(0.3)
        c.shot("live-empty")
        c.click("DestAdd")
    c.shot("destination")
    c.click("Form(Field(0))")
    c.shot("platforms")
    c.click("Form(Field(0))")
    # Down to the last one, by keyboard.
    c.keys(["down 108", "up 108"] * 4)
    port, key = 19350, "test-key-1234567"
    for i, t in ((1, "Here"), (2, f"rtmp://127.0.0.1:{port}/live"), (3, key)):
        c.click(f"Form(Field({i}))")
        c.keys([f"text {t}"])
    c.shot("destination-filled")
    c.click("Form(Submit)")
    path = os.path.join(c.home, ".local/share/lite/capture/destinations.json")
    text = c.until(lambda: os.path.exists(path) and open(path).read()) or ""
    check("the destination is saved, its key sealed", '"custom"' in text and key not in text, text.replace("\n", ""))
    check("only the user reads it", text and os.stat(path).st_mode & 0o777 == 0o600)
    c.shot("live-ready")
    out = os.path.join(c.sway.dir, "received.mkv")
    receiver = subprocess.Popen(["ffmpeg", "-v", "error", "-y", "-listen", "1", "-i", f"rtmp://127.0.0.1:{port}/live/{key}", "-c", "copy", out], stdin=subprocess.DEVNULL)
    c.procs.append(receiver)
    time.sleep(0.5)
    c.click("GoLive")
    state = lambda: [d["state"] for d in (c.live() or {}).get("live", [])]
    check("it is live", bool(c.until(lambda: state() == ["live"], 20)), json.dumps(c.live()))
    args = "".join(open(f"/proc/{pid}/cmdline").read() for pid, _ in c.children())
    check("no program was told the key", key not in args)
    c.send("open")
    time.sleep(3)
    c.shot("live")
    c.send("controls")
    time.sleep(0.4)
    c.shot("live-pill")
    c.send("stop")
    check("it ends", bool(c.until(lambda: not c.live(), 20)))
    try:
        receiver.wait(10)
    except subprocess.TimeoutExpired:
        check("the receiver heard the end", False)
        receiver.terminate()
    kinds = [s["codec_type"] for s in probe(out, "stream=codec_type").get("streams", [])]
    check("the receiver has picture and sound", kinds == ["video", "audio"], str(kinds))
    check("no key in the log", key not in "\n".join(c.log.lines()))


def step_edit(c):
    """The editor on a made-up film: preview, edits, undo, text, export, and its rest."""
    film = os.path.join(c.home, "film.mp4")
    subprocess.run([shutil.which("ffmpeg"), "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=s=640x360:r=30:d=12", "-f", "lavfi", "-i", "sine=f=330:d=12", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac", film], check=True)
    if c.app is None or c.app.poll() is not None:
        c.open("edit", "file", film)
    else:
        c.send("edit", "file", film)
    c.until(c.window)

    def state():
        with open(c.log.path, "a") as f:
            f.write("--\n")
        c.send("debug", "editor")
        said = lambda: [l for l in "\n".join(c.log.lines()).rsplit("\n--\n", 1)[-1].split("\n") if l.startswith("editor-state {")]
        line = c.until(said, 5)
        return json.loads(line[-1].split(" ", 1)[1]) if line else {}

    def when(f, seconds=20):
        return c.until(lambda: (lambda v: v if v and f(v) else None)(state()), seconds)

    s = when(lambda v: v["clips"] == 2)
    check("the film is a project: picture and sound", bool(s), str(state()))
    check("the stage shows its picture", bool(when(lambda v: v["picture"])))
    check("the preview is rendered in pieces", bool(when(lambda v: v["ready"] and v["ready"] == v["pieces"], 60)), str(state().get("size")))
    c.shot("edit")
    print("      controls: " + ", ".join(sorted(c.hits())))

    # Plays: the clock moves, the picture with it.
    c.click("Ed(Play)")
    s = when(lambda v: v["playing"] and v["t"] > 0.5)
    check("it plays", bool(s), str(state()))
    c.shot("edit-playing")
    c.keys(["down 57", "up 57"])
    check("Space stops it", bool(when(lambda v: not v["playing"])))

    # A split at the playhead, by its key, and back.
    c.keys(["down 31", "up 31"])
    check("S splits picture and sound", bool(when(lambda v: v["clips"] == 4)), str(state().get("clips")))
    c.shot("edit-split")
    c.keys(["down 29", "down 44", "up 44", "up 29"])
    check("Ctrl+Z puts them together", bool(when(lambda v: v["clips"] == 2)), str(state().get("clips")))

    # A clip dragged along the timeline.
    s = state()
    clip = next((k for k in c.hits() if k.startswith("Ed(Clip(")), None)
    if clip:
        c.click(clip)
        check("a click selects a clip", bool(when(lambda v: v["selected"])))
        c.shot("edit-clip")
        x, y = c.hits()[clip]
        for step in (f"move {x} {y}", "press", f"glide {x + 90} {y} 20", "release"):
            c.bot.do(step)
        moved = when(lambda v: any(i[2] > s["items"][0][2] + 0.3 for i in v["items"]))
        check("a drag moves it", bool(moved), str(state()["items"]))
        c.shot("edit-moved")
    for side in ("Media", "Text", "Ai"):
        key = f"Ed(Side({side}))"
        if key in c.hits():
            c.click(key)
            c.shot("edit-" + side.lower())

    # A graphic, when the program that draws them (lite-browser) is there.
    if os.environ.get("LITE_CAPTURE_RENDER"):
        html = '<style>div{position:absolute;inset:30%;border-radius:20px;background:var(--accent,#c026d3);color:#fff;font:700 40px sans-serif;display:grid;place-items:center}</style><div>Title</div>'
        a = c.tool("capture_graphic", project=state()["project"], html=html, at=0, dur=3, name="Title")
        check("a tool adds a graphic", not a.get("isError") and "error" not in a, json.dumps(a)[:300])
        check("the open editor shows it", bool(when(lambda v: v["clips"] + 1 <= len(v["items"]))), str(state()["items"]))
        check("the preview is rendered with it", bool(when(lambda v: v["ready"] == v["pieces"] and not v["working"], 60)), state()["error"])
        x, y, w, h = state()["stage"]
        ox, oy = ct.card_origin(c.sway, APP, c.log)
        at = f"{round(ox + x + w * 0.35)},{round(oy + y + h * 0.5)} 1x1"
        pixel = lambda: tuple(subprocess.run(["grim", "-t", "ppm", "-s", "1", "-g", at, "-"], env=c.sway.env, capture_output=True).stdout[-3:])
        near = lambda p: len(p) == 3 and all(abs(a - b) < 24 for a, b in zip(p, (0xC0, 0x26, 0xD3)))
        check("and stands on the stage", bool(c.until(lambda: near(pixel()), 15)), str(pixel()))
        c.shot("edit-graphic")

    c.click("Ed(Export)")
    c.shot("edit-export-menu")
    c.keys(["down 108", "up 108"] * 3 + ["down 28", "up 28"])
    out = os.path.join(c.videos, "Exports")
    done = lambda: [f for f in (os.listdir(out) if os.path.isdir(out) else []) if not f.startswith(".")]
    check("the film is exported", bool(c.until(done, 90)), str(done()))
    if done():
        info = probe(os.path.join(out, done()[0]), "stream=codec_type:format=duration")
        check("with picture and sound", len(info.get("streams", [])) == 2, json.dumps(info))
    c.shot("edit-exported")

    # Nothing plays, nothing is prepared: the editor sleeps.
    when(lambda v: v["ready"] == v["pieces"] and not v["exporting"], 60)
    time.sleep(6)
    a, t = cpu(c.app.pid), time.time()
    time.sleep(8)
    used = 100 * (cpu(c.app.pid) - a) / (time.time() - t)
    check("the editor at rest uses no CPU", used < 0.5, f"{used:.2f}% of a core")
    check("and runs no program", not [x for x in c.children() if x[1].startswith("ffmpeg")], str(c.children()))
    c.click("ViewLibrary")
    time.sleep(1)
    c.shot("edit-library")

    # The window closed while it plays: nothing is left running.
    c.click("ViewEdit")
    c.click("Ed(Play)")
    c.sway.msg(f"[app_id={APP}] kill")
    gone = c.until(lambda: not c.window(), 5)
    check("the window closes", bool(gone))
    left = lambda: c.app.poll() is None and [x for x in c.children() if x[1].startswith("ffmpeg")]
    check("and nothing keeps playing", bool(c.until(lambda: not left(), 5)), str(left()))


STEPS = {"window": step_window, "meters": step_meters, "webcam": step_webcam, "idle": step_idle, "record": step_record, "region": step_region, "live": step_live, "edit": step_edit}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--scale", type=float, default=1.0)
    ap.add_argument("--size", default="1280x800")
    ap.add_argument("--shots")
    ap.add_argument("--only", default=",".join(STEPS))
    ap.add_argument("--keep", action="store_true")
    a = ap.parse_args()
    a.size = tuple(int(n) for n in a.size.split("x"))
    c = Capture(a)
    try:
        for s in a.only.split(","):
            print(f"-- {s}", flush=True)
            STEPS[s](c)
        errors = [l for l in c.log.lines() if "panicked" in l or l.startswith(APP + ":")]
        check("no complaint in the log", not errors, "; ".join(errors[:5]))
    finally:
        c.stop()
    if failures:
        sys.exit(f"{len(failures)} failed: " + ", ".join(failures))


if __name__ == "__main__":
    main()
