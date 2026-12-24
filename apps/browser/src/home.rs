//! The start page: the time over the desktop's picture, the field to search from, the
//! bookmarks and the news, drawn with lite-ui (LiteAura drew it as a sandboxed HTML
//! document). A start page costs no web page at all: a tab only gets a Qt WebEngine view
//! when it goes somewhere.
//!
//! In plain greys and in a private tab there is no picture, and a private tab has no
//! news and no recent sites.

use lite_ui::access::{self, Info, Role};
use lite_ui::button::IconButton;
use lite_ui::canvas::fill_rrect;
use lite_ui::geom::{inside, inflate};
use lite_ui::media::{self, Shape};
use lite_ui::text::{baseline, Metrics, Spaced, FIGURE_SPACING};
use lite_ui::{color, feedback, head, i18n, icon, parts, theme, widgets, Canvas, Text, Weight, R};

use crate::bar::Hit;
use crate::ffi;
use crate::pictures;
use crate::state::Browser;

/// The head: the time, the date and the field, with a picture behind and without.
const HEAD: f32 = 400.0;
const HEAD_PLAIN: f32 = 300.0;
const CLOCK: f32 = 76.0;
/// The field to search from.
const ASK_W: f32 = 620.0;
const ASK_H: f32 = 56.0;
/// A bookmark: a rounded square with its letter, its name under it.
const CELL_MIN: f32 = 92.0;
const CELL_H: f32 = 98.0;
const CELL_GAP: f32 = 8.0;
const TILE: f32 = 52.0;
const NAME: f32 = 12.5;
/// The rows of bookmarks shown, the last cell of which adds one.
const ROWS: usize = 3;
const NEWS_MIN: f32 = 240.0;
/// The room of a heading, from the end of what is over it.
const HEADING_H: f32 = 68.0;

fn col(k: &str) -> lite_ui::tiny_skia::Color {
    theme::current().color(k)
}

fn date_line() -> String {
    use chrono::Datelike;
    let now = chrono::Local::now();
    let pick = |k: &str, i: u32| i18n::t(k).split(',').nth(i as usize).unwrap_or("").to_string();
    let (day, month) = (pick("lite.browser.weekdays", now.weekday().num_days_from_monday()), pick("lite.browser.months", now.month0()));
    let s = i18n::tf("lite.browser.date", &[("weekday", &day), ("day", &now.day().to_string()), ("month", &month)]);
    // It begins a line.
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Where the head's parts are, from the top of the page.
struct Head {
    h: f32,
    /// Baselines.
    clock: f32,
    date: f32,
    ask: R,
}

fn head_of(w: f32, picture: bool) -> Head {
    let narrow = w <= lite_ui::chrome::NARROW;
    let h = if picture { HEAD } else { HEAD_PLAIN };
    // From the bottom up: the field, the date, the time.
    let end = h - if narrow { 20.0 } else { 26.0 };
    let aw = (w - 2.0 * parts::page_pad(w)).min(ASK_W);
    Head { h, clock: end - 116.0, date: end - 83.0, ask: (((w - aw) / 2.0).round(), end - ASK_H, aw, ASK_H) }
}

/// Whether the start page has a picture behind the time.
fn has_picture(b: &Browser) -> bool {
    !lite_ui::tint::grey() && b.tab().is_none_or(|t| !t.incognito) && !b.backs.missing(&b.wallpaper_id())
}

/// Where the time is, to repaint when it goes on (surface coordinates).
pub fn clock_rect(b: &Browser) -> R {
    let hd = head_of(b.w, has_picture(b));
    (0.0, hd.clock - b.home_scroll.offset() - CLOCK, b.w, CLOCK + 50.0)
}

pub fn paint(b: &mut Browser, cv: &mut Canvas) {
    let (w, h) = (cv.width() as f32, cv.height() as f32);
    lite_ui::hosted::fill_body(cv, col("palette.panel"));
    b.home_hits.clear();
    let off = b.home_scroll.offset();
    let incognito = b.tab().is_some_and(|t| t.incognito);
    let picture = has_picture(b);
    let hd = head_of(w, picture);
    paint_head(b, cv, w, off, &hd, picture, incognito);
    let pad = parts::page_pad(w);
    let (x, cw) = (pad, w - 2.0 * pad);
    let mut y = hd.h - off + if w <= lite_ui::chrome::NARROW { 4.0 } else { 6.0 };
    y = paint_bookmarks(b, cv, x, y, cw);
    if b.settings.news && !incognito {
        y = paint_news(b, cv, x, y, cw);
    }
    if !incognito && !b.recent.is_empty() {
        media::heading(cv, &mut b.text, x, y + 46.0, i18n::t("lite.browser.recentSites"), cw);
        y += HEADING_H - 10.0;
        // As far apart as the bookmarks over them.
        let cols = columns(cw, b.bookmarks.len() + 1);
        for i in 0..cols.min(b.recent.len()) {
            let cell = cell(x, y, cw, cols, i);
            b.home_hits.push((cell, Hit::Recent(i)));
            let host = &b.recent[i].0;
            site(cv, &mut b.text, cell, Some(host), host, b.fx.get(Hit::Recent(i)));
        }
        y += CELL_H;
    }
    let content = y + off + 26.0;
    b.home_h = content;
    b.home_scroll.layout(content, h);
    if b.home_scroll.scrolls() {
        b.home_scroll.paint_bar(cv, (w - 8.0, 4.0, 4.0, h - 8.0));
    }
    if b.toast.shown() {
        b.toast.place(&b.text, w, h);
        b.toast.paint(cv, &mut b.text);
    }
}

fn paint_head(b: &mut Browser, cv: &mut Canvas, w: f32, off: f32, hd: &Head, picture: bool, incognito: bool) {
    let now = chrono::Local::now().format("%H:%M").to_string();
    let date = if incognito { i18n::t("plugin.browser.tabs.newIncognito").to_string() } else { date_line() };
    let tw = Spaced(&b.text, FIGURE_SPACING).width(&now, CLOCK, Weight::Light);
    let dw = b.text.width(&date, 14.0, Weight::Regular);
    let (mut fg, mut under) = (col("palette.text"), col("palette.text"));
    if picture {
        let wide = tw.max(dw) + 16.0;
        let texts = (((w - wide) / 2.0).round(), hd.clock - 58.0, wide.round(), hd.date + 6.0 - (hd.clock - 58.0));
        let spec = head::stage(w, hd.h, cv.scale(), texts);
        let which = b.wallpaper;
        let id = b.wallpaper_id();
        let made = b.backs.head(0, &id, &spec, || Box::new(move || pictures::wallpaper(which)));
        match made {
            Some(m) => {
                m.paint(cv, (0.0, -off, w, hd.h));
                fg = lite_ui::tiny_skia::Color::WHITE;
                under = color::fade(fg, 0.92);
            }
            None => head::tone_down(cv, (0.0, -off, w, hd.h)),
        }
    }
    if cv.visible(0.0, hd.clock - off - CLOCK, w, CLOCK + 60.0) {
        b.text.draw_spaced(cv, &now, ((w - tw) / 2.0).round(), hd.clock - off, CLOCK, Weight::Light, FIGURE_SPACING, fg);
        b.text.draw_center(cv, &date, w / 2.0, hd.date - off, 14.0, Weight::Regular, under);
    }
    // The field: what is written goes to the address bar, which has the suggestions.
    let ask = (hd.ask.0, hd.ask.1 - off, hd.ask.2, hd.ask.3);
    b.home_hits.push((ask, Hit::Ask));
    let radius = theme::current().pill(ask.3);
    fill_rrect(cv, ask.0, ask.1, ask.2, ask.3, radius, if picture { color::fade(col("palette.panel"), 0.82) } else { col("palette.soft") });
    widgets::highlight(cv, ask, radius, 0.05, b.fx.get(Hit::Ask));
    let label = i18n::t("plugin.browser.toolbar.address");
    access::add(cv, ask, || Info::new(Role::Field, label));
    let ink = col("palette.text");
    icon::draw(cv, "ui/search", ask.0 + 33.0, ask.1 + ask.3 / 2.0, 20.0, ink);
    b.text.draw_fit(cv, label, ask.0 + 53.0, baseline(ask.1, ask.3, 16.0), 16.0, Weight::Regular, ink, ask.2 - 53.0 - 22.0);
}

/// The columns of a grid of `n` cells, spread over the whole width.
fn columns(cw: f32, n: usize) -> usize {
    (((cw + CELL_GAP) / (CELL_MIN + CELL_GAP)).floor() as usize).clamp(1, n.max(1))
}

fn cell(x: f32, y: f32, cw: f32, cols: usize, i: usize) -> R {
    let left = |c: usize| media::grid_x(x, cw, cols, CELL_GAP, c);
    let c = i % cols;
    (left(c), y + (i / cols) as f32 * (CELL_H + CELL_GAP), left(c + 1) - CELL_GAP - left(c), CELL_H)
}

fn paint_bookmarks(b: &mut Browser, cv: &mut Canvas, x: f32, y: f32, cw: f32) -> f32 {
    let cols = columns(cw, b.bookmarks.len() + 1);
    let shown = b.bookmarks.len().min(ROWS * cols - 1);
    for i in 0..shown {
        let r = cell(x, y, cw, cols, i);
        b.home_hits.push((r, Hit::Bookmark(i)));
        let bm = &b.bookmarks[i];
        let host = host_of(&bm.url);
        let name = bm.title.as_deref().filter(|t| !t.trim().is_empty()).unwrap_or(&host);
        site(cv, &mut b.text, r, Some(&host), name, b.fx.get(Hit::Bookmark(i)));
    }
    let r = cell(x, y, cw, cols, shown);
    b.home_hits.push((r, Hit::AddBookmark));
    site(cv, &mut b.text, r, None, i18n::t("plugin.browser.passwords.add"), b.fx.get(Hit::AddBookmark));
    y + (shown / cols + 1) as f32 * (CELL_H + CELL_GAP) - CELL_GAP
}

fn paint_news(b: &mut Browser, cv: &mut Canvas, x: f32, y: f32, cw: f32) -> f32 {
    let (muted, title) = (col("palette.muted"), i18n::t("plugin.browser.home.news"));
    media::heading(cv, &mut b.text, x, y + 46.0, title, cw - 50.0);
    // Refresh at the end of the heading, and before it what they were chosen by.
    let rr = (x + cw - 34.0, y + 22.0, 34.0, 34.0);
    b.home_hits.push((rr, Hit::NewsRefresh));
    if b.news_loading {
        feedback::spinner(cv, rr.0 + 17.0, rr.1 + 17.0, 14.0, feedback::spinner_angle(lite_ui::anim::now().elapsed()), muted);
    } else {
        IconButton::new("ui/refresh").size(18.0).paint(cv, rr, b.fx.get(Hit::NewsRefresh));
    }
    let y = y + HEADING_H;
    let news = b.news.take();
    let cards = news.as_ref().map_or(&[] as &[lite_browser_core::news::NewsCard], |n| n.cards.as_slice());
    let end = if cards.is_empty() {
        let (title, body) = if b.news_loading {
            (i18n::t("plugin.browser.status.loadingRecommendations"), "")
        } else if news.as_ref().is_some_and(|n| n.error.is_some()) {
            (i18n::t("plugin.browser.home.loadFailed"), i18n::t("plugin.browser.home.emptyRetry"))
        } else {
            (i18n::t("plugin.browser.home.emptyTitle"), i18n::t("plugin.browser.home.emptyBody"))
        };
        b.text.draw_fit(cv, title, x, y + 12.0, 14.0, Weight::Medium, col("palette.text"), cw);
        let mut cuts = Vec::new();
        b.text.wrap(body, parts::SMALL, Weight::Regular, cw, &mut cuts);
        for (i, (s, e)) in cuts.iter().enumerate() {
            b.text.draw(cv, &body[*s..*e], x, y + 32.0 + i as f32 * 18.0, parts::SMALL, Weight::Regular, muted);
        }
        y + 24.0 + cuts.len() as f32 * 18.0
    } else {
        if let Some(n) = news.as_ref().filter(|_| cw >= 560.0) {
            let why = if n.sites.is_empty() { i18n::t("plugin.browser.home.recentSearches") } else { i18n::t("plugin.browser.home.searchesAndSites") };
            b.text.draw_right(cv, why, rr.0 - 8.0, y - HEADING_H + 43.0, parts::SMALL, Weight::Regular, muted);
        }
        let (cols, iw) = media::grid(cw, NEWS_MIN, media::GAP);
        let ih = media::card_height_for(iw, Shape::Photo);
        for (i, card) in cards.iter().enumerate() {
            let r = (media::grid_x(x, cw, cols, media::GAP, i % cols), y + (i / cols) as f32 * (ih + media::GAP), iw, ih);
            b.home_hits.push((r, Hit::News(i)));
            if !cv.visible(r.0, r.1 - 4.0, r.2, r.3 + 8.0) {
                continue;
            }
            let art = pictures::news(b, i, card, (iw, ih), cv.scale());
            let sub = match card.age.as_deref().filter(|a| !a.is_empty()) {
                Some(age) => format!("{} \u{00b7} {age}", card.source),
                None => card.source.clone(),
            };
            media::Card { art: art.as_deref().map(|p| &p.pixmap), icon: "ui/globe", title: &card.title, sub: &sub, shape: Shape::Photo, long: true, lifts: true, hover: b.fx.get(Hit::News(i)), ..media::Card::default() }.paint(cv, &mut b.text, r);
        }
        y + cards.len().div_ceil(cols) as f32 * (ih + media::GAP) - media::GAP
    };
    b.news = news;
    end
}

fn host_of(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string())).unwrap_or_default()
}

/// A site: its letter on a rounded square of its own color, its name under it. Without a
/// host it is the cell that adds one.
fn site(cv: &mut Canvas, text: &mut Text, r: R, host: Option<&str>, name: &str, hover: f32) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    access::add(cv, r, || Info::button(name));
    let th = theme::current();
    widgets::highlight(cv, r, th.round(14.0), 0.07, hover);
    let t = ((r.0 + (r.2 - TILE) / 2.0).round(), r.1 + 10.0, TILE, TILE);
    match host {
        Some(host) => {
            fill_rrect(cv, t.0, t.1, TILE, TILE, th.round(17.0), color::of_name(host, 0.56));
            // The letter of the name a person knows it by.
            let letter = parts::letter_of(if name.is_empty() { host } else { name });
            text.draw_center(cv, &letter, t.0 + TILE / 2.0, baseline(t.1, TILE, 21.0), 21.0, Weight::Bold, lite_ui::tiny_skia::Color::WHITE);
        }
        None => {
            fill_rrect(cv, t.0, t.1, TILE, TILE, th.round(17.0), th.color("palette.soft2"));
            icon::draw(cv, "ui/plus", t.0 + TILE / 2.0, t.1 + TILE / 2.0, 18.0, th.color("palette.text"));
        }
    }
    let name = text.fit(name, NAME, Weight::Regular, r.2 - 8.0);
    text.draw_center(cv, &name, r.0 + r.2 / 2.0, r.1 + 83.0, NAME, Weight::Regular, th.color("palette.text"));
}

fn hit_at(b: &Browser, x: f32, y: f32) -> Option<Hit> {
    b.home_hits.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
}

pub fn pointer(b: &mut Browser, kind: i32, x: f32, y: f32, button: u32) {
    match kind {
        ffi::ENTER | ffi::MOTION => {
            let h = hit_at(b, x, y);
            for k in b.fx.hover(h) {
                if let Some((r, _)) = b.home_hits.iter().find(|(_, hh)| *hh == k) {
                    ffi::update(ffi::HOME, inflate(*r, 4.0));
                }
            }
            let shape = match h {
                Some(Hit::Ask) => ffi::C_TEXT,
                Some(_) => ffi::C_HAND,
                None => ffi::C_ARROW,
            };
            ffi::cursor(ffi::HOME, shape);
        }
        ffi::LEAVE => {
            for k in b.fx.hover(None) {
                if let Some((r, _)) = b.home_hits.iter().find(|(_, hh)| *hh == k) {
                    ffi::update(ffi::HOME, inflate(*r, 4.0));
                }
            }
        }
        ffi::PRESS => {
            b.blur_address();
            b.press = hit_at(b, x, y);
        }
        ffi::RELEASE => {
            let h = hit_at(b, x, y);
            if b.press.take() != h || h.is_none() {
                return;
            }
            let middle = button == 0x112;
            match h {
                Some(Hit::Bookmark(i)) => {
                    if let Some(bm) = b.bookmarks.get(i) {
                        let url = bm.url.clone();
                        if middle {
                            b.open_url_background(&url);
                        } else {
                            b.go(&url);
                        }
                    }
                }
                Some(Hit::Recent(i)) => {
                    if let Some((_, url)) = b.recent.get(i).cloned() {
                        if middle {
                            b.open_url_background(&url);
                        } else {
                            b.go(&url);
                        }
                    }
                }
                Some(Hit::News(i)) => {
                    let card = b.news.as_ref().and_then(|n| n.cards.get(i)).cloned();
                    if let Some(c) = card {
                        // A click on a recommendation weighs more in the profile.
                        b.worker.record(b.ctx.clone(), c.url.clone(), None, "news_click");
                        if let Some(t) = b.tabs.get_mut(b.active) {
                            t.recorded = c.url.clone();
                        }
                        b.go(&c.url);
                    }
                }
                Some(Hit::NewsRefresh) => b.refresh_news(),
                Some(Hit::Ask) => b.focus_address(),
                Some(Hit::AddBookmark) => {
                    let r = b.home_hits.iter().find(|(_, h)| *h == Hit::AddBookmark).map(|(r, _)| *r).unwrap_or_default();
                    b.add_at = (r.0, r.1 + crate::bar::CHROME_H, r.2, r.3);
                    b.open_panel(crate::popups::PanelKind::AddBookmark);
                }
                _ => {}
            }
        }
        ffi::SCROLL => {
            if b.home_scroll.by(y) {
                ffi::update_all(ffi::HOME);
            }
        }
        _ => {}
    }
}

impl Browser {
    /// A middle click on a bookmark: a new tab behind this one.
    pub fn open_url_background(&mut self, url: &str) {
        let keep = self.active;
        self.open_url(url, false);
        self.activate(keep);
    }
}
