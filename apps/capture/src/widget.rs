//! `lite-capture --widgets`: the "Recording" desktop widget (LiteAura's
//! `widget.js`).
//!
//! * 2x2 idle: the last video's picture fills the card and fades into its own
//!   color (a tap plays it), with its name, length and date, and the red record
//!   button. Recording: the state, the big time, pause and stop.
//!   The small camera, or the head while recording, opens the window.
//! * 4x2 idle: the picture on the left fading towards the right; there its name,
//!   length, size and date, and record. Recording: a small picture of it on the left
//!   (the app makes one only while asked), the state, the time, pause and stop
//!   on the right.
//!
//! Record sends `record` to the app (started if needed: it records with the
//! window's saved choices); pause and stop go to the running copy. The live
//! state is the app's live file; the time moves on once a second only while
//! recording. Read again on `refresh` (the app sends it) and `reload`.

use std::time::{Duration, Instant};

use lite_capture_core::library::{self, Recording};
use lite_core::widgets::{self as lw, Host, Item};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::backdrop::{self, Backdrops, Fade, Load};
use lite_ui::canvas::{fill_circle, fill_rrect, Canvas};
use lite_ui::icons::IconFn;
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::widget::{self as wui, Tone};
use lite_ui::{i18n, icon, inside, theme, widgets, Text, Weight, R};
use serde_json::Value;

use crate::{clock, dir, frame_path, load_thumb, mcp, size_label, title_of, when, APP};

macro_rules! named {
    ($($f:ident = $n:literal),* $(,)?) => {
        $(fn $f(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) { icon::draw(cv, $n, x, y, s, c); })*
    };
}
named!(ic_video = "ui/video", ic_stop = "ui/stop", ic_pause = "ui/pause", ic_play = "ui/play");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Head,
    Record,
    Pause,
    Stop,
    Last,
}

/// How often the app hears that its pictures are still shown.
/// The record button in the corner of a card, and the camera that opens the window.
const RECORD: f32 = 46.0;
const BADGE: f32 = 32.0;
const WATCH_EVERY: Duration = Duration::from_secs(2);

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
}

struct Widgets {
    host: Host,
    text: Text,
    last: Option<Recording>,
    backs: Option<Backdrops>,
    live: Option<Value>,
    /// The recording as it is now, for the 4x2.
    frame: Option<Pixmap>,
    /// When to ask for another.
    watch: Instant,
    surfs: Vec<Surf>,
    next: Instant,
}

impl Widgets {
    fn load(&mut self) {
        self.last = library::list(&dir()).into_iter().next();
        self.live = mcp::live();
        if self.live.is_none() {
            self.frame = None;
        }
    }

    /// Asks the app for pictures while a 4x2 shows them.
    fn watches(&self) -> bool {
        self.recording() && !self.paused() && self.surfs.iter().any(|s| s.item.w >= 4)
    }

    /// `pm` whole in `t`, centered.
    fn picture(cv: &mut Canvas, pm: &Pixmap, t: R) {
        let r = lite_ui::video::fit(t, pm.width(), pm.height());
        lite_ui::imageview::paint_scaled(cv, pm.as_ref(), r, r, lite_ui::imageview::Quality::Best);
    }

    fn recording(&self) -> bool {
        self.live.is_some()
    }

    /// The names of the destinations of a live stream.
    fn on_air(&self) -> Option<String> {
        let l = self.live.as_ref()?.get("live")?.as_array().filter(|l| !l.is_empty())?;
        Some(l.iter().filter_map(|d| d.get("name")?.as_str()).collect::<Vec<_>>().join(", "))
    }

    fn paused(&self) -> bool {
        self.live.as_ref().and_then(|v| v.get("state")).and_then(Value::as_str) == Some("paused")
    }

    fn card(s: &Surf) -> R {
        lw::card_rect(s.w, s.h)
    }

    /// Where the time stands while recording: the one thing that moves.
    fn time_rect(s: &Surf) -> R {
        let b = wui::body(Self::card(s));
        let y = b.1 + wui::HEAD_H + wui::GAP;
        if s.item.w >= 4 {
            let x = b.0 + b.2 / 2.0 + 6.0;
            (x, y, b.0 + b.2 - x, 72.0)
        } else {
            (b.0, y, b.2, 72.0)
        }
    }

    /// The rectangles of a surface, from its size and the state.
    fn layout(&mut self, i: usize) {
        let rec = self.recording();
        let live = self.on_air().is_some();
        let s = &mut self.surfs[i];
        s.hits.clear();
        if s.w <= 0.0 {
            return;
        }
        let card = Self::card(s);
        let b = wui::body(card);
        let top = b.1 + wui::HEAD_H + wui::GAP;
        let area = (b.0, top, b.2, (b.1 + b.3 - top).max(0.0));
        let a = wui::ACTION;
        let wide = s.item.w >= 4;
        if rec {
            s.hits.push(((b.0, b.1 - 4.0, b.2, wui::HEAD_H + 8.0), Hit::Head));
            // Pause and stop: side by side under the time (2x2), on the right (4x2).
            let (cy, x0) = if wide { (area.1 + area.3 - a / 2.0, area.0 + area.2 / 2.0 + 6.0) } else { (area.1 + area.3 - a / 2.0, area.0 + area.2 / 2.0 - a - 6.0) };
            if live {
                // Its viewers would wait: no pause.
                let x = if wide { x0 } else { area.0 + (area.2 - a) / 2.0 };
                s.hits.push(((x, cy - a / 2.0, a, a), Hit::Stop));
            } else {
                s.hits.push(((x0, cy - a / 2.0, a, a), Hit::Pause));
                s.hits.push(((x0 + a + 12.0, cy - a / 2.0, a, a), Hit::Stop));
            }
        } else {
            if self.last.is_some() {
                s.hits.push((card, Hit::Last));
                s.hits.push(((b.0 - 2.0, b.1, BADGE, BADGE), Hit::Head));
            } else {
                s.hits.push((card, Hit::Head));
            }
            s.hits.push(((b.0 + b.2 - RECORD, b.1 + b.3 - RECORD, RECORD, RECORD), Hit::Record));
        }
    }

    fn layout_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.layout(i);
            cx.mark(self.surfs[i].id);
        }
    }

    fn hit_at(&self, i: usize, x: f32, y: f32) -> Option<Hit> {
        self.surfs[i].hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn rect(&self, i: usize, h: Hit) -> Option<R> {
        self.surfs[i].hits.iter().find(|(_, k)| *k == h).map(|(r, _)| *r)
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
        for (id, item) in &self.host.shown {
            match self.surfs.iter_mut().find(|s| s.id == *id) {
                Some(s) => s.item = item.clone(),
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, hits: Vec::new(), hover: None }),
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
        let wide = self.surfs[i].item.w >= 4;
        if self.live.is_none() {
            return self.paint_idle(i, cv, wide);
        }
        let (w, h) = (self.surfs[i].w, self.surfs[i].h);
        let card = lw::paint_card(cv, w, h);
        let hover = self.surfs[i].hover;
        let b = wui::body(card);
        let label = String::from(i18n::t("plugin.capture.widget.rec.name"));
        wui::head(cv, &mut self.text, b, Some(ic_video as IconFn), &label, "", hover == Some(Hit::Head));
        let top = b.1 + wui::HEAD_H + wui::GAP;
        let area = (b.0, top, b.2, (b.1 + b.3 - top).max(0.0));
        let button = |me: &Self, cv: &mut Canvas, h: Hit, icon: IconFn, tone: Tone| {
            if let Some(r) = me.rect(i, h) {
                wui::action(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, icon, tone, hover == Some(h));
            }
        };
        if let Some(v) = &self.live {
            let paused = self.paused();
            let on_air = self.on_air().map(|names| i18n::tf("plugin.capture.widget.liveOn", &[("names", &names)]));
            let state = match &on_air {
                Some(s) => s.as_str(),
                None if paused => i18n::t("plugin.capture.widget.paused"),
                None => i18n::t("plugin.capture.widget.recording"),
            };
            let time = clock(mcp::elapsed_s(v));
            if wide {
                let half = (area.2 / 2.0 - 6.0).round();
                let t = (area.0, area.1, half, area.3);
                fill_rrect(cv, t.0, t.1, t.2, t.3, 10.0, th.color("control.button_secondary"));
                match &self.frame {
                    Some(pm) => Self::picture(cv, pm, t),
                    None => {
                        icon::draw(cv, "ui/video", t.0 + t.2 / 2.0, t.1 + t.3 / 2.0, 22.0, muted);
                    }
                }
            }
            let r = Self::time_rect(&self.surfs[i]);
            fill_circle(cv, r.0 + 4.0, r.1 + 9.0, 4.0, if paused { muted } else { danger });
            self.text.draw_fit(cv, state, r.0 + 14.0, r.1 + 14.0, 13.0, Weight::Medium, if paused { muted } else { fg }, r.2 - 14.0);
            self.text.draw_fit(cv, &time, r.0, r.1 + 56.0, 40.0, Weight::Medium, fg, r.2);
            button(self, cv, Hit::Pause, if paused { ic_play } else { ic_pause }, Tone::Neutral);
            button(self, cv, Hit::Stop, ic_stop, Tone::Danger);
        }
    }

    /// No recording under way: the last video, else what the widget is for.
    fn paint_idle(&mut self, i: usize, cv: &mut Canvas, wide: bool) {
        let s = &self.surfs[i];
        let hover = s.hover;
        let card = Self::card(s);
        let b = wui::body(card);
        let foot = b.1 + b.3 - RECORD;
        if let (Some(r), Some(backs)) = (&self.last, &mut self.backs) {
            let radius = lw::paint_shell(cv, card);
            let x = if wide { card.0 + (card.2 * 0.48).round() } else { b.0 };
            let title_y = foot - 14.0;
            let fade_to = if wide { Fade::Right { picture: (card.2 * 0.62).round(), text: x - card.0 - 6.0 } } else { Fade::Down { picture: card.3, text: title_y - 18.0 - card.1 } };
            let path = r.path.clone();
            let key = format!("{} {}", r.id, r.modified);
            let load = move || Box::new(move |w, h| load_thumb(&path).and_then(|pm| backdrop::cover(&pm, w, h))) as Load;
            let (t, _) = backs.paint(cv, s.id as u64, card, radius, fade_to, Some((key.as_str(), load)), wui::tint());
            if hover == Some(Hit::Last) {
                widgets::highlight(cv, card, theme::current().num("widget.radius"), 0.06, 1.0);
            }
            wui::badge(cv, b.0 - 2.0 + BADGE / 2.0, b.1 + BADGE / 2.0, BADGE, "ui/video", &t, hover == Some(Hit::Head));
            // Play, in the middle of what is seen of the picture.
            let at = if wide { (card.0 + card.2 * 0.24, card.1 + card.3 / 2.0) } else { (card.0 + card.2 / 2.0, card.1 + (title_y - 18.0 - card.1) / 2.0) };
            wui::round(cv, at.0, at.1, 40.0, ic_play, t.text, t.ground, hover == Some(Hit::Last));
            let mut sub: Vec<String> = library::duration_s(r).map(clock).into_iter().collect();
            let date = when(r.modified);
            if wide {
                let w = b.0 + b.2 - x;
                let n = wui::lines(cv, &mut self.text, &title_of(r), x, b.1 + 16.0, w, 18.0, 22.0, Weight::Medium, t.text, 3);
                sub.push(size_label(r.bytes));
                let y = b.1 + 14.0 + n as f32 * 22.0;
                self.text.draw_fit(cv, &sub.join(" \u{00b7} "), x, (y + 6.0).round(), 12.5, Weight::Regular, t.muted, w);
                self.text.draw_fit(cv, &date, x, (y + 24.0).round(), 12.5, Weight::Regular, t.muted, w - if y + 24.0 > foot { RECORD + 8.0 } else { 0.0 });
            } else {
                let w = b.2 - RECORD - 10.0;
                self.text.draw_fit(cv, &title_of(r), x, title_y, 14.0, Weight::Medium, t.text, b.2);
                if let Some(d) = sub.first() {
                    self.text.draw_fit(cv, d, x, (foot + 20.0).round(), 20.0, Weight::Medium, t.text, w);
                }
                self.text.draw_fit(cv, date.split(' ').next().unwrap_or(""), x, (foot + 38.0).round(), 12.0, Weight::Regular, t.muted, w);
            }
        } else {
            lw::paint_card(cv, s.w, s.h);
            let mut e = wui::empty_layout(&self.text, b, None);
            e.text.2 -= RECORD + 10.0;
            wui::empty(cv, &mut self.text, &e, ic_video, i18n::t("plugin.capture.widget.empty"), None, false);
        }
        if let Some(r) = self.rect(i, Hit::Record) {
            wui::disc(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, r.2, "ui/record", Tone::Danger, hover == Some(Hit::Record));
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
                if self.surfs[i].hover != h {
                    self.surfs[i].hover = h;
                    cx.mark(id);
                }
            }
            Pointer::Leave => {
                self.surfs[i].hover = None;
                cx.mark(id);
            }
            Pointer::Release { button: BTN_LEFT, x, y } => match self.hit_at(i, x, y) {
                // Launching it while it records would stop it.
                Some(Hit::Head) => lw::open_app(APP, self.recording().then_some("open")),
                Some(Hit::Record) => lw::open_app(APP, Some("record")),
                Some(Hit::Pause) => {
                    lite_core::bus::send(APP, "pause");
                }
                Some(Hit::Stop) => {
                    lite_core::bus::send(APP, "stop");
                }
                Some(Hit::Last) => {
                    if let Some(r) = &self.last {
                        lw::open_app(APP, Some(&format!("play {}", r.id)));
                    }
                }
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
                self.next = Instant::now() + Duration::from_secs(1);
                self.layout_all(cx);
            }
            "frame" => {
                self.frame = frame_path().and_then(|p| std::fs::read(p).ok()).and_then(|b| image::load_from_memory(&b).ok()).and_then(|i| {
                    let i = i.to_rgba8();
                    let size = lite_ui::tiny_skia::IntSize::from_wh(i.width(), i.height())?;
                    Pixmap::from_vec(i.into_raw(), size)
                });
                for s in self.surfs.iter().filter(|s| s.item.w >= 4) {
                    cx.mark(s.id);
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        if self.watches() && Instant::now() >= self.watch {
            self.watch = Instant::now() + WATCH_EVERY;
            lite_core::bus::send(APP, "watch");
        }
        if self.recording() && !self.paused() && Instant::now() >= self.next {
            self.next = Instant::now() + Duration::from_secs(1);
            for s in &self.surfs {
                cx.mark_area(s.id, Self::time_rect(s));
            }
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        // Only while recording: the time moves on.
        (self.recording() && !self.paused()).then(|| self.next.saturating_duration_since(Instant::now()) + Duration::from_millis(5))
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        self.backs.iter().map(Backdrops::fd).collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        if self.backs.as_mut().is_some_and(Backdrops::take) {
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
    wui::character(wui::Hue::Red);
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), text: Text::new(), last: None, backs: Backdrops::new().ok(), live: None, frame: None, watch: Instant::now(), surfs: Vec::new(), next: Instant::now() };
        w.load();
        w.sync(cx);
        w
    });
}
