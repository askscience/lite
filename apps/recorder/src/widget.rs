//! `lite-recorder --widgets`: the "Record" desktop widget (LiteAura's
//! `widget.js`).
//!
//! * 1x1: the big red record button; while recording it is the stop button;
//! * 2x2 and 4x2: the last memo, its title and date over its waveform, how long it
//!   is and the button in the corner; while recording the time takes their place.
//!
//! The microphone belongs to the window: the button sends it `record` or
//! `stop` (starting it when closed). The live state is the small file the
//! window writes (`$XDG_RUNTIME_DIR/lite/recorder.live`); the time moves on
//! once a second only while recording. The last memo opens in the window.
//! Read again on `refresh` (the window and the MCP tools send it) and
//! `reload` (the layout changed).

use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_core::widgets::{self as lw, Host, Item};
use lite_recorder_core::store::{self, ListQuery, Recording};
use lite_recorder_core::transcript;
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::Canvas;
use lite_ui::tiny_skia::Color;
use lite_ui::widget as wui;
use lite_ui::{i18n, icon, inside, theme, waveform, Text, Weight, R};

use crate::{live_path, now_ms, open_db, parse_peaks, when, APP, USER};

/// The button in the corner of a card, and the inset of what lies on it.
const BUTTON: f32 = 48.0;

fn ic_mic(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) {
    icon::draw(cv, "ui/mic", x, y, s, c);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Head,
    Button,
    Last,
}

/// The window's recording, from its live file.
#[derive(Clone, Debug, PartialEq)]
struct LiveState {
    paused: bool,
    elapsed: f64,
    at_ms: i64,
    title: String,
}

fn read_live() -> Option<LiveState> {
    let s = std::fs::read_to_string(live_path()?).ok()?;
    let mut it = s.trim().splitn(4, ' ');
    let state = it.next()?;
    let elapsed = it.next()?.parse().ok()?;
    let at_ms = it.next()?.parse().ok()?;
    let title = it.next().unwrap_or("").to_string();
    Some(LiveState { paused: state == "paused", elapsed, at_ms, title })
}

impl LiveState {
    fn seconds(&self) -> f64 {
        if self.paused {
            self.elapsed
        } else {
            self.elapsed + (now_ms() - self.at_ms).max(0) as f64 / 1000.0
        }
    }
}

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    button: (f32, f32, f32),
    /// Where the waveform goes, and the heights of its bars.
    wave: Option<R>,
    bars: Vec<f32>,
    empty: Option<wui::EmptyBox>,
    /// What changes every second while recording.
    time: Option<R>,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
}

struct Widgets {
    host: Host,
    text: Text,
    db: Option<Db>,
    last: Option<Recording>,
    live: Option<LiveState>,
    surfs: Vec<Surf>,
    next: Instant,
}

impl Widgets {
    fn load(&mut self) {
        if self.db.is_none() {
            self.db = open_db();
        }
        self.last = self.db.as_ref().and_then(|db| store::list(db, USER, &ListQuery { limit: Some(6), ..Default::default() }).ok()).and_then(|v| v.into_iter().map(|h| h.rec).find(|r| r.state == "ready"));
        self.live = read_live();
    }

    fn layout_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.layout(i);
            cx.mark(self.surfs[i].id);
        }
    }

    fn layout(&mut self, i: usize) {
        let live = self.live.is_some();
        let s = &mut self.surfs[i];
        s.hits.clear();
        s.bars.clear();
        (s.wave, s.empty, s.time) = (None, None, None);
        if s.w <= 0.0 {
            return;
        }
        let card = lw::card_rect(s.w, s.h);
        if s.item.w <= 1 || s.item.h <= 1 {
            s.button = (card.0 + card.2 / 2.0, card.1 + card.3 / 2.0, wui::ACTION + 8.0);
        } else {
            let b = wui::body(card);
            s.button = (b.0 + b.2 - BUTTON / 2.0, b.1 + b.3 - BUTTON / 2.0, BUTTON);
            s.hits.push((card, Hit::Head));
            let foot = b.1 + b.3 - BUTTON;
            if live {
                s.time = Some((b.0, foot - 62.0, b.2, 58.0));
            } else if let Some(rec) = &self.last {
                s.hits.push(((b.0, b.1, b.2, b.3 - BUTTON), Hit::Last));
                let top = b.1 + if s.item.w >= 4 { 54.0 } else { 46.0 };
                let r = (b.0, top, b.2, (foot - 8.0 - top).max(8.0));
                let (min, max) = parse_peaks(&rec.peaks);
                if !max.is_empty() {
                    waveform::columns(&min, &max, 0..max.len(), waveform::columns_for(r.2), &mut s.bars);
                }
                s.wave = Some(r);
            } else {
                let mut e = wui::empty_layout(&self.text, b, None);
                e.text.2 -= BUTTON + 10.0;
                s.empty = Some(e);
            }
        }
        let (bx, by, bd) = s.button;
        s.hits.push(((bx - bd / 2.0, by - bd / 2.0, bd, bd), Hit::Button));
    }

    fn hit_at(&self, i: usize, x: f32, y: f32) -> Option<Hit> {
        self.surfs[i].hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn set_hover(&mut self, cx: &mut Cx<Self>, i: usize, h: Option<Hit>) {
        let s = &mut self.surfs[i];
        if s.hover != h {
            s.hover = h;
            cx.mark(s.id);
        }
    }

    fn sync(&mut self, cx: &mut Cx<Self>) {
        let fresh = self.host.sync(cx, APP);
        if self.host.shown.is_empty() {
            cx.quit();
            return;
        }
        self.surfs.retain(|s| self.host.item(s.id).is_some());
        for (id, item) in &self.host.shown {
            match self.surfs.iter_mut().find(|s| s.id == *id) {
                Some(s) => s.item = item.clone(),
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, button: (0.0, 0.0, 0.0), wave: None, bars: Vec::new(), empty: None, time: None, hits: Vec::new(), hover: None }),
            }
        }
        for id in fresh {
            if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
                self.layout(i);
                cx.mark(id);
            }
        }
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        let th = theme::current();
        let (fg, muted, danger) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.danger"));
        cv.fill(Color::TRANSPARENT);
        let (w, h) = (self.surfs[i].w, self.surfs[i].h);
        let card = lw::paint_card(cv, w, h);
        let s = &self.surfs[i];
        let hover = s.hover;
        let (bx, by, bd) = s.button;
        let glyph = if self.live.is_some() { "ui/stop" } else { "ui/record" };
        wui::disc(cv, bx, by, bd, glyph, wui::Tone::Danger, hover == Some(Hit::Button));
        if s.item.w <= 1 || s.item.h <= 1 {
            return;
        }
        let b = wui::body(card);
        let wide = s.item.w >= 4;
        // The line beside the button.
        let (foot, room) = ((by + 5.0).round(), b.2 - bd - 10.0);
        if let Some(e) = &s.empty {
            wui::empty(cv, &mut self.text, e, ic_mic, i18n::t("plugin.recorder.widget.empty"), None, false);
        } else if let Some(l) = &self.live {
            let state = if l.paused { i18n::t("plugin.recorder.widget.paused") } else { i18n::t("plugin.recorder.state.recording") };
            lite_ui::canvas::fill_circle(cv, b.0 + 5.0, b.1 + 9.0, 5.0, if l.paused { muted } else { danger });
            self.text.draw_fit(cv, state, b.0 + 18.0, b.1 + 14.0, 14.0, Weight::Medium, fg, b.2 - 18.0);
            if let Some(t) = s.time {
                self.text.draw_fit(cv, &transcript::clock(l.seconds()), t.0, (t.1 + 44.0).round(), if wide { 52.0 } else { 40.0 }, Weight::Medium, fg, t.2);
            }
            self.text.draw_fit(cv, &l.title, b.0, foot, 12.5, Weight::Regular, muted, room);
        } else if let Some(rec) = &self.last {
            let on = hover == Some(Hit::Last);
            let size = if wide { 19.0 } else { 15.5 };
            let title = if rec.title.is_empty() { i18n::t("plugin.recorder.widget.untitled") } else { &rec.title };
            self.text.draw_fit(cv, title, b.0, (b.1 + size * 0.85).round(), size, Weight::Medium, if on { wui::tint() } else { fg }, b.2);
            self.text.draw_fit(cv, &when(&rec.created_at), b.0, (b.1 + size * 0.85 + 19.0).round(), 12.5, Weight::Regular, muted, b.2);
            if let Some(r) = s.wave {
                let tint = wui::tint();
                waveform::paint_columns(cv, r, &s.bars, None, None, tint, tint);
            }
            self.text.draw_fit(cv, &transcript::clock(rec.duration), b.0, (by + 9.0).round(), 26.0, Weight::Medium, fg, room);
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
        if (s.w, s.h) != (w as f32, h as f32) {
            s.w = w as f32;
            s.h = h as f32;
            self.layout(i);
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.hit_at(i, x, y);
                self.set_hover(cx, i, h);
            }
            Pointer::Leave => self.set_hover(cx, i, None),
            Pointer::Release { button: BTN_LEFT, x, y } => match self.hit_at(i, x, y) {
                Some(Hit::Head) => lw::open_app(APP, None),
                Some(Hit::Button) => lw::open_app(APP, Some(if self.live.is_some() { "stop" } else { "record" })),
                Some(Hit::Last) => match (&self.live, &self.last) {
                    (None, Some(r)) => lw::open_app(APP, Some(&format!("open {}", r.id))),
                    _ => lw::open_app(APP, None),
                },
                None => {}
            },
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "reload" => {
                self.load();
                self.sync(cx);
                self.layout_all(cx);
            }
            "refresh" => {
                self.load();
                self.layout_all(cx);
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        if self.live.as_ref().is_some_and(|l| !l.paused) && Instant::now() >= self.next {
            self.next = Instant::now() + Duration::from_secs(1);
            for s in &self.surfs {
                if let Some(r) = s.time {
                    cx.mark_area(s.id, r);
                }
            }
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        // Only while recording: the time moves on.
        self.live.as_ref().filter(|l| !l.paused).map(|_| self.next.saturating_duration_since(Instant::now()) + Duration::from_millis(5))
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.layout_all(cx);
    }
}

pub fn run() {
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    wui::character(wui::Hue::Pink);
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), text: Text::new(), db: None, last: None, live: None, surfs: Vec::new(), next: Instant::now() };
        w.load();
        w.sync(cx);
        w
    });
}
