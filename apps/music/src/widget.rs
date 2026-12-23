//! `lite-music --widgets`: the "Now playing" desktop widget (LiteAura's
//! `widget.js`).
//!
//! One process draws every placed `now-playing` widget on its own
//! bottom-layer surface (see `lite_core::widgets::Host`):
//!
//! * 1x1: the cover with play/pause over it;
//! * 2x2: the cover, going over to its own color at the bottom, where the title,
//!   the progress and the controls are;
//! * 4x2: the cover at the left fading into its color towards the right, with the
//!   title and artist (or the station and its in-stream title) and the favourite
//!   star; previous/play/next and the progress at the bottom;
//! * 4x4: the cover on top, then the controls and the next tracks of the queue; a
//!   station, or nothing queued after the current track, has the whole card.
//!
//! Without a cover a gradient in the theme's accent takes its place, with an icon.
//!
//! What it shows comes from the player daemon (`lite-music --player`): its
//! `player <json>` messages while it runs, else the state file it left, the
//! saved queue, or the newest of "recently played". The buttons drive the
//! player directly (starting it when needed), so the window need not be open.
//!
//! Netbook first: the cover is decoded (from the window's disk cache), scaled and
//! faded once per song and size on a worker ([`lite_ui::backdrop`]); the last one
//! stays until the next is ready. Nothing runs while paused or stopped; while
//! playing only the progress strip is painted again, once a second.

use std::os::fd::BorrowedFd;
use std::time::{Duration, Instant};

use lite_core::widgets::{self as lw, Host, Item};
use lite_music_core::library::{self, TrackFilter};
use lite_music_core::store;
use serde_json::{json, Value};

use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::button::IconButton;
use lite_ui::backdrop::{self, Backdrops, Fade, Load, Look, Spec, Tones};
use lite_ui::canvas::{fill_circle, Canvas};
use lite_ui::color::{fade, mix};
use lite_ui::tiny_skia::Color;
use lite_ui::widget::{self as wui, EmptyBox};
use lite_ui::{i18n, icon, inside, theme, widgets, Text, Weight, R};

use crate::covers;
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
}

struct Widgets {
    host: Host,
    db: Option<lite_compat::Db>,
    text: Text,
    surfs: Vec<Surf>,
    show: Show,
    queue_gen: Option<u64>,
    /// The cards' pictures, by surface.
    backs: Option<Backdrops>,
    next_tick: Option<Instant>,
}

fn ic_music(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) {
    icon::draw(cv, "ui/music", x, y, s, c);
}

/// The cover of a store row: the library's cover cache, else a streamed
/// track's artwork.
fn track_cover(t: &library::Track) -> String {
    library::cover_url(&t.cover).unwrap_or_else(|| t.artwork_url.clone())
}

fn stem(path: &str) -> String {
    std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Whether a card lists the queue under the cover: 4x4, after a track that has
/// something after it.
fn lists(item: &Item, show: &Show) -> bool {
    item.w >= 4 && item.h >= 4 && !show.station && !show.upcoming.is_empty()
}

/// Room left between a card's edge and its content.
const PAD: f32 = 16.0;
/// The strip of the progress line with its times, at the bottom of a wide card.
const TIMES_W: f32 = 40.0;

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
        self.show = s;
        for i in 0..self.surfs.len() {
            self.layout(i);
        }
        self.plan_tick();
    }

    /// Ticks once a second while playing, if a widget shows the progress.
    fn plan_tick(&mut self) {
        let ps = &self.show.ps;
        let shows = self.surfs.iter().any(|s| s.item.w >= 2);
        self.next_tick = (ps.playing() && shows && !ps.live && ps.duration > 0.0).then(|| Instant::now() + TICK);
    }

    fn card(&self, i: usize) -> R {
        let s = &self.surfs[i];
        lw::card_rect(s.w, s.h)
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
        let action = (s.item.h >= 2).then(|| i18n::t("plugin.music.widget.open"));
        s.empty = Some(wui::empty_layout(&self.text, area, action));
    }

    fn sync(&mut self, cx: &mut Cx<Self>) {
        let fresh = self.host.sync(cx, APP);
        if self.host.shown.is_empty() {
            cx.quit();
            return;
        }
        if let Some(b) = &mut self.backs {
            for s in self.surfs.iter().filter(|s| self.host.item(s.id).is_none()) {
                b.forget(s.id as u64);
            }
        }
        self.surfs.retain(|s| self.host.item(s.id).is_some());
        for (id, item) in self.host.shown.clone() {
            match self.surfs.iter_mut().find(|s| s.id == id) {
                Some(s) => s.item = item,
                None => self.surfs.push(Surf { id, item, w: 0.0, h: 0.0, hits: Vec::new(), hover: None, empty: None, progress: None }),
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

    // ---------- painting ----------

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        cv.fill(Color::TRANSPARENT);
        self.surfs[i].hits.clear();
        self.surfs[i].progress = None;
        let card = self.card(i);
        if let Some(e) = self.surfs[i].empty {
            lw::paint_card(cv, self.surfs[i].w, self.surfs[i].h);
            wui::watermark(cv, card, "ui/music", wui::tint());
            let b = wui::body(card);
            let small = self.surfs[i].item.w < 2;
            if small {
                icon::draw(cv, "ui/music", card.0 + card.2 / 2.0, card.1 + card.3 / 2.0, 34.0, wui::tint());
            } else {
                wui::head(cv, &mut self.text, b, None, i18n::t("plugin.music.widget.nowPlaying"), "", false);
                let hover = self.surfs[i].hover == Some(Hit::Empty);
                let action = e.button.map(|_| i18n::t("plugin.music.widget.open"));
                wui::empty(cv, &mut self.text, &e, ic_music, i18n::t("plugin.music.widget.empty"), action, hover);
            }
            self.surfs[i].hits.push((card, Hit::Empty));
            return;
        }
        let item = self.surfs[i].item.clone();
        if item.w <= 1 {
            self.paint_tiny(i, cv, card);
        } else if item.w <= 2 {
            self.paint_square(i, cv, card);
        } else if item.h <= 2 {
            self.paint_wide(i, cv, card);
        } else {
            self.paint_tall(i, cv, card, lists(&item, &self.show));
        }
    }

    fn hover(&self, i: usize, h: Hit) -> bool {
        self.surfs[i].hover == Some(h)
    }

    /// The card's ground: the cover with its fade, or a gradient in the accent with
    /// the icon at `mark` (center and size) when there is none. Returns the colors to
    /// write on it with.
    fn ground(&mut self, i: usize, cv: &mut Canvas, card: R, fade_to: Fade, mark: (f32, f32, f32)) -> Tones {
        let radius = lw::paint_shell(cv, card);
        let slot = self.surfs[i].id as u64;
        let spec = Spec { w: card.2, h: card.3, scale: cv.scale(), radius, fade: fade_to, look: Look::current() };
        let Some(backs) = self.backs.as_mut() else { return Tones::plain() };
        let src = covers::source_of(&self.show.cover).filter(|s| !backs.missing(s));
        let has = src.is_some();
        let back = match src {
            Some(src) => backs.get(slot, &src, &spec, || {
                let src = src.clone();
                Box::new(move |w, h| covers::picture(&src, w, h)) as Load
            }),
            None => {
                let c = theme::current().color("palette.accent");
                let id = format!("tint {:?}", c.to_color_u8());
                backs.get(slot, &id, &spec, || Box::new(move |w, h| backdrop::tinted(c, w, h)) as Load)
            }
        };
        let Some(b) = back else {
            // The very first picture is on its way: a plain card for a moment.
            let t = Tones::of(theme::current().color("palette.accent"), spec.look.dark);
            lite_ui::canvas::fill_rrect(cv, card.0, card.1, card.2, card.3, radius, t.ground);
            return t;
        };
        b.paint(cv, card);
        if !has {
            let name = if self.show.station { "ui/broadcast" } else { "ui/music" };
            icon::draw(cv, name, card.0 + mark.0, card.1 + mark.1, mark.2, fade(Color::WHITE, 0.92));
        }
        b.tones
    }

    /// The round play or pause button in the cover's color.
    fn play_button(&self, cv: &mut Canvas, i: usize, c: (f32, f32), d: f32, t: &Tones) {
        let name = if self.show.playing { "ui/pause" } else { "ui/play" };
        let on = self.hover(i, Hit::Play);
        fill_circle(cv, c.0, c.1, d / 2.0 * if on { 1.05 } else { 1.0 }, t.text);
        icon::draw(cv, name, c.0, c.1, (d * 0.44).round(), t.ground);
    }

    fn small_button(&self, cv: &mut Canvas, i: usize, r: R, hit: Hit, b: IconButton) {
        b.size((r.2 * 0.6).round()).paint(cv, r, if self.hover(i, hit) { 1.0 } else { 0.0 });
    }

    /// Previous, play and next in a row centered on `c`; returns their hits.
    fn controls(&self, cv: &mut Canvas, i: usize, c: (f32, f32), d: f32, gap: f32, t: &Tones) -> [(R, Hit); 3] {
        let side = (d * 0.86).round();
        let prev = (c.0 - d / 2.0 - gap - side, c.1 - side / 2.0, side, side);
        let next = (c.0 + d / 2.0 + gap, c.1 - side / 2.0, side, side);
        // A station has nothing before or after.
        let skip = if self.show.station { fade(t.text, 0.35) } else { t.text };
        self.small_button(cv, i, prev, Hit::Prev, IconButton::new("ui/skip-previous").color(skip));
        self.small_button(cv, i, next, Hit::Next, IconButton::new("ui/skip-next").color(skip));
        self.play_button(cv, i, c, d, t);
        [((c.0 - d / 2.0, c.1 - d / 2.0, d, d), Hit::Play), (prev, Hit::Prev), (next, Hit::Next)]
    }

    /// 1x1: the cover with play/pause over it.
    fn paint_tiny(&mut self, i: usize, cv: &mut Canvas, card: R) {
        let t = self.ground(i, cv, card, Fade::None, (card.2 - 20.0, 20.0, 18.0));
        let c = (card.0 + card.2 / 2.0, card.1 + card.3 / 2.0);
        self.play_button(cv, i, c, 40.0, &t);
        self.surfs[i].hits.push((card, Hit::Play));
    }

    /// The title and under it the artist, the title's baseline at `y`.
    #[allow(clippy::too_many_arguments)]
    fn titles(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, size: f32, t: &Tones) {
        self.text.draw_fit(cv, &self.show.title, x, y.round(), size, Weight::Medium, t.text, w);
        let sub = (size * 0.72).max(12.5);
        self.text.draw_fit(cv, &self.show.sub, x, (y + sub * 1.5).round(), sub, Weight::Regular, t.muted, w);
    }

    /// 2x2: the cover, and at the bottom the title, the progress and the controls.
    fn paint_square(&mut self, i: usize, cv: &mut Canvas, card: R) {
        let d = 38.0;
        let bottom = card.1 + card.3 - 12.0;
        let line_y = bottom - d - 12.0;
        let title_y = line_y - 27.0;
        let t = self.ground(i, cv, card, Fade::Down { picture: card.3, text: title_y - 16.0 - card.1 }, (card.2 / 2.0, 42.0, 40.0));
        if self.hover(i, Hit::Open) {
            widgets::highlight(cv, card, theme::current().num("widget.radius"), 0.06, 1.0);
        }
        // The card opens the window; the buttons over it come after.
        let mut hits = vec![(card, Hit::Open)];
        self.titles(cv, card.0 + 14.0, title_y, card.2 - 28.0, 15.0, &t);
        self.progress(i, cv, (card.0 + 14.0, line_y, card.2 - 28.0, 3.0), false, &t);
        hits.extend(self.controls(cv, i, (card.0 + card.2 / 2.0, bottom - d / 2.0), d, 14.0, &t));
        self.surfs[i].hits = hits;
    }

    /// A slim progress line in `r`, with the times at its ends when `times` (or the
    /// live mark of a station); remembers the strip to paint again.
    fn progress(&mut self, i: usize, cv: &mut Canvas, r: R, times: bool, t: &Tones) {
        let ps = &self.show.ps;
        if self.show.station || (self.show.active && ps.live) {
            if self.show.active {
                let cy = r.1 + r.3 / 2.0;
                fill_circle(cv, r.0 + 4.0, cy, 4.0, theme::current().color("palette.danger"));
                self.text.draw(cv, i18n::t("plugin.music.status.live"), r.0 + 14.0, (cy + 4.0).round(), 11.5, Weight::Medium, t.text);
            }
            return;
        }
        let known = self.show.active && ps.duration > 0.0;
        let (pos, dur) = if known { (ps.position_now(), ps.duration) } else { (0.0, 0.0) };
        let mut bar = r;
        if times && known {
            let base = (r.1 + r.3 / 2.0 + 4.0).round();
            self.text.draw(cv, &clock(pos), r.0, base, 11.5, Weight::Regular, t.muted);
            self.text.draw_right(cv, &clock(dur), r.0 + r.2, base, 11.5, Weight::Regular, t.muted);
            bar = (r.0 + TIMES_W, r.1, r.2 - 2.0 * TIMES_W, r.3);
        }
        let frac = if known { (pos / dur) as f32 } else { 0.0 };
        wui::line(cv, bar, frac, t.accent, mix(t.ground, t.text, 0.24));
        if known {
            self.surfs[i].progress = Some((r.0 - 2.0, r.1 - 7.0, r.2 + 4.0, r.3 + 14.0));
        }
    }

    /// The favourite star at the top right corner, for a track.
    fn star(&self, cv: &mut Canvas, i: usize, card: R, t: &Tones, hits: &mut Vec<(R, Hit)>) -> f32 {
        if self.show.station || self.show.track_id.is_empty() {
            return 0.0;
        }
        let r = (card.0 + card.2 - 12.0 - 32.0, card.1 + 12.0, 32.0, 32.0);
        let c = if self.show.favorite { t.accent } else { t.muted };
        self.small_button(cv, i, r, Hit::Fav, IconButton::new("ui/star").color(c));
        hits.push((r, Hit::Fav));
        36.0
    }

    /// 4x2: the cover at the left fading into its color, the title beside it, the
    /// controls and the progress at the bottom.
    fn paint_wide(&mut self, i: usize, cv: &mut Canvas, card: R) {
        let x = card.0 + (card.2 * 0.43).round();
        let t = self.ground(i, cv, card, Fade::Right { picture: (card.2 * 0.6).round(), text: x - card.0 - 6.0 }, (card.2 * 0.2, card.3 / 2.0, 64.0));
        if self.hover(i, Hit::Open) {
            widgets::highlight(cv, card, theme::current().num("widget.radius"), 0.05, 1.0);
        }
        let mut hits = vec![(card, Hit::Open)];
        let right = card.0 + card.2 - PAD;
        let star = self.star(cv, i, card, &t, &mut hits);
        // A long title takes a second line rather than losing its end.
        let (size, room) = (20.0, right - x - star);
        let mut lines = Vec::new();
        self.text.wrap(&self.show.title, size, Weight::Medium, room, &mut lines);
        let mut y = card.1 + 34.0;
        if lines.len() > 1 {
            let (a, b) = lines[0];
            self.text.draw_fit(cv, &self.show.title[a..b], x, y.round(), size, Weight::Medium, t.text, room);
            y += 25.0;
            let rest = self.show.title[b..].trim_start();
            self.text.draw_fit(cv, rest, x, y.round(), size, Weight::Medium, t.text, right - x);
        } else {
            self.text.draw_fit(cv, &self.show.title, x, y.round(), size, Weight::Medium, t.text, room);
        }
        self.text.draw_fit(cv, &self.show.sub, x, (y + 22.0).round(), 14.0, Weight::Regular, t.muted, right - x);
        let bottom = card.1 + card.3 - PAD;
        self.progress(i, cv, (x, bottom - 5.0, right - x, 4.0), true, &t);
        let d = 44.0;
        hits.extend(self.controls(cv, i, ((x + right) / 2.0, bottom - 18.0 - d / 2.0), d, 20.0, &t));
        self.surfs[i].hits = hits;
    }

    /// 4x4: the cover on top, the title on its fade, the controls, and the next
    /// tracks (`list`), else a taller cover.
    fn paint_tall(&mut self, i: usize, cv: &mut Canvas, card: R, list: bool) {
        let rows = if list { ((card.3 - 288.0) / wui::ROW_H).floor().clamp(1.0, 3.0) as usize } else { 0 }.min(self.show.upcoming.len());
        let foot = if list { rows as f32 * (wui::ROW_H + 2.0) + 14.0 } else { 0.0 };
        let bottom = card.1 + card.3 - foot - PAD;
        let d = 52.0;
        let line_y = bottom - d - 18.0;
        let title_y = line_y - 36.0;
        // The whole width of the cover where there is room, so it is cut little.
        let picture = if list { title_y - card.1 + 20.0 } else { card.3 };
        let t = self.ground(i, cv, card, Fade::Down { picture, text: title_y - 24.0 - card.1 }, (card.2 / 2.0, (title_y - card.1) * 0.42, 84.0));
        if self.hover(i, Hit::Open) {
            widgets::highlight(cv, card, theme::current().num("widget.radius"), 0.05, 1.0);
        }
        let mut hits = vec![(card, Hit::Open)];
        let (x, right) = (card.0 + 18.0, card.0 + card.2 - 18.0);
        self.titles(cv, x, title_y, right - x, 23.0, &t);
        self.progress(i, cv, (x, line_y, right - x, 4.0), true, &t);
        let mid = card.0 + card.2 / 2.0;
        hits.extend(self.controls(cv, i, (mid, bottom - d / 2.0), d, 26.0, &t));
        if !self.show.station && !self.show.track_id.is_empty() {
            let r = (right - 34.0, bottom - d / 2.0 - 17.0, 34.0, 34.0);
            let c = if self.show.favorite { t.accent } else { t.muted };
            self.small_button(cv, i, r, Hit::Fav, IconButton::new("ui/star").color(c));
            hits.push((r, Hit::Fav));
        }
        let top = card.1 + card.3 - foot;
        for k in 0..rows {
            let r = (x, top + k as f32 * (wui::ROW_H + 2.0), right - x, wui::ROW_H);
            let on = self.hover(i, Hit::Row(k));
            widgets::highlight(cv, (r.0 - 8.0, r.1, r.2 + 16.0, r.3), 10.0, 0.08, if on { 1.0 } else { 0.0 });
            let (title, artist, _) = &self.show.upcoming[k];
            let base = (r.1 + r.3 / 2.0 + 5.0).round();
            icon::draw(cv, "ui/play", x + 7.0, r.1 + r.3 / 2.0, 12.0, if on { t.text } else { t.muted });
            let room = right - x - 26.0;
            // The artist at the right, in at most two fifths of the row.
            let aw = self.text.width(artist, 12.5, Weight::Regular).min(room * 0.4);
            self.text.draw_fit(cv, title, x + 26.0, base, 14.0, Weight::Medium, t.text, room - aw - 12.0);
            self.text.draw_fit(cv, artist, right - aw, base, 12.5, Weight::Regular, t.muted, aw + 1.0);
            hits.push((r, Hit::Row(k)));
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
        self.backs.iter().map(|b| b.fd()).collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        if self.backs.as_mut().is_some_and(|b| b.take()) {
            self.mark_all(cx);
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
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
        let mut w = Widgets { host: Host::default(), db: None, text: Text::new(), surfs: Vec::new(), show: Show::default(), queue_gen: None, backs: Backdrops::new().ok(), next_tick: None };
        w.sync(cx);
        w.load(None);
        w
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tall_card_lists_the_queue_only_after_a_track() {
        let item = |w, h| Item { id: "w".into(), app: APP.into(), widget: "now-playing".into(), x: 0, y: 0, w, h, config: Value::Null };
        let mut show = Show { upcoming: vec![("a".into(), "b".into(), 1)], ..Show::default() };
        assert!(lists(&item(4, 4), &show));
        assert!(!lists(&item(4, 2), &show));
        assert!(!lists(&item(2, 2), &show));
        show.station = true;
        assert!(!lists(&item(4, 4), &show));
        show.station = false;
        show.upcoming.clear();
        assert!(!lists(&item(4, 4), &show));
    }
}
