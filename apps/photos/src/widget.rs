//! `lite-photos --widgets`: the "Photo frame" desktop widget (LiteAura's
//! `widget.js`).
//!
//! One process draws every placed `frame` widget on its own bottom-layer
//! surface (see `lite_core::widgets::Host`):
//!
//! * 2x2: the photo full-bleed, nothing over it;
//! * 4x2: the photo with the date (or "3 years ago") at the bottom;
//! * 4x4: the same with where the photos come from above the date.
//!
//! A slideshow of the user's photos (not videos), shuffled, crossfading
//! every `config.interval` seconds (10 by default). `config.source` picks
//! them: `all` (the newest 500, the default), `day` (taken on this day in
//! past years; a day with none falls back to all) or `album`
//! (`config.album`, an album id). The deck is read again every 30 minutes,
//! on `refresh` (the window and the MCP server send it after a change) and on
//! `reload` (the layout changed).
//!
//! Netbook first: one picture is decoded at a time, in a short-lived thread,
//! from the thumbnail cache the window and Files share (a 1024 px JPEG at
//! most), cut to the card and given its rounded corners and caption scrim
//! there; the window thread only blends it. The crossfade lasts 600 ms in
//! eight steps and is the only animation; between slides the process sleeps.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use chrono::Datelike;
use lite_core::widgets::{self as lw, Host, Item};
use lite_photos_core::store::{self, Filter, Row};
use lite_photos_core::thumbs as core_thumbs;
use serde_json::Value;

use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::{blend_pixmap_px, Canvas};
use lite_ui::tiny_skia::{Color, Pixmap, PixmapPaint, Transform};
use lite_ui::widget::{self as wui, EmptyBox};
use lite_ui::{i18n, icons, inside, theme, Text, Weight, R};

use crate::{model, thumbs, APP, USER};

const REFRESH: Duration = Duration::from_secs(30 * 60);
const DEFAULT_INTERVAL: u64 = 10;
const INTERVALS: [u64; 5] = [5, 10, 30, 60, 300];
const DECK_LIMIT: i64 = 500;
const FADE: Duration = Duration::from_millis(600);
const FADE_STEPS: u32 = 8;
/// The caption band at the bottom of a 4x2 or 4x4 frame.
const CAPTION_H: f32 = 58.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Used {
    All,
    Day,
    Album,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Stage,
    Empty,
}

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    deck: Vec<Row>,
    index: usize,
    used: Used,
    album: Option<i64>,
    album_name: String,
    /// The picture shown, and the one fading out under it.
    cur: Option<(i64, Pixmap)>,
    prev: Option<Pixmap>,
    fade_at: Option<Instant>,
    /// The crossfade step painted last.
    fade_step: u32,
    next_at: Option<Instant>,
    /// The job asked for (a newer answer replaces an older one).
    asked: u64,
    empty: Option<EmptyBox>,
    hover: Option<Hit>,
}

struct Job {
    surf: Id,
    gen: u64,
    id: i64,
    pm: Option<Pixmap>,
}

struct Widgets {
    host: Host,
    home: PathBuf,
    db: Option<lite_compat::Db>,
    text: Text,
    surfs: Vec<Surf>,
    next_refresh: Instant,
    failed: bool,
    tx: Sender<Job>,
    rx: Receiver<Job>,
    wake: UnixStream,
    wake_tx: UnixStream,
    gen: u64,
    seed: u64,
}

fn interval_of(config: &Value) -> Duration {
    let n = config["interval"].as_u64().or_else(|| config["interval"].as_str()?.parse().ok()).unwrap_or(DEFAULT_INTERVAL);
    Duration::from_secs(if INTERVALS.contains(&n) { n } else { DEFAULT_INTERVAL })
}

fn album_of(config: &Value) -> Option<i64> {
    config["album"].as_i64().or_else(|| config["album"].as_str()?.trim().parse().ok())
}

/// "3 years ago" for a photo of this day in a past year.
fn years_ago(ts: i64, year: i32) -> String {
    let n = (year - model::wall(ts).year()).max(1) as i64;
    i18n::tp("plugin.photos.widget.yearsAgo", n, &[("n", &n.to_string())])
}

impl Widgets {
    fn shuffle(&mut self, deck: &mut [Row]) {
        // xorshift: a new order on every load, no extra crate.
        for i in (1..deck.len()).rev() {
            self.seed ^= self.seed << 13;
            self.seed ^= self.seed >> 7;
            self.seed ^= self.seed << 17;
            deck.swap(i, (self.seed % (i as u64 + 1)) as usize);
        }
    }

    /// Reads the deck of surface `i` again (its source, else all photos).
    fn load(&mut self, i: usize) {
        let t0 = Instant::now();
        if self.db.is_none() {
            self.db = crate::open_db().map_err(|e| eprintln!("{APP} widgets: {e}")).ok();
        }
        let Some(db) = &self.db else {
            self.failed = true;
            return;
        };
        self.failed = false;
        let config = self.surfs[i].item.config.clone();
        let base = Filter { kind: Some("photo".into()), limit: Some(DECK_LIMIT), ..Default::default() };
        let now = chrono::Local::now().date_naive();
        let mut used = Used::All;
        let mut album_name = String::new();
        let album = album_of(&config);
        let mut list: Vec<Row> = match config["source"].as_str() {
            Some("album") if album.is_some() => {
                used = Used::Album;
                album_name = store::albums(db, USER).ok().and_then(|a| a.iter().find(|x| x["id"].as_i64() == album).and_then(|x| x["name"].as_str().map(String::from))).unwrap_or_default();
                store::rows(db, USER, &Filter { album_id: album, ..base.clone() }).unwrap_or_default()
            }
            Some("day") => {
                used = Used::Day;
                let day = format!("{:02}-{:02}", now.month(), now.day());
                store::rows(db, USER, &Filter { day: Some(day), to: Some((now.year() - 1).to_string()), ..base.clone() }).unwrap_or_default()
            }
            _ => Vec::new(),
        };
        if list.is_empty() {
            used = Used::All;
            list = store::rows(db, USER, &base).unwrap_or_default();
        }
        self.shuffle(&mut list);
        if std::env::var_os("LITE_UI_TRACE").is_some() {
            eprintln!("{APP} widgets: deck of {} in {:.1} ms", list.len(), t0.elapsed().as_secs_f32() * 1000.0);
        }
        let s = &mut self.surfs[i];
        let keep = s.cur.as_ref().map(|(id, _)| *id);
        s.deck = list;
        s.used = used;
        s.album = album;
        s.album_name = album_name;
        // The picture on screen stays first, so a refresh does not jump.
        s.index = keep.and_then(|id| s.deck.iter().position(|r| r.id == id)).unwrap_or(0);
        if keep.is_none() || s.deck.is_empty() {
            s.cur = None;
        }
    }

    fn layout(&mut self, i: usize) {
        let failed = self.failed;
        let s = &mut self.surfs[i];
        s.empty = None;
        if s.w <= 0.0 || !(failed || s.deck.is_empty()) {
            return;
        }
        let f = lw::FRAME as f32;
        let b = wui::body((f, f, s.w - 2.0 * f, s.h - 2.0 * f));
        let area = (b.0, b.1 + wui::HEAD_H + wui::GAP, b.2, (b.3 - wui::HEAD_H - wui::GAP).max(0.0));
        let action = (!failed).then(|| i18n::t("plugin.photos.widget.openPhotos").to_string());
        s.empty = Some(wui::empty_layout(&self.text, area, action.as_deref()));
    }

    fn card(&self, i: usize) -> R {
        let s = &self.surfs[i];
        let f = lw::FRAME as f32;
        (f, f, s.w - 2.0 * f, s.h - 2.0 * f)
    }

    /// Asks for the picture at the deck's index, cut to the card.
    fn ask(&mut self, i: usize) {
        let card = self.card(i);
        let s = &mut self.surfs[i];
        let Some(row) = s.deck.get(s.index).copied() else { return };
        let Some(db) = &self.db else { return };
        let Some(src) = store::source(db, USER, &self.home, row.id) else {
            s.deck.remove(s.index);
            if !s.deck.is_empty() {
                s.index %= s.deck.len();
            }
            return;
        };
        self.gen += 1;
        s.asked = self.gen;
        let (tx, mut wake, surf, gen) = (self.tx.clone(), self.wake_tx.try_clone().ok(), s.id, self.gen);
        let (w, h) = (card.2.round().max(1.0) as u32, card.3.round().max(1.0) as u32);
        let radius = theme::current().num("widget.radius");
        let scrim = s.item.w >= 4;
        let _ = std::thread::Builder::new().name("frame".into()).spawn(move || {
            let b = core_thumbs::bucket(w, h);
            let pm = core_thumbs::load(&core_thumbs::cache_dir(), &src, b).and_then(|(img, _)| thumbs::cover(&img, w, h)).map(|mut pm| {
                if scrim {
                    darken_bottom(&mut pm, CAPTION_H + 26.0);
                }
                lite_ui::canvas::round_corners(&mut pm, radius);
                pm
            });
            let _ = tx.send(Job { surf, gen, id: row.id, pm });
            if let Some(w) = &mut wake {
                let _ = w.write(&[1]);
            }
        });
    }

    fn sync(&mut self, cx: &mut Cx<Self>) {
        let fresh = self.host.sync(cx, APP);
        if self.host.shown.is_empty() {
            cx.quit();
            return;
        }
        self.surfs.retain(|s| self.host.item(s.id).is_some());
        let mut changed = Vec::new();
        for (id, item) in self.host.shown.clone() {
            match self.surfs.iter_mut().find(|s| s.id == id) {
                Some(s) => {
                    if s.item.config != item.config {
                        changed.push(id);
                    }
                    s.item = item;
                }
                None => {
                    self.surfs.push(Surf {
                        id,
                        item,
                        w: 0.0,
                        h: 0.0,
                        deck: Vec::new(),
                        index: 0,
                        used: Used::All,
                        album: None,
                        album_name: String::new(),
                        cur: None,
                        prev: None,
                        fade_at: None,
                        fade_step: 0,
                        next_at: None,
                        asked: 0,
                        empty: None,
                        hover: None,
                    });
                    changed.push(id);
                }
            }
        }
        let mut todo = fresh;
        for id in changed {
            if !todo.contains(&id) {
                todo.push(id);
            }
        }
        for id in todo {
            if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
                self.surfs[i].cur = None;
                self.load(i);
                self.layout(i);
                if self.surfs[i].w > 0.0 {
                    self.ask(i);
                }
                cx.mark(id);
            }
        }
    }

    fn reload_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.load(i);
            self.layout(i);
            if self.surfs[i].cur.is_none() {
                self.ask(i);
            }
            cx.mark(self.surfs[i].id);
        }
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        let th = theme::current();
        cv.fill(Color::TRANSPARENT);
        let (w, h) = (self.surfs[i].w, self.surfs[i].h);
        let card = lw::paint_card(cv, w, h);
        let s = &self.surfs[i];
        let hover = s.hover;
        if let Some(e) = &s.empty {
            let b = wui::body(card);
            let label = String::from(i18n::t("plugin.photos.widget.frame.name"));
            wui::head(cv, &mut self.text, b, Some(crate::view::ic_image), &label, "", false);
            let (msg, action) = if self.failed {
                (i18n::t("plugin.photos.widget.unavailable").to_string(), None)
            } else {
                (i18n::t("plugin.photos.widget.empty").to_string(), Some(i18n::t("plugin.photos.widget.openPhotos").to_string()))
            };
            let e = *e;
            wui::empty(cv, &mut self.text, &e, crate::view::ic_image, &msg, action.as_deref(), hover == Some(Hit::Empty));
            return;
        }
        let (x, y) = (card.0.round() as i32, card.1.round() as i32);
        let s = &self.surfs[i];
        let fade = s.fade_at.map(|_| s.fade_step as f32 / FADE_STEPS as f32);
        match (&s.cur, &s.prev, fade) {
            (Some((_, cur)), Some(prev), Some(a)) if a < 1.0 => {
                blend_pixmap_px(cv, prev.as_ref(), 0, 0, prev.width(), prev.height(), x, y);
                let paint = PixmapPaint { opacity: a, ..PixmapPaint::default() };
                cv.draw_pixmap(x, y, cur.as_ref(), &paint, Transform::identity(), None);
            }
            (Some((_, cur)), _, _) => blend_pixmap_px(cv, cur.as_ref(), 0, 0, cur.width(), cur.height(), x, y),
            (None, Some(prev), _) => blend_pixmap_px(cv, prev.as_ref(), 0, 0, prev.width(), prev.height(), x, y),
            _ => lite_ui::canvas::fill_rrect(cv, card.0, card.1, card.2, card.3, th.num("widget.radius"), lite_ui::color::fade(th.color("palette.text"), 0.08)),
        }
        if s.item.w >= 4 {
            self.paint_caption(i, cv, card);
        }
        if hover == Some(Hit::Stage) {
            lite_ui::widgets::highlight(cv, card, th.num("widget.radius"), 0.06, 1.0);
        }
    }

    fn paint_caption(&mut self, i: usize, cv: &mut Canvas, card: R) {
        let s = &self.surfs[i];
        let Some(row) = s.cur.as_ref().and_then(|(id, _)| s.deck.iter().find(|r| r.id == *id)).copied() else { return };
        let white = Color::WHITE;
        let x = card.0 + 14.0;
        let base = card.1 + card.3 - 13.0;
        let size = if s.item.h >= 4 { 16.0 } else { 14.0 };
        let line = match s.used {
            Used::Day => years_ago(row.taken_ts, chrono::Local::now().year()),
            _ => model::day_label(model::wall(row.taken_ts).date()),
        };
        let line = self.text.fit(&line, size, Weight::Medium, card.2 - 28.0);
        if s.item.h >= 4 {
            let label = match s.used {
                Used::Day => i18n::t("plugin.photos.widget.onThisDay").to_string(),
                Used::Album => s.album_name.clone(),
                Used::All => i18n::t("plugin.photos.widget.frame.name").to_string(),
            };
            if !label.is_empty() {
                let icon: icons::IconFn = if s.used == Used::Day { icons::history } else { crate::view::ic_image };
                let hy = base - size - 6.0;
                icon(cv, x + 6.0, hy - 4.0, 12.0, lite_ui::color::fade(white, 0.85));
                let label = self.text.fit(&String::from(&label), 11.0, Weight::Medium, card.2 - 46.0);
                self.text.draw(cv, &label, x + 17.0, hy, 11.0, Weight::Medium, lite_ui::color::fade(white, 0.85));
            }
        }
        self.text.draw(cv, &line, x, base, size, Weight::Medium, white);
    }

    /// The next photo of surface `i`: asked now, crossfaded in when made.
    fn advance(&mut self, i: usize) {
        let s = &mut self.surfs[i];
        s.next_at = None;
        if s.deck.len() < 2 {
            return;
        }
        s.index = (s.index + 1) % s.deck.len();
        self.ask(i);
    }

    fn arrived(&mut self, cx: &mut Cx<Self>, job: Job) {
        let Some(i) = self.surfs.iter().position(|s| s.id == job.surf) else { return };
        let s = &mut self.surfs[i];
        if job.gen != s.asked {
            return;
        }
        let interval = interval_of(&s.item.config);
        match job.pm {
            Some(pm) => {
                let had = s.cur.take();
                s.prev = had.map(|(_, p)| p);
                s.fade_at = s.prev.is_some().then(Instant::now);
                s.fade_step = 0;
                s.cur = Some((job.id, pm));
                s.next_at = Some(Instant::now() + interval);
                cx.mark(s.id);
            }
            None => {
                // A file gone or unreadable: drop it and go on.
                if let Some(k) = s.deck.iter().position(|r| r.id == job.id) {
                    s.deck.remove(k);
                }
                if s.deck.is_empty() {
                    s.cur = None;
                    self.layout(i);
                    cx.mark(self.surfs[i].id);
                } else {
                    s.index %= s.deck.len();
                    self.ask(i);
                }
            }
        }
    }

    fn hit_at(&self, i: usize, x: f32, y: f32) -> Option<Hit> {
        let s = &self.surfs[i];
        if let Some(e) = &s.empty {
            return e.button.filter(|b| inside(*b, x, y)).map(|_| Hit::Empty);
        }
        inside(self.card(i), x, y).then_some(Hit::Stage)
    }
}

/// Darkens the bottom `band` pixels of a picture (the caption's scrim).
fn darken_bottom(pm: &mut Pixmap, band: f32) {
    let (w, h) = (pm.width() as usize, pm.height() as usize);
    let band = (band as usize).min(h);
    let data = pm.data_mut();
    for row in h - band..h {
        let t = (row + band + 1 - h) as f32 / band as f32;
        let keep = 1.0 - 0.5 * t * t;
        let k = (keep * 256.0) as u32;
        for px in data[row * w * 4..(row + 1) * w * 4].as_chunks_mut::<4>().0 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * k) >> 8) as u8;
            }
        }
    }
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
        if (s.w, s.h) == (w as f32, h as f32) {
            return;
        }
        s.w = w as f32;
        s.h = h as f32;
        s.cur = None;
        s.prev = None;
        self.layout(i);
        self.ask(i);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.hit_at(i, x, y);
                if self.surfs[i].hover != h {
                    self.surfs[i].hover = h;
                    cx.mark(id);
                }
            }
            Pointer::Leave => {
                if self.surfs[i].hover.take().is_some() {
                    cx.mark(id);
                }
            }
            Pointer::Release { button: BTN_LEFT, x, y } => match self.hit_at(i, x, y) {
                Some(Hit::Stage) => match self.surfs[i].cur.as_ref().map(|(pid, _)| *pid) {
                    Some(pid) => lw::open_app(APP, Some(&format!("open {pid}"))),
                    None => lw::open_app(APP, None),
                },
                Some(Hit::Empty) => lw::open_app(APP, None),
                None => {}
            },
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "reload" => {
                self.sync(cx);
                self.reload_all(cx);
            }
            "refresh" => self.reload_all(cx),
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        if now >= self.next_refresh {
            self.next_refresh = now + REFRESH;
            self.reload_all(cx);
        }
        for i in 0..self.surfs.len() {
            if let Some(t) = self.surfs[i].fade_at {
                let s = &mut self.surfs[i];
                let step = ((now.duration_since(t).as_secs_f32() / FADE.as_secs_f32() * FADE_STEPS as f32) as u32).min(FADE_STEPS);
                if step != s.fade_step {
                    s.fade_step = step;
                    cx.mark(s.id);
                }
                if step >= FADE_STEPS {
                    s.fade_at = None;
                    s.prev = None;
                }
            }
            if self.surfs[i].next_at.is_some_and(|t| now >= t) {
                self.advance(i);
            }
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        // A crossfade is drawn in FADE_STEPS steps, not at the display's rate:
        // a desktop ornament on the netbook costs a few frames, not 36.
        let steps = self.surfs.iter().filter_map(|s| s.fade_at.map(|t| t + FADE * (s.fade_step + 1) / FADE_STEPS));
        self.surfs.iter().filter_map(|s| s.next_at).chain([self.next_refresh]).chain(steps).map(|t| t.saturating_duration_since(now) + Duration::from_millis(2)).min()
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        vec![self.wake.as_fd()]
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        while let Ok(job) = self.rx.try_recv() {
            self.arrived(cx, job);
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.layout(i);
            self.ask(i);
            cx.mark(self.surfs[i].id);
        }
    }
}

/// Runs the widget process until no `frame` widget is placed.
pub fn run() {
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    let Ok((wake, wake_tx)) = UnixStream::pair() else { return };
    let _ = wake.set_nonblocking(true);
    let home = crate::home_dir();
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1;
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let (tx, rx) = channel();
        let mut w = Widgets { host: Host::default(), home, db: None, text: Text::new(), surfs: Vec::new(), next_refresh: Instant::now() + REFRESH, failed: false, tx, rx, wake, wake_tx, gen: 0, seed };
        w.sync(cx);
        w
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn config_is_read_like_liteaura() {
        assert_eq!(interval_of(&json!({})), Duration::from_secs(10));
        assert_eq!(interval_of(&json!({ "interval": 60 })), Duration::from_secs(60));
        assert_eq!(interval_of(&json!({ "interval": 7 })), Duration::from_secs(10));
        assert_eq!(album_of(&json!({ "album": "3" })), Some(3));
    }

    #[test]
    fn the_scrim_darkens_only_the_bottom() {
        let mut pm = Pixmap::new(4, 10).unwrap();
        pm.fill(Color::WHITE);
        darken_bottom(&mut pm, 4.0);
        assert_eq!(pm.pixel(0, 0).unwrap().red(), 255);
        assert!(pm.pixel(0, 9).unwrap().red() < 160);
    }
}
