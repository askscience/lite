#!/usr/bin/env python3
"""Runs every packaged program on an emulated old processor.

    scripts/release/cpu-test.py DIST x86-64|bonnell [--one]

DIST holds the archives of scripts/package.sh. Each lite-* program starts under
qemu-x86_64 with a processor that has only what the build may use. Apps with an
MCP server also get `initialize`, `tools/list` and every read-only tool that
needs no argument: that opens their databases and runs their cores. Only an
illegal instruction fails the test; a tool that answers with an error (no
network, no compositor) is fine.

--one: DIST holds a single package (publish-one.yml), so nothing is asked of how
much there is to run; lite-session and lite-icons have no program at all.
"""
import json
import os
import select
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
from pathlib import Path

# qemu64: the first x86-64 generation plus SSE3 and CX16. Conroe: up to SSSE3,
# and the MOVBE of the Atoms; no SSE4, no AVX.
MODELS = {"x86-64": "qemu64", "bonnell": "Conroe,movbe=on"}
# Seconds of tool calls for one app.
LIMIT = 150


def rpc(n, method, params):
    return json.dumps({"jsonrpc": "2.0", "id": n, "method": method, "params": params}) + "\n"


class Server:
    def __init__(self, cmd, env):
        self.log = tempfile.TemporaryFile()  # a pipe nobody reads would fill and block it
        self.p = subprocess.Popen(cmd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.log)
        os.set_blocking(self.p.stdout.fileno(), False)
        self.buf = b""

    def ask(self, n, method, params, timeout):
        """The answer to request n; None when the program ended or took too long."""
        try:
            self.p.stdin.write(rpc(n, method, params).encode())
            self.p.stdin.flush()
        except OSError:
            return None
        end = time.time() + timeout
        while time.time() < end:
            while b"\n" in self.buf:
                line, self.buf = self.buf.split(b"\n", 1)
                try:
                    m = json.loads(line)
                except ValueError:
                    continue
                if m.get("id") == n and "method" not in m:
                    return m
            if select.select([self.p.stdout], [], [], 0.5)[0]:
                data = self.p.stdout.read()
                if data == b"":
                    return None
                self.buf += data or b""
        return None

    def end(self):
        """Closes it; what it printed on stderr."""
        try:
            self.p.stdin.close()
        except OSError:
            pass
        try:
            self.p.wait(10)
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.wait()
        self.log.seek(0)
        return self.log.read().decode(errors="replace")


def illegal(code, err):
    return "Illegal instruction" in err or code in (-4, 132)


def loader(root, prog):
    """How a program built against the shared library starts before it is installed:
    by the loader of its own archive, which the program names under /usr/lib/lite."""
    lib = root / "usr/lib/lite"
    ld = lib / "ld-musl-x86_64.so.1"
    with open(prog, "rb") as f:
        shared = b"/usr/lib/lite/ld-musl" in f.read(4096)
    if not shared:
        return []
    assert ld.is_file(), f"{prog.name} needs the lite-ui archive beside it"
    return [str(ld), "--library-path", str(lib)]


def main():
    dist, cpu = Path(sys.argv[1]), sys.argv[2]
    one = sys.argv[3:] == ["--one"]
    qemu = [shutil.which("qemu-x86_64") or sys.exit("qemu-x86_64 (qemu-user) is missing"), "-cpu", MODELS[cpu]]
    tmp = Path(tempfile.mkdtemp(prefix="cpu-test-"))
    for a in sorted(dist.glob("lite-*.tar.gz")):
        with tarfile.open(a) as t:
            t.extractall(tmp / "root", filter="data")
    bad, called, served = [], 0, 0
    programs = sorted(p for p in (tmp / "root").glob("usr/**/bin/lite-*") if p.read_bytes()[:4] == b"\x7fELF")
    assert one or len(programs) > 20, f"only {len(programs)} programs in {dist}"
    for prog in programs:
        home = tmp / "home" / prog.name
        run = home / "run"
        run.mkdir(parents=True, mode=0o700)
        env = {"HOME": str(home), "XDG_RUNTIME_DIR": str(run), "PATH": f"{tmp}/none:/usr/bin:/bin", "LITE_AUDIO": "null", "LANG": "C.UTF-8"}
        t0, note = time.time(), "starts"
        s = Server(qemu + loader(tmp / "root", prog) + [str(prog), "--mcp"], env)
        hello = {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "cpu-test", "version": "1"}}
        if s.ask(1, "initialize", hello, 40):
            served += 1
            s.p.stdin.write(b'{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
            tools = ((s.ask(2, "tools/list", {}, 40) or {}).get("result") or {}).get("tools", [])
            n = 0
            for t in tools:
                if not t.get("annotations", {}).get("readOnlyHint") or t.get("inputSchema", {}).get("required"):
                    continue
                if time.time() - t0 > LIMIT or s.p.poll() is not None:
                    break
                s.ask(10 + n, "tools/call", {"name": t["name"], "arguments": {}}, 40)
                n += 1
            called += n
            note = f"server, {n} tools"
        err = s.end()
        if illegal(s.p.returncode, err):
            bad.append(prog.name)
            note = "ILLEGAL INSTRUCTION"
        print(f"{prog.name:22} {note} ({time.time() - t0:.0f} s)", flush=True)
    print(f"{len(programs)} programs on {MODELS[cpu]}: {served} servers, {called} tools called, {len(bad)} failed")
    if not one and (served < 15 or called < 20):
        sys.exit("the test reached too little: fix it before trusting it")
    if bad:
        sys.exit("cannot run on this processor: " + ", ".join(bad))


if __name__ == "__main__":
    main()
