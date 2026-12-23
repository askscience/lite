//! `lite-capture --widgets`: the "Recording" desktop widget (LiteAura's
//! `widget.js`).
//!
//! * 2x2 idle: the last video's thumbnail (a tap plays it) with its length,
//!   and the red record button. Recording: the state, the big time, pause
//!   and stop.
//!   A press on the head opens the window, also then.
//! * 4x2 idle: the thumbnail on the left; on the right its name, length,
//!   size and date, and record. Recording: a small picture of it on the left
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
use lite_ui::canvas::{fill_rrect, Canvas};
use lite_ui::color::fade;
use lite_ui::icons::IconFn;
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::widget::{self as wui, Tone};
use lite_ui::{i18n, icon, inside, theme, Text, Weight, R};
use serde_json::Value;

use crate::{clock, dir, frame_path, load_thumb, mcp, size_label, title_of, when, APP};

macro_rules! named {
    ($($f:ident = $n:literal),* $(,)?) => {
        $(fn $f(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) { icon::draw(cv, $n, x, y, s, c); })*
    };
}
named!(ic_video = "ui/video", ic_record = "ui/record", ic_stop = "ui/stop", ic_pause = "ui/pause", ic_play = "ui/play");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Head,
    Record,
    Pause,
    Stop,
    Last,
}

/// How often the app hears that its pictures are still shown.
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
    thumb: Option<Pixmap>,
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
        self.thumb = self.last.as_ref().and_then(|r| load_thumb(&r.path));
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
        let f = lw::FRAME as f32;
        (f, f, s.w - 2.0 * f, s.h - 2.0 * f)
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
        let b = wui::body(Self::card(s));
        s.hits.push(((b.0, b.1 - 4.0, b.2, wui::HEAD_H + 8.0), Hit::Head));
        let top = b.1 + wui::HEAD_H + wui::GAP;
        let area = (b.0, top, b.2, (b.1 + b.3 - top).max(0.0));
        let a = wui::ACTION;
        let wide = s.item.w >= 4;
        if rec {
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
            let (cx, cy) = if wide { (area.0 + area.2 - a / 2.0, area.1 + area.3 - a / 2.0) } else { (area.0 + area.2 / 2.0, area.1 + area.3 - a / 2.0) };
            s.hits.push(((cx - a / 2.0, cy - a / 2.0, a, a), Hit::Record));
            let thumb = if wide { (area.0, area.1, (area.2 / 2.0 - 6.0).round(), area.3) } else { (area.0, area.1, area.2, (area.3 - a - wui::GAP).max(0.0)) };
            if self.last.is_some() {
                s.hits.push((thumb, Hit::Last));
            }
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
        let (w, h) = (self.surfs[i].w, self.surfs[i].h);
        let card = lw::paint_card(cv, w, h);
        let hover = self.surfs[i].hover;
        let wide = self.surfs[i].item.w >= 4;
        let b = wui::body(card);
        let label = String::from(i18n::t("plugin.capture.widget.rec.name"));
        // The 2x2 has no room for the date elsewhere.
        let date = self.last.as_ref().filter(|_| !wide && self.live.is_none()).map(|r| when(r.modified)).unwrap_or_default();
        let date = date.split(' ').next().unwrap_or("");
        wui::head(cv, &mut self.text, b, Some(ic_video as IconFn), &label, date, hover == Some(Hit::Head));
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
                let x = t.0 + half + 12.0;
                self.text.draw_fit(cv, state, x, area.1 + 14.0, 12.0, Weight::Medium, if paused { muted } else { danger }, half);
                self.text.draw_fit(cv, &time, x, area.1 + 44.0, 26.0, Weight::Medium, fg, half);
            } else {
                let cxm = area.0 + area.2 / 2.0;
                let sw = self.text.width(state, 12.0, Weight::Medium).min(area.2);
                self.text.draw_fit(cv, state, (cxm - sw / 2.0).round(), area.1 + 14.0, 12.0, Weight::Medium, if paused { muted } else { danger }, area.2 + 1.0);
                self.text.draw_center(cv, &time, cxm, area.1 + 44.0, 26.0, Weight::Medium, fg);
            }
            button(self, cv, Hit::Pause, if paused { ic_play } else { ic_pause }, Tone::Neutral);
            button(self, cv, Hit::Stop, ic_stop, Tone::Danger);
            return;
        }
        button(self, cv, Hit::Record, ic_record, Tone::Danger);
        let Some(r) = self.last.clone() else {
            let msg = i18n::t("plugin.capture.widget.empty");
            if wide {
                self.text.draw_fit(cv, msg, area.0, area.1 + 18.0, 12.5, Weight::Regular, muted, area.2 - wui::ACTION - 12.0);
            } else {
                self.text.draw_center(cv, msg, area.0 + area.2 / 2.0, area.1 + 18.0, 12.5, Weight::Regular, muted);
            }
            return;
        };
        if let Some(t) = self.rect(i, Hit::Last) {
            fill_rrect(cv, t.0, t.1, t.2, t.3, 10.0, th.color("control.button_secondary"));
            match &self.thumb {
                Some(pm) => Self::picture(cv, pm, t),
                None => {
                    icon::draw(cv, "ui/video", t.0 + t.2 / 2.0, t.1 + t.3 / 2.0, 22.0, muted);
                }
            }
            if hover == Some(Hit::Last) {
                fill_rrect(cv, t.0, t.1, t.2, t.3, 10.0, fade(Color::BLACK, 0.18));
                icon::draw(cv, "ui/play", t.0 + t.2 / 2.0, t.1 + t.3 / 2.0, 24.0, Color::WHITE);
            }
            if let (Some(d), false) = (library::duration_s(&r), wide) {
                let s = clock(d);
                let lw = self.text.width(&s, 11.0, Weight::Medium) + 10.0;
                fill_rrect(cv, t.0 + t.2 - lw - 6.0, t.1 + t.3 - 24.0, lw, 18.0, 6.0, fade(Color::BLACK, 0.6));
                self.text.draw(cv, &s, t.0 + t.2 - lw - 1.0, t.1 + t.3 - 11.0, 11.0, Weight::Medium, Color::WHITE);
            }
            if wide {
                let x = t.0 + t.2 + 12.0;
                let mw = area.0 + area.2 - x;
                self.text.draw_fit(cv, &title_of(&r), x, area.1 + 16.0, 13.5, Weight::Medium, fg, mw);
                let mut sub = Vec::new();
                if let Some(d) = library::duration_s(&r) {
                    sub.push(clock(d));
                }
                sub.push(size_label(r.bytes));
                self.text.draw_fit(cv, &sub.join(" \u{00b7} "), x, area.1 + 34.0, 11.5, Weight::Regular, muted, mw);
                self.text.draw_fit(cv, &when(r.modified), x, area.1 + 51.0, 11.5, Weight::Regular, muted, mw - wui::ACTION - 8.0);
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
                cx.mark(s.id);
            }
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        // Only while recording: the time moves on.
        (self.recording() && !self.paused()).then(|| self.next.saturating_duration_since(Instant::now()) + Duration::from_millis(5))
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.layout_all(cx);
    }
}

pub fn run() {
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), text: Text::new(), last: None, thumb: None, live: None, frame: None, watch: Instant::now(), surfs: Vec::new(), next: Instant::now() };
        w.load();
        w.sync(cx);
        w
    });
}
