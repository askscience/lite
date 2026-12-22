//! `lite-recorder --widgets`: the "Record" desktop widget (LiteAura's
//! `widget.js`).
//!
//! * 1x1: the big red record button; while recording it is the stop button;
//! * 2x2: the button; under it the time while recording, else the last memo;
//! * 4x2: the button on the left; on the right the state and the time while
//!   recording, else "Last recording", its title, date and length.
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
use lite_ui::canvas::{fill_circle, Canvas};
use lite_ui::icons::IconFn;
use lite_ui::tiny_skia::Color;
use lite_ui::widget as wui;
use lite_ui::{i18n, icon, inside, theme, Text, Weight, R};

use crate::{live_path, now_ms, open_db, when, APP, USER};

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
    head: Option<R>,
    info: Option<R>,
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
        let s = &mut self.surfs[i];
        s.hits.clear();
        (s.head, s.info) = (None, None);
        if s.w <= 0.0 {
            return;
        }
        let f = lw::FRAME as f32;
        let card = (f, f, s.w - 2.0 * f, s.h - 2.0 * f);
        let d = wui::ACTION + 8.0;
        if s.item.w <= 1 || s.item.h <= 1 {
            s.button = (card.0 + card.2 / 2.0, card.1 + card.3 / 2.0, d);
        } else {
            let b = wui::body(card);
            let head = (b.0, b.1 - 4.0, b.2, wui::HEAD_H + 8.0);
            s.head = Some(head);
            s.hits.push((head, Hit::Head));
            let top = b.1 + wui::HEAD_H + wui::GAP;
            let area = (b.0, top, b.2, (b.1 + b.3 - top).max(0.0));
            if s.item.w >= 4 {
                s.button = (area.0 + d / 2.0 + 4.0, area.1 + area.3 / 2.0, d);
                let x = area.0 + d + 20.0;
                s.info = Some((x, area.1, (area.0 + area.2 - x).max(0.0), area.3));
            } else {
                s.button = (area.0 + area.2 / 2.0, area.1 + d / 2.0 + 4.0, d);
                let y = area.1 + d + 14.0;
                s.info = Some((area.0, y, area.2, (area.1 + area.3 - y).max(0.0)));
            }
            if let Some(info) = s.info {
                s.hits.push((info, Hit::Last));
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
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, button: (0.0, 0.0, 0.0), head: None, info: None, hits: Vec::new(), hover: None }),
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
        if s.head.is_some() {
            let label = wui::upper(i18n::t("plugin.recorder.widget.record.name"));
            wui::head(cv, &mut self.text, wui::body(card), Some(ic_mic as IconFn), &label, "", hover == Some(Hit::Head));
        }
        let (bx, by, bd) = s.button;
        let k = if hover == Some(Hit::Button) { 1.05 } else { 1.0 };
        fill_circle(cv, bx, by, bd / 2.0 * k, danger);
        let glyph = if self.live.is_some() { "ui/stop" } else { "ui/record" };
        icon::draw(cv, glyph, bx, by, (bd * 0.4).round(), th.color("palette.on_accent"));
        let Some(r) = s.info else { return };
        let wide = s.item.w >= 4;
        let center = |text: &mut Text, cv: &mut Canvas, t: &str, y: f32, size: f32, weight: Weight, c: Color| {
            if wide {
                text.draw_fit(cv, t, r.0, y, size, weight, c, r.2);
            } else {
                let tw = text.width(t, size, weight).min(r.2);
                text.draw_fit(cv, t, (r.0 + (r.2 - tw) / 2.0).round(), y, size, weight, c, r.2);
            }
        };
        let top = if wide { r.1 + (r.3 / 2.0 - 30.0).max(0.0) } else { r.1 };
        match &self.live {
            Some(l) => {
                let state = if l.paused { i18n::t("plugin.recorder.widget.paused") } else { i18n::t("plugin.recorder.state.recording") };
                center(&mut self.text, cv, state, top + 13.0, 12.0, Weight::Medium, danger);
                center(&mut self.text, cv, &transcript::clock(l.seconds()), top + 38.0, 22.0, Weight::Medium, fg);
                if wide {
                    center(&mut self.text, cv, &l.title, top + 58.0, 12.0, Weight::Regular, muted);
                }
            }
            None => match &self.last {
                Some(rec) => {
                    let on = hover == Some(Hit::Last);
                    if wide {
                        center(&mut self.text, cv, i18n::t("plugin.recorder.widget.last"), top + 13.0, 11.5, Weight::Medium, muted);
                    }
                    let ty = if wide { top + 34.0 } else { top + 14.0 };
                    center(&mut self.text, cv, &rec.title, ty, 13.5, Weight::Medium, if on { th.color("palette.accent") } else { fg });
                    let sub = format!("{} \u{00b7} {}", when(&rec.created_at), transcript::clock(rec.duration));
                    center(&mut self.text, cv, &sub, ty + 18.0, 11.5, Weight::Regular, muted);
                }
                None => center(&mut self.text, cv, i18n::t("plugin.recorder.widget.empty"), top + 14.0, 12.0, Weight::Regular, muted),
            },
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
                cx.mark(s.id);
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
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), text: Text::new(), db: None, last: None, live: None, surfs: Vec::new(), next: Instant::now() };
        w.load();
        w.sync(cx);
        w
    });
}
