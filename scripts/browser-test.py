#!/usr/bin/env python3
"""End-to-end checks of lite-browser in a private headless sway.

    scripts/browser-test.py [--keep]

Starts its own headless sway (plain sway, pixman), a local page server that
also acts as the browser's HTTP proxy (so pages load from made-up public
names like news.test, which the filter lists treat as ordinary sites; they
exempt localhost and 127.0.0.1 from element hiding), and lite-browser with a
private HOME and software rendering. Then it checks:

The output is the netbook's (1024x600) with a 30 px exclusive bar on top,
and the theme's panel color is slightly translucent, as there.

0. the start page: the window's card lies under the bar and inside the
   output, the start page and the toolbar are opaque (no wallpaper through a
   translucent panel color), and the window fits again when the output
   shrinks;
1. ad blocking in a tab restored from the last session: the page itself reads
   the computed `display` of its two banners (`.ad-slot`, `#ad_banner`, both
   hidden by EasyList's generic rules) and
   reports it to the server; both must be `none`, and the ad script
   (pagead2.googlesyndication.com) must never reach the server;
2. the same for a page opened later from the command line (second instance);
3. on 127.0.0.1 the ad script is still blocked (element hiding is exempt
   there by the lists' own `$generichide` rule, so it is not checked);
4. the link preview: the pointer rests on a link and the preview popup opens;
5. on plain sway the window draws its own card: the top corners of the card
   are rounded (they do not show the toolbar's colour), and square again in
   full screen.

The filter cache is kept in ~/.cache/lite-browser-test/adfilter (the first
run downloads EasyList and EasyPrivacy). Exit status 1 when a check fails.
Never touches the live session. Binaries come from $CARGO_TARGET_DIR
(default ~/.cache/lite-main-target)/release; build them first:
    /var/tmp/claude-scripts/lite-build cargo build --release -p lite-browser -p lite-ui --example clickbot
"""

import argparse
import re
import http.server
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

# Scratch space outside /tmp (the session's tmpfs is small).
tempfile.tempdir = "/var/tmp"
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
spec = importlib.util.spec_from_file_location("click_test", os.path.join(ROOT, "scripts/click-test.py"))
click_test = importlib.util.module_from_spec(spec)
spec.loader.exec_module(click_test)
BIN = click_test.BIN
BROWSER = os.path.join(BIN, "lite-browser")
WALL = "#30a040"
OTHER_WALL = "#c040c0"
# The netbook's output and bar: 1024x600, a 30 px exclusive bar on top.
SCREEN = (1024, 600)
BAR_H = 30
# A theme whose panel color is slightly translucent (as on the netbook); the
# window body must stay opaque all the same (no compositor blur here).
PANEL = "#1a1d27"
THEME = {"palette": {"panel": PANEL + "f5"}}

AD_PAGE = """<!doctype html><html><head><title>Ad page</title></head>
<body style="font:16px sans-serif;margin:0">
<h1>Ad page</h1>
<div class="ad-slot" style="height:60px;background:red">AD</div>
<div id="ad_banner" style="height:40px;background:orange">AD BY ID</div>
<script src="http://pagead2.googlesyndication.com/pagead/show_ads.js"></script>
<script>
// Reports what the reader sees: the computed display of both banners, until
// both are hidden or six seconds passed.
(function () {
  var tag = new URLSearchParams(location.search).get('tag') || '';
  var start = Date.now(), last = '';
  function look() {
    var a = getComputedStyle(document.querySelector('.ad-slot')).display;
    var b = getComputedStyle(document.getElementById('ad_banner')).display;
    var now = a + ',' + b;
    if (now !== last) {
      last = now;
      fetch('/lite-test-report?tag=' + tag + '&class=' + a + '&id=' + b + '&ms=' + (Date.now() - start));
    }
    if ((a !== 'none' || b !== 'none') && Date.now() - start < 6000) setTimeout(look, 200);
  }
  look();
})();
</script>
</body></html>
"""

LINK_PAGE = """<!doctype html><html><head><title>Links</title></head>
<body style="margin:0;font:40px sans-serif">
<a href="http://news.test/ad.html?tag=link" style="display:block;height:400px;background:#ddf">A big link</a>
</body></html>
"""


class Ppm:
    """A binary PPM screenshot (grim -t ppm)."""

    def __init__(self, data):
        parts = data.split(b"\n", 3)
        self.w, self.h = map(int, parts[1].split())
        self.px = parts[3]

    def at(self, x, y):
        i = (y * self.w + x) * 3
        return tuple(self.px[i:i + 3])


class Server:
    """Serves the pages for any host (it is the browser's proxy) and records
    every request and the pages' reports."""

    def __init__(self):
        self.requests = []
        self.reports = {}
        outer = self

        class H(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                u = urllib.parse.urlsplit(self.path)
                host = u.netloc or self.headers.get("Host", "")
                outer.requests.append(host + u.path)
                if u.path == "/lite-test-report":
                    q = dict(urllib.parse.parse_qsl(u.query))
                    outer.reports[q.get("tag", "")] = q
                    body, ct = b"ok", "text/plain"
                elif u.path == "/ad.html":
                    body, ct = AD_PAGE.encode(), "text/html"
                elif u.path == "/links.html":
                    body, ct = LINK_PAGE.encode(), "text/html"
                elif u.path.endswith(".js"):
                    body, ct = b"window.adsLoaded = 1;", "application/javascript"
                else:
                    self.send_response(404)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                self.send_response(200)
                self.send_header("Content-Type", ct)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *a):
                pass

        self.httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.port = self.httpd.server_address[1]
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def wait_report(self, tag, timeout=20):
        end = time.time() + timeout
        while time.time() < end:
            r = self.reports.get(tag)
            if r and r.get("class") == "none" and r.get("id") == "none":
                return r
            time.sleep(0.2)
        return self.reports.get(tag)

    def ad_script_requested(self):
        return any("googlesyndication" in r for r in self.requests)


class Browser:
    def __init__(self, sway, home, port, log):
        self.env = dict(
            sway.env,
            HOME=home,
            XDG_DATA_HOME=os.path.join(home, ".local/share"),
            XDG_CONFIG_HOME=os.path.join(home, ".config"),
            XDG_CACHE_HOME=os.path.join(home, ".cache"),
            ADFILTER_DIR=os.path.expanduser("~/.cache/lite-browser-test/adfilter"),
            LITE_BROWSER_DEBUG="1",
            LITE_BROWSER_SOFTWARE="1",
            QT_QPA_PLATFORM="wayland",
            LITE_UI_RESERVE_TOP=str(BAR_H),
            LITE_AUDIO="null",
        )
        self.args = [f"--proxy-server=http://127.0.0.1:{port}"]
        self.log_path = log
        self.proc = None

    def start(self, *urls):
        self.log = open(self.log_path, "a")
        self.proc = subprocess.Popen([BROWSER, *self.args, *urls], env=self.env, stdout=self.log, stderr=self.log, stdin=subprocess.DEVNULL)

    def send(self, *urls):
        subprocess.run([BROWSER, *urls], env=self.env, timeout=10, capture_output=True)

    def log_text(self):
        with open(self.log_path, errors="replace") as f:
            return f.read()

    def stop(self, sway):
        if self.proc and self.proc.poll() is None:
            sway.msg('[app_id="lite-browser"]', "kill")
            try:
                self.proc.wait(8)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()


def warm_filter(browser, sway):
    """The first run downloads and compiles the lists; wait for the cache."""
    cache = os.path.join(browser.env["ADFILTER_DIR"], "engine.dat")
    if os.path.exists(cache):
        return
    print("downloading the filter lists once ...")
    browser.start()
    for _ in range(600):
        if os.path.exists(cache):
            break
        time.sleep(0.5)
    time.sleep(1)
    browser.stop(sway)
    if not os.path.exists(cache):
        raise SystemExit("the filter lists could not be fetched")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--keep", action="store_true", help="keep the temporary home and logs")
    ap.add_argument("--debug", action="store_true", help="use the debug build of lite-browser")
    args = ap.parse_args()
    global BROWSER
    if args.debug:
        BROWSER = os.path.join(os.path.dirname(BIN), "debug", "lite-browser")

    server = Server()
    bar = f"bar {{\n position top\n height {BAR_H}\n status_command none\n}}"
    sway = click_test.Sway(False, 1, SCREEN, extra=f"output * bg {WALL} solid_color\n{bar}")
    home = tempfile.mkdtemp(prefix="lite-browser-test.")
    browser = Browser(sway, home, server.port, os.path.join(home, "browser.log"))
    failures = []

    def check(name, ok, detail=""):
        print(f"{'ok  ' if ok else 'FAIL'} {name}{': ' + detail if detail else ''}")
        if not ok:
            failures.append(name)

    def frame():
        m = re.search(r"frame=(\d+) radius=(\d+)", browser.log_text())
        return (int(m.group(1)), int(m.group(2))) if m else (0, 0)

    def placed(name, limit_h):
        win = sway.window("lite-browser")
        if not win:
            check(name, False, "no window")
            return
        r, (f, _) = win["rect"], frame()
        top, bottom = r["y"] + f, r["y"] + r["height"] - f
        check(name, top >= BAR_H and bottom <= limit_h, f"card from y {top} to {bottom}, bar {BAR_H}, output height {limit_h}")

    def shot():
        return Ppm(subprocess.run(["grim", "-t", "ppm", "-"], env=sway.env, capture_output=True).stdout)

    try:
        os.makedirs(os.path.join(home, ".config/lite"), exist_ok=True)
        with open(os.path.join(home, ".config/lite/theme.json"), "w") as f:
            json.dump(THEME, f)
        warm_filter(browser, sway)

        # 0. The start page: the window fits under the bar, its body is opaque,
        # and it fits again when the output shrinks.
        browser.start()
        time.sleep(4)
        placed("window under the bar", SCREEN[1])
        win = sway.window("lite-browser")
        if win:
            r, (f, radius) = win["rect"], frame()
            # Nothing changes with what is behind the window.
            at = [(r["x"] + f + 12, r["y"] + r["height"] - f - radius - 12), (r["x"] + r["width"] - f - 40, r["y"] + f + 4)]
            first = shot()
            sway.msg("output", "*", "bg", OTHER_WALL, "solid_color")
            time.sleep(1)
            then = shot()
            sway.msg("output", "*", "bg", WALL, "solid_color")
            check("opaque start page and toolbar", all(first.at(*p) == then.at(*p) for p in at), f"{[(first.at(*p), then.at(*p)) for p in at]}")
        sway.msg("output", "*", "mode", "1024x480")
        time.sleep(2)
        placed("window fits a smaller output", 480)
        sway.msg("output", "*", "mode", f"{SCREEN[0]}x{SCREEN[1]}")
        browser.stop(sway)

        # 1. A tab restored from the last session.
        data = os.path.join(home, ".local/share/lite/browser")
        os.makedirs(data, exist_ok=True)
        with open(os.path.join(data, "session.json"), "w") as f:
            json.dump({"tabs": [{"url": "http://news.test/ad.html?tag=restored", "title": "Ad page"}], "active": 0}, f)
        browser.start()
        r = server.wait_report("restored")
        check("restored tab: banners hidden", bool(r) and r.get("class") == "none" and r.get("id") == "none", json.dumps(r))

        # 2. A page opened later (handed to the running window).
        browser.send("http://news.test/ad.html?tag=opened")
        r = server.wait_report("opened")
        check("opened page: banners hidden", bool(r) and r.get("class") == "none" and r.get("id") == "none", json.dumps(r))

        # 3. 127.0.0.1: the network rule still applies.
        browser.send(f"http://127.0.0.1:{server.port}/ad.html?tag=ip")
        server.wait_report("ip", timeout=4)
        check("ad script never requested", not server.ad_script_requested())

        # 4. The link preview.
        browser.send("http://news.test/links.html")
        time.sleep(3)
        win = sway.window("lite-browser")
        rect = win["rect"] if win else {"x": 0, "y": 0, "width": 1280, "height": 800}
        bot = click_test.Bot(sway.env, sway.logical)
        before = browser.log_text().count("lite-browser: status Some")
        x, y = rect["x"] + 200, rect["y"] + 200
        bot.do(f"move {x - 40} {y - 40}")
        bot.do(f"glide {x} {y} 10")
        time.sleep(2)
        shown = browser.log_text().count("lite-browser: status Some") > before
        check("link preview shown", shown)
        shot = os.path.join(home, "preview.png")
        subprocess.run(["grim", shot], env=sway.env)
        print(f"screenshot: {shot}")
        bot.stop()

        # 5. The card's corners.
        frame = re.search(r"frame=(\d+) radius=(\d+)", browser.log_text())
        if frame and int(frame.group(1)) > 0 and win:
            f = int(frame.group(1))
            img = Ppm(subprocess.run(["grim", "-t", "ppm", "-"], env=sway.env, capture_output=True).stdout)
            cx, cy, cw = rect["x"] + f, rect["y"] + f, rect["width"] - 2 * f
            bar = img.at(cx + cw // 2, cy + 3)
            corners = [img.at(cx, cy), img.at(cx + cw - 1, cy)]
            near = lambda p, q: sum(abs(a - b) for a, b in zip(p, q)) < 40
            check("rounded top corners", not any(near(c, bar) for c in corners), f"corners {corners} toolbar {bar}")
            # Full screen: no frame, the toolbar reaches the screen's corner.
            sway.msg('[app_id="lite-browser"]', "fullscreen", "enable")
            time.sleep(1.5)
            img = Ppm(subprocess.run(["grim", "-t", "ppm", "-"], env=sway.env, capture_output=True).stdout)
            check("square in full screen", near(img.at(0, 0), bar), f"corner {img.at(0, 0)}")
        else:
            print("skip rounded top corners: the compositor draws the frame")
    finally:
        browser.stop(sway)
        sway.stop()
        server.httpd.shutdown()
        if not args.keep and not failures:
            shutil.rmtree(home, ignore_errors=True)
        else:
            print(f"kept: {home}")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
