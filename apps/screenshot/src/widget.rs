//! `lite-screenshot --widgets`: the "Screenshot" desktop widget (LiteAura's
//! `widget.js`).
//!
//! * 1x1: one capture button (the whole screen; `config.mode` may pick
//!   `region` or `window`);
//! * 2x2: the last shot fills the card and fades into its own color, with three
//!   round capture buttons on it (whole screen, region, window);
//! * 4x2: the shot on the left fading towards the right; there what was captured,
//!   when and how big, and the three buttons.
//!
//! A button runs the same quick shot as the Print keys (`lite-screenshot
//! full`: saved, copied, announced); the thumbnail opens the shot in the
//! window's editor. Read again on `refresh` (the window and the MCP tools
//! send it) and `reload` (the layout changed); no timer while nothing moves,
//! the time label only shows the date and clock time.

use std::os::fd::BorrowedFd;
use std::path::PathBuf;

use lite_compat::Db;
use lite_core::widgets::{self as lw, Host, Item};
use lite_screenshot_core::grab;
use lite_screenshot_core::store::{self, Shot};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::backdrop::{self, Backdrops, Fade, Load};
use lite_ui::canvas::Canvas;
use lite_ui::color::{fade, mix};
use lite_ui::icons::IconFn;
use lite_ui::tiny_skia::Color;
use lite_ui::widget as wui;
use lite_ui::{i18n, icon, inside, theme, widgets, Text, Weight, R};

use crate::{describe, load_thumb, open_db, when, APP, USER};

const MODES: [&str; 3] = ["full", "region", "window"];
const BTN: f32 = 40.0;

fn ic_full(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) {
    icon::draw(cv, "ui/monitor", x, y, s, c);
}
fn ic_region(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) {
    icon::draw(cv, "ui/marquee-rect", x, y, s, c);
}
fn ic_window(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) {
    icon::draw(cv, "ui/window", x, y, s, c);
}
fn ic_crop(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) {
    icon::draw(cv, "ui/crop", x, y, s, c);
}

const MODE_ICON: [IconFn; 3] = [ic_full, ic_region, ic_window];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Head,
    Capture(usize),
    Thumb,
}

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    head: Option<R>,
    info: Option<R>,
    empty: Option<wui::EmptyBox>,
    buttons: Vec<(usize, f32, f32, f32)>,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
}

struct Widgets {
    host: Host,
    home: PathBuf,
    text: Text,
    db: Option<Db>,
    last: Option<Shot>,
    backs: Option<Backdrops>,
    can_grab: bool,
    surfs: Vec<Surf>,
}

fn small_mode(item: &Item) -> usize {
    item.config.get("mode").and_then(|m| m.as_str()).and_then(|m| MODES.iter().position(|x| *x == m)).unwrap_or(0)
}

impl Widgets {
    fn load(&mut self) {
        if self.db.is_none() {
            self.db = open_db();
        }
        self.last = self.db.as_ref().and_then(|db| store::list(db, USER, 1).ok()).and_then(|mut v| v.pop());
        self.can_grab = grab::available();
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
        s.buttons.clear();
        (s.head, s.info, s.empty) = (None, None, None);
        if s.w <= 0.0 {
            return;
        }
        let card = lw::card_rect(s.w, s.h);
        if s.item.w <= 1 || s.item.h <= 1 {
            // One big button in the middle of the card.
            let (cx, cy) = (card.0 + card.2 / 2.0, card.1 + card.3 / 2.0);
            let m = small_mode(&s.item);
            s.buttons.push((m, cx, cy, wui::ACTION));
            s.hits.push(((cx - wui::ACTION / 2.0, cy - wui::ACTION / 2.0, wui::ACTION, wui::ACTION), Hit::Capture(m)));
            return;
        }
        let b = wui::body(card);
        let wide = s.item.w >= 4;
        let cy = b.1 + b.3 - BTN / 2.0;
        let gap = 12.0;
        let total = 3.0 * BTN + 2.0 * gap;
        // At the right end of a wide card, in the middle of a small one.
        let x0 = if wide { b.0 + b.2 - total } else { b.0 + (b.2 - total) / 2.0 } + BTN / 2.0;
        for k in 0..3 {
            s.buttons.push((k, x0 + k as f32 * (BTN + gap), cy, BTN));
        }
        if self.last.is_some() {
            s.hits.push((card, Hit::Thumb));
            let head = (b.0 - 2.0, b.1, 32.0, 32.0);
            s.head = Some(head);
            s.hits.push((head, Hit::Head));
            if wide {
                let x = card.0 + (card.2 * 0.5).round();
                s.info = Some((x, b.1, b.0 + b.2 - x, b.3 - BTN - 8.0));
            }
        } else {
            s.hits.push((card, Hit::Head));
            s.empty = Some(wui::empty_layout(&self.text, (b.0, b.1, b.2, b.3 - BTN - 10.0), None));
        }
        for &(k, x, y, d) in &s.buttons {
            s.hits.push(((x - d / 2.0, y - d / 2.0, d, d), Hit::Capture(k)));
        }
    }

    fn hit_at(&self, i: usize, x: f32, y: f32) -> Option<Hit> {
        self.surfs[i].hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn set_hover(&mut self, cx: &mut Cx<Self>, i: usize, h: Option<Hit>) {
        let s = &mut self.surfs[i];
        if s.hover == h {
            return;
        }
        for old in [s.hover, h].into_iter().flatten() {
            if let Some((r, _)) = s.hits.iter().find(|(_, x)| *x == old) {
                cx.mark_area(s.id, (r.0 - 6.0, r.1 - 6.0, r.2 + 12.0, r.3 + 12.0));
            }
        }
        s.hover = h;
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
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, head: None, info: None, empty: None, buttons: Vec::new(), hits: Vec::new(), hover: None }),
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
        cv.fill(Color::TRANSPARENT);
        let s = &self.surfs[i];
        let hover = s.hover;
        let off = !self.can_grab;
        let card = lw::card_rect(s.w, s.h);
        let mut t = wui::tones();
        let mut first = (t.accent, t.on_accent);
        match (&self.last, &mut self.backs) {
            (Some(last), Some(backs)) if s.item.w >= 2 => {
                let radius = lw::paint_shell(cv, card);
                let (id, home) = (last.id.clone(), self.home.clone());
                let key = format!("{} {}", last.id, last.updated_at);
                let load = move || Box::new(move |w, h| load_thumb(&home, &id).and_then(|pm| backdrop::cover(&pm, w, h))) as Load;
                let fade_to = match s.info {
                    Some(r) => Fade::Right { picture: (card.2 * 0.62).round(), text: r.0 - card.0 - 6.0 },
                    None => Fade::Down { picture: card.3, text: card.3 - BTN - 26.0 },
                };
                let has;
                (t, has) = backs.paint(cv, s.id as u64, card, radius, fade_to, Some((key.as_str(), load)), wui::tint());
                first = (t.text, t.ground);
                if !has {
                    icon::draw(cv, "ui/image", card.0 + card.2 * if s.info.is_some() { 0.25 } else { 0.5 }, card.1 + card.3 * 0.4, 40.0, fade(Color::WHITE, 0.9));
                }
                if hover == Some(Hit::Thumb) {
                    widgets::highlight(cv, card, theme::current().num("widget.radius"), 0.06, 1.0);
                }
            }
            _ => {
                lw::paint_card(cv, s.w, s.h);
            }
        }
        if let Some(r) = s.head {
            wui::badge(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, r.2, "ui/crop", &t, hover == Some(Hit::Head));
        }
        if let Some(e) = &s.empty {
            let msg = i18n::t(if off { "plugin.screenshot.error.unsupported" } else { "plugin.screenshot.empty.title" });
            wui::empty(cv, &mut self.text, e, ic_crop, msg, None, false);
        }
        if let (Some(r), Some(last)) = (s.info, &self.last) {
            let (ow, oh) = last.output_size();
            let n = wui::lines(cv, &mut self.text, &describe(last), r.0, r.1 + 16.0, r.2, 18.0, 22.0, Weight::Medium, t.text, 2);
            let y = r.1 + 14.0 + n as f32 * 22.0;
            self.text.draw_fit(cv, &when(&last.created_at), r.0, (y + 6.0).round(), 12.5, Weight::Regular, t.muted, r.2);
            self.text.draw_fit(cv, &format!("{ow} \u{00d7} {oh}"), r.0, (y + 24.0).round(), 12.5, Weight::Regular, t.muted, r.2);
        }
        for &(k, x, y, d) in &s.buttons {
            let on = hover == Some(Hit::Capture(k)) && !off;
            if d >= wui::ACTION {
                wui::action(cv, x, y, MODE_ICON[k], wui::Tone::Accent, on);
                continue;
            }
            let (bg, fg) = if k == 0 { first } else { (mix(t.ground, t.text, 0.16), t.text) };
            let see = |c: Color| if off { fade(c, 0.4) } else { c };
            wui::round(cv, x, y, d, MODE_ICON[k], see(bg), see(fg), on);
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
        self.layout(i);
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
                Some(Hit::Capture(k)) if self.can_grab => lw::open_app(APP, Some(MODES[k])),
                Some(Hit::Capture(_)) => lw::open_app(APP, None),
                Some(Hit::Thumb) => {
                    if let Some(s) = &self.last {
                        lw::open_app(APP, Some(&format!("edit {}", s.id)));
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
                self.layout_all(cx);
            }
            _ => {}
        }
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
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
    let home = crate::home();
    wui::character(wui::Hue::Violet);
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), home, text: Text::new(), db: None, last: None, backs: Backdrops::new().ok(), can_grab: false, surfs: Vec::new() };
        w.load();
        w.sync(cx);
        w
    });
}
