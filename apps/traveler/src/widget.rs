//! `lite-traveler --widgets`: the "Trip" desktop widget (LiteAura's
//! `widget.js`).
//!
//! * 2x2: the active trip's name in the head, the place you are at and the
//!   distance covered today;
//! * 4x2: the place on the left, today's distance large on the right;
//! * 4x4: the same, with the last diary entry under it.
//!
//! The points come from the window's database: it stores one every 30 s while
//! a trip records and sends `refresh`. The place's name is asked from the map
//! once per ~100 m and kept in `~/.cache/lite/traveler/places.json`. A tap
//! opens the window.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_core::widgets::{self as lw, Host, Item};
use lite_traveler_core::osm::OsmClient;
use lite_traveler_core::store::{self, DiaryEntry, Location};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::{fill_rect, Canvas};
use lite_ui::icons::IconFn;
use lite_ui::{i18n, inside, theme, widget as wui, Text, Weight, R};
use serde_json::{json, Value};

use crate::state::{open_db, Settings};
use crate::{fmt, icons, net, t, APP, USER};

/// A position older than this is "last seen", not "here".
const FRESH: i64 = 10 * 60;
/// Slower than this (m/s, about 3 km/h) is standing still.
const MOVING: f64 = 0.8;
/// Place names kept.
const NAMES: usize = 40;

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    hover: bool,
    /// The diary's text in lines.
    lines: Vec<(usize, usize)>,
    empty: Option<wui::EmptyBox>,
}

struct Widgets {
    host: Host,
    text: Text,
    db: Option<Db>,
    trip: String,
    today: f64,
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
        self.today = store::day_points(db, USER, &day).map(|p| store::day_distance(&p)).unwrap_or(0.0);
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
        s.lines.clear();
        s.empty = None;
        if s.w <= 0.0 {
            return;
        }
        let b = body(s);
        if self.here.is_none() {
            let top = b.1 + wui::HEAD_H + wui::GAP;
            s.empty = Some(wui::empty_layout(&self.text, (b.0, top, b.2, b.1 + b.3 - top), Some(t("widget.open"))));
        } else if let (true, Some((_, p))) = (s.item.h >= 4, &self.diary) {
            self.text.wrap(p, 12.5, Weight::Regular, b.2, &mut s.lines);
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
        self.surfs.retain(|s| self.host.item(s.id).is_some());
        for (id, item) in &self.host.shown {
            match self.surfs.iter_mut().find(|s| s.id == *id) {
                Some(s) => s.item = item.clone(),
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, hover: false, lines: Vec::new(), empty: None }),
            }
        }
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        cv.fill(lite_ui::tiny_skia::Color::TRANSPARENT);
        lw::paint_card(cv, self.surfs[i].w, self.surfs[i].h);
        let place = self.place();
        let (age, today) = (self.age().unwrap_or(0), fmt::distance(self.today, self.miles));
        let speed = self.here.as_ref().and_then(|l| l.speed).filter(|v| age < 180 && *v > MOVING).map(|v| fmt::speed(v, self.miles)).unwrap_or_default();
        let s = &self.surfs[i];
        let text = &mut self.text;
        let b = body(s);
        let label = String::from(if self.trip.is_empty() { t("widget.title") } else { &self.trip });
        let label = text.fit(&label, wui::HEAD_SIZE, Weight::Medium, b.2 - 30.0 - if s.item.w < 4 { text.width(&speed, 12.0, Weight::Medium) } else { 0.0 });
        let top = wui::head(cv, text, b, Some(icons::compass as IconFn), &label, "", s.hover);
        let Some((name, area)) = place else {
            if let Some(e) = &s.empty {
                wui::empty(cv, text, e, icons::pin, t("widget.noPosition"), Some(t("widget.open")), s.hover);
            }
            return;
        };
        let area = if age >= FRESH { i18n::tf("plugin.traveler.widget.lastSeen", &[("when", &ago(age))]) } else { area };
        let wide = s.item.w >= 4;
        if !wide && !speed.is_empty() {
            text.draw_right(cv, &speed, b.0 + b.2, b.1 + 12.0, 12.0, Weight::Medium, accent);
        }
        let left = if wide { b.2 * 0.58 } else { b.2 };
        let mut lines = Vec::new();
        text.wrap(&name, 16.0, Weight::Medium, left, &mut lines);
        let mut y = top + 16.0;
        for (k, &(a, z)) in lines.iter().take(2).enumerate() {
            // The rest of a long name on the second line, cut.
            let part = if k == 1 { &name[a..] } else { &name[a..z] };
            text.draw_fit(cv, part, b.0, y, 16.0, Weight::Medium, fg, left);
            y += 20.0;
        }
        text.draw_fit(cv, &area, b.0, y - 2.0, 12.0, Weight::Regular, muted, left);
        let top_h = if s.item.h >= 4 { 104.0 } else { b.1 + b.3 - top };
        if wide {
            let right = b.0 + b.2;
            text.draw_right(cv, t("widget.today"), right, top + 12.0, 11.5, Weight::Medium, muted);
            text.draw_right(cv, &today, right, top + 40.0, 24.0, Weight::Medium, fg);
            text.draw_right(cv, &speed, right, top + 60.0, 13.0, Weight::Medium, accent);
        } else {
            let y = top + top_h - 4.0;
            let e = text.draw(cv, &today, b.0, y, 18.0, Weight::Medium, fg);
            text.draw(cv, t("widget.today"), e + 6.0, y, 11.5, Weight::Regular, muted);
        }
        if s.item.h >= 4 {
            let y = top + top_h;
            fill_rect(cv, b.0, y, b.2, 1.0, th.color("control.separator"));
            let Some((e, p)) = &self.diary else {
                text.draw_fit(cv, t("widget.noDiary"), b.0, y + 26.0, 12.5, Weight::Regular, muted, b.2);
                return;
            };
            let day = chrono::NaiveDate::parse_from_str(&e.date, "%Y-%m-%d").map(fmt::day).unwrap_or_else(|_| e.date.clone());
            let x = text.draw(cv, t("widget.diary"), b.0, y + 22.0, 11.5, Weight::Medium, muted);
            text.draw(cv, &day, x + 8.0, y + 22.0, 11.5, Weight::Regular, muted);
            let mut ly = y + 42.0;
            if let Some(title) = e.title.as_deref().filter(|t| !t.is_empty() && *t != e.date) {
                text.draw_fit(cv, title, b.0, ly, 14.0, Weight::Medium, fg, b.2);
                ly += 20.0;
            }
            for (k, &(a, z)) in s.lines.iter().enumerate() {
                let last = ly + 17.0 > b.1 + b.3;
                if ly > b.1 + b.3 {
                    break;
                }
                let part = if last && k + 1 < s.lines.len() { &p[a..] } else { &p[a..z] };
                text.draw_fit(cv, part, b.0, ly, 12.5, Weight::Regular, fg, b.2);
                ly += 17.0;
            }
        }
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
        vec![self.wake.as_fd()]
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
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let (tx, rx) = channel();
        let mut w = Widgets {
            host: Host::default(),
            text: Text::new(),
            db: None,
            trip: String::new(),
            today: 0.0,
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
