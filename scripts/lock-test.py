#!/usr/bin/env python3
"""Tests lite-lock from end to end in a private headless sway.

    scripts/lock-test.py [--bin DIR] [--out DIR] [--size 1024x600]

Needs a build that takes a test password (LITE_LOCK_TEST_PASSWORD) instead of
checking the account's: a debug one, or an optimized one with lite-lock's
`test-password` feature. DIR holds the programs and an `examples` folder with the
two bots; check.yml makes such a set (artifacts lite-bin, then lite-test-bin over it).

    cargo build -p lite-lock -p lite-notifications
    cargo build -p lite-ui --example typebot --example clickbot

It locks a sway of its own, with two outputs, and checks that a wrong password does
not unlock, that a killed lock screen leaves the session locked and comes back,
that messages do not unlock, that the right password does; then the idle lock, the
screens going off and back on, a held screen (org.freedesktop.ScreenSaver) and the
lock before sleep with a stand-in for logind on a private bus. Never touches the
live session or its buses.
"""

import argparse
import importlib.util
import json
import os
import signal
import socket
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("click_test", os.path.join(HERE, "click-test.py"))
ct = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ct)
DEBUG = next((sys.argv[i + 1] for i, a in enumerate(sys.argv) if a == "--bin"), os.path.join(ct.TARGET, "debug"))
DEBUG = os.path.abspath(DEBUG)
LOCK = os.path.join(DEBUG, "lite-lock")
PASSWORD = "Tèst 42!"

LOGIND = r'''
import os, sys
from gi.repository import Gio, GLib
XML = """<node><interface name="org.freedesktop.login1.Manager">
<method name="Inhibit"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="h" direction="out"/></method>
<method name="GetSession"><arg type="s" direction="in"/><arg type="o" direction="out"/></method></interface>
<interface name="org.freedesktop.login1.Session"><property name="Id" type="s" access="read"/></interface></node>"""
S = "/org/freedesktop/login1/session/_31"
bus = Gio.bus_get_sync(Gio.BusType.SYSTEM)
info = Gio.DBusNodeInfo.new_for_xml(XML)
def call(conn, sender, path, iface, member, args, inv):
    if member == "GetSession":
        return inv.return_value(GLib.Variant("(o)", (S,)))
    r, w = os.pipe()
    print("inhibit", args[0], args[3], flush=True)
    GLib.io_add_watch(r, GLib.IO_HUP, lambda *a: print("released", flush=True) or False)
    fds = Gio.UnixFDList.new(); n = fds.append(w); os.close(w)
    inv.return_value_with_unix_fd_list(GLib.Variant("(h)", (n,)), fds)
get = lambda conn, sender, path, iface, prop: GLib.Variant("s", "1")
bus.register_object("/org/freedesktop/login1", info.interfaces[0], call, None, None)
bus.register_object(S, info.interfaces[1], None, get, None)
M = "org.freedesktop.login1.Manager"
say = lambda path, iface, sig, v=None: bus.emit_signal(None, path, iface, sig, v)
def cmd(*a):
    c = sys.stdin.readline().strip()
    # The test closed the pipe. (A watch for IO_IN alone would never run on the
    # hang-up, and the main loop would spin on it.)
    if not c: sys.exit(0)
    if c in ("sleep", "wake"): say("/org/freedesktop/login1", M, "PrepareForSleep", GLib.Variant("(b)", (c == "sleep",)))
    else: say(S, "org.freedesktop.login1.Session", c.capitalize())
    return True
GLib.io_add_watch(0, GLib.IO_IN | GLib.IO_HUP | GLib.IO_ERR, cmd)
bus.connect("closed", lambda *a: os._exit(0))
Gio.bus_own_name_on_connection(bus, "org.freedesktop.login1", 0, lambda *a: print("ready", flush=True), None)
GLib.MainLoop().run()
'''

HOLD = r'''
import sys
from gi.repository import Gio, GLib
b = Gio.bus_get_sync(Gio.BusType.SESSION)
print(b.call_sync("org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver", "org.freedesktop.ScreenSaver", "Inhibit", GLib.Variant("(ss)", ("test", "film")), None, 0, 5000, None), flush=True)
sys.stdin.read()
'''


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", help="the folder of the programs (default: the debug build)")
    ap.add_argument("--out", default="/var/tmp/lite-lock-test")
    ap.add_argument("--size", default="1024x600")
    a = ap.parse_args()
    os.makedirs(a.out, exist_ok=True)
    size = tuple(int(v) for v in a.size.split("x"))
    sway = ct.Sway(False, 1, size)
    run = sway.dir
    home = os.path.join(run, "home")
    os.makedirs(os.path.join(home, ".config/lite"), exist_ok=True)
    env = dict(sway.env, HOME=home, LITE_AUDIO="null", LITE_LOCK_TEST_PASSWORD=PASSWORD, LITE_LANG="en", PATH=DEBUG + ":" + os.environ["PATH"])
    for k in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_SESSION_ID", "LITE_COMPOSITOR"):
        env.pop(k, None)
    procs = []
    failed = []

    def bus(kind):
        p = subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--print-address=1", f"--address=unix:path={run}/{kind}.bus"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, preexec_fn=ct.with_parent)
        procs.append(p)
        return p.stdout.readline().strip()

    env["DBUS_SESSION_BUS_ADDRESS"] = bus("session")
    env["DBUS_SYSTEM_BUS_ADDRESS"] = bus("system")
    # Nothing here may reach the live session.
    assert env["WAYLAND_DISPLAY"].startswith(run) and env["SWAYSOCK"].startswith(run) and env["XDG_RUNTIME_DIR"] == run

    log = open(os.path.join(a.out, "lock.log"), "w")

    def start(*args, **kw):
        p = subprocess.Popen(list(args), env=env, stdin=kw.pop("stdin", subprocess.DEVNULL), stdout=kw.pop("stdout", log), stderr=log, text=True, preexec_fn=ct.with_parent, **kw)
        procs.append(p)
        return p

    def ended(p):
        try:
            p.wait(3)
            return True
        except subprocess.TimeoutExpired:
            return False

    def locked():
        return subprocess.run([LOCK, "--status"], env=env).returncode == 0

    def until(f, limit=5.0):
        end = time.time() + limit
        while time.time() < end:
            if f():
                return True
            time.sleep(0.05)
        return False

    def check(what, ok):
        print(("ok   " if ok else "FAIL ") + what, flush=True)
        if not ok:
            failed.append(what)

    keyboard = start(os.path.join(DEBUG, "examples", "typebot"), "--lines", "".join(sorted(set("abcdef" + PASSWORD))), stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    time.sleep(0.3)

    def typed(text, enter=True):
        for l in ([f"text {text}"] if text else []) + (["enter"] if enter else []):
            keyboard.stdin.write(l + "\n")
            keyboard.stdin.flush()
            keyboard.stdout.readline()
        time.sleep(0.25)

    def shot(name):
        subprocess.run(["grim", "-o", "HEADLESS-1", os.path.join(a.out, name)], env=env)

    def pid_of_screen():
        # /proc/PID/exe of a non-dumpable process is not readable: ask its parent.
        for d in os.listdir("/proc"):
            if d.isdigit():
                try:
                    args = open(f"/proc/{d}/cmdline").read().split("\0")
                    ppid = int(open(f"/proc/{d}/stat").read().rsplit(")", 1)[1].split()[1])
                    if "--screen" in args and args[0] == LOCK and f"XDG_RUNTIME_DIR={run}" in open(f"/proc/{ppid}/environ").read().split("\0"):
                        return int(d)
                except (OSError, ValueError, IndexError):
                    pass
        return None

    def powered():
        return [o["power"] for o in json.loads(sway.msg("-t", "get_outputs", "-r")) if o["active"]]

    def tell(name, msg):
        s = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
        try:
            s.sendto(msg.encode(), f"{run}/lite/{name}.sock")
        except OSError:
            pass

    def picture(output, path):
        """Shoots `output`; whether it shows more than a plain color (which packs
        into a few kB)."""
        if os.path.exists(path):
            os.remove(path)
        subprocess.run(["grim", "-o", output, path], env=env, stderr=subprocess.DEVNULL)
        return os.path.exists(path) and os.path.getsize(path) > 15000

    def active():
        return [o["name"] for o in json.loads(sway.msg("-t", "get_outputs", "-r")) if o["active"]]

    def ready():
        """The lock screen is painted on every output (a debug build needs seconds
        for its first frame): the compositor gives it the keyboard after that."""
        until(lambda: pid_of_screen() and all(picture(o, os.path.join(a.out, "ready.png")) for o in active()), 30)
        time.sleep(0.5)

    def settings(**kw):
        with open(os.path.join(home, ".config/lite/settings.conf"), "w") as f:
            f.write("".join(f"{k}={v}\n" for k, v in kw.items()))

    try:
        sway.msg("create_output")
        start(os.path.join(DEBUG, "lite-background"))
        start(os.path.join(DEBUG, "lite-notifications"))
        time.sleep(1)
        for i in range(3):
            tell("lite-notifications", "notify " + json.dumps({"title": f"Secret {i}", "body": "never shown", "app_name": "Test"}))
        time.sleep(0.5)
        bot = ct.Bot.__new__(ct.Bot)
        bot.p = subprocess.Popen([os.path.join(DEBUG, "examples", "clickbot"), str(size[0]), str(size[1])], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, preexec_fn=ct.with_parent)

        t0 = time.time()
        r = subprocess.run([LOCK], env=env, stderr=log)
        print(f"     lite-lock returned after {(time.time() - t0) * 1000:.0f} ms")
        check("lite-lock returns 0 with the session locked", r.returncode == 0 and locked())
        ready()
        tell("lite-lock-screen", "player " + json.dumps({"state": "playing", "title": "Clair de lune", "artist": "Claude Debussy"}))
        typed("abcdef", False)
        time.sleep(0.5)
        shot("locked.png")
        check("a second lite-lock says locked at once", subprocess.run([LOCK], env=env, stderr=log).returncode == 0)
        typed("")  # the typed text and Enter
        time.sleep(0.9)
        shot("wrong.png")
        check("a wrong password does not unlock", locked())
        for m in ("unlock", "unlocked", "quit", "close"):
            tell("lite-lock-screen", m)
        time.sleep(0.3)
        check("messages do not unlock the screen", locked() and pid_of_screen() is not None)
        for _ in range(2):
            typed("bad")
            time.sleep(0.4)
        shot("wait.png")
        typed(PASSWORD)  # within the two seconds
        time.sleep(0.4)
        check("the right password during the wait is not taken", locked())

        # Outputs that come, go, change scale and size while the session is locked:
        # it stays locked and every output shows the lock screen.
        def drawn(what):
            time.sleep(0.5)
            ready()
            outs = active()
            plain = [o for i, o in enumerate(outs) if not picture(o, os.path.join(a.out, f"out-{what.replace(' ', '-')}-{i + 1}.png"))]
            check(f"{what}: locked and drawn on {len(outs)}", bool(outs) and not plain and locked() and pid_of_screen() == first)

        first = pid_of_screen()
        drawn("two outputs")
        sway.msg("output", "HEADLESS-2", "scale", "2")
        drawn("one at scale 2")
        sway.msg("output", "HEADLESS-1", "scale", "1.5")
        drawn("one at scale 1.5")
        sway.msg("output", "HEADLESS-1", "scale", "1", "mode", "1600x900")
        drawn("another size")
        sway.msg("create_output")
        drawn("a third plugged in")
        sway.msg("output", "HEADLESS-1", "disable")
        drawn("the first off")
        sway.msg("output", "HEADLESS-2", "unplug")
        sway.msg("output", "HEADLESS-3", "disable")
        time.sleep(1)
        check("no output at all: still locked", locked() and pid_of_screen() == first)
        sway.msg("output", "HEADLESS-1", "enable", "mode", a.size)
        sway.msg("output", "HEADLESS-3", "enable")
        drawn("back on")
        typed("bad")
        time.sleep(0.5)
        check("and it still takes the keyboard", locked())
        shot("outputs-back.png")
        time.sleep(4)

        old = pid_of_screen()
        os.kill(old, signal.SIGKILL)
        subprocess.run(["grim", "-o", "HEADLESS-1", os.path.join(a.out, "killed.png")], env=env)
        check("a killed lock screen comes back", until(lambda: pid_of_screen() not in (None, old)))
        ready()
        shot("again.png")
        check("still locked", locked())
        typed(PASSWORD)
        check("the right password unlocks", until(lambda: not locked()))
        time.sleep(0.3)
        shot("unlocked.png")
        check("no lock screen is left", pid_of_screen() is None)

        # A keeper that dies too: the daemon finds the session abandoned and
        # puts a screen up again.
        subprocess.run([LOCK], env=env, stderr=log)
        scr = pid_of_screen()
        sup = int(open(f"/proc/{scr}/stat").read().rsplit(")", 1)[1].split()[1])
        os.kill(sup, signal.SIGKILL)
        os.kill(scr, signal.SIGKILL)
        time.sleep(0.4)
        check("locked with no screen and no keeper", locked() and pid_of_screen() is None)
        subprocess.run([LOCK], env=env, stderr=log)
        check("lite-lock (from another terminal) takes the lock over", pid_of_screen() is not None and locked())
        ready()
        typed(PASSWORD)
        check("and unlocks", until(lambda: not locked()))

        # The daemon, with a stand-in for logind.
        login = start(sys.executable, "-c", LOGIND, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        os.set_blocking(login.stdout.fileno(), True)
        assert login.stdout.readline().strip() == "ready"
        settings(lock_after=0, screen_off_after=0, lock_on_suspend=1)
        daemon = start(LOCK, "--daemon")
        check("the daemon takes a delay inhibitor", login.stdout.readline().strip() == "inhibit sleep delay")

        def say(c):
            login.stdin.write(c + "\n")
            login.stdin.flush()

        say("sleep")
        check("sleep waits for the lock", login.stdout.readline().strip() == "released" and locked())
        say("wake")
        check("a new inhibitor after the wake", login.stdout.readline().strip() == "inhibit sleep delay")
        say("unlock")
        time.sleep(0.4)
        check("loginctl unlock-session does not unlock", locked())
        ready()
        typed(PASSWORD)
        check("unlocked by the password", until(lambda: not locked()))
        say("lock")
        check("loginctl lock-session locks", until(locked))
        ready()
        typed(PASSWORD)
        until(lambda: not locked())

        # The system bus goes away and comes back: nothing spins, and the daemon
        # takes its inhibitor again.
        login.stdin.close()
        check("the stand-in ends with its pipe", ended(login))
        procs[1].terminate()
        procs[1].wait()
        time.sleep(1)
        c0 = cpu(daemon.pid)
        time.sleep(5)
        used = cpu(daemon.pid) - c0
        check(f"no CPU without a system bus ({used} ticks in 5 s)", used < 10)

        # Idle: one minute is the shortest setting.
        settings(lock_after=1, screen_off_after=2, lock_on_suspend=1)
        tell("lite-lock", "reload")
        hold = subprocess.Popen([sys.executable, "-c", HOLD], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log, text=True, preexec_fn=ct.with_parent)
        procs.append(hold)
        hold.stdout.readline()
        cpu0 = cpu(daemon.pid)
        time.sleep(66)
        check("a program that holds the screen stops the idle lock", not locked())
        print(f"     daemon: {cpu(daemon.pid) - cpu0} ticks of CPU in 66 s, {pss(daemon.pid)}")
        hold.stdin.close()
        hold.wait()
        check("it locks by itself once let go", until(locked, 75))
        lockpid = pid_of_screen()
        c0 = cpu(lockpid, False)
        check("the screens go off a minute later", until(lambda: powered() and not any(powered()), 75))
        print(f"     lock screen: {cpu(lockpid, False) - c0} ticks of CPU in that minute")
        bot.do("move 300 300")
        bot.do("move 320 320")
        check("and on again at a touch of the mouse", until(lambda: all(powered())))
        time.sleep(0.4)
        typed(PASSWORD)
        check("unlocked", until(lambda: not locked()))
        bot.stop()
    finally:
        for p in reversed(procs):
            p.terminate()
        for p in procs:
            try:
                p.wait(3)
            except subprocess.TimeoutExpired:
                p.kill()
        sway.stop()
    print(f"{len(failed)} failed; pictures in {a.out}")
    sys.exit(1 if failed else 0)


def family(pid):
    out = [pid]
    for d in os.listdir("/proc"):
        if d.isdigit():
            try:
                if int(open(f"/proc/{d}/stat").read().rsplit(")", 1)[1].split()[1]) == pid:
                    out.append(int(d))
            except OSError:
                pass
    return out


def cpu(pid, children=True):
    n = 0
    for p in family(pid) if children else [pid]:
        f = open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()
        n += int(f[11]) + int(f[12])
    return n


def pss(pid):
    kb = []
    for p in family(pid):
        for l in open(f"/proc/{p}/smaps_rollup"):
            if l.startswith("Pss:"):
                kb.append(int(l.split()[1]))
    return " + ".join(f"{k} kB" for k in kb) + " PSS"


if __name__ == "__main__":
    main()
