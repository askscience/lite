//! `lite-videos --widgets`: the "Continue watching" desktop widget
//! (LiteAura's `widget.js`).
//!
//! * 2x2: the first video stopped halfway, its picture full-bleed with its
//!   title, what is left, a progress line and play;
//! * 4x2: the same on the left, the next two as small rows on the right.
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
use lite_ui::canvas::{fill_circle, fill_rrect, Canvas};
use lite_ui::color::fade;
use lite_ui::media::{self, Shape};
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::widget as wui;
use lite_ui::{i18n, icon, inside, theme, Text, Weight, R};
use lite_videos_core::library::{self, Filter, Item};

use crate::art::{self, Covers, Key};
use crate::{model, open_db, APP, USER};

fn ic_history(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) {
    icon::draw(cv, "ui/history", x, y, s, c);
}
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
    /// The darkened copy of the big picture, by its key.
    bleed: Option<(Key, Pixmap)>,
}

struct Widgets {
    host: Host,
    text: Text,
    db: Option<Db>,
    items: Vec<Item>,
    surfs: Vec<Surf>,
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

/// Darkens the bottom of a picture (premultiplied: transparent corners stay so).
fn darken_bottom(pm: &mut Pixmap, band: f32) {
    let (w, h) = (pm.width() as usize, pm.height() as usize);
    let band = (band as usize).clamp(1, h.max(1));
    let data = pm.data_mut();
    for row in h - band..h {
        let t = (row + band + 1 - h) as f32 / band as f32;
        let k = ((1.0 - 0.7 * t * t) * 256.0) as u32;
        for px in data[row * w * 4..(row + 1) * w * 4].chunks_exact_mut(4) {
            for c in &mut px[..3] {
                *c = ((*c as u32 * k) >> 8) as u8;
            }
        }
    }
}

impl Widgets {
    fn load(&mut self) {
        if self.db.is_none() {
            self.db = open_db().ok();
        }
        self.items = self.db.as_ref().and_then(|db| library::list(db, USER, &Filter { view: Some("continue".into()), limit: Some(3), ..Default::default() }).ok()).unwrap_or_default();
    }

    fn picture(&mut self, v: &Item, a: R, radius: f32, scale: f32) -> Option<(Key, Rc<Pixmap>)> {
        let src = art::source_of(&model::item_art(v))?;
        let key: Key = (src, (a.2 * scale).round().max(1.0) as u32, (a.3 * scale).round().max(1.0) as u32, (radius * scale).round() as u32);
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
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, hits: Vec::new(), hover: None, bleed: None }),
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
        let th = theme::current();
        cv.fill(Color::TRANSPARENT);
        let (w, h) = (self.surfs[i].w, self.surfs[i].h);
        let card = lw::paint_card(cv, w, h);
        let hover = self.surfs[i].hover;
        let mut hits = Vec::new();
        if self.items.is_empty() {
            let b = wui::body(card);
            let top = wui::head(cv, &mut self.text, b, Some(ic_history), &wui::upper(i18n::t("plugin.videos.widget.continue.name")), "", false);
            let area = (b.0, top, b.2, b.1 + b.3 - top);
            let open = i18n::t("plugin.videos.widget.open");
            let e = wui::empty_layout(&self.text, area, Some(open));
            wui::empty(cv, &mut self.text, &e, ic_video, i18n::t("plugin.videos.empty.continue"), e.button.map(|_| open), hover == Some(Hit::Open));
            hits.push((e.button.unwrap_or(card), Hit::Open));
            self.surfs[i].hits = hits;
            return;
        }
        let wide = self.surfs[i].item.w >= 4 && self.items.len() > 1;
        let radius = th.num("widget.radius");
        let hero_r = if wide { (card.0, card.1, (card.2 * 0.56).round(), card.3) } else { card };
        let first = self.items[0].clone();
        // The picture, darkened at the bottom under the text.
        let scale = cv.scale();
        match self.picture(&first, hero_r, radius, scale) {
            Some((key, pm)) => {
                let s = &mut self.surfs[i];
                if s.bleed.as_ref().map(|(k, _)| k) != Some(&key) {
                    let mut p = (*pm).clone();
                    let ph = p.height() as f32;
                    darken_bottom(&mut p, ph * 0.62);
                    s.bleed = Some((key, p));
                }
                if let Some((_, p)) = &s.bleed {
                    media::artwork(cv, hero_r, Some(p), "ui/video", Shape::Wide);
                }
            }
            None => {
                fill_rrect(cv, hero_r.0, hero_r.1, hero_r.2, hero_r.3, radius, fade(th.color("palette.accent"), 0.16));
                icon::draw(cv, "ui/video", hero_r.0 + hero_r.2 / 2.0, hero_r.1 + hero_r.3 * 0.36, 32.0, th.color("palette.accent"));
            }
        }
        let white = lite_ui::rgba(245, 246, 250, 1.0);
        let b = wui::body(hero_r);
        let label = wui::upper(i18n::t("plugin.videos.view.continue"));
        wui::head(cv, &mut self.text, b, Some(ic_history), &label, "", hover == Some(Hit::Open));
        hits.push(((b.0, b.1 - 4.0, b.2, wui::HEAD_H + 8.0), Hit::Open));
        // Title, what is left, play, progress.
        let play_d = 40.0;
        let pc = (b.0 + b.2 - play_d / 2.0, b.1 + b.3 - 12.0 - play_d / 2.0);
        let room = (b.2 - play_d - 10.0).max(10.0);
        self.text.draw_fit(cv, &title_of(&first), b.0, (b.1 + b.3 - 30.0).round(), 14.0, Weight::Medium, white, room);
        self.text.draw_fit(cv, &sub_of(&first), b.0, (b.1 + b.3 - 13.0).round(), 11.5, Weight::Regular, fade(white, 0.8), room);
        let on = hover == Some(Hit::Play(0));
        fill_circle(cv, pc.0, pc.1, play_d / 2.0 * if on { 1.05 } else { 1.0 }, th.color("palette.accent"));
        icon::draw(cv, "ui/play", pc.0, pc.1, 18.0, th.color("palette.on_accent"));
        hits.push(((pc.0 - play_d / 2.0, pc.1 - play_d / 2.0, play_d, play_d), Hit::Play(0)));
        let meter = (b.0, b.1 + b.3 - 3.0, b.2, 3.0);
        wui::meter(cv, meter, fraction(&first));
        hits.push((hero_r, Hit::Play(0)));
        if wide {
            let side = (hero_r.0 + hero_r.2 + 12.0, card.1 + wui::PAD_Y, card.0 + card.2 - hero_r.0 - hero_r.2 - 12.0 - wui::PAD_X, card.3 - 2.0 * wui::PAD_Y);
            let rh = (side.3 - 10.0) / 2.0;
            let items: Vec<Item> = self.items.iter().skip(1).take(2).cloned().collect();
            for (k, v) in items.iter().enumerate() {
                let r = (side.0, side.1 + k as f32 * (rh + 10.0), side.2, rh);
                let tw = (rh * 16.0 / 9.0).min(side.2 * 0.5).round();
                let a = (r.0, r.1, tw, (tw * 9.0 / 16.0).round().min(rh));
                let a = (a.0, r.1 + (rh - a.3) / 2.0, a.2, a.3);
                let pm = self.picture(v, a, 8.0, scale).map(|(_, p)| p);
                media::artwork(cv, a, pm.as_deref(), "ui/video", Shape::Wide);
                media::art_progress(cv, a, fraction(v));
                let hv = hover == Some(Hit::Play(k + 1));
                if hv {
                    lite_ui::widgets::highlight(cv, (r.0 - 4.0, r.1 - 2.0, r.2 + 8.0, r.3 + 4.0), 10.0, 0.06, 1.0);
                }
                let tx = a.0 + a.2 + 10.0;
                let fg = th.color("palette.text");
                let cy = r.1 + r.3 / 2.0;
                self.text.draw_fit(cv, &title_of(v), tx, (cy - 2.0).round(), 13.0, Weight::Medium, fg, (r.0 + r.2 - tx).max(0.0));
                self.text.draw_fit(cv, &sub_of(v), tx, (cy + 14.0).round(), 11.5, Weight::Regular, th.color("palette.muted"), (r.0 + r.2 - tx).max(0.0));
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
        s.bleed = None;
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
        self.covers.as_ref().map(|c| vec![c.fd()]).unwrap_or_default()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        if self.covers.as_mut().is_some_and(|c| c.take()) {
            self.wanted.clear();
            self.mark_all(cx);
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        for s in &mut self.surfs {
            s.bleed = None;
        }
        self.mark_all(cx);
    }
}

pub fn run() {
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), text: Text::new(), db: None, items: Vec::new(), surfs: Vec::new(), covers: Covers::new(), wanted: Vec::new() };
        w.load();
        w.sync(cx);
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
        darken_bottom(&mut pm, 5.0);
        assert_eq!(pm.data()[0], 255);
        assert!(pm.data()[(9 * 4) * 4] < 120);
    }
}
