//! The start page: the date, the bookmarks as tiles and the related news,
//! drawn with lite-ui (LiteAura drew it as a sandboxed HTML document). A start
//! page costs no web page at all: a tab only gets a Qt WebEngine view when it
//! goes somewhere.

use lite_ui::canvas::fill_rrect;
use lite_ui::geom::inside;
use lite_ui::{data, editorial, feedback, i18n, theme, widgets, Canvas, Text, Weight, R};

use crate::bar::Hit;
use crate::ffi;
use crate::state::Browser;

const TILE: f32 = 56.0;
const CELL_W: f32 = 92.0;
const CELL_H: f32 = 92.0;
const NEWS_ROW: f32 = 78.0;
const MAX_W: f32 = 860.0;

fn col(k: &str) -> lite_ui::tiny_skia::Color {
    theme::current().color(k)
}

/// The content column: centred, at most `MAX_W` wide.
fn column(b: &Browser) -> (f32, f32) {
    let pad = if b.compact() { 14.0 } else { 28.0 };
    let w = (b.w - 2.0 * pad).min(MAX_W);
    (((b.w - w) / 2.0).round(), w)
}

fn date_line() -> String {
    use chrono::Datelike;
    let now = chrono::Local::now();
    let days: Vec<&str> = i18n::t("lite.browser.weekdays").split(',').collect();
    let months: Vec<&str> = i18n::t("lite.browser.months").split(',').collect();
    let day = days.get(now.weekday().num_days_from_monday() as usize).copied().unwrap_or("");
    let month = months.get(now.month0() as usize).copied().unwrap_or("");
    i18n::tf("lite.browser.date", &[("weekday", day), ("day", &now.day().to_string()), ("month", month)])
}

pub fn paint(b: &mut Browser, cv: &mut Canvas) {
    let (w, h) = (cv.width() as f32, cv.height() as f32);
    lite_ui::hosted::fill_body(cv, col("palette.panel"));
    b.home_hits.clear();
    let (x0, cw) = column(b);
    let off = b.home_scroll.offset();
    let mut y = 28.0 - off;
    let fg = col("palette.text");
    let muted = col("palette.muted");
    let incognito = b.tab().is_some_and(|t| t.incognito);
    editorial::eyebrow(cv, &mut b.text, x0, y, &date_line().to_uppercase(), None);
    y += 26.0;
    if incognito {
        b.text.draw_fit(cv, i18n::t("plugin.browser.tabs.newIncognito"), x0, y + 18.0, 20.0, Weight::Medium, fg, cw);
        y += 34.0;
    }
    // Bookmarks, then the sites of the latest visits (one row), as tiles.
    let cols = ((cw / CELL_W).floor() as usize).max(1);
    if !b.bookmarks.is_empty() {
        let rows = b.bookmarks.len().div_ceil(cols).min(3);
        let shown = (rows * cols).min(b.bookmarks.len());
        for i in 0..shown {
            let (c, r) = (i % cols, i / cols);
            let cell = (x0 + c as f32 * CELL_W, y + r as f32 * CELL_H, CELL_W, CELL_H);
            b.home_hits.push((cell, Hit::Bookmark(i)));
            let bm = &b.bookmarks[i];
            let host = host_of(&bm.url);
            let name = bm.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| host.clone());
            let hover = b.fx.get(Hit::Bookmark(i));
            tile(cv, &mut b.text, cell, &host, &name, hover);
        }
        y += rows as f32 * CELL_H + 18.0;
    }
    if !incognito && !b.recent.is_empty() {
        editorial::eyebrow(cv, &mut b.text, x0, y + 4.0, &i18n::t("lite.browser.recentSites").to_uppercase(), None);
        y += 18.0;
        let shown = cols.min(b.recent.len());
        for i in 0..shown {
            let cell = (x0 + i as f32 * CELL_W, y, CELL_W, CELL_H);
            b.home_hits.push((cell, Hit::Recent(i)));
            let host = b.recent[i].0.clone();
            let hover = b.fx.get(Hit::Recent(i));
            tile(cv, &mut b.text, cell, &host, &host, hover);
        }
        y += CELL_H + 18.0;
    }
    // News.
    let news_on = b.settings.news && !incognito;
    if news_on {
        let label = i18n::t("plugin.browser.home.news");
        editorial::eyebrow(cv, &mut b.text, x0, y + 4.0, &label.to_uppercase(), None);
        // Refresh, a grey pill at the end of the heading.
        let rl = if b.news_loading { i18n::t("plugin.browser.home.refreshing") } else { i18n::t("plugin.browser.home.refresh") };
        let pw = b.text.width(rl, 12.0, Weight::Medium) + 26.0;
        let pr = (x0 + cw - pw, y - 10.0, pw, 26.0);
        b.home_hits.push((pr, Hit::NewsRefresh));
        fill_rrect(cv, pr.0, pr.1, pr.2, pr.3, 13.0, col("control.button_secondary"));
        widgets::highlight(cv, pr, 13.0, 0.10, b.fx.get(Hit::NewsRefresh));
        b.text.draw_center(cv, rl, pr.0 + pr.2 / 2.0, pr.1 + 17.0, 12.0, Weight::Medium, fg);
        y += 26.0;
        let cards = b.news.as_ref().map(|n| n.cards.clone()).unwrap_or_default();
        if cards.is_empty() {
            let (title, body) = if b.news_loading {
                (i18n::t("plugin.browser.status.loadingRecommendations"), "")
            } else if b.news.as_ref().is_some_and(|n| n.error.is_some()) {
                (i18n::t("plugin.browser.home.loadFailed"), i18n::t("plugin.browser.home.emptyRetry"))
            } else {
                (i18n::t("plugin.browser.home.emptyTitle"), i18n::t("plugin.browser.home.emptyBody"))
            };
            if b.news_loading {
                feedback::spinner(cv, x0 + 8.0, y + 20.0, 14.0, feedback::spinner_angle(lite_ui::anim::now().elapsed()), muted);
                b.text.draw_fit(cv, title, x0 + 26.0, y + 25.0, 13.0, Weight::Regular, muted, cw - 26.0);
            } else {
                b.text.draw_fit(cv, title, x0, y + 24.0, 15.0, Weight::Medium, fg, cw);
                b.text.draw_fit(cv, body, x0, y + 46.0, 13.0, Weight::Regular, muted, cw);
            }
            y += 70.0;
        } else {
            if let Some(n) = &b.news {
                let why = if n.sites.is_empty() { i18n::t("plugin.browser.home.recentSearches") } else { i18n::t("plugin.browser.home.searchesAndSites") };
                b.text.draw_fit(cv, why, x0, y + 8.0, 12.0, Weight::Regular, muted, cw);
                y += 20.0;
            }
            for (i, card) in cards.iter().enumerate() {
                let row = (x0, y, cw, NEWS_ROW);
                b.home_hits.push((row, Hit::News(i)));
                if cv.visible(row.0, row.1, row.2, row.3) {
                    widgets::highlight(cv, row, 10.0, 0.06, b.fx.get(Hit::News(i)));
                    editorial::hairline(cv, row.0, row.1, row.2);
                    let tile = (row.0 + 4.0, row.1 + 11.0, 56.0, 56.0);
                    fill_rrect(cv, tile.0, tile.1, tile.2, tile.3, 10.0, col("control.button_secondary"));
                    let letter: String = card.source.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                    b.text.draw_center(cv, &letter, tile.0 + 28.0, tile.1 + 36.0, 20.0, Weight::Medium, data::avatar_color(&card.source));
                    let tx = tile.0 + 56.0 + 14.0;
                    let tw = cw - (tx - x0) - 8.0;
                    let mut meta = card.source.to_uppercase();
                    if let Some(age) = card.age.as_deref().filter(|a| !a.is_empty()) {
                        meta.push_str(" \u{00b7} ");
                        meta.push_str(&age.to_uppercase());
                    }
                    if !card.topic.is_empty() {
                        meta.push_str(" \u{00b7} ");
                        meta.push_str(&card.topic.to_uppercase());
                    }
                    b.text.draw_fit(cv, &meta, tx, row.1 + 22.0, 10.0, Weight::Mono, muted, tw);
                    b.text.draw_fit(cv, &card.title, tx, row.1 + 42.0, 14.5, Weight::Medium, fg, tw);
                    b.text.draw_fit(cv, &card.snippet, tx, row.1 + 61.0, 12.5, Weight::Regular, muted, tw);
                }
                y += NEWS_ROW;
            }
        }
    }
    y += 24.0;
    let content = y + off;
    b.home_h = content;
    b.home_scroll.layout(content, h);
    if b.home_scroll.scrolls() {
        b.home_scroll.paint_bar(cv, (w - 8.0, 4.0, 4.0, h - 8.0));
    }
    // The toast of the start page.
    if b.toast.shown() {
        b.toast.place(&b.text, w, h);
        b.toast.paint(cv, &mut b.text);
    }
}

fn host_of(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string())).unwrap_or_default()
}

/// A site tile: its initial on a rounded square, its name under it.
fn tile(cv: &mut Canvas, text: &mut Text, cell: R, host: &str, name: &str, hover: f32) {
    if !cv.visible(cell.0, cell.1, cell.2, cell.3) {
        return;
    }
    widgets::highlight(cv, cell, 12.0, 0.08, hover);
    let tx = cell.0 + (CELL_W - TILE) / 2.0;
    let ty = cell.1 + 6.0;
    fill_rrect(cv, tx, ty, TILE, TILE, 14.0, col("control.button_secondary"));
    let letter: String = host.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into());
    text.draw_center(cv, &letter, tx + TILE / 2.0, ty + TILE / 2.0 + 8.0, 22.0, Weight::Medium, data::avatar_color(host));
    let caption = name.to_uppercase();
    let cap = text.fit(&caption, 10.0, Weight::Mono, CELL_W - 8.0);
    text.draw_center(cv, &cap, cell.0 + CELL_W / 2.0, ty + TILE + 18.0, 10.0, Weight::Mono, col("palette.muted"));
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
                    ffi::update(ffi::HOME, lite_ui::geom::inflate(*r, 2.0));
                }
            }
            ffi::cursor(ffi::HOME, if h.is_some() { ffi::C_HAND } else { ffi::C_ARROW });
        }
        ffi::LEAVE => {
            for k in b.fx.hover(None) {
                if let Some((r, _)) = b.home_hits.iter().find(|(_, hh)| *hh == k) {
                    ffi::update(ffi::HOME, lite_ui::geom::inflate(*r, 2.0));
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
