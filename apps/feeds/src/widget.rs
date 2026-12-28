//! `lite-feeds --widgets`: the "Headlines" desktop widget (LiteAura's
//! `widget.js`).
//!
//! One process draws every placed `headlines` widget on its own bottom-layer
//! surface (`lite_core::widgets::Host`). Sizes as in LiteAura: 2x2 the latest
//! article over its picture, with the source and age; 4x2 its picture at the left
//! fading towards its title, the next ones under it; 4x4 the picture on top, the
//! next ones under it with theirs. Read titles step back. `config.feed` picks one
//! feed. A tap opens the article in the window (`open <id>`), the round mark at the
//! top left opens the app.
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
use lite_ui::backdrop::{Backdrops, Fade, Load, Tones};
use lite_ui::color::fade;
use lite_ui::widget::{self as wui, EmptyBox};
use lite_ui::{i18n, inside, Canvas, Text, Weight, R};

use crate::images::{self, Fit, Images, Req};
use crate::list::Row;
use crate::{icons, model, net, APP, USER};

const RELOAD: Duration = Duration::from_secs(5 * 60);
const LIMIT: i64 = 24;

/// A row's picture at the device's resolution.
fn thumb_fit(scale: f32) -> Fit {
    let px = |v: f32| (v * scale).round() as u32;
    Fit::Cover { w: px(wui::ART), h: px(wui::ART), round: px(wui::ART_RADIUS) }
}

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
    title: String,
    source: String,
}

/// The newest article: its picture is the card's ground, its title the large thing.
struct Hero {
    title: String,
    source: String,
    /// Left, first baseline and width of the title.
    at: (f32, f32, f32),
    size: f32,
    lh: f32,
    most: usize,
    fade: Fade,
}

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    label: String,
    hero: Option<Hero>,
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
    /// The newest articles' pictures, by surface.
    backs: Backdrops,
    scale: f32,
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
        let area = (b.0, top, b.2, b.1 + b.3 - top);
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
        let title_of = |r: &Row| if r.title.trim().is_empty() { i18n::t("plugin.feeds.untitled").to_string() } else { r.title.clone() };
        let source = |r: &Row| [r.feed_title.as_str(), &model::format_when(&r.when, now)].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
        let (wide, tall) = (s.item.w >= 4, s.item.h >= 4);
        let (title, right, bottom) = (title_of(&rows[0]), card.0 + card.2, card.1 + card.3);
        // Text sizes, line height and the most lines of the title.
        let (size, lh, most) = if !wide { (14.5, 19.0, 4) } else if !tall { (16.0, 21.0, 3) } else { (20.0, 25.0, 2) };
        let x = card.0 + if wide && !tall { (card.2 * 0.4).round() } else { 16.0 };
        let w = right - 16.0 - x;
        let n = wui::count_lines(text, &title, w, size, Weight::Medium, most) as f32;
        // The rows under it, as many as fit, and where the title starts.
        let (rows_h, fade) = if !wide {
            (0.0, Fade::Down { picture: card.3, text: card.3 - 40.0 - n * lh })
        } else if tall {
            let h = 3.0f32.min(rows.len() as f32 - 1.0) * (wui::ROW_H + wui::ROW_GAP) + 8.0;
            (h, Fade::Down { picture: card.3 - h - 4.0, text: card.3 - h - 40.0 - n * lh })
        } else {
            (0.0, Fade::Right { picture: (card.2 * 0.58).round(), text: x - card.0 - 6.0 })
        };
        let y = if wide && !tall { card.1 + 30.0 } else { bottom - rows_h - 34.0 - (n - 1.0) * lh };
        s.hits.push((card, Hit::Item(0)));
        s.hits.push(((card.0 + 6.0, card.1 + 6.0, 36.0, 36.0), Hit::Head));
        s.hero = Some(Hero { title, source: source(&rows[0]), at: (x, y, w), size, lh, most, fade });
        if !wide {
            return;
        }
        let mut y = if tall { bottom - rows_h } else { y + n * lh + 10.0 };
        for (k, r) in rows.iter().enumerate().skip(1) {
            let r2 = (x, y, w, wui::ROW_H);
            if y + r2.3 > bottom - 10.0 {
                break;
            }
            y += r2.3 + wui::ROW_GAP;
            s.hits.push((r2, Hit::Item(k)));
            s.lines.push(Line { row: k, r: r2, title: title_of(r), source: source(r) });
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
        for s in self.surfs.iter().filter(|s| self.host.item(s.id).is_none()) {
            self.backs.forget(s.id as u64);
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
            if s.item.w >= 4 && s.item.h >= 4 {
                for l in &s.lines {
                    if let Some(url) = self.picture_of(&rows[l.row]) {
                        reqs.push(Req { url, fit: thumb_fit(self.scale), from: String::new() });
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
        cv.fill(lite_ui::tiny_skia::Color::TRANSPARENT);
        self.scale = cv.scale();
        let s = &self.surfs[i];
        let (w, h) = (s.w, s.h);
        if let Some((e, msg, action)) = &s.empty {
            let b = wui::body(lw::paint_card(cv, w, h));
            wui::head(cv, &mut self.text, b, None, &s.label, "", s.hover == Some(Hit::Head));
            wui::empty(cv, &mut self.text, e, icons::broadcast, msg, action.as_deref(), s.hover == Some(Hit::Empty));
            return;
        }
        let Some(hero) = &s.hero else { return };
        let feed = feed_of(&s.item);
        let rows: Vec<Row> = self.rows_of(&feed).to_vec();
        let Some(first) = rows.first() else { return };
        let card = lw::card_rect(w, h);
        let radius = lw::paint_shell(cv, card);
        let url = first.image.as_str();
        let picture = (!url.is_empty()).then(|| {
            let own = url.to_string();
            (url, move || Box::new(move |w, h| images::picture(&own, w, h)) as Load)
        });
        let (t, has) = self.backs.paint(cv, s.id as u64, card, radius, hero.fade, picture, wui::tint());
        if !has {
            let (cx, cy) = match hero.fade {
                Fade::Right { text, .. } => (text / 2.0, card.3 / 2.0),
                Fade::Down { text, .. } => (card.2 / 2.0, text / 2.0),
                Fade::Under { .. } | Fade::Head(_) | Fade::Stage(_) | Fade::None => (card.2 / 2.0, card.3 / 2.0),
            };
            icons::broadcast(cv, card.0 + cx, card.1 + cy, 52.0, fade(lite_ui::tiny_skia::Color::WHITE, 0.92));
        }
        if s.hover == Some(Hit::Item(0)) {
            lite_ui::widgets::highlight(cv, card, radius, 0.05, 1.0);
        }
        wui::badge(cv, card.0 + 24.0, card.1 + 24.0, 28.0, "ui/broadcast", &t, s.hover == Some(Hit::Head));
        let (x, y, width) = hero.at;
        let n = wui::lines(cv, &mut self.text, &hero.title, x, y, width, hero.size, hero.lh, Weight::Medium, t.text, hero.most);
        self.text.draw_fit(cv, &hero.source, x, (y + n as f32 * hero.lh - 1.0).round(), 12.0, Weight::Regular, t.muted, width);
        for l in &s.lines {
            let row = &rows[l.row];
            let hover = if s.hover == Some(Hit::Item(l.row)) { 1.0 } else { 0.0 };
            // A read title steps back.
            let t = if row.read { Tones { text: t.muted, ..t } } else { t };
            let pm = if s.item.h >= 4 { self.picture_of(row).and_then(|u| self.images.get(&(u, thumb_fit(self.scale)))) } else { None };
            let art = (s.item.h >= 4).then_some(wui::Art::Picture(pm.as_deref(), icons::broadcast));
            wui::row_on(cv, &mut self.text, l.r, art, &l.title, &l.source, 0.0, hover, &t);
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
        vec![self.net.fd(), self.images.fd(), self.backs.fd()]
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        if index == 0 {
            let mut changed = false;
            let mut busy = false;
            self.backs.retry();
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
        } else if if index == 1 { self.images.take() } else { self.backs.take() } {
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
    let (Ok(net), Ok(images), Ok(backs)) = (net::Net::new(path), Images::new(), Backdrops::new()) else {
        eprintln!("{APP} widgets: no worker channel");
        return;
    };
    wui::character(wui::Hue::Orange);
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
            backs,
            scale: 1.0,
            net,
            next_reload: Instant::now() + RELOAD,
            refresh_at: None,
            wanted: Vec::new(),
        };
        w.sync(cx);
        w
    });
}
