#!/usr/bin/env python3
"""Whether lite-lock opens with the user's real password on Debian, Fedora and Alpine.

    scripts/lock-password-test.py deb|rpm|apk --packages DIR --typebot FILE [--out DIR]

For the `lock-password` job of the check workflow, on a throwaway machine with docker:
nothing here is meant for a computer someone uses, and the script refuses to run
outside GitHub Actions. It starts the distribution's own container, installs the
packages in DIR with its package manager (dependencies from the distribution), makes an
account with a password made up on the spot, and as that account, not root:

  1. a right password opens; wrong, empty and very long ones do not;
  2. with spaces, accents and symbols in it;
  3. also after several wrong ones, with pam_faillock where the distribution has it;
  4. what checks the password is missing or broken: lite-lock says so and does not lock;
  5. the password is in no log, argument, environment or file.

The lock screen itself is locked and typed into, in a headless sway in the container.
Prints one line for each check and never the password. Nothing is published.
"""

import argparse
import os
import secrets
import socket
import subprocess
import sys
import threading
import time

IMAGE = {"deb": "debian:13", "rpm": "fedora:latest", "apk": "alpine:3.24"}
INSTALL = {
    "deb": "apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq /packages/*.deb",
    "rpm": "dnf install -y -q /packages/*.rpm",
    "apk": "apk add -q --allow-untrusted /packages/*.apk",
}
# For the test alone, after the packages have shown that they need nothing more.
TOOLS = {
    "deb": "DEBIAN_FRONTEND=noninteractive apt-get install -y -qq strace grim",
    "rpm": "dnf install -y -q strace grim authselect findutils",
    "apk": "apk add -q strace grim",
}
USER = "locktest"
RUN = "/run/locktest"


class Box:
    def __init__(self, a):
        self.fmt, self.out, self.failed, self.lines = a.format, os.path.abspath(a.out), 0, []
        os.makedirs(self.out, exist_ok=True)
        self.name = f"lite-lock-{a.format}-{os.getpid()}"
        # A mark that is found again however the rest gets written (strace, logs).
        self.mark = "Zq7" + secrets.token_hex(5)
        self.pw = self.mark + " è già ß ñ€ \"$x`; #'\\!%"
        logs = os.path.join(self.out, "dev")
        os.makedirs(logs, exist_ok=True)
        self.syslog = []
        s = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
        s.bind(os.path.join(logs, "log"))
        os.chmod(os.path.join(logs, "log"), 0o777)
        threading.Thread(target=lambda: [self.syslog.append(s.recv(65536)) for _ in iter(int, 1)], daemon=True).start()
        # SYS_PTRACE: strace below. SYS_NICE: Fedora's sway carries it as a file capability.
        subprocess.run(["docker", "run", "-d", "--name", self.name, "--cap-add", "SYS_PTRACE", "--cap-add", "SYS_NICE", "-v", f"{os.path.abspath(a.packages)}:/packages:ro", "-v", f"{os.path.abspath(a.typebot)}:/typebot:ro", "-v", f"{logs}/log:/dev/log", IMAGE[a.format], "sleep", "7200"], check=True, stdout=subprocess.DEVNULL)

    def sh(self, script, user=None, stdin=None, env=(), detach=False):
        cmd = ["docker", "exec"] + (["-d"] if detach else ["-i"])
        for e in env:
            cmd += ["-e", e]
        if user:
            cmd += ["-u", user, "-e", f"XDG_RUNTIME_DIR={RUN}", "-e", f"HOME=/home/{user}", "-e", "WAYLAND_DISPLAY=wayland-1", "-e", "LITE_LANG=en", "-e", "LITE_AUDIO=null"]
        data = stdin.encode() if isinstance(stdin, str) else stdin or b""
        r = subprocess.run(cmd + [self.name, "sh", "-c", script], input=None if detach else data, stdin=subprocess.DEVNULL if detach else None, capture_output=True, timeout=1500)
        r.out, r.err = r.stdout.decode("utf-8", "replace"), r.stderr.decode("utf-8", "replace")
        return r

    def root(self, script, stdin=None):
        r = self.sh(script, stdin=stdin)
        if r.returncode:
            sys.exit(f"in the container: {script.replace(self.mark, '***')}: {r.err[-2000:].replace(self.mark, '***')}")
        return r.out

    def check(self, what, ok, more=""):
        self.failed += not ok
        self.say(("PASS  " if ok else "FAIL  ") + what + (f" ({more})" if more else ""))

    def say(self, line):
        line = line.replace(self.mark, "***")
        self.lines.append(line)
        print(line, flush=True)

    def set_password(self, pw):
        self.root("chpasswd", stdin=f"{USER}:{pw}\n")

    # ---- the check alone: `lite-lock --check`

    def ask(self, pw):
        return self.sh("lite-lock --check", USER, pw + "\n").returncode

    def answers(self, when):
        got = [self.ask(p) for p in (self.pw, "not it", "", self.pw + "x" * 5000, "x" * 5000, self.pw[:-1], self.pw.swapcase())]
        self.check(f"{when}: right opens (0), wrong, empty, right with 5000 more, 5000, one short, other case do not (1)", got == [0, 1, 1, 1, 1, 1, 1], str(got))

    # ---- the screen, in a headless sway

    def sway(self):
        self.root(f"mkdir -p {RUN} && chown {USER} {RUN} && chmod 700 {RUN}")
        self.sh("printf 'output HEADLESS-1 resolution 1024x600\\nfocus_follows_mouse no\\n' > /tmp/sway.conf; exec sway -c /tmp/sway.conf > /tmp/sway.log 2>&1", USER, env=("WLR_BACKENDS=headless", "WLR_RENDERER=pixman", "WLR_LIBINPUT_NO_DEVICES=1"), detach=True)
        if not self.until(lambda: self.sh(f"test -S {RUN}/wayland-1", USER).returncode == 0, 20):
            sys.exit("sway did not start: " + self.sh("cat /tmp/sway.log").out[-2000:])
        time.sleep(1)

    def until(self, f, limit=8.0):
        end = time.time() + limit
        while time.time() < end:
            if f():
                return True
            time.sleep(0.1)
        return False

    def locked(self):
        return self.sh("lite-lock --status", USER).returncode == 0

    def lock(self):
        r = self.sh("lite-lock", USER)
        return r.returncode == 0 and self.locked(), r

    def type(self, text):
        p = subprocess.Popen(["docker", "exec", "-i", "-u", USER, "-e", f"XDG_RUNTIME_DIR={RUN}", "-e", "WAYLAND_DISPLAY=wayland-1", self.name, "/typebot", "--lines", "èàßñ€"], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL)
        time.sleep(0.7)
        p.stdin.write((f"text {text}\n" if text else "").encode() + b"enter\n")
        p.stdin.flush()
        time.sleep(0.5)
        p.stdin.close()
        p.wait(20)
        time.sleep(1.2)

    def shot(self, name):
        r = subprocess.run(["docker", "exec", "-u", USER, "-e", f"XDG_RUNTIME_DIR={RUN}", "-e", "WAYLAND_DISPLAY=wayland-1", self.name, "grim", "-"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        with open(os.path.join(self.out, f"{self.fmt}-{name}.png"), "wb") as f:
            f.write(r.stdout)

    def screen(self, name):
        """Locks, tries what must not open, waits, and opens."""
        ok, r = self.lock()
        self.check(f"{name}: the screen locks", ok, r.err.strip()[-200:])
        if not ok:
            return
        self.shot(f"{name}-locked")
        self.type("")
        self.check(f"{name}: an empty password keeps it locked", self.locked())
        self.type("not it")
        self.check(f"{name}: a wrong one too", self.locked())
        self.type(self.pw + "x" * 600)
        self.check(f"{name}: the right one with 600 more too", self.locked())
        self.type("not this either")
        self.shot(f"{name}-wait")
        self.check(f"{name}: and a third wrong one, after which the wait shows (see the picture)", self.locked())
        time.sleep(4)
        self.type(self.pw)
        opened = self.until(lambda: not self.locked())
        self.shot(f"{name}-after")
        self.check(f"{name}: the right password opens it", opened)
        if not opened:
            self.sh("pkill -u locktest lite-lock")

    # ---- what checks the password is broken

    def refuses(self, what, broken, undo):
        self.root(broken)
        try:
            r = self.sh("lite-lock", USER)
            still = self.locked() or self.sh("cat /proc/[0-9]*/cmdline | tr '\\0' ' ' | grep -q 'lite-lock --scree[n]'").returncode == 0
            self.check(f"{what}: refuses before locking and says why", r.returncode == 1 and not still and "not locking" in r.err, r.err.strip()[-260:])
        finally:
            self.root(undo)

    def end(self):
        subprocess.run(["docker", "rm", "-f", self.name], stdout=subprocess.DEVNULL)
        with open(os.path.join(self.out, f"{self.fmt}.txt"), "w") as f:
            f.write("\n".join(self.lines) + "\n")


def run(b):
    b.root(INSTALL[b.fmt])
    b.say("on " + b.root(". /etc/os-release; echo \"$PRETTY_NAME\"").strip())
    b.root(f"adduser -D {USER}" if b.fmt == "apk" else f"useradd -m {USER}")
    b.set_password(b.pw)
    who = b.sh("id -u; stat -L -c '%A %U:%G %n' /usr/sbin/unix_chkpwd /sbin/unix_chkpwd /bin/su 2>/dev/null", USER).out.split("\n")
    b.check("lite-lock runs as the user, not root", who[0] not in ("0", ""), "; ".join(w for w in who if w))
    b.answers("as installed")
    b.set_password("Plain-" + b.mark)
    b.check("a plain password opens, the old one does not", (b.ask("Plain-" + b.mark), b.ask(b.pw)) == (0, 1))
    b.set_password(b.pw)
    b.root(TOOLS[b.fmt])

    # Everything the user could see of other programs while passwords are typed.
    b.root("cat > /root/mark && chmod 600 /root/mark", stdin=b.mark + "\n")
    b.sh("while :; do cat /proc/[0-9]*/cmdline /proc/[0-9]*/environ 2>/dev/null | grep -a -F -f /root/mark >> /tmp/seen; : > /tmp/looked; sleep 0.02; done", detach=True)
    b.sway()
    b.screen("installed")

    # Many wrong ones in a row, with the distribution's own counting on.
    if b.fmt == "rpm":
        r = b.sh("authselect select local with-faillock --force && grep -c faillock /etc/pam.d/system-auth")
        b.say(f"NOTE  pam_faillock on through authselect: {'yes' if r.returncode == 0 else 'no: ' + r.err[-200:]}")
    wrong = [b.ask(f"wrong {i}") for i in range(6)]
    b.check("after six wrong ones the right one still opens", b.ask(b.pw) == 0, str(wrong))
    if b.fmt == "rpm":
        b.say("NOTE  failures pam_faillock counted: " + str(b.sh(f"faillock --user {USER} | grep -c -w V").out.strip()))

    # Broken in every way; the real files come back after each.
    chk = b.root("readlink -f /usr/sbin/unix_chkpwd || readlink -f /sbin/unix_chkpwd").strip()
    su = b.root("readlink -f /bin/su").strip()
    b.root(f"mkdir -p /keep && cp -a {chk} /keep/chk && cp -a {su} /keep/su && cp -a /etc/pam.d /keep/pam.d 2>/dev/null || true")
    fix = f"rm -f {chk} {su}; cp -a /keep/chk {chk}; cp -a /keep/su {su}; rm -rf /etc/pam.d; cp -a /keep/pam.d /etc/pam.d"
    junk = lambda f: f"rm -f {f}; echo junk > {f}; chmod 4755 {f}"
    fails = lambda f: f"rm -f {f}; printf '#!/bin/sh\\nexit 127\\n' > {f}; chmod 4755 {f}"
    b.refuses("unix_chkpwd and su missing", f"rm -f {chk} {su}", fix)
    b.refuses("neither set-id", f"chmod u-s,g-s {chk} {su}", fix)
    b.refuses("unix_chkpwd damaged, su missing", f"{junk(chk)}; rm -f {su}", fix)
    b.refuses("unix_chkpwd without its libraries (status 127), su missing", f"{fails(chk)}; rm -f {su}", fix)
    if b.fmt == "apk":
        b.say("NOTE  BusyBox's su reads no PAM files: nothing to break there")
    else:
        common = "common-auth" if b.fmt == "deb" else "system-auth"
        b.refuses("unix_chkpwd missing, su damaged", f"rm -f {chk}; {fails(su)}", fix)
        b.refuses("unix_chkpwd missing, su's PAM file missing", f"rm -f {chk} /etc/pam.d/su", fix)
        b.refuses("unix_chkpwd missing, PAM names a module that is not there", f"rm -f {chk}; f=$(readlink -f /etc/pam.d/{common}); sed -i 's/pam_unix.so/pam_gone.so/' $f", fix + f"; f=$(readlink -f /etc/pam.d/{common}); sed -i 's/pam_gone.so/pam_unix.so/' $f")
        b.refuses("the account is locked (passwd -l)", f"passwd -l {USER}", f"passwd -u {USER}")
    b.answers("with everything back in place")

    # Without unix_chkpwd su does it, alone. pam_faillock then counts, as at a login.
    b.root(f"rm -f {chk}")
    if b.fmt == "rpm":
        r = [b.ask(b.pw), b.ask("wrong"), b.ask("wrong"), b.ask("wrong"), b.ask(b.pw)]
        b.say(f"NOTE  through su with pam_faillock: right, 3 wrong, right: {r}; faillock's own lockout {'applies' if r[-1] else 'does not apply'} then")
        b.root(f"faillock --user {USER} --reset; authselect select local --force")
    b.answers("unix_chkpwd missing, su checks")
    b.screen("su-only")
    b.root(fix)

    # Where the password has been.
    b.check("in no argument and no environment while it was typed", b.root("test -e /tmp/looked && cat /tmp/seen | wc -l").strip() == "0")
    left = b.sh("grep -r -a -l -F -f /root/mark / --exclude-dir=proc --exclude-dir=sys --exclude=mark 2>/dev/null").out.split()
    b.check("in no file of the system", not left, " ".join(left))
    b.root(f"cat > /tmp/in && chmod 644 /tmp/in", stdin=b.pw + "\n")
    trace = f"strace -f -v -y -s 9999 -u {USER} -o /root/trace -e trace=execve,write,sendto,sendmsg,openat sh -c 'lite-lock --check < /tmp/in'; e=$?; rm -f /tmp/in; cat /root/trace; rm -f /root/trace; exit $e"
    r = b.sh(trace)
    calls = [l for l in r.out.split("\n") if b.mark in l]
    b.check("traced: written once, to the helper's pipe, and passed nowhere else", r.returncode == 0 and len(calls) == 1 and "write(" in calls[0] and "<pipe:" in calls[0], f"status {r.returncode}, {len(calls)} call(s) with it: " + ", ".join(sorted({c.split("(")[0].split()[-1] for c in calls})))
    logs = b"\n".join(b.syslog)
    b.check("in no message to the system log", b.mark.encode() not in logs and len(b.syslog) > 0, f"{len(b.syslog)} messages, {logs.count(b'password check failed')} of them unix_chkpwd's \"password check failed\"")
    if b.fmt != "apk":
        b.say("NOTE  " + b.sh(f"passwd -S {USER}", USER).out.strip()[:40])


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("format", choices=IMAGE)
    ap.add_argument("--packages", required=True)
    ap.add_argument("--typebot", required=True)
    ap.add_argument("--out", default="lock-password")
    a = ap.parse_args()
    if os.environ.get("GITHUB_ACTIONS") != "true":
        sys.exit("only on a throwaway runner of GitHub Actions (docs/lock.md)")
    b = Box(a)
    try:
        run(b)
    finally:
        b.end()
    print(f"{b.failed} failed")
    sys.exit(1 if b.failed else 0)


if __name__ == "__main__":
    main()
