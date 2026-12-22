//! `lite-screenshot --widgets`: the "Screenshot" desktop widget (LiteAura's
//! `widget.js`).
//!
//! * 1x1: one capture button (the whole screen; `config.mode` may pick
//!   `region` or `window`);
//! * 2x2: the last shot's thumbnail over three round capture buttons
//!   (whole screen, region, window);
//! * 4x2: the thumbnail on the left; on the right what was captured, when
//!   and how big, and the three buttons.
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
use lite_ui::canvas::{fill_circle, fill_rrect, Canvas};
use lite_ui::icons::IconFn;
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::widget as wui;
use lite_ui::{i18n, icon, inside, theme, Text, Weight, R};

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
fn ic_image(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) {
    icon::draw(cv, "ui/image", x, y, s, c);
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
    thumb: Option<R>,
    info: Option<R>,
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
    pm: Option<Pixmap>,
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
        let last = self.db.as_ref().and_then(|db| store::list(db, USER, 1).ok()).and_then(|mut v| v.pop());
        let same = matches!((&last, &self.last), (Some(a), Some(b)) if a.id == b.id && a.updated_at == b.updated_at);
        if !same {
            self.pm = last.as_ref().and_then(|s| load_thumb(&self.home, &s.id));
        }
        self.last = last;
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
        (s.head, s.thumb, s.info) = (None, None, None);
        if s.w <= 0.0 {
            return;
        }
        let f = lw::FRAME as f32;
        let card = (f, f, s.w - 2.0 * f, s.h - 2.0 * f);
        if s.item.w <= 1 || s.item.h <= 1 {
            // One big button in the middle of the card.
            let (cx, cy) = (card.0 + card.2 / 2.0, card.1 + card.3 / 2.0);
            let m = small_mode(&s.item);
            s.buttons.push((m, cx, cy, wui::ACTION));
            s.hits.push(((cx - wui::ACTION / 2.0, cy - wui::ACTION / 2.0, wui::ACTION, wui::ACTION), Hit::Capture(m)));
            return;
        }
        let b = wui::body(card);
        let head = (b.0, b.1 - 4.0, b.2, wui::HEAD_H + 8.0);
        s.head = Some(head);
        s.hits.push((head, Hit::Head));
        let top = b.1 + wui::HEAD_H + wui::GAP;
        let area = (b.0, top, b.2, (b.1 + b.3 - top).max(0.0));
        let row_h = BTN + 4.0;
        if s.item.w >= 4 {
            let tw = (area.2 * 0.48).round();
            let thumb = (area.0, area.1, tw, area.3);
            s.thumb = Some(thumb);
            let rx = area.0 + tw + 14.0;
            let rw = (area.0 + area.2 - rx).max(0.0);
            s.info = Some((rx, area.1, rw, (area.3 - row_h).max(0.0)));
            let gap = ((rw - 3.0 * BTN) / 2.0).clamp(6.0, 14.0);
            let cy = area.1 + area.3 - BTN / 2.0;
            for k in 0..3 {
                s.buttons.push((k, rx + BTN / 2.0 + k as f32 * (BTN + gap), cy, BTN));
            }
        } else {
            let thumb = (area.0, area.1, area.2, (area.3 - row_h - 4.0).max(0.0));
            s.thumb = Some(thumb);
            let gap = 12.0;
            let total = 3.0 * BTN + 2.0 * gap;
            let x0 = area.0 + (area.2 - total) / 2.0 + BTN / 2.0;
            let cy = area.1 + area.3 - BTN / 2.0;
            for k in 0..3 {
                s.buttons.push((k, x0 + k as f32 * (BTN + gap), cy, BTN));
            }
        }
        for &(k, x, y, d) in &s.buttons {
            s.hits.push(((x - d / 2.0, y - d / 2.0, d, d), Hit::Capture(k)));
        }
        if self.last.is_some() {
            if let Some(t) = s.thumb {
                s.hits.push((t, Hit::Thumb));
            }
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
        self.surfs.retain(|s| self.host.item(s.id).is_some());
        for (id, item) in &self.host.shown {
            match self.surfs.iter_mut().find(|s| s.id == *id) {
                Some(s) => s.item = item.clone(),
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, head: None, thumb: None, info: None, buttons: Vec::new(), hits: Vec::new(), hover: None }),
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
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        cv.fill(Color::TRANSPARENT);
        let (w, h) = (self.surfs[i].w, self.surfs[i].h);
        let card = lw::paint_card(cv, w, h);
        let s = &self.surfs[i];
        let hover = s.hover;
        let off = !self.can_grab;
        if s.head.is_some() {
            let b = wui::body(card);
            let label = wui::upper(i18n::t("plugin.screenshot.meta.name"));
            wui::head(cv, &mut self.text, b, Some(ic_crop as IconFn), &label, "", hover == Some(Hit::Head));
        }
        if let Some(t) = s.thumb {
            fill_rrect(cv, t.0, t.1, t.2, t.3, 10.0, th.color("control.button_secondary"));
            match &self.pm {
                Some(pm) if self.last.is_some() => {
                    let k = (t.2 / pm.width() as f32).min(t.3 / pm.height() as f32);
                    let (dw, dh) = ((pm.width() as f32 * k).round(), (pm.height() as f32 * k).round());
                    let dest = ((t.0 + (t.2 - dw) / 2.0).round(), (t.1 + (t.3 - dh) / 2.0).round(), dw, dh);
                    lite_ui::imageview::paint_scaled(cv, pm.as_ref(), dest, dest, lite_ui::imageview::Quality::Best);
                    if hover == Some(Hit::Thumb) {
                        lite_ui::widgets::highlight(cv, t, 10.0, 0.08, 1.0);
                    }
                }
                _ => {
                    ic_image(cv, t.0 + t.2 / 2.0, t.1 + t.3 / 2.0 - 8.0, 22.0, muted);
                    let msg = i18n::t(if off { "plugin.screenshot.error.unsupported" } else { "plugin.screenshot.empty.title" });
                    let tw = self.text.width(msg, 11.5, Weight::Regular).min(t.2 - 12.0);
                    self.text.draw_fit(cv, msg, (t.0 + (t.2 - tw) / 2.0).round(), (t.1 + t.3 / 2.0 + 20.0).round(), 11.5, Weight::Regular, muted, t.2 - 12.0);
                }
            }
        }
        if let (Some(r), Some(last)) = (s.info, &self.last) {
            let (ow, oh) = last.output_size();
            self.text.draw_fit(cv, &describe(last), r.0, (r.1 + 14.0).round(), 13.5, Weight::Medium, fg, r.2);
            self.text.draw_fit(cv, &when(&last.created_at), r.0, (r.1 + 32.0).round(), 12.0, Weight::Regular, muted, r.2);
            self.text.draw_fit(cv, &format!("{ow} \u{00d7} {oh}"), r.0, (r.1 + 49.0).round(), 12.0, Weight::Regular, muted, r.2);
        }
        let buttons = s.buttons.clone();
        for (k, x, y, d) in buttons {
            let on = hover == Some(Hit::Capture(k)) && !off;
            if d >= wui::ACTION {
                wui::action(cv, x, y, MODE_ICON[k], wui::Tone::Accent, on);
                continue;
            }
            let bg = if k == 0 { th.color("palette.accent") } else { th.color("control.button_secondary") };
            let ic = if k == 0 { th.color("palette.on_accent") } else { fg };
            let r = d / 2.0 * if on { 1.05 } else { 1.0 };
            let alpha = if off { 0.45 } else { 1.0 };
            fill_circle(cv, x, y, r, lite_ui::color::fade(bg, alpha));
            MODE_ICON[k](cv, x, y, 18.0, lite_ui::color::fade(ic, alpha));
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
        Vec::new()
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
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), home, text: Text::new(), db: None, last: None, pm: None, can_grab: false, surfs: Vec::new() };
        w.load();
        w.sync(cx);
        w
    });
}
