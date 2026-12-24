#!/usr/bin/env python3
"""Sync between three computers that are three folders of this one: the real programs,
each with a home and a runtime folder of its own, on 127.0.0.1 only. The first one also
has a private headless sway with Settings open on the Sync page; a picture of each step
is left in --out.

    scripts/sync-test.py --bin DIR [--size 1024x600] [--scale 1] [--lang en] [--out DIR]
    scripts/sync-test.py --bin DIR --cost 60      # what the service costs at rest

DIR holds lite-sync, lite-settings and, to have a server in it too, lite-sync-server (the
artifacts of the check workflow, see docs/development.md). No relay, no other machine, no
sound; only programs started here are stopped, by their process id. --cost needs neither
sway nor lite-settings.
"""

import argparse
import importlib.util
import json
import os
import shutil
import sqlite3
import stat
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("click_test", os.path.join(HERE, "click-test.py"))
ct = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ct)

SECRET = "sk-test-never-to-travel"


class Pc:
    def __init__(self, t, name, env=None):
        self.t, self.name = t, name
        self.dir = os.path.join(t.dir, name)
        self.home = os.path.join(self.dir, "home")
        self.conf = os.path.join(self.home, ".config/lite")
        os.makedirs(os.path.join(self.conf, "themes"))
        screen = env is not None
        env = dict(env or os.environ)
        if not screen:
            env["XDG_RUNTIME_DIR"] = os.path.join(self.dir, "run")
            os.makedirs(env["XDG_RUNTIME_DIR"], mode=0o700)
            for k in ("WAYLAND_DISPLAY", "SWAYSOCK", "DISPLAY"):
                env.pop(k, None)
        for k in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_SESSION_ID"):
            env.pop(k, None)
        # The desktop's stand-ins first: no sound and no power action from a test.
        self.env = dict(env, HOME=self.home, LITE_AUDIO="null", LITE_AUDIO_IN="null", LITE_LANG=t.lang, LITE_I18N_DIR=t.i18n, LITE_SYNC_NET="relay" if t.relay else "loopback", LITE_SYNC_MINUTE_MS=str(t.minute), PATH=f"{t.stub}:{t.bin}:{os.environ['PATH']}")
        self.run = self.env["XDG_RUNTIME_DIR"]
        self.p = None

    def start(self, *args):
        self.p = subprocess.Popen([os.path.join(self.t.bin, "lite-sync"), *(args or ("--daemon",))], env=self.env, stdin=subprocess.DEVNULL, stdout=self.t.log, stderr=self.t.log, preexec_fn=ct.with_parent)
        self.t.procs.append(self.p)

    def say(self, *words, given=""):
        return subprocess.run([os.path.join(self.t.bin, "lite-sync"), *words], env=self.env, input=given, text=True, stdout=self.t.log, stderr=self.t.log, timeout=10).returncode

    def status(self):
        try:
            with open(os.path.join(self.run, "lite/sync.json")) as f:
                return json.load(f)
        except (OSError, ValueError):
            return {}

    def step(self):
        return self.status().get("pairing", {}).get("step")

    def put(self, name, text):
        path = os.path.join(self.conf, name)
        with open(path + ".new", "w") as f:
            f.write(text)
        os.rename(path + ".new", path)

    def text(self, name):
        try:
            with open(os.path.join(self.conf, name)) as f:
                return f.read()
        except OSError:
            return ""


class Test:
    def __init__(self, a):
        self.bin, self.out, self.lang = os.path.abspath(a.bin), a.out, a.lang
        self.minute = 60000 if a.cost else 500
        self.relay = a.cost and a.relay
        os.makedirs(self.out, exist_ok=True)
        self.dir = tempfile.mkdtemp(prefix="sync-test.")
        self.stub = os.path.join(self.dir, "stub")
        os.makedirs(self.stub)
        for name in ("lite-voice", "amixer", "pactl", "systemctl", "loginctl", "doas", "sudo"):
            with open(os.path.join(self.stub, name), "w") as f:
                f.write("#!/bin/sh\nexit 1\n")
            os.chmod(os.path.join(self.stub, name), 0o755)
        # The catalogs as installed: one folder per app.
        self.i18n = os.path.join(self.dir, "i18n")
        shutil.copytree(os.path.join(HERE, "../apps/settings/i18n"), os.path.join(self.i18n, "lite-settings"))
        self.log = open(os.path.join(self.out, "sync.log"), "w")
        self.procs, self.failed, self.sway = [], 0, None

    def check(self, what, ok):
        self.failed += not ok
        print(("ok      " if ok else "FAILED  ") + what, flush=True)
        return ok

    def until(self, what, f, limit=30.0):
        end = time.time() + limit
        while time.time() < end:
            if f():
                return self.check(what, True)
            time.sleep(0.05)
        return self.check(what, False)

    def end(self):
        for p in reversed(self.procs):
            if p.poll() is None:
                p.terminate()
        for p in self.procs:
            try:
                p.wait(3)
            except subprocess.TimeoutExpired:
                p.kill()
        if self.sway:
            self.sway.stop()
        shutil.rmtree(self.dir, ignore_errors=True)


def pair(t, a, b, shot=lambda *_: None):
    a.say("pair")
    t.until(f"{a.name} shows a code", lambda: a.step() == "code" and (t.relay or "?" in a.status()["pairing"]["link"]))
    shot("code")
    b.say("join", given=a.status()["pairing"]["code"].lower() + "\n")
    t.until("both show a number", lambda: a.step() == b.step() == "compare")
    t.check("the same number", a.status()["pairing"]["number"] == b.status()["pairing"]["number"])
    shot("compare")
    a.say("yes")
    time.sleep(0.3)
    t.check("one yes is not enough", not any(c["name"] == b.name for c in a.status()["computers"]))
    shot("waiting")
    b.say("yes")
    for p, o in ((a, b), (b, a)):
        t.until(f"{p.name} has {o.name}", lambda: any(c["name"] == o.name and c["state"] == "synced" for c in p.status().get("computers", [])))


def whole(t, a):
    size = tuple(int(v) for v in a.size.split("x"))
    t.sway = ct.Sway(False, a.scale, size, extra="seat seat0 fallback true\nfocus_follows_mouse no")
    desk, book, third = Pc(t, "Desk", t.sway.env), Pc(t, "Netbook", None), Pc(t, "Third", None)
    assert desk.run.startswith(t.sway.dir) and book.run.startswith(t.dir), "private runtime folders"

    p = subprocess.Popen([os.path.join(t.bin, "lite-settings"), "open", "sync"], env=desk.env, stdin=subprocess.DEVNULL, stdout=t.log, stderr=t.log, preexec_fn=ct.with_parent)
    t.procs.append(p)

    def ui(*words):
        subprocess.run([os.path.join(t.bin, "lite-settings"), *words], env=desk.env, stdin=subprocess.DEVNULL, stdout=t.log, stderr=t.log, timeout=10)

    def shot(name):
        time.sleep(0.6)
        subprocess.run(["grim", os.path.join(t.out, name + ".png")], env=desk.env, check=False)

    time.sleep(1.2)
    shot("off")
    desk.start()
    t.check("off: the service ends at once", desk.p.wait(5) == 0)
    t.check("off: no file, no key", not os.path.exists(os.path.join(desk.home, ".local/share/lite/sync")))

    for pc in (desk, book, third):
        pc.start("on")
        t.until(f"{pc.name} runs", lambda: pc.status().get("name") is not None)
        pc.say("name", pc.name)
    t.until("the name is taken", lambda: desk.status()["name"] == "Desk")
    shot("on")
    port = os.path.join(desk.home, ".local/share/lite/sync/port")
    t.check("alone: not on the network", not os.path.exists(port))
    key = os.path.join(desk.home, ".local/share/lite/sync/key")
    t.check("the key is its owner's only", not os.path.exists(key) or stat.S_IMODE(os.stat(key).st_mode) == 0o600)

    desk.put("settings.conf", "dock=0\ndock_size=2\nlock_after=30\n")
    desk.put("ai.json", json.dumps({"api_key": SECRET}))
    desk.put("voice.env", f"KEY={SECRET}\n")
    desk.put("themes/dusk.json", json.dumps({"name": "Dusk", "palette": {"accent": "#ff8855"}, "api_key": SECRET, "wallpaper": "/home/x/p.png"}))
    pair(t, desk, book, shot)
    shot("paired")
    t.check("the key is its owner's only", stat.S_IMODE(os.stat(key).st_mode) == 0o600)

    for pc in (desk, book, third):
        pc.say("item", "settings", "1")
        pc.say("item", "themes", "1")
    t.until("a setting arrives", lambda: "dock=0" in book.text("settings.conf"))
    t.until("a theme arrives", lambda: "Dusk" in book.text("themes/dusk.json"))
    t.check("what is one machine's stays", not any(k in book.text("settings.conf") for k in ("dock_size=2", "lock_after=30")))
    book.put("settings.conf", book.text("settings.conf").replace("dock=0", "dock=1") + "gap=12\n")
    t.until("and a change comes back", lambda: "gap=12" in desk.text("settings.conf") and "dock=1" in desk.text("settings.conf"))
    os.remove(os.path.join(book.conf, "themes/dusk.json"))
    t.until("a deleted theme goes there too", lambda: not desk.text("themes/dusk.json"))
    t.until("the page has what was replaced", lambda: any(x["gone"] for x in desk.status()["past"]))
    shot("replaced")
    for i in range(1, 4):
        ui("debug", "scroll", "300")
        shot(f"replaced-{i}")
    n = next(x["n"] for x in desk.status()["past"] if x["gone"])
    desk.say("undo", str(n))
    t.until("undo brings it back, everywhere", lambda: "Dusk" in desk.text("themes/dusk.json") and "Dusk" in book.text("themes/dusk.json"))
    ui("debug", "scroll", "-2000")

    pair(t, book, third)
    for pc in (desk, third):
        t.until(f"{pc.name} has the other two", lambda: sum(c["state"] == "synced" for c in pc.status()["computers"]) == 2)
    shot("three")
    gone = next(c["id"] for c in desk.status()["computers"] if c["name"] == "Third")
    desk.say("remove", gone)
    t.until("removed everywhere", lambda: len(book.status()["computers"]) == 1 and not third.status()["computers"])
    desk.put("settings.conf", desk.text("settings.conf").replace("gap=12", "gap=20"))
    t.until("the two go on", lambda: "gap=20" in book.text("settings.conf"))
    time.sleep(1.5)
    t.check("the removed one gets nothing more", "gap=20" not in third.text("settings.conf"))

    book.p.terminate()
    book.p.wait(5)
    desk.put("settings.conf", desk.text("settings.conf").replace("gap=20", "gap=24"))
    time.sleep(2.5)
    shot("away")
    book.start()
    t.until("back, it catches up", lambda: "gap=24" in book.text("settings.conf"))

    for pc, sites in ((desk, ("example.com", "example.org", "a-rather-long-name-of-a-site.example.net")), (book, ("example.com",))):
        cookies(pc, sites)
    desk.say("hand-sites")
    t.until("the sites to choose from", lambda: len(desk.status()["hand"].get("sites", [])) == 3)
    for i in range(1, 5):
        ui("debug", "scroll", "250")
        shot(f"hand-{i}")
    desk.say("hand-stop")
    ui("debug", "scroll", "-2000")
    book.say("hand", book.status()["computers"][0]["id"], "example.com")
    t.until("the other one is asked", lambda: desk.status()["hand"]["step"] == "ask")
    shot("hand-ask")
    t.check("nothing before the yes", cookies(desk) == ["Desk"] * 3)
    desk.say("hand-yes")
    t.until("the sign-ins of one site arrive", lambda: sorted(cookies(desk)) == ["Desk", "Desk", "Netbook"])
    shot("hand-taken")

    if os.path.exists(os.path.join(t.bin, "lite-sync-server")):
        server = Server(t)
        t.until("the server runs", lambda: server.status().get("computers") == 0)
        server.hire(desk, shot)
        desk.say("pair-stop")
        t.until("the other one has it too", lambda: any(s["state"] == "synced" for s in book.status().get("servers", [])))
        shot("server")
        desk.p.terminate()
        desk.p.wait(5)
        book.put("settings.conf", book.text("settings.conf").replace("gap=24", "gap=28"))
        time.sleep(3)
        book.p.terminate()
        book.p.wait(5)
        desk.start()
        t.until("what was written while it was off comes from the server", lambda: "gap=28" in desk.text("settings.conf"))
        data = b"".join(open(os.path.join(d, f), "rb").read() for d, _, fs in os.walk(os.path.join(server.dir, "data")) for f in fs)
        t.check("the server cannot read it", data and b"gap" not in data and b"Dusk" not in data)
        desk.say("paper")
        t.until("a recovery code", lambda: desk.status()["paper"]["code"])
        ui("debug", "scroll", "-2000")
        ui("debug", "scroll", "120")
        shot("paper")
        desk.say("paper-seen")
        for i in range(1, 4):
            ui("debug", "scroll", "300")
            shot(f"server-{i}")
        ui("debug", "scroll", "-2000")
        desk.say("remove", desk.status()["servers"][0]["id"])
        t.until("a removed server has nothing left", lambda: server.status().get("computers") == 0 and server.status()["used"] == 0)
        book.start()
        t.until("both are back", lambda: any(c["state"] == "synced" for c in book.status().get("computers", [])))

    for pc in (book, desk):
        pc.say("join", given="0000-0000-0000\n")
    t.until("a wrong code finds nobody", lambda: desk.step() == "failed" and book.step() == "failed", 60)
    shot("failed")
    desk.say("pair-stop")
    for pc in (book, third):
        found = [f for d, _, fs in os.walk(pc.dir) for f in fs if os.path.isfile(os.path.join(d, f)) and SECRET.encode() in open(os.path.join(d, f), "rb").read()]
        t.check(f"no key of Desk's on {pc.name}", not found)
    desk.say("off")
    t.check("off: it ends", desk.p.wait(10) == 0)
    t.check("off: its state is gone", not desk.status())
    shot("off-again")
    with open(os.path.join(t.out, "sync.log")) as f:
        t.check("nobody panicked", "panicked" not in f.read())


def cookies(pc, sites=None):
    """Invented ones, in a file as Chromium has it. Without `sites`: whose they are."""
    path = os.path.join(pc.home, ".local/share/lite/browser/qtwebengine/Cookies")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    db = sqlite3.connect(path)
    try:
        if sites is None:
            return [v for (v,) in db.execute("SELECT value FROM cookies")]
        texts, ints = ("host_key", "top_frame_site_key", "name", "value", "path"), ("creation_utc", "expires_utc", "is_secure", "is_httponly", "last_access_utc", "has_expires", "is_persistent", "priority", "samesite", "source_scheme", "source_port", "last_update_utc")
        db.execute(f"CREATE TABLE cookies ({', '.join(f'{c} TEXT NOT NULL' for c in texts)}, {', '.join(f'{c} INTEGER NOT NULL' for c in ints)}, encrypted_value BLOB NOT NULL)")
        now = int((time.time() + 11644473600) * 1e6)
        for site in sites:
            db.execute(f"INSERT INTO cookies VALUES ({', '.join('?' * 18)})", ("." + site, "", "sid", pc.name, "/", now, now + 10**12, 1, 1, now, 1, 1, 1, 1, 2, 443, now, b""))
        db.commit()
    finally:
        db.close()


class Server:
    """lite-sync-server, on this machine only and with a folder of its own."""

    def __init__(self, t, port=17685):
        self.t, self.dir = t, os.path.join(t.dir, "server")
        os.makedirs(self.dir)
        with open(os.path.join(self.dir, "conf"), "w") as f:
            f.write(f"name = Attic\nport = {port}\n")
        self.env = dict(os.environ, LITE_SYNC_NET="loopback", LITE_SYNC_SERVER_CONFIG=os.path.join(self.dir, "conf"), LITE_SYNC_SERVER_DATA=os.path.join(self.dir, "data"), LITE_SYNC_SERVER_SOCKET=os.path.join(self.dir, "control.sock"))
        self.exe = os.path.join(t.bin, "lite-sync-server")
        self.p = subprocess.Popen([self.exe, "serve"], env=self.env, stdin=subprocess.DEVNULL, stdout=t.log, stderr=t.log, preexec_fn=ct.with_parent)
        t.procs.append(self.p)

    def status(self):
        r = subprocess.run([self.exe, "status", "--json"], env=self.env, capture_output=True, text=True, timeout=10)
        return json.loads(r.stdout) if r.returncode == 0 else {}

    def hire(self, a, shot=lambda *_: None):
        """Paired with `a` from the command line, as a person does it."""
        t = self.t
        p = subprocess.Popen([self.exe, "pair"], env=self.env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=t.log, text=True, preexec_fn=ct.with_parent)
        t.procs.append(p)
        lines = []

        def upto(good):
            while True:
                l = p.stdout.readline()
                if not l:
                    return ""
                lines.append(l.strip())
                if good(lines[-1]):
                    return lines[-1]

        code = upto(lambda l: len(l) == 14 and l.count("-") == 2)
        a.say("join", given=code.lower() + "\n")
        number = upto(lambda l: len(l.replace(" ", "")) == 6 and l.replace(" ", "").isdigit())
        t.until("the server and the computer show the same number", lambda: a.step() == "compare" and a.status()["pairing"]["number"].replace(" ", "") == number.replace(" ", ""))
        t.check("the page knows that it is a server", a.status()["pairing"]["server"])
        shot("server-compare")
        p.stdin.write("y\n")
        p.stdin.flush()
        a.say("yes")
        t.until(f"{a.name} has the server", lambda: any(s["state"] == "synced" for s in a.status().get("servers", [])))
        t.check("the command says so and ends", p.wait(10) == 0)


def cost(t, seconds):
    def read(p, f):
        with open(f"/proc/{p.pid}/{f}") as h:
            return h.read()

    def rest(what, p):
        def counts():
            s = {l.split(":")[0]: int(l.split()[1]) for l in read(p, "status").splitlines() if "ctxt" in l}
            return sum(s.values()), int(read(p, "schedstat").split()[0])

        time.sleep(4)
        (w0, c0) = counts()
        time.sleep(seconds)
        (w1, c1) = counts()
        m = {l.split(":")[0]: int(l.split()[1]) for l in read(p, "smaps_rollup").splitlines()[1:]}
        print(f"{what}: {m['Rss']} kB resident, {m['Pss']} kB shared out, {m['Private_Dirty']} kB of its own; {(c1 - c0) / 1e6:.2f} ms CPU ({(c1 - c0) / seconds / 1e7:.4f} %), {(w1 - w0) * 60 / seconds:.1f} wakeups a minute", flush=True)

    a, b = Pc(t, "A"), Pc(t, "B")
    a.start("on")
    b.start("on")
    t.until("they run", lambda: a.status() and b.status())
    for pc in (a, b):
        pc.say("name", pc.name)
        if t.relay:
            pc.say("net", *(["public"] if t.relay == "public" else ["own", t.relay]))
    rest("on, nobody paired", a.p)
    pair(t, a, b)
    for pc in (a, b):
        pc.say("pair-stop")
        pc.say("item", "settings", "1")
        pc.say("item", "themes", "1")
    t.until("the items are taken", lambda: all(c["state"] == "synced" and len(c["items"]) == 2 for pc in (a, b) for c in pc.status()["computers"]))
    rest("paired, nothing to do", a.p)
    a.put("settings.conf", "gap=1\n")
    t.until("a first change", lambda: "gap=1" in b.text("settings.conf"))
    time.sleep(2)
    cpu = lambda: int(read(a.p, "schedstat").split()[0]) / 1e6
    before, start = cpu(), time.time()
    a.put("settings.conf", "gap=7\n")
    t.until("a change arrives", lambda: "gap=7" in b.text("settings.conf"))
    took = time.time() - start
    time.sleep(2)
    print(f"one change: {took:.2f} s until it is on the other (0.7 of them waiting for more), {cpu() - before:.1f} ms CPU", flush=True)
    b.p.terminate()
    b.p.wait(5)
    rest("paired, the other away", a.p)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", required=True)
    ap.add_argument("--out", default="/var/tmp/lite-sync-test")
    ap.add_argument("--size", default="1024x600")
    ap.add_argument("--scale", type=float, default=1)
    ap.add_argument("--lang", default="en")
    ap.add_argument("--cost", type=int, metavar="SECONDS")
    ap.add_argument("--relay", metavar="public|ADDRESS", help="with --cost: through this relay only. It leaves this machine")
    a = ap.parse_args()
    t = Test(a)
    try:
        if a.cost:
            cost(t, a.cost)
        else:
            whole(t, a)
    finally:
        t.end()
    print(f"{t.failed} failed; pictures in {t.out}")
    sys.exit(1 if t.failed else 0)


if __name__ == "__main__":
    main()
