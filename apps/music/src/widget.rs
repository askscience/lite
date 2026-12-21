//! `lite-music --widgets`: the "Now playing" desktop widget (LiteAura's
//! `widget.js`).
//!
//! One process draws every placed `now-playing` widget on its own
//! bottom-layer surface (see `lite_core::widgets::Host`):
//!
//! * 1x1: the cover with play/pause over it;
//! * 2x2: the cover full-bleed with the title and play;
//! * 4x2: cover, title, artist (or the station and its in-stream title),
//!   progress, previous/play/next and the favourite star;
//! * 4x4: the same with the next tracks of the queue; a station, or nothing
//!   queued after the current track, draws the cover full-bleed instead.
//!
//! What it shows comes from the player daemon (`lite-music --player`): its
//! `player <json>` messages while it runs, else the state file it left, the
//! saved queue, or the newest of "recently played". The buttons drive the
//! player directly (starting it when needed), so the window need not be open.
//!
//! Netbook first: covers are decoded by the window's cover worker (on its own
//! thread, from the shared disk cache). Nothing runs while paused or stopped;
//! while playing only the progress strip of a 4x2 or 4x4 widget is painted
//! again, once a second.

use std::os::fd::BorrowedFd;
use std::rc::Rc;
use std::time::{Duration, Instant};

use lite_core::widgets::{self as lw, Host, Item};
use lite_music_core::library::{self, TrackFilter};
use lite_music_core::store;
use serde_json::{json, Value};

use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::{blend_pixmap_px, fill_circle, fill_rrect, Canvas};
use lite_ui::color::fade;
use lite_ui::icons::IconFn;
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::widget::{self as wui, Art, EmptyBox};
use lite_ui::{i18n, icon, inside, theme, widgets, Text, Weight, R};

use crate::covers::{self, Covers, Key};
use crate::model::clock;
use crate::proto::{self, PlayerState, QueueFile};
use crate::{APP, USER};

/// How often a playing widget moves its progress strip.
const TICK: Duration = Duration::from_secs(1);
/// The most "up next" rows read from the store.
const UPCOMING: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Play,
    Prev,
    Next,
    Fav,
    Open,
    Row(usize),
    Empty,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Label {
    #[default]
    Now,
    Last,
    Radio,
}

/// What every widget shows (they all show the same player).
#[derive(Default)]
struct Show {
    label: Label,
    station: bool,
    title: String,
    sub: String,
    cover: String,
    /// The player runs and has something loaded.
    active: bool,
    playing: bool,
    ps: PlayerState,
    favorite: bool,
    track_id: String,
    /// The queue's entries after the current one: title, artist, queue index.
    upcoming: Vec<(String, String, usize)>,
    /// A recently played track to start when nothing is queued.
    resume: Option<String>,
    empty: bool,
}

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
    empty: Option<EmptyBox>,
    /// The progress strip (repainted alone while playing).
    progress: Option<R>,
    /// The cover darkened at the bottom for a full-bleed card.
    bleed: Option<(Key, Pixmap)>,
}

struct Widgets {
    host: Host,
    db: Option<lite_compat::Db>,
    text: Text,
    surfs: Vec<Surf>,
    show: Show,
    queue_gen: Option<u64>,
    covers: Option<Covers>,
    /// Every cover the widgets miss: asked for together, as the worker's
    /// queue holds the last request only.
    wanted: Vec<Key>,
    next_tick: Option<Instant>,
}

fn ic_music(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) {
    icon::draw(cv, "ui/music", x, y, s, c);
}

fn ic_radio(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) {
    icon::draw(cv, "ui/broadcast", x, y, s, c);
}

/// The cover of a store row: the library's cover cache, else a streamed
/// track's artwork.
fn track_cover(t: &library::Track) -> String {
    library::cover_url(&t.cover).unwrap_or_else(|| t.artwork_url.clone())
}

fn stem(path: &str) -> String {
    std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Darkens the bottom `band` pixels of a premultiplied picture (the scrim
/// under the title of a full-bleed card).
fn darken_bottom(pm: &mut Pixmap, band: f32) {
    let (w, h) = (pm.width() as usize, pm.height() as usize);
    let band = (band as usize).min(h);
    let data = pm.data_mut();
    for row in h - band..h {
        let t = (row + band + 1 - h) as f32 / band as f32;
        let k = ((1.0 - 0.62 * t * t) * 256.0) as u32;
        for px in data[row * w * 4..(row + 1) * w * 4].as_chunks_mut::<4>().0 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * k) >> 8) as u8;
            }
        }
    }
}

/// Whether a card draws the cover full-bleed: 2x2 always, 4x4 when there is
/// no queue to list (a station, or nothing after the current track).
fn bleed_size(item: &Item, show: &Show) -> bool {
    item.w <= 2 || (item.h >= 4 && (show.station || show.upcoming.is_empty()))
}

impl Widgets {
    fn db(&mut self) -> Option<&lite_compat::Db> {
        if self.db.is_none() {
            self.db = crate::open_db().map_err(|e| eprintln!("{APP} widgets: {e}")).ok();
        }
        self.db.as_ref()
    }

    /// The queue's titles from `from` on (store rows for library tracks).
    fn queue_rows(&mut self, q: &QueueFile, from: usize) -> Vec<(String, String, usize)> {
        let items: Vec<(usize, proto::Entry)> = q.items.iter().cloned().enumerate().skip(from).take(UPCOMING).collect();
        let ids: Vec<String> = items.iter().filter(|(_, e)| !e.id.is_empty()).map(|(_, e)| e.id.clone()).collect();
        let tracks = if ids.is_empty() {
            Vec::new()
        } else {
            self.db().and_then(|db| library::tracks(db, USER, &TrackFilter { ids: Some(ids.join(",")), limit: Some(UPCOMING as i64), ..Default::default() }).ok()).unwrap_or_default()
        };
        items
            .into_iter()
            .map(|(i, e)| match tracks.iter().find(|t| t.id == e.id) {
                Some(t) => (if t.title.is_empty() { stem(&t.path) } else { t.title.clone() }, t.artist.clone(), i),
                None => (if e.title.is_empty() { e.url } else { e.title }, e.artist, i),
            })
            .collect()
    }

    /// Reads what to show: the player's state, else what it would resume.
    fn load(&mut self, ps: Option<PlayerState>) {
        let from_file = ps.is_none();
        let mut ps = ps.or_else(PlayerState::read).unwrap_or_default();
        if from_file && ps.active() && !lite_core::bus::send(proto::PLAYER, "state") {
            // A state file left by a player that is gone.
            ps.state = "stopped".into();
        }
        let q = QueueFile::read();
        self.queue_gen = Some(q.gen);
        let mut s = Show { active: ps.active(), playing: ps.playing() || ps.state == "loading", ..Show::default() };
        if s.active {
            s.station = ps.kind == "station";
            s.label = if s.station { Label::Radio } else { Label::Now };
            s.title = if s.station { ps.station.clone() } else { ps.title.clone() };
            s.sub = ps.subtitle();
            if s.station && s.sub == s.title {
                s.sub = i18n::t("plugin.music.status.live").to_string();
            }
            s.cover = ps.cover.clone();
            s.favorite = ps.favorite;
            s.track_id = ps.track_id.clone();
            if !s.station {
                s.upcoming = self.queue_rows(&q, ps.index + 1);
            }
        } else {
            s.label = Label::Last;
            let session: Value = std::fs::read_to_string(proto::session_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            let index = (session["index"].as_u64().unwrap_or(0) as usize).min(q.items.len().saturating_sub(1));
            if let Some(st) = session["station"].as_object() {
                s.station = true;
                s.title = st.get("name").and_then(Value::as_str).unwrap_or("").to_string();
                s.sub = i18n::t("plugin.music.widget.radio").to_string();
                s.cover = st.get("favicon").and_then(Value::as_str).unwrap_or("").to_string();
            } else if let Some(e) = q.items.get(index).cloned() {
                let track = if e.id.is_empty() {
                    None
                } else {
                    self.db().and_then(|db| library::tracks(db, USER, &TrackFilter { ids: Some(e.id.clone()), limit: Some(1), ..Default::default() }).ok()).and_then(|v| v.into_iter().next())
                };
                match track {
                    Some(t) => {
                        s.cover = track_cover(&t);
                        s.title = if t.title.is_empty() { stem(&t.path) } else { t.title };
                        s.sub = t.artist;
                        s.favorite = t.favorite;
                        s.track_id = t.id;
                    }
                    None => {
                        s.title = if e.title.is_empty() { e.url } else { e.title };
                        s.sub = e.artist;
                        s.cover = e.cover;
                    }
                }
                s.upcoming = self.queue_rows(&q, index + 1);
            } else if let Some(t) = self.db().and_then(|db| library::recent(db, USER, 1).ok()).and_then(|v| v.into_iter().next()) {
                s.cover = track_cover(&t);
                s.title = if t.title.is_empty() { stem(&t.path) } else { t.title };
                s.sub = t.artist;
                s.favorite = t.favorite;
                s.resume = Some(t.id.clone());
                s.track_id = t.id;
            } else {
                s.empty = true;
            }
        }
        s.ps = ps;
        if s.cover != self.show.cover {
            self.wanted.clear();
        }
        self.show = s;
        for i in 0..self.surfs.len() {
            self.layout(i);
        }
        self.plan_tick();
    }

    /// Ticks once a second while playing, if a widget shows the progress.
    fn plan_tick(&mut self) {
        let ps = &self.show.ps;
        let shows = self.surfs.iter().any(|s| s.item.w >= 4);
        self.next_tick = (ps.playing() && shows && !ps.live && ps.duration > 0.0).then(|| Instant::now() + TICK);
    }

    fn card(&self, i: usize) -> R {
        let s = &self.surfs[i];
        let f = lw::FRAME as f32;
        (f, f, s.w - 2.0 * f, s.h - 2.0 * f)
    }

    fn layout(&mut self, i: usize) {
        let card = self.card(i);
        let empty = self.show.empty;
        let s = &mut self.surfs[i];
        s.empty = None;
        if s.w <= 0.0 || !empty {
            return;
        }
        let b = wui::body(card);
        let head = if s.item.w >= 2 { wui::HEAD_H + wui::GAP } else { 0.0 };
        let area = (b.0, b.1 + head, b.2, (b.3 - head).max(0.0));
        let action = (s.item.h >= 2).then(|| i18n::t("plugin.music.widget.open").to_string());
        s.empty = Some(wui::empty_layout(&self.text, area, action.as_deref()));
    }

    fn sync(&mut self, cx: &mut Cx<Self>) {
        let fresh = self.host.sync(cx, APP);
        if self.host.shown.is_empty() {
            cx.quit();
            return;
        }
        self.surfs.retain(|s| self.host.item(s.id).is_some());
        for (id, item) in self.host.shown.clone() {
            match self.surfs.iter_mut().find(|s| s.id == id) {
                Some(s) => {
                    if (s.item.w, s.item.h) != (item.w, item.h) {
                        s.bleed = None;
                    }
                    s.item = item;
                }
                None => self.surfs.push(Surf { id, item, w: 0.0, h: 0.0, hits: Vec::new(), hover: None, empty: None, progress: None, bleed: None }),
            }
        }
        for id in fresh {
            cx.mark(id);
        }
        self.plan_tick();
    }

    fn mark_all(&self, cx: &mut Cx<Self>) {
        for s in &self.surfs {
            cx.mark(s.id);
        }
    }

    /// The cover of side `side` (rounded `radius`), asked for when missing.
    fn cover(&mut self, side: f32, radius: f32) -> Option<(Key, Rc<Pixmap>)> {
        let src = covers::source_of(&self.show.cover)?;
        let side = side.round().max(1.0) as u32;
        let key: Key = (src, side, radius.round() as u32);
        let c = self.covers.as_mut()?;
        match c.get(&key) {
            Some(pm) => Some((key, pm)),
            None => {
                if !c.missing(&key) && !self.wanted.contains(&key) {
                    self.wanted.push(key);
                    c.want(self.wanted.clone());
                }
                None
            }
        }
    }

    // ---------- painting ----------

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        cv.fill(Color::TRANSPARENT);
        let (w, h) = (self.surfs[i].w, self.surfs[i].h);
        let card = lw::paint_card(cv, w, h);
        self.surfs[i].hits.clear();
        self.surfs[i].progress = None;
        if let Some(e) = self.surfs[i].empty {
            let b = wui::body(card);
            if self.surfs[i].item.w >= 2 {
                let label = wui::upper(i18n::t("plugin.music.widget.nowPlaying"));
                wui::head(cv, &mut self.text, b, Some(ic_music), &label, "", false);
            }
            let hover = self.surfs[i].hover == Some(Hit::Empty);
            let action = e.button.map(|_| i18n::t("plugin.music.widget.open"));
            wui::empty(cv, &mut self.text, &e, ic_music, i18n::t("plugin.music.widget.empty"), action, hover);
            self.surfs[i].hits.push((e.button.unwrap_or(card), Hit::Empty));
            return;
        }
        let item = self.surfs[i].item.clone();
        if item.w <= 1 {
            self.paint_tiny(i, cv, card);
        } else if bleed_size(&item, &self.show) {
            self.paint_bleed(i, cv, card, item.w >= 4);
        } else {
            self.paint_full(i, cv, card);
        }
    }

    fn hover(&self, i: usize, h: Hit) -> bool {
        self.surfs[i].hover == Some(h)
    }

    /// The cover filling `r` (darkened at the bottom for surface `bleed`), or
    /// an icon on a tinted square when there is none. Whether a cover drew.
    fn art(&mut self, cv: &mut Canvas, r: R, radius: f32, bleed: Option<usize>) -> bool {
        let th = theme::current();
        let (x, y) = (r.0.round() as i32, r.1.round() as i32);
        match self.cover(r.2, radius) {
            Some((key, pm)) => {
                match bleed {
                    Some(i) => {
                        let s = &mut self.surfs[i];
                        if s.bleed.as_ref().map(|(k, _)| k) != Some(&key) {
                            let mut p = (*pm).clone();
                            darken_bottom(&mut p, (r.3 * 0.62).max(40.0));
                            s.bleed = Some((key, p));
                        }
                        if let Some((_, p)) = &s.bleed {
                            blend_pixmap_px(cv, p.as_ref(), 0, 0, p.width(), p.height(), x, y);
                        }
                    }
                    None => blend_pixmap_px(cv, (*pm).as_ref(), 0, 0, pm.width(), pm.height(), x, y),
                }
                true
            }
            None => {
                fill_rrect(cv, r.0, r.1, r.2, r.3, radius, fade(th.color("palette.accent"), 0.16));
                let name = if self.show.station { "ui/broadcast" } else { "ui/music" };
                let cy = if bleed.is_some() { r.1 + r.3 * 0.36 } else { r.1 + r.3 / 2.0 };
                icon::draw(cv, name, r.0 + r.2 / 2.0, cy, (r.2 * 0.3).clamp(16.0, 64.0).round(), th.color("palette.accent"));
                false
            }
        }
    }

    fn play_button(&self, cv: &mut Canvas, c: (f32, f32), d: f32, hover: bool) {
        let th = theme::current();
        let r = d / 2.0 * if hover { 1.05 } else { 1.0 };
        fill_circle(cv, c.0, c.1, r, th.color("palette.accent"));
        let name = if self.show.playing { "ui/pause" } else { "ui/play" };
        icon::draw(cv, name, c.0, c.1, (d * 0.44).round(), th.color("palette.on_accent"));
    }

    fn small_button(cv: &mut Canvas, r: R, name: &str, color: Color, hover: bool) {
        if hover {
            widgets::highlight(cv, r, r.2 / 2.0, 0.10, 1.0);
        }
        icon::draw(cv, name, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, (r.2 * 0.56).round(), color);
    }

    /// 1x1: the cover with play/pause over it.
    fn paint_tiny(&mut self, i: usize, cv: &mut Canvas, card: R) {
        let radius = theme::current().num("widget.radius");
        let has = self.art(cv, card, radius, None);
        let c = (card.0 + card.2 / 2.0, card.1 + card.3 / 2.0);
        if has {
            fill_circle(cv, c.0, c.1, 20.0, Color::from_rgba8(0, 0, 0, 90));
        }
        self.play_button(cv, c, 34.0, self.hover(i, Hit::Play));
        self.surfs[i].hits.push((card, Hit::Play));
    }

    /// 2x2 (and a 4x4 with no queue): the cover full-bleed, the title on it.
    fn paint_bleed(&mut self, i: usize, cv: &mut Canvas, card: R, big: bool) {
        let th = theme::current();
        let radius = th.num("widget.radius");
        let has = self.art(cv, card, radius, Some(i));
        let (fg, dim) = if has { (Color::WHITE, fade(Color::WHITE, 0.78)) } else { (th.color("palette.text"), th.color("palette.muted")) };
        let pad = if big { 18.0 } else { 12.0 };
        let bottom = card.1 + card.3 - pad;
        let (title, sub) = (self.show.title.clone(), self.show.sub.clone());
        // The card opens the window; the buttons over it come after.
        let mut hits = vec![(card, Hit::Open)];
        if self.hover(i, Hit::Open) {
            widgets::highlight(cv, card, radius, 0.06, 1.0);
        }
        if big {
            // Previous, play, next at the bottom right; progress above.
            let d = 48.0;
            let next = (card.0 + card.2 - pad - 36.0, bottom - d / 2.0 - 18.0, 36.0, 36.0);
            let pc = (next.0 - 6.0 - d / 2.0, bottom - d / 2.0);
            let prev = (pc.0 - d / 2.0 - 6.0 - 36.0, next.1, 36.0, 36.0);
            let skip = if self.show.station { fade(fg, 0.35) } else { fg };
            Self::small_button(cv, prev, "ui/skip-previous", skip, self.hover(i, Hit::Prev));
            Self::small_button(cv, next, "ui/skip-next", skip, self.hover(i, Hit::Next));
            self.play_button(cv, pc, d, self.hover(i, Hit::Play));
            hits.push((prev, Hit::Prev));
            hits.push((next, Hit::Next));
            hits.push(((pc.0 - d / 2.0, pc.1 - d / 2.0, d, d), Hit::Play));
            let room = (prev.0 - 12.0 - card.0 - pad).max(0.0);
            self.text.draw_fit(cv, &title, card.0 + pad, (bottom - 26.0).round(), 20.0, Weight::Medium, fg, room);
            self.text.draw_fit(cv, &sub, card.0 + pad, (bottom - 4.0).round(), 14.0, Weight::Regular, dim, room);
            let p = (card.0 + pad, bottom - d - 22.0, card.2 - 2.0 * pad, 4.0);
            self.paint_progress_line(i, cv, p, fade(fg, 0.25), fg);
        } else {
            let d = 36.0;
            let pc = (card.0 + card.2 - pad - d / 2.0, bottom - d / 2.0);
            self.play_button(cv, pc, d, self.hover(i, Hit::Play));
            hits.push(((pc.0 - d / 2.0, pc.1 - d / 2.0, d, d), Hit::Play));
            let room = (pc.0 - d / 2.0 - 8.0 - card.0 - pad).max(0.0);
            self.text.draw_fit(cv, &title, card.0 + pad, (bottom - 18.0).round(), 14.0, Weight::Medium, fg, room);
            self.text.draw_fit(cv, &sub, card.0 + pad, (bottom - 2.0).round(), 12.0, Weight::Regular, dim, room);
        }
        self.surfs[i].hits = hits;
    }

    /// A thin bar (or the live mark for a station); remembers the strip.
    fn paint_progress_line(&mut self, i: usize, cv: &mut Canvas, r: R, track: Color, fill: Color) {
        let ps = &self.show.ps;
        if !self.show.active {
            return;
        }
        if self.show.station || ps.live {
            fill_circle(cv, r.0 + 4.0, r.1 + 2.0, 4.0, theme::current().color("palette.danger"));
            self.text.draw(cv, i18n::t("plugin.music.status.live"), r.0 + 14.0, (r.1 + 6.0).round(), 11.0, Weight::Medium, fill);
            return;
        }
        let frac = if ps.duration > 0.0 { (ps.position_now() / ps.duration) as f32 } else { 0.0 };
        fill_rrect(cv, r.0, r.1, r.2, r.3, r.3 / 2.0, track);
        if frac > 0.0 {
            fill_rrect(cv, r.0, r.1, (r.2 * frac.clamp(0.0, 1.0)).max(r.3), r.3, r.3 / 2.0, fill);
        }
        self.surfs[i].progress = Some((r.0 - 2.0, r.1 - 2.0, r.2 + 4.0, r.3 + 4.0));
    }

    /// 4x2 and 4x4 with a queue: head, cover, titles, progress, controls.
    fn paint_full(&mut self, i: usize, cv: &mut Canvas, card: R) {
        let th = theme::current();
        let (fg, muted, acc) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        let b = wui::body(card);
        let (key, ic): (&str, IconFn) = match self.show.label {
            Label::Now => ("plugin.music.widget.nowPlaying", ic_music),
            Label::Last => ("plugin.music.widget.lastPlayed", ic_music),
            Label::Radio => ("plugin.music.widget.radio", ic_radio),
        };
        let label = wui::upper(i18n::t(key));
        let y0 = wui::head(cv, &mut self.text, b, Some(ic), &label, "", false);
        let side = 96.0_f32.min(b.1 + b.3 - y0).max(40.0);
        let art = (b.0, y0, side, side);
        self.art(cv, art, 10.0, None);
        let mut hits = vec![(art, Hit::Open)];
        let tx = art.0 + side + 14.0;
        let room = (b.0 + b.2 - tx).max(0.0);
        let star = !self.show.station && !self.show.track_id.is_empty();
        let title_room = if star { room - 34.0 } else { room }.max(0.0);
        let (title, sub) = (self.show.title.clone(), self.show.sub.clone());
        self.text.draw_fit(cv, &title, tx, (y0 + 14.0).round(), 16.0, Weight::Medium, fg, title_room);
        self.text.draw_fit(cv, &sub, tx, (y0 + 33.0).round(), 13.0, Weight::Regular, muted, title_room);
        hits.push(((tx, y0, title_room, 40.0), Hit::Open));
        if star {
            let r = (b.0 + b.2 - 30.0, y0 - 6.0, 30.0, 30.0);
            Self::small_button(cv, r, "ui/star", if self.show.favorite { acc } else { muted }, self.hover(i, Hit::Fav));
            hits.push((r, Hit::Fav));
        }
        // Progress and times.
        let p = (tx, y0 + 44.0, room, 4.0);
        self.paint_progress_line(i, cv, p, th.color("control.slider_track"), acc);
        let ps = &self.show.ps;
        if self.show.active && !self.show.station && !ps.live && ps.duration > 0.0 {
            let (pos, dur) = (clock(ps.position_now()), clock(ps.duration));
            self.text.draw(cv, &pos, tx, (y0 + 61.0).round(), 11.0, Weight::Regular, muted);
            self.text.draw_right(cv, &dur, tx + room, (y0 + 61.0).round(), 11.0, Weight::Regular, muted);
            self.surfs[i].progress = Some((tx - 2.0, y0 + 42.0, room + 4.0, 24.0));
        }
        // Previous, play, next centered under the titles.
        let d = 34.0;
        let cy = (y0 + side - d / 2.0).max(y0 + 66.0 + d / 2.0);
        let mid = tx + room / 2.0;
        let prev = (mid - d / 2.0 - 10.0 - 32.0, cy - 16.0, 32.0, 32.0);
        let next = (mid + d / 2.0 + 10.0, cy - 16.0, 32.0, 32.0);
        let skip = if self.show.station { fade(fg, 0.35) } else { fg };
        Self::small_button(cv, prev, "ui/skip-previous", skip, self.hover(i, Hit::Prev));
        Self::small_button(cv, next, "ui/skip-next", skip, self.hover(i, Hit::Next));
        self.play_button(cv, (mid, cy), d, self.hover(i, Hit::Play));
        hits.push(((mid - d / 2.0, cy - d / 2.0, d, d), Hit::Play));
        hits.push((prev, Hit::Prev));
        hits.push((next, Hit::Next));
        // 4x4: up next.
        if self.surfs[i].item.h >= 4 && !self.show.upcoming.is_empty() {
            let top = (art.1 + side).max(cy + d / 2.0) + 16.0;
            let label = wui::upper(i18n::t("plugin.music.widget.upNext"));
            let y = wui::head(cv, &mut self.text, (b.0, top, b.2, wui::HEAD_H), None, &label, "", false);
            let n = wui::fit_rows(self.show.upcoming.iter().map(|_| wui::ROW_H), wui::ROW_GAP, b.1 + b.3 - y);
            for k in 0..n.min(self.show.upcoming.len()) {
                let r = (b.0, y + k as f32 * (wui::ROW_H + wui::ROW_GAP), b.2, wui::ROW_H);
                if r.1 + r.3 > b.1 + b.3 + 1.0 {
                    break;
                }
                let (t, s, _) = self.show.upcoming[k].clone();
                let hv = if self.hover(i, Hit::Row(k)) { 1.0 } else { 0.0 };
                wui::row(cv, &mut self.text, r, Some(Art::Icon(ic_music, None)), &t, &s, 0.0, hv);
                hits.push((r, Hit::Row(k)));
            }
        }
        self.surfs[i].hits = hits;
    }

    // ---------- actions ----------

    /// The topmost part under the pointer (buttons are pushed after the area
    /// under them).
    fn hit_at(&self, i: usize, x: f32, y: f32) -> Option<Hit> {
        self.surfs[i].hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn press(&mut self, cx: &mut Cx<Self>, hit: Hit) {
        match hit {
            Hit::Play => {
                if self.show.active {
                    proto::send("toggle");
                } else if let Some(id) = self.show.resume.clone() {
                    proto::send_json("load", &json!({ "tracks": [id], "start": 0, "play": true }));
                } else {
                    proto::send("play");
                }
                // Feedback before the player answers.
                self.show.playing = !self.show.playing;
                self.mark_all(cx);
            }
            Hit::Prev | Hit::Next if self.show.station => {}
            Hit::Prev => proto::send("previous"),
            Hit::Next => proto::send("next"),
            Hit::Fav => {
                let on = !self.show.favorite;
                let id = self.show.track_id.clone();
                if self.db().is_some_and(|db| store::set_favorite(db, USER, std::slice::from_ref(&id), on).is_ok()) {
                    self.show.favorite = on;
                    if self.show.active {
                        proto::send("refresh");
                    }
                    crate::notify_window("refresh");
                    self.mark_all(cx);
                }
            }
            Hit::Row(k) => {
                if let Some(&(_, _, index)) = self.show.upcoming.get(k) {
                    if self.show.active {
                        proto::send(&format!("jump {index}"));
                    } else {
                        lw::open_app(APP, None);
                    }
                }
            }
            Hit::Open | Hit::Empty => lw::open_app(APP, None),
        }
    }
}

impl App for Widgets {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
            self.paint_surf(i, cv);
        }
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        let s = &mut self.surfs[i];
        if (s.w, s.h) == (w as f32, h as f32) {
            return;
        }
        s.w = w as f32;
        s.h = h as f32;
        s.bleed = None;
        self.layout(i);
        cx.mark(id);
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
            Pointer::Release { button: BTN_LEFT, x, y } => {
                if let Some(h) = self.hit_at(i, x, y) {
                    self.press(cx, h);
                }
            }
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if let Some(text) = msg.strip_prefix("player ") {
            let Some(ps) = PlayerState::parse(text) else { return };
            let same = self.queue_gen == Some(ps.queue_gen) && ps.index == self.show.ps.index && ps.active() == self.show.active && ps.track_id == self.show.ps.track_id && ps.stationuuid == self.show.ps.stationuuid && ps.kind == self.show.ps.kind;
            if same {
                // Position, volume, play/pause or the station's song.
                self.show.playing = ps.playing() || ps.state == "loading";
                self.show.favorite = ps.favorite;
                if ps.kind == "station" && !ps.stream_title.is_empty() {
                    self.show.sub = ps.stream_title.clone();
                }
                self.show.ps = ps;
                self.plan_tick();
            } else {
                self.load(Some(ps));
            }
            self.mark_all(cx);
            return;
        }
        match msg {
            "reload" => {
                self.sync(cx);
                self.load(None);
                self.mark_all(cx);
            }
            "refresh" => {
                self.load(None);
                self.mark_all(cx);
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let Some(t) = self.next_tick else { return };
        if Instant::now() < t {
            return;
        }
        for s in &self.surfs {
            if let Some(r) = s.progress {
                cx.mark_area(s.id, r);
            }
        }
        self.plan_tick();
    }

    fn wake_in(&self) -> Option<Duration> {
        self.next_tick.map(|t| t.saturating_duration_since(Instant::now()) + Duration::from_millis(2))
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        self.covers.iter().map(|c| c.fd()).collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        let Some(c) = self.covers.as_mut() else { return };
        if c.take() {
            self.wanted.retain(|k| c.get(k).is_none() && !c.missing(k));
            self.mark_all(cx);
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.surfs[i].bleed = None;
            self.layout(i);
        }
        self.mark_all(cx);
    }
}

/// Runs the widget process until no `now-playing` widget is placed.
pub fn run() {
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), db: None, text: Text::new(), surfs: Vec::new(), show: Show::default(), queue_gen: None, covers: Covers::new(), wanted: Vec::new(), next_tick: None };
        w.sync(cx);
        w.load(None);
        w
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scrim_darkens_only_the_bottom() {
        let mut pm = Pixmap::new(4, 10).unwrap();
        pm.fill(Color::WHITE);
        darken_bottom(&mut pm, 4.0);
        assert_eq!(pm.pixel(0, 0).unwrap().red(), 255);
        assert!(pm.pixel(0, 9).unwrap().red() < 120);
    }

    #[test]
    fn a_tall_card_lists_the_queue_only_after_a_track() {
        let item = |w, h| Item { id: "w".into(), app: APP.into(), widget: "now-playing".into(), x: 0, y: 0, w, h, config: Value::Null };
        let mut show = Show { upcoming: vec![("a".into(), "b".into(), 1)], ..Show::default() };
        assert!(!bleed_size(&item(4, 4), &show));
        assert!(!bleed_size(&item(4, 2), &show));
        assert!(bleed_size(&item(2, 2), &show));
        show.station = true;
        assert!(bleed_size(&item(4, 4), &show));
        show.station = false;
        show.upcoming.clear();
        assert!(bleed_size(&item(4, 4), &show));
    }
}
