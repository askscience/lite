#!/usr/bin/env python3
"""Every desktop widget at every size, in a private headless sway, with a home of
its own full of made-up data. A picture of each is left in --out.

    scripts/widget-shot.py --bin DIR --out DIR [--home DIR] [--size 1536x960] [--scale 1]
        [--theme night|light|plain|clear|clear-light] [--lang en] [--empty] [--desktop] [--cost] [APP...]

DIR holds the programs of a build (the artifacts of the check workflow, see
docs/development.md). --home keeps the made-up home for the next run. `clear` is a
transparent theme over a busy picture. --empty shows the empty states, --desktop one
whole desktop as a user would lay it out, --cost the CPU and memory of each app's
widgets at rest. Nothing reaches the session it is started from and nothing plays.
"""

import argparse
import datetime
import importlib.util
import json
import os
import shutil
import sqlite3
import subprocess
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
spec = importlib.util.spec_from_file_location("click_test", os.path.join(HERE, "click-test.py"))
ct = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ct)

CELL, GAP = 92, 14
CLEAR = {"palette.panel": "#10141c", "widget.background": "#0c0f16/38%"}
CLEAR_LIGHT = {"widget.background": "#ffffff/42%"}


def fnv(s):
    h = 0xCBF29CE484222325
    for b in s.encode():
        h = ((h ^ b) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return f"{h:016x}"


def ago(**kw):
    t = datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(**kw)
    return t.strftime("%Y-%m-%dT%H:%M:%S.000Z")


def ff(*args):
    subprocess.run(["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", *args], check=True, stdin=subprocess.DEVNULL)


# Pictures of very different kinds: dark, nearly white, busy, grey, vivid.
PICTURES = {
    "dusk": "gradients=s=640x640:c0=0x2b1055:c1=0xd76d77:c2=0xffaf7b:n=3:x0=0:y0=640:x1=500:y1=0:d=1",
    "snow": "gradients=s=640x640:c0=0xffffff:c1=0xe8eef5:c2=0xf7f3ea:n=3:x0=0:y0=0:x1=640:y1=640:d=1",
    "fractal": "mandelbrot=s=640x640:start_scale=0.02:start_x=-0.745:start_y=0.11:end_pts=1",
    "stone": "perlin=s=640x640:octaves=6:persistence=0.7,format=gray,format=rgb24",
    "reef": "gradients=s=640x640:c0=0x00c6a7:c1=0x1e4d92:c2=0x05203c:n=3:x0=320:y0=0:x1=100:y1=640:d=1",
    "poppy": "gradients=s=640x640:c0=0xe52d27:c1=0xf9d423:c2=0xb31217:n=3:type=radial:x0=200:y0=240:x1=640:y1=640:d=1",
}


class Home:
    def __init__(self, bin_, path, run):
        self.bin, self.path = bin_, path
        self.env = dict(PATH="/usr/bin:/bin", HOME=path, XDG_RUNTIME_DIR=run, LITE_AUDIO="null", LITE_AUDIO_IN="null", LITE_LANG="en")
        self.pics = {}

    def p(self, *parts):
        f = os.path.join(self.path, *parts)
        os.makedirs(os.path.dirname(f), exist_ok=True)
        return f

    def mcp(self, app, *calls):
        msgs = [dict(id=0, method="initialize", params=dict(protocolVersion="2024-11-05", capabilities={}, clientInfo=dict(name="shot", version="1"))), dict(method="notifications/initialized")]
        msgs += [dict(id=i + 1, method="tools/call", params=dict(name=n, arguments=a)) for i, (n, a) in enumerate(calls)]
        text = "".join(json.dumps(dict(m, jsonrpc="2.0")) + "\n" for m in msgs)
        r = subprocess.run([os.path.join(self.bin, app), "--mcp"], input=text, env=self.env, capture_output=True, text=True, timeout=120)
        out = {}
        for line in r.stdout.splitlines():
            m = json.loads(line)
            if m.get("id"):
                res = m.get("result", {})
                body = "".join(c.get("text", "") for c in res.get("content", []))
                out[m["id"]] = body
                if "error" in m or res.get("isError"):
                    print(f"seed {app} {calls[m['id'] - 1][0]}: {m.get('error') or body}"[:300])
        return [out.get(i + 1, "") for i in range(len(calls))]

    def db(self, name):
        for d, _, files in os.walk(self.path):
            if name in files:
                return sqlite3.connect(os.path.join(d, name))
        print(f"seed: no {name}")

    def picture(self, name, w, h, to):
        ff("-i", self.pics[name], "-vf", f"scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}", "-frames:v", "1", "-update", "1", to)
        return to

    def seed(self):
        for name, src in PICTURES.items():
            self.pics[name] = self.p("src", name + ".png")
            ff("-f", "lavfi", "-i", src, "-frames:v", "1", "-update", "1", self.pics[name])
        for name, f in {"street": "happywalk/store/screenshots/1-street.jpg", "evening": "happywalk/store/screenshots/2-evening.jpg", "planet": "oorbit/store/screenshots/1-planet.jpg", "village": "oorbit/store/screenshots/2-village.jpg"}.items():
            self.pics[name] = os.path.join(ROOT, "apps", f)
        for step in (self.music, self.photos, self.videos, self.feeds, self.mail, self.words, self.office, self.reader, self.recorder, self.trip, self.studio, self.shots):
            step()

    def music(self):
        songs = [("Slow Light over the Harbour", "Marta Vale", "Harbour", "dusk"), ("White Room", "The Paper Cranes", "Snowblind", "snow"), ("Spirals", "Kite Theory", "Recursion", "fractal"), ("Granite", "Low Orchard", "Quarry", "stone"), ("Undertow", "Marta Vale", "Reef", "reef")]
        for i, (t, a, al, pic) in enumerate(songs):
            f = self.p("Music", al, f"{t}.mp3")
            ff("-f", "lavfi", "-i", "anullsrc=r=22050:cl=mono", "-i", self.picture(pic, 600, 600, self.p("src", f"cover-{pic}.jpg")), "-t", str(200 + 13 * i), "-map", "0", "-map", "1", "-c:a", "libmp3lame", "-b:a", "16k", "-c:v", "copy", "-id3v2_version", "3", "-disposition:v", "attached_pic", "-metadata", f"title={t}", "-metadata", f"artist={a}", "-metadata", f"album={al}", f)
        self.mcp("lite-music", ("music_library", {"scan": True, "online_lookup": False}))

    def photos(self):
        for i, n in enumerate(("street", "evening", "planet", "village", "reef", "snow")):
            self.picture(n, 1600, 1067, self.p("Pictures", "Summer", f"IMG_{i}.jpg"))
        self.mcp("lite-photos", ("photos_library", {"action": "scan"}))

    def videos(self):
        for n, t in (("evening", "Evening Walk"), ("planet", "Small Worlds")):
            ff("-loop", "1", "-i", self.picture(n, 1280, 720, self.p("src", f"v-{n}.jpg")), "-t", "600", "-r", "1", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", self.p("Videos", f"{t}.mp4"))
        self.mcp("lite-videos", ("videos_library", {"action": "scan", "full": True}))
        db = self.db("videos.db")
        if db:
            db.execute("update videos_items set position_ms = 240000, last_played = ? where title like 'Evening%'", (ago(hours=3),))
            db.execute("update videos_items set position_ms = 90000, last_played = ? where title like 'Small%'", (ago(days=1),))
            db.commit()

    def feeds(self):
        self.mcp("lite-feeds", ("feeds_folders", {"op": "create", "name": "News"}))
        db = self.db("feeds.db")
        user = db.execute("select user_id from feeds_folders").fetchone()[0]
        items = [("A quiet street gets its trees back after forty years", "street"), ("Night lights: how small towns save power without going dark", "evening"), ("The smallest worlds astronomers have ever mapped", "planet"), ("Village school wins the national science prize", "village"), ("Reef survey finds twelve new species", "reef"), ("First snow closes the high passes", "snow"), ("Why old bridges sing in the wind", None), ("Letters from the archive", None)]
        for f, (fid, title) in enumerate((("f1", "Daily Lantern"), ("f2", "Field Notes"))):
            db.execute("insert or ignore into feeds_feeds (id, user_id, url, title, next_fetch_at) values (?,?,?,?,?)", (fid, user, f"https://example.org/{fid}.xml", title, "2099-01-01T00:00:00.000Z"))
        for i, (t, pic) in enumerate(items):
            url = f"https://example.org/{pic}.jpg" if pic else ""
            if pic:
                self.picture(pic, 800, 500, self.p(".cache/lite/feeds/images", fnv(url) + ".jpg"))
                os.replace(self.p(".cache/lite/feeds/images", fnv(url) + ".jpg"), self.p(".cache/lite/feeds/images", fnv(url)))
            db.execute("insert or ignore into feeds_items (id, user_id, feed_id, guid, url, title, summary, image_url, published_at, sort_at) values (?,?,?,?,?,?,?,?,?,?)", (f"i{i}", user, "f1" if i % 3 else "f2", f"g{i}", f"https://example.org/{i}", t, "A short summary of the story, in two lines at most.", url, ago(hours=i * 2 + 1), ago(hours=i * 2 + 1)))
        db.commit()

    def mail(self):
        self.mcp("lite-mail", ("mail_status", {}))
        db = self.db("mail.db")
        if not db:
            return
        db.execute("insert or ignore into mail_accounts (id, user_id, label, email, imap_host, smtp_host, username, password, verified) values ('a1','local','Home','ada@example.org','127.0.0.1','127.0.0.1','ada','x',1)")
        row = db.execute("select user_id from mail_accounts").fetchone()
        for i, (who, subj, seen) in enumerate((("Grace Hopper", "The compiler is ready", 0), ("Alan Turing", "Lunch on Thursday?", 0), ("Marta Vale", "Photos from the harbour", 0), ("Library", "Your loan ends in two days", 1), ("Edith Clarke", "Notes from the meeting", 1), ("Kite Theory", "New record out on Friday", 1), ("Post office", "A parcel is on its way", 1))):
            js = json.dumps([{"name": who, "address": f"p{i}@example.org", "email": f"p{i}@example.org"}])
            db.execute("insert or ignore into mail_messages (id, user_id, account_id, folder, uid, uid_num, message_id, thread_id, subject, from_addr, from_json, sent_at, seen, body_text) values (?,?,?,?,?,?,?,?,?,?,?,?,?,?)", (f"a1:INBOX:{i + 1}", row[0], "a1", "INBOX", str(i + 1), i + 1, f"<m{i}@example.org>", f"<m{i}@example.org>", subj, f"{who} <p{i}@example.org>", js, ago(hours=i * 5 + 1), seen, "Hello, here is a line of text."))
        db.execute("insert or ignore into mail_folders (account_id, name, user_id, total, unread) values ('a1','INBOX',?,7,3)", (row[0],))
        db.execute("insert or ignore into mail_sync_state (account_id, folder, user_id, last_synced_at, total, server_total, server_unread) values ('a1','INBOX',?,?,7,7,3)", (row[0], ago(minutes=1)))
        db.commit()

    def words(self):
        day = datetime.date.today()
        soon = datetime.datetime.now() + datetime.timedelta(minutes=95)
        cal = [("calendar_create", {"title": "Dentist", "date": soon.date().isoformat(), "start_time": soon.strftime("%H:%M"), "location": "Main Street 4", "reminders": []}), ("calendar_create", {"title": "Book club: the long winter", "date": "tomorrow", "start_time": "18:30", "reminders": []}), ("calendar_create", {"title": "Grandma's birthday", "date": "tomorrow", "all_day": True, "reminders": []}), ("calendar_create", {"title": "Train to the coast", "date": (day + datetime.timedelta(days=3)).isoformat(), "start_time": "08:12", "reminders": []})]
        self.mcp("lite-calendar", *cal)
        self.mcp("lite-tasks", ("tasks_add", {"tasks": [{"title": "Send the invoice to the printer", "due": (day - datetime.timedelta(days=1)).isoformat(), "priority": "high"}, {"title": "Water the plants", "due": "today"}, {"title": "Buy tickets for the concert", "due": "today", "priority": "medium"}, {"title": "Call the garage", "due": "tomorrow"}, {"title": "Return the library books", "due": "tomorrow"}, {"title": "Plan the garden", "priority": "low"}, {"title": "Sort the photos from summer"}]}))
        self.mcp("lite-notes", ("notes_create", {"title": "Packing list", "body": "- [x] Passport\n- [ ] Rain jacket\n- [ ] Camera and charger\n- [ ] A book for the train", "color": "teal", "pinned": True}), ("notes_create", {"title": "Ideas for the terrace", "body": "Two long planters on the left, herbs near the door. A table for six if it fits.", "color": "yellow"}), ("notes_create", {"title": "Bread", "body": "500 g flour, 350 g water, 10 g salt.\nFold every half hour.", "color": "pink"}), ("notes_create", {"title": "Meeting", "body": "Ask about the new schedule."}))
        people = ("Ada Lovelace", "Grace Hopper", "Alan Turing", "Marta Vale", "Edith Clarke", "Kurt Weber", "Lin Zhao", "Omar Haddad")
        calls = []
        for i, n in enumerate(people):
            a = {"name": n, "favorite": True, "phones": [f"+100000000{i}"], "emails": [f"p{i}@example.org"]}
            if i in (1, 3):
                a["photo_path"] = os.path.relpath(self.picture(("planet", "dusk")[i // 2], 300, 300, self.p("Pictures", f"face{i}.jpg")), self.path)
            calls.append(("contacts_create", a))
        self.mcp("lite-contacts", *calls)
        self.mcp("lite-clock", ("clock_alarm", {"time": "07:00", "days": "weekdays", "label": "Wake up"}), ("clock_alarm", {"time": "09:30", "days": "weekends", "label": "Market"}), ("clock_timer", {"minutes": 45, "label": "Bread"}))

    def office(self):
        for i, t in enumerate(("Letter to the council", "Harbour walk, second draft", "Recipe book")):
            self.mcp("lite-word", ("doc_create", {"title": t, "content": f"# {t}\n\nThe path begins behind the old mill and follows the water for two miles. In spring the banks are full of birds.\n\n- Bring boots\n- Start early\n\nThe second half is quieter."}))
            self.mcp("lite-calc", ("calc_create", {"title": ("Household budget", "Garden plan", "Race times")[i], "data": [["Month", "In", "Out"], ["January", 2100, 1720], ["February", 2100, 1810], ["March", 2350, 1650], ["April", 2100, 1902], ["May", 2280, 1744]]}))
            self.mcp("lite-impress", ("slide_create", {"title": ("Tides explained", "Yearly review", "Class trip")[i], "theme": ("ocean", "ember", "aurora")[i], "slides": [{"title": ("Tides explained", "Yearly review", "Class trip")[i], "body": "A short talk"}]}))
        for i, t in enumerate(("Manual.pdf", "Tickets.pdf", "Lease.pdf")):
            self.pdf(self.p("Documents", t), t[:-4])
            with open(self.p("Documents", ("notes.md", "plan.rs", "todo.txt")[i]), "w") as f:
                f.write(("# Notes\n\nSome *text* with a [link](https://example.org).\n", "fn main() {\n    let tides = [1.2, 3.4, 2.2];\n    println!(\"{:?}\", tides);\n}\n", "one\ntwo\nthree\n")[i])

        self.mcp("lite-editor", ("editor_list_open", {}))
        db = self.db("editor.db")
        if db:
            for i, n in enumerate(("plan.rs", "notes.md", "todo.txt")):
                db.execute("insert or ignore into editor_recent (user_id, path, opened_at) values ('local', ?, ?)", (f"Documents/{n}", int(time.time() * 1000) - i * 3600000))
            db.commit()
        with open(self.p(".local/share/lite/pdf/recent.json"), "w") as f:
            json.dump([{"path": self.p("Documents", n), "title": n[:-4], "pages": p, "at": int(time.time()) - i * 90000} for i, (n, p) in enumerate((("Manual.pdf", 24), ("Tickets.pdf", 1), ("Lease.pdf", 8)))], f)

    def pdf(self, path, title):
        text = f"BT /F1 34 Tf 60 740 Td ({title}) Tj ET\n" + "".join(f"BT /F1 13 Tf 60 {690 - 22 * i} Td (Line {i + 1} of a document made for a picture of a widget.) Tj ET\n" for i in range(24))
        objs = ["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R] /Count 1 >>", "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>", f"<< /Length {len(text)} >>\nstream\n{text}endstream", "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"]
        out, at = "%PDF-1.4\n", []
        for i, o in enumerate(objs):
            at.append(len(out))
            out += f"{i + 1} 0 obj\n{o}\nendobj\n"
        x = len(out)
        out += f"xref\n0 {len(objs) + 1}\n0000000000 65535 f \n" + "".join(f"{a:010} 00000 n \n" for a in at) + f"trailer << /Size {len(objs) + 1} /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n"
        with open(path, "w") as f:
            f.write(out)

    def reader(self):
        import zipfile

        for i, (t, a, pic) in enumerate((("The Long Winter", "Marta Vale", "dusk"), ("Atlas of Small Islands", "Edith Clarke", "reef"), ("Paper Birds", "Lin Zhao", None))):
            f = self.p("Books", t + ".epub")
            with zipfile.ZipFile(f, "w") as z:
                z.writestr("mimetype", "application/epub+zip")
                z.writestr("META-INF/container.xml", '<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="c.opf" media-type="application/oebps-package+xml"/></rootfiles></container>')
                cover = '<item id="cv" href="cover.jpg" media-type="image/jpeg" properties="cover-image"/>' if pic else ""
                z.writestr("c.opf", f'<?xml version="1.0"?><package version="3.0" xmlns="http://www.idpf.org/2007/opf" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">b{i}</dc:identifier><dc:title>{t}</dc:title><dc:creator>{a}</dc:creator><dc:language>en</dc:language><meta name="cover" content="cv"/></metadata><manifest>{cover}<item id="t" href="t.xhtml" media-type="application/xhtml+xml"/><item id="u" href="u.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="t"/><itemref idref="u"/></spine></package>')
                for n in "tu":
                    z.writestr(f"{n}.xhtml", '<html xmlns="http://www.w3.org/1999/xhtml"><head><title>One</title></head><body><h1>One</h1>' + "<p>Snow had fallen for nine days before anyone thought of counting.</p>" * 200 + "</body></html>")
                if pic:
                    z.write(self.picture(pic, 600, 900, self.p("src", f"book-{pic}.jpg")), "cover.jpg")
        self.mcp("lite-reader", ("reader_library", {"rescan": True}))
        for t, pc in (("Paper Birds", 12), ("Atlas", 71), ("Long Winter", 38)):
            self.mcp("lite-reader", ("reader_open", {"book": t, "percent": pc}))

    def recorder(self):
        self.mcp("lite-recorder", ("recorder_list", {}))
        db = self.db("recorder.db")
        for i, (t, s) in enumerate((("Idea for the chorus", 42), ("Shopping, spoken", 18), ("Interview with Edith", 1260))):
            f = self.p("Recordings", f"{i}.wav")
            ff("-f", "lavfi", "-i", "anullsrc=r=8000:cl=mono", "-t", "1", f)
            peaks = [int(100 * abs(((k * 37 + i * 11) % 29) / 29 - 0.4)) for k in range(min(s, 60) * 20)]
            db.execute("insert or ignore into recorder_recordings (id, user_id, title, path, mime, size, duration, state, peaks, created_at) values (?,?,?,?,?,?,?,?,?,?)", (f"r{i}", "local", t, f, "audio/wav", 16044, s, "ready", json.dumps({"rate": 20, "min": [-v for v in peaks], "max": peaks}), ago(hours=5 * i + 1)))
        db.commit()

    def trip(self):
        out = self.mcp("lite-traveler", ("create_trip", {"name": "Along the coast"}), ("list_trips", {}))
        try:
            tid = json.loads(out[0]).get("id") or json.loads(out[0]).get("trip_id") or json.loads(out[0])["trip"]["id"]
        except (ValueError, KeyError, AttributeError):
            print("seed trip:", out[0][:200])
            return
        calls = []
        import math

        for k in range(40):
            calls.append(("submit_location", {"latitude": 44.30 + 0.004 * k + 0.012 * math.sin(k / 4), "longitude": 9.20 - 0.009 * k, "trip_id": tid, "accuracy": 8}))
        calls.append(("generate_diary", {"content": "We left the harbour early. The road climbs through olive trees, then the whole gulf opens below."}))
        self.mcp("lite-traveler", *calls)

    def studio(self):
        self.mcp("lite-studio", ("studio_create", {"title": "Night Bus", "bpm": 96, "steps": 16, "voices": [{"kind": "kick", "steps": "x...x...x...x..."}, {"kind": "hat", "steps": "..x...x...x...x."}]}), ("studio_create", {"title": "Porch Light", "bpm": 118, "steps": 16, "voices": [{"kind": "kick", "steps": "x...x...x...x..."}]}))


        for i, (t, bpm) in enumerate((("Harbour at Night", 92), ("Second Window", 124), ("Rain Loop", 80))):
            self.mcp("lite-studio", ("studio_arrangement_save", {"title": t, "bpm": bpm, "length_beats": 128 + 64 * i, "tracks": [], "clips": []}))
        ff("-f", "lavfi", "-i", "sine=f=220:d=95,tremolo=f=0.4:d=0.9", "-ac", "1", "-ar", "16000", self.p("Music/Studio/Harbour at Night.wav"))

    def shots(self):
        self.mcp("lite-screenshot", ("screenshot_list", {}))
        db = self.db("screenshot.db")
        for i, n in enumerate(("village", "street")):
            d = os.path.join(".local/share/lite/screenshot/local", f"s{i}")
            self.picture(n, 1280, 800, self.p(d + ".png"))
            self.picture(n, 320, 200, self.p(d + ".jpg"))
            db.execute("insert or ignore into screenshot_shots (id, user_id, width, height, created_at, updated_at) values (?, 'local', 1280, 800, ?, ?)", (f"s{i}", ago(minutes=20 + i * 90), ago(minutes=20 + i * 90)))
        db.commit()
        d = "Videos/Screen recordings"
        shutil.copy(self.p("Videos", "Small Worlds.mp4"), self.p(d, "Recording 2026-12-20.mp4"))
        self.picture("planet", 640, 360, self.p(d, ".Recording 2026-12-20.mp4.thumb.jpg"))


def manifests():
    """app -> [(widget, sizes)]"""
    out = {}
    for a in sorted(os.listdir(os.path.join(ROOT, "apps"))):
        f = os.path.join(ROOT, "apps", a, "data/widgets.json")
        if os.path.exists(f):
            with open(f) as h:
                m = json.load(h)
            out[a] = (m["app"], [(w["id"], w["sizes"]) for w in m["widgets"]])
    return out


def pack(items, cols, rows):
    """First free spot for each; what does not fit goes to the next page."""
    pages = []
    for it in sorted(items, key=lambda i: (-i["h"], -i["w"])):
        for page in pages + [None]:
            if page is None:
                page = (set(), [])
                pages.append(page)
            used, held = page
            spot = next(((x, y) for y in range(rows - it["h"] + 1) for x in range(cols - it["w"] + 1) if not any((x + i, y + j) in used for i in range(it["w"]) for j in range(it["h"]))), None)
            if spot:
                used.update((spot[0] + i, spot[1] + j) for i in range(it["w"]) for j in range(it["h"]))
                held.append(dict(it, x=spot[0], y=spot[1]))
                break
    return [p[1] for p in pages]


# A desktop somebody would have (9 x 5 cells: a 1024x600 screen).
DESKTOP = [("music", "now-playing", 0, 0, 4, 2), ("clock", "alarms", 4, 0, 2, 2), ("monitor", "system", 6, 0, 2, 1), ("mail", "inbox", 6, 1, 2, 1), ("feeds", "headlines", 0, 2, 4, 2), ("tasks", "todo", 4, 2, 2, 2), ("calendar", "today", 6, 2, 2, 3), ("photos", "frame", 8, 0, 2, 2), ("notes", "note", 8, 2, 2, 2), ("videos", "continue", 10, 0, 4, 2), ("reader", "reading", 10, 2, 4, 2), ("traveler", "trip", 0, 4, 4, 2), ("contacts", "favorites", 4, 4, 2, 2), ("recorder", "record", 8, 4, 2, 2), ("files", "recent", 10, 4, 4, 2)]


class Run:
    def __init__(self, a, home):
        self.a, self.home = a, home
        size = tuple(int(v) for v in a.size.split("x"))
        self.sway = ct.Sway(False, a.scale, size, extra="seat seat0 fallback true")
        self.env = dict(self.sway.env, HOME=home.path, LITE_AUDIO="null", LITE_AUDIO_IN="null", LITE_LANG=a.lang, PULSE_SERVER="none", LITE_WIDGETS_DIR=self.dir_of_manifests(), LITE_I18N_DIR=self.dir_of_words(), DBUS_SESSION_BUS_ADDRESS=f"unix:path={self.sway.dir}/none", DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={self.sway.dir}/none")
        stub = os.path.join(self.sway.dir, "stub")
        os.makedirs(stub)
        for n in ("lite-voice", "pactl", "amixer", "systemctl", "loginctl"):
            with open(os.path.join(stub, n), "w") as f:
                f.write("#!/bin/sh\nexit 1\n")
            os.chmod(os.path.join(stub, n), 0o755)
        self.env["PATH"] = f"{stub}:{a.bin}:/usr/bin:/bin"
        for k in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "LITE_COMPOSITOR"):
            self.env.pop(k, None)
        self.log = open(os.path.join(a.out, "widgets.log"), "a")
        self.procs, self.player = [], None
        w, h = self.sway.logical
        self.cols, self.rows = (w - GAP) // (CELL + GAP), (h - 32 - GAP) // (CELL + GAP)
        cfg = os.path.join(home.path, ".config/lite")
        os.makedirs(cfg, exist_ok=True)
        theme = {"extends": {"clear": "night", "clear-light": "light"}.get(a.theme, a.theme)}
        for k, v in {"clear": CLEAR, "clear-light": CLEAR_LIGHT}.get(a.theme, {}).items():
            group, name = k.split(".")
            theme.setdefault(group, {})[name] = v
        with open(os.path.join(cfg, "theme.json"), "w") as f:
            json.dump(theme, f)
        pic = os.path.join(self.sway.dir, "wall.png")
        ff("-i", os.path.join(ROOT, "apps/happywalk/store/screenshots/2-evening.jpg"), "-vf", "scale=1920:1200,gblur=sigma=24", "-frames:v", "1", "-update", "1", pic)
        self.sway.msg(f"output * bg {pic} fill")
        time.sleep(0.5)

    def dir_of_manifests(self):
        d = os.path.join(self.sway.dir, "manifests")
        os.makedirs(d)
        for app, (bin_, _) in manifests().items():
            shutil.copy(os.path.join(ROOT, "apps", app, "data/widgets.json"), os.path.join(d, bin_ + ".json"))
        return d

    def dir_of_words(self):
        d = os.path.join(self.sway.dir, "i18n")
        os.makedirs(d)
        for app in os.listdir(os.path.join(ROOT, "apps")):
            words = os.path.join(ROOT, "apps", app, "i18n")
            if os.path.isdir(words):
                os.symlink(words, os.path.join(d, app))
                os.symlink(words, os.path.join(d, "lite-" + app))
        return d

    def place(self, items):
        with open(os.path.join(self.home.path, ".config/lite/widgets.json"), "w") as f:
            json.dump({"items": items}, f)

    def show(self, items, wait):
        """Starts the widget programs of `items`; stops the ones before."""
        self.stop()
        self.place(items)
        for app in sorted({i["app"] for i in items}):
            b = os.path.join(self.a.bin, app)
            if os.path.exists(b):
                self.procs.append((app, subprocess.Popen([b, "--widgets"], env=self.env, stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log, preexec_fn=ct.with_parent)))
        time.sleep(wait)

    def music(self, state):
        """A player of the test's own, playing or paused at 1:20 of the first song."""
        self.player = subprocess.Popen([os.path.join(self.a.bin, "lite-music"), "--player"], env=self.env, stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log, preexec_fn=ct.with_parent)
        time.sleep(1)
        h = Home(self.a.bin, self.home.path, self.sway.dir)
        h.env = self.env
        calls = [("music_play", {"query": self.a.song} if self.a.song else {"start": 0}), ("music_control", {"command": "seek", "value": 80})]
        if state == "paused":
            calls.append(("music_control", {"command": "pause"}))
        h.mcp("lite-music", *calls)

    def stop(self):
        for _, p in self.procs:
            p.terminate()
        for _, p in self.procs:
            try:
                p.wait(3)
            except subprocess.TimeoutExpired:
                p.kill()
        self.procs = []

    def grim(self, name, rect=None):
        args = ["grim"] + (["-g", "{},{} {}x{}".format(*rect)] if rect else []) + [os.path.join(self.a.out, name + ".png")]
        subprocess.run(args, env=self.env, check=True)

    def cost(self):
        for app, p in self.procs:
            def spent():
                with open(f"/proc/{p.pid}/schedstat") as f:
                    return int(f.read().split()[0]) / 1e6

            t = spent()
            time.sleep(10)
            t = (t, spent() - t)
            with open(f"/proc/{p.pid}/status") as f:
                mem = {l.split(":")[0]: int(l.split()[1]) for l in f if l.startswith(("VmRSS:", "RssAnon:", "VmHWM:"))}
            print(f"cost {app}: {t[1]:.1f} ms of CPU in 10 s, {t[0]:.0f} before; {mem['RssAnon']} kB of its own, {mem['VmRSS']} resident, {mem['VmHWM']} at most", flush=True)

    def end(self):
        self.stop()
        if self.player:
            self.player.terminate()
            self.player.wait(5)
        self.sway.stop()


def item(app, bin_, widget, w, h, x=0, y=0):
    cfg = {}
    if app == "terminal":
        cfg = {"commands": [{"name": "Update", "command": "true"}, {"name": "Disk space", "command": "df -h"}, {"name": "Backup", "command": "true"}]}
    return {"id": f"{app}-{widget}-{w}x{h}", "app": bin_, "widget": widget, "x": x, "y": y, "w": w, "h": h, "config": cfg}


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--bin", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--home")
    p.add_argument("--size", default="1536x960")
    p.add_argument("--scale", type=float, default=1.0)
    p.add_argument("--theme", default="night")
    p.add_argument("--lang", default="en")
    p.add_argument("--wait", type=float, default=3.0)
    p.add_argument("--empty", action="store_true")
    p.add_argument("--desktop", action="store_true")
    p.add_argument("--music", choices=("playing", "paused"), help="with the player running (else what was played last)")
    p.add_argument("--song", help="the song to play, by its title")
    p.add_argument("--cost", action="store_true")
    p.add_argument("apps", nargs="*")
    a = p.parse_args()
    a.bin, a.out = os.path.abspath(a.bin), os.path.abspath(a.out)
    os.makedirs(a.out, exist_ok=True)
    tmp = tempfile.mkdtemp(prefix="widget-shot.", dir=os.path.expanduser("~/.cache"))
    home = Home(a.bin, os.path.abspath(a.home) if a.home else os.path.join(tmp, "home"), os.path.join(tmp, "run"))
    os.makedirs(home.env["XDG_RUNTIME_DIR"], mode=0o700)
    run = None
    try:
        if a.empty:
            home.path = os.path.join(tmp, "empty")
        if not os.path.exists(home.path):
            os.makedirs(home.path)
            if not a.empty:
                home.seed()
        db = home.db("clock.db")
        if db:
            # A timer that ended since the home was made would open the app.
            db.execute("UPDATE clock_timers SET state = 'running', ends_at = ?", (int(time.time() * 1000) + 26 * 60000,))
            db.commit()
            db.close()
        run = Run(a, home)
        if a.music:
            run.music(a.music)
        all_ = manifests()
        if a.desktop:
            items = [item(n, all_[n][0], w, cw, ch, x, y) for n, w, x, y, cw, ch in DESKTOP if n in all_ and x + cw <= run.cols and y + ch <= run.rows]
            run.show(items, a.wait * 2)
            run.grim("desktop")
            if a.cost:
                run.cost()
            return
        items = []
        for n, (bin_, ws) in all_.items():
            if a.apps and n not in a.apps:
                continue
            for w, sizes in ws:
                items += [item(n, bin_, w, *map(int, s.split("x"))) for s in sizes]
        for page in pack(items, run.cols, run.rows):
            run.show(page, a.wait)
            for i in page:
                x, y = GAP + i["x"] * (CELL + GAP), GAP + i["y"] * (CELL + GAP)
                run.grim(i["id"], (x - 8, y - 8, i["w"] * (CELL + GAP) + 2, i["h"] * (CELL + GAP) + 2))
            run.grim(f"page{len(os.listdir(a.out))}")
            if a.cost:
                run.cost()
    finally:
        if run:
            run.end()
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
