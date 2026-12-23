//! `lite-traveler --widgets`: the "Trip" desktop widget (LiteAura's
//! `widget.js`).
//!
//! The card's ground is the map around you with today's route, drawn off the UI
//! thread from the tiles the window has kept (nothing is downloaded here) and fading
//! into its color where the text is.
//!
//! * 2x2: the place you are at and the distance covered today under the map;
//! * 4x2: the map at the left, the trip, the place and the distance at the right;
//! * 4x4: the map on top, then the place, the distance and the last diary entry.
//!
//! The points come from the window's database: it stores one every 30 s while
//! a trip records and sends `refresh`. The place's name is asked from the map
//! once per ~100 m and kept in `~/.cache/lite/traveler/places.json`. A tap
//! opens the window.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_core::widgets::{self as lw, Host, Item};
use lite_traveler_core::osm::OsmClient;
use lite_traveler_core::store::{self, DiaryEntry, Location};
use lite_traveler_core::tiles::ATTRIBUTION;
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::backdrop::{Backdrops, Fade, Load, Look as BackLook, Tones};
use lite_ui::canvas::{fill_circle, fill_rrect, Canvas};
use lite_ui::color::fade;
use lite_ui::mapview::{project, MapView, Wanted};
use lite_ui::tiny_skia::Color;
use lite_ui::{i18n, inside, widget as wui, Text, Weight, R};
use serde_json::{json, Value};

use crate::state::{open_db, Settings};
use crate::render::{Line, Look};
use crate::{fmt, icons, map, net, t, APP, USER};

/// A position older than this is "last seen", not "here".
const FRESH: i64 = 10 * 60;
/// Slower than this (m/s, about 3 km/h) is standing still.
const MOVING: f64 = 0.8;
/// Points of the route drawn.
const ROUTE: usize = 600;
/// Place names kept.
const NAMES: usize = 40;

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    hover: bool,
    empty: Option<wui::EmptyBox>,
}

struct Widgets {
    host: Host,
    text: Text,
    db: Option<Db>,
    trip: String,
    today: f64,
    /// Today's points, thinned out.
    route: Arc<Vec<[f64; 2]>>,
    backs: Backdrops,
    here: Option<Location>,
    diary: Option<(DiaryEntry, String)>,
    names: Vec<(String, String, String)>,
    asked: String,
    miles: bool,
    surfs: Vec<Surf>,
    tx: Sender<(String, String, String)>,
    rx: Receiver<(String, String, String)>,
    wake: UnixStream,
    tell: UnixStream,
    next: Option<Instant>,
}

fn names_file() -> std::path::PathBuf {
    lite_traveler_core::tiles::cache_dir().with_file_name("places.json")
}

fn load_names() -> Vec<(String, String, String)> {
    let v: Value = std::fs::read_to_string(names_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    v.as_array().into_iter().flatten().map(|r| (text(&r[0]), text(&r[1]), text(&r[2]))).filter(|r| !r.0.is_empty()).collect()
}

/// The entry as plain text: no Markdown marks.
fn plain(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    for line in md.lines() {
        let l = line.trim_start().trim_start_matches(['#', '>', '-', '+', ' ']);
        let l = l.strip_prefix("* ").unwrap_or(l);
        if !out.is_empty() && !l.is_empty() {
            out.push(' ');
        }
        out.extend(l.chars().filter(|c| !matches!(c, '*' | '_' | '`' | '~')));
    }
    out.trim().to_string()
}

/// "5 min. ago", in steps that match what is shown.
fn ago(secs: i64) -> String {
    let (key, n) = match secs {
        s if s < 3600 => ("lite.traveler.ago.minutes", (s / 60).max(1)),
        s if s < 86_400 => ("lite.traveler.ago.hours", s / 3600),
        s => ("lite.traveler.ago.days", s / 86_400),
    };
    i18n::tf(key, &[("n", &n.to_string())])
}

impl Widgets {
    fn age(&self) -> Option<i64> {
        let at = store::parse_ts(self.here.as_ref()?.timestamp.as_deref()?)?;
        Some((chrono::Utc::now().naive_utc() - at).num_seconds().max(0))
    }

    fn load(&mut self) {
        if self.db.is_none() {
            self.db = open_db();
        }
        self.miles = Settings::load().miles();
        let Some(db) = &self.db else { return };
        self.trip = store::active_trip(db, USER).ok().flatten().map(|t| t.name).unwrap_or_default();
        let day = chrono::Local::now().format("%Y-%m-%d").to_string();
        let points = store::day_points(db, USER, &day).unwrap_or_default();
        self.today = store::day_distance(&points);
        let step = points.len().div_ceil(ROUTE).max(1);
        self.route = Arc::new(points.iter().step_by(step).map(|p| [p.longitude, p.latitude]).collect());
        self.backs.retry();
        self.here = store::locations(db, USER, None, 1).ok().and_then(|v| v.into_iter().next());
        self.diary = store::diary(db, USER, 1).ok().and_then(|v| v.into_iter().next()).map(|e| {
            let p = plain(&e.content_markdown);
            (e, p)
        });
        self.ask_name();
        // "Last seen" ages, and midnight empties today's distance; nothing
        // else moves by itself.
        let now = chrono::Local::now();
        let midnight = 86_400 - chrono::Timelike::num_seconds_from_midnight(&now) as i64 + 1;
        let step = match self.age() {
            None => midnight,
            Some(a) if a < FRESH => FRESH - a + 1,
            Some(a) if a < 3600 => 60,
            Some(a) if a < 86_400 => 3600 - a % 3600 + 1,
            Some(_) => midnight,
        };
        self.next = self.here.is_some().then(|| Instant::now() + Duration::from_secs(step.min(midnight).max(1) as u64));
    }

    fn key(l: &Location) -> String {
        format!("{:.3},{:.3}", l.latitude, l.longitude)
    }

    /// Asks the place's name off the UI thread, once per place.
    fn ask_name(&mut self) {
        let Some(l) = &self.here else { return };
        let key = Self::key(l);
        if self.asked == key || self.names.iter().any(|n| n.0 == key) {
            return;
        }
        self.asked = key.clone();
        let (lat, lon, tx) = (l.latitude, l.longitude, self.tx.clone());
        let Ok(tell) = self.tell.try_clone() else { return };
        std::thread::spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            if let Ok(p) = rt.block_on(OsmClient::new().reverse_geocode(lat, lon)) {
                let p = net::place(&p);
                let area = p.address.split(", ").filter(|s| !s.chars().next().is_some_and(|c| c.is_ascii_digit())).take(2).collect::<Vec<_>>().join(", ");
                let _ = tx.send((key, p.name, area));
                let _ = (&tell).write_all(b"1");
            }
        });
    }

    fn place(&self) -> Option<(String, String)> {
        let l = self.here.as_ref()?;
        let key = Self::key(l);
        Some(self.names.iter().find(|n| n.0 == key).map(|n| (n.1.clone(), n.2.clone())).unwrap_or_else(|| (fmt::coords(l.latitude, l.longitude), String::new())))
    }

    fn layout(&mut self, i: usize) {
        let s = &mut self.surfs[i];
        s.empty = None;
        if s.w <= 0.0 {
            return;
        }
        let b = body(s);
        if self.here.is_none() {
            let top = b.1 + wui::HEAD_H + wui::GAP;
            s.empty = Some(wui::empty_layout(&self.text, (b.0, top, b.2, b.1 + b.3 - top), Some(t("widget.open"))));
        }
    }

    fn layout_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.layout(i);
            cx.mark(self.surfs[i].id);
        }
    }

    fn sync(&mut self, cx: &mut Cx<Self>) {
        self.host.sync(cx, APP);
        if self.host.shown.is_empty() {
            return cx.quit();
        }
        for s in self.surfs.iter().filter(|s| self.host.item(s.id).is_none()) {
            self.backs.forget(s.id as u64);
        }
        self.surfs.retain(|s| self.host.item(s.id).is_some());
        for (id, item) in &self.host.shown {
            match self.surfs.iter_mut().find(|s| s.id == *id) {
                Some(s) => s.item = item.clone(),
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, hover: false, empty: None }),
            }
        }
    }

    /// The card's ground: the map with today's route, `(x, y)` (in the card) the middle
    /// of the part of it that stays clear and `clear` that part's size.
    fn ground(&mut self, i: usize, cv: &mut Canvas, card: R, fade_to: Fade, (x, y): (f32, f32), clear: (f32, f32)) -> Tones {
        let radius = lw::paint_shell(cv, card);
        let slot = self.surfs[i].id as u64;
        let dark = BackLook::current().dark;
        let picture = self.here.as_ref().map(|l| {
            let here = [l.longitude, l.latitude];
            let route = self.route.clone();
            let corner = route.iter().fold([here[0], here[1], here[0], here[1]], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]);
            // About 100 m: a new map while travelling, not at every reading.
            let id = format!("{:.3},{:.3} {:.3},{:.3},{:.3},{:.3} {dark}", here[0], here[1], corner[0], corner[1], corner[2], corner[3]);
            let (tint, scale, lang) = (wui::tint(), cv.scale(), i18n::language().to_string());
            (id, move || -> Load {
                Box::new(move |w, h| {
                    let (lw, lh) = (w as f32 / scale, h as f32 / scale);
                    let mut view = MapView::default();
                    view.layout((0.0, 0.0, clear.0, clear.1));
                    let mut camera = view.fitting(corner, 26.0);
                    camera.zoom = camera.zoom.clamp(3.0, 14.5);
                    // The middle of the clear part is what the camera looks at.
                    let (px, py) = camera.from_offset((lw / 2.0 - x) as f64, (lh / 2.0 - y) as f64);
                    (camera.x, camera.y) = (px, py);
                    let casing = if dark { Color::BLACK } else { Color::WHITE };
                    let lines = if route.len() > 1 { vec![Line { points: route, color: tint, width: 4.0, casing: Some(casing) }] } else { Vec::new() };
                    let look = if dark { Look::Dark } else { Look::Light };
                    let ask = map::Ask { want: Wanted { camera, w: lw, h: lh }, scale, look, lang, lines: Arc::new(lines) };
                    let mut pm = map::offline(&ask)?.pm;
                    // Where you are.
                    let (hx, hy) = project(here[0], here[1]);
                    let (dx, dy) = camera.offset(hx, hy);
                    let (cx, cy) = ((lw / 2.0 + dx as f32) * scale, (lh / 2.0 + dy as f32) * scale);
                    let (pw, ph) = (pm.width(), pm.height());
                    let mut cv = Canvas::new(pm.as_mut(), 0, 0, pw, ph);
                    fill_circle(&mut cv, cx, cy, 9.0 * scale, Color::WHITE);
                    fill_circle(&mut cv, cx, cy, 6.5 * scale, tint);
                    Some(pm)
                })
            })
        });
        let (id, load) = picture.unzip();
        let (t, has) = self.backs.paint(cv, slot, card, radius, fade_to, id.as_deref().zip(load), wui::tint());
        if !has {
            icons::compass(cv, card.0 + x, card.1 + y, 52.0, fade(Color::WHITE, 0.9));
        } else {
            // The map's makers, out of the way of the text.
            let cw = self.text.width(ATTRIBUTION, 10.0, Weight::Regular) + 10.0;
            let (ax, ay) = match fade_to {
                Fade::Right { .. } => (card.0 + 8.0, card.1 + card.3 - 23.0),
                _ => (card.0 + card.2 - cw - 8.0, card.1 + 8.0),
            };
            if cw < clear.0 - 16.0 {
                fill_rrect(cv, ax, ay, cw, 15.0, 7.5, t.ground);
                self.text.draw(cv, ATTRIBUTION, ax + 5.0, ay + 11.0, 10.0, Weight::Regular, t.muted);
            }
        }
        t
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        cv.fill(Color::TRANSPARENT);
        let (w, h, wide, tall, hover) = {
            let s = &self.surfs[i];
            (s.w, s.h, s.item.w >= 4, s.item.h >= 4, s.hover)
        };
        let place = self.place();
        let (age, today) = (self.age().unwrap_or(0), fmt::distance(self.today, self.miles));
        let speed = self.here.as_ref().and_then(|l| l.speed).filter(|v| age < 180 && *v > MOVING).map(|v| fmt::speed(v, self.miles)).unwrap_or_default();
        let trip = if self.trip.is_empty() { t("widget.title").to_string() } else { self.trip.clone() };
        let Some((name, area)) = place else {
            let b = wui::body(lw::paint_card(cv, w, h));
            wui::head(cv, &mut self.text, b, None, &trip, "", hover);
            if let Some(e) = &self.surfs[i].empty {
                wui::empty(cv, &mut self.text, e, icons::pin, t("widget.noPosition"), Some(t("widget.open")), hover);
            }
            return;
        };
        let area = if age >= FRESH { i18n::tf("plugin.traveler.widget.lastSeen", &[("when", &ago(age))]) } else { area };
        let card = lw::card_rect(w, h);
        let (right, bottom) = (card.0 + card.2 - 16.0, card.1 + card.3);
        let x = card.0 + if wide && !tall { (card.2 * 0.47).round() } else { 16.0 };
        let (size, lh) = if tall { (21.0, 26.0) } else if wide { (18.0, 23.0) } else { (15.0, 19.0) };
        // Beside the distance on the tall card.
        let far = if tall { self.text.width(&today, 26.0, Weight::Medium).max(90.0) + 16.0 } else { 0.0 };
        let room = right - x - far;
        let n = wui::count_lines(&self.text, &name, room, size, Weight::Medium, 2) as f32;
        let y = if tall {
            card.1 + 214.0
        } else if wide {
            card.1 + 54.0
        } else {
            bottom - 57.0 - (n - 1.0) * lh
        };
        let text_top = y - size - 4.0 - card.1;
        let ts = if wide && !tall {
            let part = x - card.0 - 6.0;
            self.ground(i, cv, card, Fade::Right { picture: (card.2 * 0.66).round(), text: part }, (part / 2.0, card.3 / 2.0), (part, card.3))
        } else {
            let picture = if tall { text_top + 26.0 } else { card.3 };
            self.ground(i, cv, card, Fade::Down { picture, text: text_top }, (card.2 / 2.0, text_top / 2.0 + 4.0), (card.2, text_top))
        };
        if hover {
            lite_ui::widgets::highlight(cv, card, lite_ui::theme::current().num("widget.radius"), 0.05, 1.0);
        }
        let text = &mut self.text;
        if wide && !tall {
            text.draw_fit(cv, &trip, x, card.1 + 29.0, wui::HEAD_SIZE, Weight::Medium, ts.muted, right - x);
        }
        wui::lines(cv, text, &name, x, y, room, size, lh, Weight::Medium, ts.text, 2);
        let under = y + (n - 1.0) * lh + 18.0;
        text.draw_fit(cv, &area, x, under.round(), 12.5, Weight::Regular, ts.muted, room);
        // The day's distance, with how fast you go when you do.
        if tall {
            text.draw_right(cv, &today, right, y + 2.0, 26.0, Weight::Medium, ts.accent);
            let below = if speed.is_empty() { t("widget.today") } else { &speed };
            text.draw_right(cv, below, right, (y + 20.0).round(), 12.5, Weight::Regular, ts.muted);
        } else {
            let base = bottom - 17.0;
            let e = text.draw(cv, &today, x, base, if wide { 28.0 } else { 19.0 }, Weight::Medium, ts.accent);
            let mut end = right;
            if !speed.is_empty() {
                end = text.draw_right(cv, &speed, right, base, 13.0, Weight::Medium, ts.text) - 8.0;
            }
            text.draw_fit(cv, t("widget.today"), e + 7.0, base, 12.5, Weight::Regular, ts.muted, (end - e - 7.0).max(0.0));
            return;
        }
        // The last diary entry.
        let mut ly = y + (n - 1.0).max(0.0) * lh + 54.0;
        let Some((e, p)) = &self.diary else {
            text.draw_fit(cv, t("widget.noDiary"), x, ly.round(), 13.0, Weight::Regular, ts.muted, right - x);
            return;
        };
        let day = chrono::NaiveDate::parse_from_str(&e.date, "%Y-%m-%d").map(fmt::day).unwrap_or_else(|_| e.date.clone());
        let title = e.title.as_deref().filter(|t| !t.is_empty() && *t != e.date).unwrap_or(t("widget.diary"));
        let end = text.draw_right(cv, &day, right, ly.round(), 12.0, Weight::Regular, ts.muted);
        text.draw_fit(cv, title, x, ly.round(), 15.0, Weight::Medium, ts.text, end - 12.0 - x);
        ly += 24.0;
        let rows = (((bottom - 14.0 - ly) / 19.0).floor() + 1.0).max(0.0) as usize;
        wui::lines(cv, text, p, x, ly.round(), right - x, 13.0, 19.0, Weight::Regular, ts.text, rows);
    }
}

fn body(s: &Surf) -> R {
    let f = lw::FRAME as f32;
    wui::body((f, f, s.w - 2.0 * f, s.h - 2.0 * f))
}

impl App for Widgets {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
            self.paint_surf(i, cv);
        }
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        let s = &mut self.surfs[i];
        if (s.w, s.h) != (w as f32, h as f32) {
            (s.w, s.h) = (w as f32, h as f32);
            self.layout(i);
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        let Some(s) = self.surfs.iter_mut().find(|s| s.id == id) else { return };
        let f = lw::FRAME as f32;
        let card = (f, f, s.w - 2.0 * f, s.h - 2.0 * f);
        let on = match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => inside(card, x, y),
            Pointer::Release { button: BTN_LEFT, x, y } if inside(card, x, y) => {
                lw::open_app(APP, None);
                true
            }
            Pointer::Leave => false,
            _ => return,
        };
        if s.hover != on {
            s.hover = on;
            cx.mark(id);
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if matches!(msg, "reload" | "refresh") {
            self.load();
            if msg == "reload" {
                self.sync(cx);
            }
            self.layout_all(cx);
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let mut buf = [0u8; 16];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        let mut changed = false;
        while let Ok(n) = self.rx.try_recv() {
            self.names.insert(0, n);
            self.names.truncate(NAMES);
            changed = true;
        }
        if changed {
            let v: Vec<Value> = self.names.iter().map(|n| json!([n.0, n.1, n.2])).collect();
            if let Some(d) = names_file().parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = lite_core::paths::write_atomic(&names_file(), json!(v).to_string().as_bytes());
        }
        if self.next.is_some_and(|t| Instant::now() >= t) {
            self.load();
            changed = true;
        }
        if changed {
            self.layout_all(cx);
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        self.next.map(|t| t.saturating_duration_since(Instant::now()))
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        vec![self.wake.as_fd(), self.backs.fd()]
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        if index == 1 && self.backs.take() {
            for s in &self.surfs {
                cx.mark(s.id);
            }
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.layout_all(cx);
    }
}

pub fn run() {
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    let Ok((wake, tell)) = UnixStream::pair() else { return };
    let _ = wake.set_nonblocking(true);
    let _ = tell.set_nonblocking(true);
    let Ok(backs) = Backdrops::new() else { return };
    wui::character(wui::Hue::Teal);
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let (tx, rx) = channel();
        let mut w = Widgets {
            host: Host::default(),
            text: Text::new(),
            db: None,
            trip: String::new(),
            today: 0.0,
            route: Arc::default(),
            backs,
            here: None,
            diary: None,
            names: load_names(),
            asked: String::new(),
            miles: false,
            surfs: Vec::new(),
            tx,
            rx,
            wake,
            tell,
            next: None,
        };
        w.load();
        w.sync(cx);
        w
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_diary_shows_without_its_marks() {
        assert_eq!(super::plain("# Day\n- **Lago di Braies** (46.7, 12.1): 10:00\n\n*12 km*"), "Day Lago di Braies (46.7, 12.1): 10:00 12 km");
    }
}
