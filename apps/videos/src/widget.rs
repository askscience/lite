//! `lite-videos --widgets`: the "Continue watching" desktop widget
//! (LiteAura's `widget.js`).
//!
//! * 2x2: the first video stopped halfway: its picture going over to its own color
//!   at the bottom, with the title, what is left, a progress line and play;
//! * 4x2: the picture at the left, with play and the progress on it, fading towards
//!   the title; the next two under that.
//!
//! Play (or a row) opens the window with `play {"video_ids": […]}`, which
//! plays from where it stopped. With nothing to continue: an empty state
//! that opens Videos. Read again on `refresh` (the window sends it when a
//! video stops, the MCP server after a change) and `reload` (the layout
//! changed); no timer at all.

use std::os::fd::BorrowedFd;
use std::rc::Rc;

use lite_compat::Db;
use lite_core::widgets::{self as lw, Host, Item as WItem};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::backdrop::{Backdrops, Fade, Load};
use lite_ui::canvas::{fill_circle, fill_rrect, Canvas};
use lite_ui::color::{fade, mix};
use lite_ui::media::{self, Shape};
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::widget as wui;
use lite_ui::{i18n, icon, inside, Text, Weight, R};
use lite_videos_core::library::{self, Filter, Item};

use crate::art::{self, Covers, Key};
use crate::{model, open_db, APP, USER};

fn ic_video(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) {
    icon::draw(cv, "ui/video", x, y, s, c);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Open,
    Play(usize),
}

struct Surf {
    id: Id,
    item: WItem,
    w: f32,
    h: f32,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
}

struct Widgets {
    host: Host,
    text: Text,
    db: Option<Db>,
    items: Vec<Item>,
    surfs: Vec<Surf>,
    /// The first video's picture, by surface.
    backs: Backdrops,
    covers: Option<Covers>,
    wanted: Vec<Key>,
}

fn title_of(v: &Item) -> String {
    if !v.title.is_empty() {
        v.title.clone()
    } else if v.episode > 0 {
        i18n::tf("plugin.videos.meta.episode", &[("n", &v.episode.to_string())])
    } else {
        i18n::t("plugin.videos.unknown.title").to_string()
    }
}

fn sub_of(v: &Item) -> String {
    let base = if !v.show.is_empty() {
        if v.season > 0 && v.episode > 0 { format!("{} · S{:02}E{:02}", v.show, v.season, v.episode) } else { v.show.clone() }
    } else {
        v.author.clone()
    };
    let left = if v.duration_ms > 0 {
        let n = ((v.duration_ms - v.resume_ms()).max(0) as f64 / 60_000.0).round().max(1.0) as i64;
        i18n::tf("plugin.videos.widget.left", &[("n", &n.to_string())])
    } else {
        String::new()
    };
    [base, left].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
}

fn fraction(v: &Item) -> f32 {
    if v.duration_ms > 0 && v.resume_ms() > 0 { (v.resume_ms() as f32 / v.duration_ms as f32).min(1.0) } else { 0.0 }
}

impl Widgets {
    fn load(&mut self) {
        if self.db.is_none() {
            self.db = open_db().ok();
        }
        self.items = self.db.as_ref().and_then(|db| library::list(db, USER, &Filter { view: Some("continue".into()), limit: Some(3), ..Default::default() }).ok()).unwrap_or_default();
    }

    /// A row's picture; while the exact size is made, the closest one there is.
    fn picture(&mut self, v: &Item, a: R, radius: f32, scale: f32) -> Option<Rc<Pixmap>> {
        let src = art::source_of(&model::item_art(v))?;
        let key: Key = (src, (a.2 * scale).round().max(1.0) as u32, (a.3 * scale).round().max(1.0) as u32, (radius * scale).round() as u32);
        let c = self.covers.as_mut()?;
        if let Some(pm) = c.get(&key) {
            return Some(pm);
        }
        if !c.missing(&key) && !self.wanted.contains(&key) {
            self.wanted.push(key.clone());
            c.want(self.wanted.clone());
        }
        c.near(&key)
    }

    fn sync(&mut self, cx: &mut Cx<Self>) {
        let fresh = self.host.sync(cx, APP);
        if self.host.shown.is_empty() {
            cx.quit();
            return;
        }
        for s in self.surfs.iter().filter(|s| self.host.item(s.id).is_none()) {
            self.backs.forget(s.id as u64);
        }
        self.surfs.retain(|s| self.host.item(s.id).is_some());
        for (id, item) in &self.host.shown {
            match self.surfs.iter_mut().find(|s| s.id == *id) {
                Some(s) => s.item = item.clone(),
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, hits: Vec::new(), hover: None }),
            }
        }
        for id in fresh {
            cx.mark(id);
        }
    }

    fn mark_all(&self, cx: &mut Cx<Self>) {
        for s in &self.surfs {
            cx.mark(s.id);
        }
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        cv.fill(Color::TRANSPARENT);
        let (w, h) = (self.surfs[i].w, self.surfs[i].h);
        let hover = self.surfs[i].hover;
        let mut hits = Vec::new();
        if self.items.is_empty() {
            let card = lw::paint_card(cv, w, h);
            let b = wui::body(card);
            let top = wui::head(cv, &mut self.text, b, None, i18n::t("plugin.videos.widget.continue.name"), "", false);
            let area = (b.0, top, b.2, b.1 + b.3 - top);
            let open = i18n::t("plugin.videos.widget.open");
            let e = wui::empty_layout(&self.text, area, Some(open));
            wui::empty(cv, &mut self.text, &e, ic_video, i18n::t("plugin.videos.empty.continue"), e.button.map(|_| open), hover == Some(Hit::Open));
            hits.push((e.button.unwrap_or(card), Hit::Open));
            self.surfs[i].hits = hits;
            return;
        }
        let card = lw::card_rect(w, h);
        let radius = lw::paint_shell(cv, card);
        let wide = self.surfs[i].item.w >= 4;
        let first = self.items[0].clone();
        let (title, sub, frac) = (title_of(&first), sub_of(&first), fraction(&first));
        let (right, bottom) = (card.0 + card.2, card.1 + card.3);
        let x = card.0 + if wide { (card.2 * 0.46).round() } else { 14.0 };
        let play_d = if wide { 50.0 } else { 38.0 };
        let w = right - 16.0 - x - if wide { 0.0 } else { play_d + 8.0 };
        // Beside others the title takes two lines, alone it may be larger.
        let more = wide && self.items.len() > 1;
        let (size, lh, most) = if !wide { (14.5, 19.0, 2) } else if more { (16.0, 21.0, 2) } else { (20.0, 26.0, 3) };
        let n = wui::count_lines(&self.text, &title, w, size, Weight::Medium, most) as f32;
        let y = if wide { card.1 + 32.0 } else { bottom - 45.0 - (n - 1.0) * lh };
        let fade_to = if wide { Fade::Right { picture: (card.2 * 0.68).round(), text: x - card.0 - 6.0 } } else { Fade::Down { picture: card.3, text: y - size - 4.0 - card.1 } };
        let src = art::source_of(&model::item_art(&first));
        let picture = src.as_ref().map(|s| (s.as_str(), move || Box::new({ let s = s.clone(); move |w, h| art::picture(&s, w, h) }) as Load));
        let slot = self.surfs[i].id as u64;
        let (t, has) = self.backs.paint(cv, slot, card, radius, fade_to, picture, wui::tint());
        if !has {
            let c = if wide { (card.2 * 0.2, card.3 * 0.28) } else { (card.2 / 2.0, card.3 * 0.3) };
            icon::draw(cv, "ui/video", card.0 + c.0, card.1 + c.1, 44.0, fade(Color::WHITE, 0.92));
        }
        if hover == Some(Hit::Play(0)) {
            lite_ui::widgets::highlight(cv, card, radius, 0.05, 1.0);
        }
        let badge = (card.0 + 10.0, card.1 + 10.0, 28.0, 28.0);
        wui::badge(cv, badge.0 + 14.0, badge.1 + 14.0, 28.0, "ui/video", &t, hover == Some(Hit::Open));
        hits.push((badge, Hit::Open));
        // Title, what is left, play, progress.
        wui::lines(cv, &mut self.text, &title, x, y, w, size, lh, Weight::Medium, t.text, most);
        let sub_y = y + n * lh - 1.0;
        self.text.draw_fit(cv, &sub, x, sub_y.round(), 12.0, Weight::Regular, t.muted, w);
        let pc = if wide { (card.0 + card.2 * 0.2, card.1 + card.3 * 0.54) } else { (right - 14.0 - play_d / 2.0, bottom - 26.0 - play_d / 2.0) };
        let on = hover == Some(Hit::Play(0));
        fill_circle(cv, pc.0, pc.1, play_d / 2.0 * if on { 1.05 } else { 1.0 }, t.text);
        icon::draw(cv, "ui/play", pc.0, pc.1, (play_d * 0.44).round(), t.ground);
        let line = if wide { (card.0 + 16.0, bottom - 18.0, card.2 * 0.4 - 16.0, 4.0) } else { (card.0 + 14.0, bottom - 15.0, card.2 - 28.0, 3.0) };
        wui::line(cv, line, frac, t.accent, mix(t.ground, t.text, 0.24));
        hits.push((card, Hit::Play(0)));
        if more {
            let items: Vec<Item> = self.items.iter().skip(1).take(2).cloned().collect();
            let (rh, gap) = (36.0, 10.0);
            let top = bottom - 16.0 - items.len() as f32 * (rh + gap) + gap;
            for (k, v) in items.iter().enumerate() {
                let r = (x, top + k as f32 * (rh + gap), right - 16.0 - x, rh);
                let a = (r.0, r.1, 64.0, 36.0);
                let pm = self.picture(v, a, 8.0, cv.scale());
                if hover == Some(Hit::Play(k + 1)) {
                    fill_rrect(cv, r.0 - 6.0, r.1 - 4.0, r.2 + 12.0, r.3 + 8.0, 12.0, fade(t.text, 0.08));
                }
                media::artwork(cv, a, pm.as_deref(), "ui/video", Shape::Wide);
                media::art_progress(cv, a, fraction(v));
                let tx = a.0 + a.2 + 10.0;
                let cy = r.1 + r.3 / 2.0;
                self.text.draw_fit(cv, &title_of(v), tx, (cy - 2.0).round(), 13.5, Weight::Medium, t.text, (r.0 + r.2 - tx).max(0.0));
                self.text.draw_fit(cv, &sub_of(v), tx, (cy + 14.0).round(), 12.0, Weight::Regular, t.muted, (r.0 + r.2 - tx).max(0.0));
                hits.push((r, Hit::Play(k + 1)));
            }
        }
        // The topmost first: play and the head before the picture.
        hits.sort_by_key(|(_, h)| match h {
            Hit::Play(0) => 1,
            _ => 0,
        });
        self.surfs[i].hits = hits;
    }

    fn hit_at(&self, i: usize, x: f32, y: f32) -> Option<Hit> {
        self.surfs[i].hits.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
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
        s.w = w as f32;
        s.h = h as f32;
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
            Pointer::Release { button: BTN_LEFT, x, y } => match self.hit_at(i, x, y) {
                Some(Hit::Open) => lw::open_app(APP, None),
                Some(Hit::Play(k)) => {
                    if let Some(v) = self.items.get(k) {
                        let msg = format!("play {}", serde_json::json!({ "video_ids": [v.id] }));
                        lw::open_app(APP, Some(&msg));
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
                self.mark_all(cx);
            }
            "refresh" => {
                self.load();
                self.mark_all(cx);
            }
            _ => {}
        }
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        [self.backs.fd()].into_iter().chain(self.covers.as_ref().map(|c| c.fd())).collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        if index == 0 {
            if self.backs.take() {
                self.mark_all(cx);
            }
        } else if self.covers.as_mut().is_some_and(|c| c.take()) {
            self.wanted.clear();
            self.mark_all(cx);
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        for s in &mut self.surfs {
            }
        self.mark_all(cx);
    }
}

pub fn run() {
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    let Ok(backs) = Backdrops::new() else { return };
    wui::character(wui::Hue::Red);
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), text: Text::new(), db: None, items: Vec::new(), surfs: Vec::new(), backs, covers: Covers::new(), wanted: Vec::new() };
        w.load();
        w.sync(cx);
        w
    });
}
