//! `lite-feeds --widgets`: the "Headlines" desktop widget (LiteAura's
//! `widget.js`).
//!
//! One process draws every placed `headlines` widget on its own bottom-layer
//! surface (`lite_core::widgets::Host`). Sizes as in LiteAura: 2x2 the latest
//! titles (up to two lines) with the source and age under each; 4x2 rows with
//! the article's picture (or the feed's icon) at the start; 4x4 the newest
//! article with its picture on top, the others under it. Unread titles are
//! bold. `config.feed` picks one feed. A tap opens the article in the window
//! (`open <id>`), the head opens the app.
//!
//! The process also keeps the feeds fresh while no window is open: when the
//! schedule says so it refreshes on a worker thread (one process at a time,
//! see `net::RefreshLock`), then tells the window. Data is read again on
//! `refresh` and every five minutes (the ages move).

use std::time::{Duration, Instant};

use chrono::Utc;
use lite_compat::Db;
use lite_core::widgets::{self as lw, Host, Item};
use lite_feeds_core::store::{self, ItemQuery};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::color::fade;
use lite_ui::widget::{self as wui, EmptyBox};
use lite_ui::{i18n, inside, theme, Canvas, Text, Weight, R};

use crate::images::{Fit, Images, Req};
use crate::list::{clamp_lines, Row};
use crate::side::draw_picture;
use crate::{icons, model, net, APP, USER};

const RELOAD: Duration = Duration::from_secs(5 * 60);
const LIMIT: i64 = 24;
const THUMB: u32 = 36;
const THUMB_FIT: Fit = Fit::Cover { w: THUMB, h: THUMB, round: 8 };

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Head,
    Item(usize),
    Empty,
}

/// A headline, laid out.
struct Line {
    row: usize,
    r: R,
    title: Vec<String>,
    source: String,
}

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    label: String,
    /// The newest article with its picture (4x4): the row and its box.
    hero: Option<(usize, R)>,
    lines: Vec<Line>,
    empty: Option<(EmptyBox, String, Option<String>)>,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
}

struct Widgets {
    host: Host,
    db: Db,
    text: Text,
    /// Articles per feed choice ("" for all feeds).
    rows: Vec<(String, Vec<Row>)>,
    /// Feed id: (title, icon).
    feeds: Vec<(String, String, String)>,
    failed: bool,
    surfs: Vec<Surf>,
    images: Images,
    net: net::Net,
    next_reload: Instant,
    refresh_at: Option<Instant>,
    wanted: Vec<crate::images::Key>,
}

fn feed_of(item: &Item) -> String {
    item.config["feed"].as_str().unwrap_or("").to_string()
}

impl Widgets {
    fn load(&mut self) {
        let mut wanted: Vec<String> = self.surfs.iter().map(|s| feed_of(&s.item)).collect();
        wanted.sort();
        wanted.dedup();
        self.feeds = store::feeds(&self.db, USER).unwrap_or_default().into_iter().map(|f| (f.id.clone(), f.display_title(), f.icon_url.clone())).collect();
        let mut rows = Vec::new();
        self.failed = false;
        for feed in wanted {
            let q = ItemQuery { view: "all".into(), feed_id: (!feed.is_empty()).then(|| feed.clone()), limit: LIMIT, ..ItemQuery::default() };
            match store::items(&self.db, USER, &q) {
                Ok(list) => rows.push((feed, list.iter().map(Row::from_item).collect())),
                Err(e) => {
                    eprintln!("{APP} widgets: {e}");
                    self.failed = true;
                }
            }
        }
        self.rows = rows;
        self.schedule();
    }

    fn schedule(&mut self) {
        self.refresh_at = net::next_due(&self.db).map(|at| Instant::now() + (at - Utc::now()).to_std().unwrap_or_default());
    }

    fn rows_of(&self, feed: &str) -> &[Row] {
        self.rows.iter().find(|(f, _)| f == feed).map(|(_, r)| r.as_slice()).unwrap_or(&[])
    }

    fn layout_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.layout(i);
            cx.mark(self.surfs[i].id);
        }
    }

    fn layout(&mut self, i: usize) {
        let feed = feed_of(&self.surfs[i].item);
        let rows: Vec<Row> = self.rows_of(&feed).to_vec();
        let label = self.feeds.iter().find(|f| f.0 == feed).map(|f| f.1.clone()).unwrap_or_else(|| i18n::t("plugin.feeds.widget.headlines.name").to_string());
        let now = Utc::now();
        let text = &self.text;
        let s = &mut self.surfs[i];
        s.lines.clear();
        s.hits.clear();
        s.empty = None;
        s.hero = None;
        s.label = String::from(&label);
        if s.w <= 0.0 {
            return;
        }
        let f = lw::FRAME as f32;
        let card = (f, f, s.w - 2.0 * f, s.h - 2.0 * f);
        let b = wui::body(card);
        s.hits.push(((b.0, b.1 - 4.0, b.2, wui::HEAD_H + 8.0), Hit::Head));
        let top = b.1 + wui::HEAD_H + wui::GAP;
        let mut area = (b.0, top, b.2, b.1 + b.3 - top);
        if self.failed || rows.is_empty() {
            let (msg, action) = if self.failed {
                (i18n::t("plugin.feeds.widget.unavailable").to_string(), None)
            } else {
                (i18n::t("plugin.feeds.widget.empty").to_string(), Some(i18n::t("plugin.feeds.widget.openFeeds").to_string()))
            };
            let e = wui::empty_layout(text, area, action.as_deref());
            if let Some(btn) = e.button {
                s.hits.push((btn, Hit::Empty));
            }
            s.empty = Some((e, msg, action));
            return;
        }
        let source = |r: &Row| [r.feed_title.as_str(), &model::format_when(&r.when, now)].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
        let mut first = 0;
        if s.item.w >= 4 && s.item.h >= 4 && !rows[0].image.is_empty() {
            let hh = (area.3 * 0.48).round();
            let hr = (area.0, area.1, area.2, hh);
            s.hero = Some((0, hr));
            s.hits.push((hr, Hit::Item(0)));
            area = (area.0, area.1 + hh + wui::GAP, area.2, area.3 - hh - wui::GAP);
            first = 1;
        }
        let small = s.item.w < 4;
        let mut y = area.1;
        for (k, r) in rows.iter().enumerate().skip(first) {
            let title = if r.title.trim().is_empty() { i18n::t("plugin.feeds.untitled") } else { r.title.as_str() };
            let line = if small {
                let t = clamp_lines(text, title, 13.0, Weight::Medium, area.2, 2);
                let h = t.len() as f32 * 17.0 + 16.0;
                Line { row: k, r: (area.0, y, area.2, h), title: t, source: source(r) }
            } else {
                Line { row: k, r: (area.0, y, area.2, wui::ROW_H), title: vec![title.to_string()], source: source(r) }
            };
            if line.r.1 + line.r.3 > area.1 + area.3 + 0.5 {
                break;
            }
            y += line.r.3 + if small { 8.0 } else { wui::ROW_GAP };
            s.hits.push((line.r, Hit::Item(k)));
            s.lines.push(line);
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
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, label: String::new(), hero: None, lines: Vec::new(), empty: None, hits: Vec::new(), hover: None }),
            }
        }
        self.load();
        for id in fresh {
            if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
                self.layout(i);
                cx.mark(id);
            }
        }
    }

    /// The pictures the widgets show.
    fn want_images(&mut self) {
        let mut reqs = Vec::new();
        for s in &self.surfs {
            let rows = self.rows_of(&feed_of(&s.item));
            if let Some((k, r)) = s.hero {
                reqs.push(Req { url: rows[k].image.clone(), fit: Fit::Cover { w: r.2 as u32, h: r.3 as u32, round: 10 }, private_ok: false });
            }
            if s.item.w >= 4 {
                for l in &s.lines {
                    if let Some(url) = self.picture_of(&rows[l.row]) {
                        reqs.push(Req { url, fit: THUMB_FIT, private_ok: false });
                    }
                }
            }
        }
        let keys: Vec<crate::images::Key> = reqs.iter().map(|r| (r.url.clone(), r.fit)).collect();
        if keys != self.wanted {
            self.wanted = keys;
            self.images.want(reqs);
        }
    }

    /// A row's picture: the article's, else its feed's icon.
    fn picture_of(&self, r: &Row) -> Option<String> {
        if !r.image.is_empty() {
            return Some(r.image.clone());
        }
        self.feeds.iter().find(|f| f.0 == r.feed_id).map(|f| f.2.clone()).filter(|u| !u.is_empty())
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        cv.fill(lite_ui::tiny_skia::Color::TRANSPARENT);
        let (w, h) = (self.surfs[i].w, self.surfs[i].h);
        let card = lw::paint_card(cv, w, h);
        let b = wui::body(card);
        let feed = feed_of(&self.surfs[i].item);
        let rows: Vec<Row> = self.rows_of(&feed).to_vec();
        let s = &self.surfs[i];
        wui::head(cv, &mut self.text, b, Some(icons::broadcast), &s.label, "", s.hover == Some(Hit::Head));
        if let Some((e, msg, action)) = &s.empty {
            wui::empty(cv, &mut self.text, e, icons::broadcast, msg, action.as_deref(), s.hover == Some(Hit::Empty));
            return;
        }
        if let Some((k, r)) = s.hero {
            let row = &rows[k];
            let fit = Fit::Cover { w: r.2 as u32, h: r.3 as u32, round: 10 };
            match self.images.get(&(row.image.clone(), fit)) {
                Some(pm) => draw_picture(cv, &pm, r),
                None => fill_rrect(cv, r.0, r.1, r.2, r.3, 10.0, th.color("control.search")),
            }
            // A scrim under the text, as LiteAura's `ui-widget-scrim`.
            let sh = 46.0f32.min(r.3);
            let steps = 12;
            for n in 0..steps {
                let a = 0.55 * (n as f32 + 1.0) / steps as f32;
                let y = r.1 + r.3 - sh + n as f32 * sh / steps as f32;
                fill_rect(cv, r.0, y, r.2, sh / steps as f32 + 0.5, lite_ui::color::rgba(0, 0, 0, a * 0.5));
            }
            let white = lite_ui::color::rgba(255, 255, 255, 1.0);
            let title = if row.title.is_empty() { i18n::t("plugin.feeds.untitled") } else { row.title.as_str() };
            let weight = if row.read { Weight::Regular } else { Weight::Medium };
            self.text.draw_fit(cv, title, r.0 + 10.0, (r.1 + r.3 - 24.0).round(), 13.5, weight, white, r.2 - 20.0);
            let when = model::format_when(&row.when, Utc::now());
            let line = [row.feed_title.as_str(), when.as_str()].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
            self.text.draw_fit(cv, &line, r.0 + 10.0, (r.1 + r.3 - 8.0).round(), 11.0, Weight::Regular, fade(white, 0.85), r.2 - 20.0);
        }
        let small = s.item.w < 4;
        for l in &s.lines {
            let row = &rows[l.row];
            let hover = s.hover == Some(Hit::Item(l.row));
            let weight = if row.read { Weight::Regular } else { Weight::Medium };
            let color = if row.read { fade(fg, 0.8) } else { fg };
            if small {
                if hover {
                    lite_ui::widgets::highlight(cv, (l.r.0 - 4.0, l.r.1 - 2.0, l.r.2 + 8.0, l.r.3 + 4.0), 10.0, 0.06, 1.0);
                }
                let mut y = l.r.1;
                for t in &l.title {
                    self.text.draw(cv, t, l.r.0, (y + 13.0).round(), 13.0, weight, color);
                    y += 17.0;
                }
                self.text.draw_fit(cv, &l.source, l.r.0, (y + 12.0).round(), 11.0, Weight::Regular, muted, l.r.2);
            } else {
                let art = l.r.3.min(wui::ART);
                let ar = (l.r.0, l.r.1 + (l.r.3 - art) / 2.0, art, art);
                let pm = self.picture_of(row).and_then(|u| self.images.get(&(u, THUMB_FIT)));
                wui::row(cv, &mut self.text, l.r, Some(wui::Art::Icon(icons::broadcast, None)), "", "", 0.0, if hover { 1.0 } else { 0.0 });
                if let Some(pm) = pm {
                    draw_picture(cv, &pm, ar);
                }
                let x = l.r.0 + art + 10.0;
                let room = (l.r.0 + l.r.2 - x).max(0.0);
                let top = l.r.1 + l.r.3 / 2.0 - 16.0;
                self.text.draw_fit(cv, &l.title[0], x, (top + 13.0).round(), 13.0, weight, color, room);
                self.text.draw_fit(cv, &l.source, x, (top + 30.0).round(), 11.5, Weight::Regular, muted, room);
            }
        }
    }
}

impl App for Widgets {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
            self.paint_surf(i, cv);
        }
        self.want_images();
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
                Some(Hit::Head) | Some(Hit::Empty) => lw::open_app(APP, None),
                Some(Hit::Item(k)) => {
                    let feed = feed_of(&self.surfs[i].item);
                    if let Some(r) = self.rows_of(&feed).get(k) {
                        lw::open_app(APP, Some(&format!("open {}", r.id)));
                    }
                }
                None => {}
            },
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "reload" => self.sync(cx),
            "refresh" => {
                self.load();
                self.layout_all(cx);
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        if now >= self.next_reload {
            self.next_reload = now + RELOAD;
            self.load();
            self.layout_all(cx);
        }
        if self.refresh_at.is_some_and(|t| now >= t) {
            self.refresh_at = None;
            if !self.net.refreshing() {
                self.net.start(net::Job::Due);
            }
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let at = [Some(self.next_reload), self.refresh_at].into_iter().flatten().min()?;
        Some(at.saturating_duration_since(now) + Duration::from_millis(5))
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        vec![self.net.fd(), self.images.fd()]
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        if index == 0 {
            let mut changed = false;
            let mut busy = false;
            for d in self.net.take() {
                if let net::Done::Refreshed { new_items, busy: b, .. } = d {
                    changed |= new_items > 0;
                    busy |= b;
                }
            }
            self.load();
            if busy {
                self.refresh_at = Some(Instant::now() + Duration::from_secs(60));
            }
            if changed {
                app::send(APP, "refresh");
            }
            self.layout_all(cx);
        } else if self.images.take() {
            for s in &self.surfs {
                cx.mark(s.id);
            }
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.images.clear();
        self.wanted.clear();
        self.layout_all(cx);
    }
}

/// Runs the widget process until no `headlines` widget is placed.
pub fn run(db: Db, path: std::path::PathBuf) {
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    let (Ok(net), Ok(images)) = (net::Net::new(path), Images::new()) else {
        eprintln!("{APP} widgets: no worker channel");
        return;
    };
    app::run(&lw::bus_name(APP), |cx: &mut Cx<Widgets>| {
        let mut w = Widgets {
            host: Host::default(),
            db,
            text: Text::new(),
            rows: Vec::new(),
            feeds: Vec::new(),
            failed: false,
            surfs: Vec::new(),
            images,
            net,
            next_reload: Instant::now() + RELOAD,
            refresh_at: None,
            wanted: Vec::new(),
        };
        w.sync(cx);
        w
    });
}
