//! The article list: a bar with the scope's name (and Back while stacked),
//! then one row per article as in LiteAura: the meta line (the unread dot,
//! the feed, the age, an episode's length, a star), the title (bold while
//! unread, up to three lines), two lines of excerpt and a thumbnail; episodes
//! get Play and Download buttons. With no subscriptions the list is the
//! welcome, with starter feeds to subscribe to.

use chrono::Utc;
use lite_feeds_core::store::Item;
use lite_ui::button::tool_button;
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_rrect};
use lite_ui::color::fade;
use lite_ui::{data, editorial, panes, theme, Canvas, Text, Weight, R};

use crate::images::{Fit, Req};
use crate::model::{self, Scope};
use crate::side::draw_picture;
use crate::{icons, t, Feeds, Hit, Pane};

const PAD_X: f32 = 16.0;
const PAD_TOP: f32 = 10.0;
const PAD_BOTTOM: f32 = 11.0;
const THUMB: f32 = 64.0;
pub const THUMB_FIT: Fit = Fit::Cover { w: 64, h: 64, round: 8 };
const ACTIONS_W: f32 = 40.0;
const META: f32 = 10.5;
const META_H: f32 = 14.0;
const GAP: f32 = 3.0;
const TITLE: f32 = 14.0;
const TITLE_LH: f32 = 19.0;
const EXCERPT: f32 = 12.5;
const EXCERPT_LH: f32 = 17.0;
/// A welcome suggestion's row.
const SUGGEST_H: f32 = 40.0;

#[derive(Clone, Debug)]
pub struct Media {
    pub duration: i64,
    pub position: f64,
    pub played: bool,
    pub queue_pos: Option<i64>,
    pub dl_state: String,
    pub dl_progress: f64,
}

/// An article as the list shows it (the body stays in the database).
#[derive(Clone, Debug)]
pub struct Row {
    pub id: String,
    pub feed_id: String,
    pub feed_title: String,
    pub title: String,
    pub excerpt: String,
    pub image: String,
    pub when: String,
    pub sort_at: String,
    pub url: String,
    pub read: bool,
    pub starred: bool,
    pub media: Option<Media>,
}

impl Row {
    pub fn from_item(it: &Item) -> Row {
        Row {
            id: it.id.clone(),
            feed_id: it.feed_id.clone(),
            feed_title: it.feed_title.clone(),
            title: it.title.clone(),
            excerpt: it.excerpt(220),
            image: it.image_url.clone(),
            when: it.published_at.clone().unwrap_or_else(|| it.sort_at.clone()),
            sort_at: it.sort_at.clone(),
            url: it.url.clone(),
            read: it.read,
            starred: it.starred,
            media: it.is_media().then(|| Media {
                duration: it.duration,
                position: it.position,
                played: it.played,
                queue_pos: it.queue_pos,
                dl_state: it.download_state.clone(),
                dl_progress: it.download_progress,
            }),
        }
    }
}

/// A row as laid out.
#[derive(Clone, Debug, Default)]
pub struct RowLay {
    /// Top, from the top of the list's content.
    pub y: f32,
    pub h: f32,
    pub meta: String,
    pub title: Vec<String>,
    pub excerpt: Vec<String>,
}

#[derive(Default)]
pub struct ListLay {
    pub rows: Vec<RowLay>,
    pub height: f32,
    /// The welcome's text block height and where its suggestions start.
    pub empty_h: f32,
    pub suggest_y: f32,
}

impl ListLay {
    /// Where row `i` is in the content: (top, bottom).
    pub fn row_span(&self, i: usize) -> Option<(f32, f32)> {
        self.rows.get(i).map(|r| (r.y, r.y + r.h))
    }

    fn first_at(&self, y: f32) -> usize {
        self.rows.partition_point(|r| r.y + r.h <= y)
    }
}

/// `s` wrapped in `max` px, at most `lines` lines (the last one cut with an ellipsis).
pub fn clamp_lines(text: &Text, s: &str, size: f32, w: Weight, max: f32, lines: usize) -> Vec<String> {
    let mut spans = Vec::new();
    text.wrap(s, size, w, max, &mut spans);
    let mut out: Vec<String> = spans.iter().take(lines).map(|&(a, b)| s[a..b].trim_end().to_string()).collect();
    if spans.len() > lines && lines > 0 {
        let rest = s[spans[lines - 1].0..].trim();
        if let Some(last) = out.last_mut() {
            *last = text.fit(rest, size, w, max);
        }
    }
    out
}

/// What the length of an episode reads: played, time left, or its length.
pub fn media_label(m: &Media) -> String {
    if m.played {
        t("plugin.feeds.episode.played").to_string()
    } else if m.position > 0.0 {
        model::remaining_label(m.duration, m.position)
    } else {
        model::duration_label(m.duration)
    }
}

impl Feeds {
    pub fn layout_list(&mut self) {
        let body = self.lay.list_body;
        let now = Utc::now();
        let in_feed = matches!(self.scope, Scope::Feed(_));
        let mut y = 0.0;
        let mut rows = Vec::with_capacity(self.rows.len());
        for r in &self.rows {
            let mut room = body.2 - 2.0 * PAD_X;
            if !r.image.is_empty() {
                room -= THUMB + 12.0;
            }
            if r.media.is_some() {
                room -= ACTIONS_W - 8.0;
            }
            let room = room.max(40.0);
            let mut bits: Vec<String> = Vec::new();
            if !in_feed && !r.feed_title.is_empty() {
                bits.push(r.feed_title.clone());
            }
            bits.push(model::format_when(&r.when, now));
            if let Some(m) = &r.media {
                let l = media_label(m);
                if !l.is_empty() {
                    bits.push(l);
                }
            }
            let title = if r.title.trim().is_empty() { t("plugin.feeds.untitled") } else { r.title.as_str() };
            let weight = if r.read { Weight::Regular } else { Weight::Medium };
            let title = clamp_lines(&self.text, title, TITLE, weight, room, 3);
            let excerpt = if r.excerpt.is_empty() { Vec::new() } else { clamp_lines(&self.text, &r.excerpt, EXCERPT, Weight::Regular, room, 2) };
            let mut h = PAD_TOP + META_H + GAP + title.len() as f32 * lite_ui::theme::line(TITLE_LH);
            if !excerpt.is_empty() {
                h += GAP + excerpt.len() as f32 * lite_ui::theme::line(EXCERPT_LH);
            }
            if r.media.as_ref().is_some_and(|m| !m.played && m.position > 0.0) {
                h += 6.0;
            }
            h += PAD_BOTTOM;
            if !r.image.is_empty() {
                h = h.max(PAD_TOP + THUMB + PAD_BOTTOM);
            }
            if r.media.is_some() {
                h = h.max(PAD_TOP + 2.0 * 34.0 + PAD_BOTTOM);
            }
            let h = h.round();
            rows.push(RowLay { y, h, meta: bits.join(" · "), title, excerpt });
            y += h;
        }
        let mut ll = ListLay { rows, height: y, ..ListLay::default() };
        if self.rows.is_empty() {
            let (_, _, body_text) = self.empty_texts();
            ll.empty_h = self.empty.layout(&self.text, body_text, body.2 - 32.0);
            ll.suggest_y = 40.0 + ll.empty_h + 16.0;
            ll.height = if self.feeds.is_empty() { ll.suggest_y + self.suggestions.len() as f32 * SUGGEST_H + 24.0 } else { ll.empty_h + 80.0 };
        }
        self.list_scroll.layout(ll.height, body.3);
        self.list = ll;
    }

    /// The empty list's icon, title and text for the scope.
    fn empty_texts(&self) -> (&'static str, &'static str, &'static str) {
        if self.feeds.is_empty() {
            return ("ui/broadcast", t("plugin.feeds.empty.welcome"), t("plugin.feeds.empty.welcomeBody"));
        }
        if !self.query.trim().is_empty() {
            return ("ui/search", t("plugin.feeds.empty.noMatch"), t("plugin.feeds.empty.noMatchBody"));
        }
        let (title, body) = match &self.scope {
            Scope::View("unread") => ("plugin.feeds.empty.unread", "plugin.feeds.empty.unreadBody"),
            Scope::View("starred") => ("plugin.feeds.empty.starred", "plugin.feeds.empty.starredBody"),
            Scope::View("queue") => ("plugin.feeds.empty.queue", "plugin.feeds.empty.queueBody"),
            Scope::View("downloads") => ("plugin.feeds.empty.downloads", "plugin.feeds.empty.downloadsBody"),
            Scope::View("podcasts") => ("plugin.feeds.empty.podcasts", "plugin.feeds.empty.podcastsBody"),
            _ => ("plugin.feeds.empty.items", "plugin.feeds.empty.itemsBody"),
        };
        let icon = if matches!(self.scope, Scope::View("unread")) { "ui/check" } else { "ui/list" };
        (icon, t(title), t(body))
    }

    /// The rows on screen: (index, rectangle).
    fn list_visible(&self) -> Vec<(usize, R)> {
        let b = self.lay.list_body;
        let off = self.list_scroll.offset();
        let mut out = Vec::new();
        for (i, l) in self.list.rows.iter().enumerate().skip(self.list.first_at(off)) {
            let y = b.1 + l.y - off;
            if y > b.1 + b.3 {
                break;
            }
            out.push((i, (b.0, y, b.2, l.h)));
        }
        out
    }

    pub fn list_images(&self, reqs: &mut Vec<Req>) {
        if !self.panes.shows(Pane::List) || !self.settings.proxy_images {
            return;
        }
        for (i, _) in self.list_visible() {
            let r = &self.rows[i];
            if !r.image.is_empty() {
                let private_ok = self.feeds.iter().find(|f| f.id == r.feed_id).is_some_and(|f| Feeds::private_feed(&f.url));
                reqs.push(Req { url: r.image.clone(), fit: THUMB_FIT, private_ok });
            }
        }
    }

    /// The rectangles of the episode buttons of a row in `r`: play, download.
    fn row_buttons(r: R) -> (R, R) {
        let cx = r.0 + r.2 - 8.0 - 16.0;
        let cy = r.1 + r.3 / 2.0;
        ((cx - 16.0, cy - 34.0, 32.0, 32.0), (cx - 16.0, cy + 2.0, 32.0, 32.0))
    }

    pub fn paint_list(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let l = self.lay.list;
        let b = self.lay.list_body;
        let stacked = self.lay.stacked;
        // Hits first, from the layout alone.
        let bar = self.lay.list_bar;
        if stacked {
            hits.push(((bar.0 + 4.0, bar.1 + 7.0, 44.0, 32.0), Hit::Back(Pane::List)));
        }
        let vis = self.list_visible();
        for &(i, r) in &vis {
            let top = r.1.max(b.1);
            let bottom = (r.1 + r.3).min(b.1 + b.3);
            if bottom <= top {
                continue;
            }
            hits.push(((r.0, top, r.2, bottom - top), Hit::Row(i as u32)));
            if self.rows[i].media.is_some() {
                let (p, d) = Self::row_buttons(r);
                for (rr, h) in [(p, Hit::RowPlay(i as u32)), (d, Hit::RowDownload(i as u32))] {
                    if rr.1 >= b.1 && rr.1 + rr.3 <= b.1 + b.3 {
                        hits.push((rr, h));
                    }
                }
            }
        }
        if self.rows.is_empty() && self.feeds.is_empty() {
            let off = self.list_scroll.offset();
            for i in 0..self.suggestions.len() {
                let y = b.1 + self.list.suggest_y + i as f32 * SUGGEST_H - off;
                let rr = (b.0 + b.2 - 16.0 - 34.0, y + 3.0, 34.0, 34.0);
                if rr.1 >= b.1 && rr.1 + rr.3 <= b.1 + b.3 {
                    hits.push((rr, Hit::Suggest(i as u16)));
                }
            }
        }
        if !cv.visible(l.0, l.1, l.2, l.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        // The bar.
        if cv.visible(bar.0, bar.1, bar.2, bar.3) {
            let mut x = bar.0 + 16.0;
            if stacked {
                panes::back_button(cv, bar.0 + 26.0, bar.1 + BAR_MID, self.fx.get(Hit::Back(Pane::List)));
                x = bar.0 + 52.0;
            }
            let title = self.scope_title();
            let n = self.scope_unread();
            let mut right = bar.0 + bar.2 - 16.0;
            if n > 0 {
                right = self.text.draw_right(cv, &n.to_string(), right, (bar.1 + BAR_MID + 11.0 * 0.36).round(), 11.0, Weight::Mono, muted) - 10.0;
            }
            self.text.draw_fit(cv, &title, x, (bar.1 + BAR_MID + 15.0 * 0.36).round(), 15.0, Weight::Medium, fg, (right - x).max(0.0));
            editorial::hairline(cv, bar.0, bar.1 + bar.3 - 1.0, bar.2);
        }
        if !cv.visible(b.0, b.1, b.2, b.3) {
            return;
        }
        if self.rows.is_empty() {
            if !self.loaded {
                return;
            }
            let (icon, title, body) = self.empty_texts();
            let off = self.list_scroll.offset();
            let welcome = self.feeds.is_empty();
            let Feeds { empty, text, suggestions, fx, list, .. } = self;
            clipped(cv, b, |cv| {
                let r = (b.0 + 16.0, b.1 + 40.0 - off, b.2 - 32.0, list.empty_h);
                let icon_fn: lite_ui::icons::IconFn = match icon {
                    "ui/broadcast" => icons::broadcast,
                    "ui/search" => icons::search,
                    "ui/check" => icons::check,
                    _ => lite_ui::icons::list,
                };
                empty.paint(cv, text, r, icon_fn, title, body);
                if !welcome {
                    return;
                }
                for (i, s) in suggestions.iter().enumerate() {
                    let y = b.1 + list.suggest_y + i as f32 * SUGGEST_H - off;
                    let rr = (b.0 + 16.0, y, b.2 - 32.0, SUGGEST_H);
                    if !cv.visible(rr.0, rr.1, rr.2, rr.3) {
                        continue;
                    }
                    if i > 0 {
                        editorial::hairline(cv, rr.0, rr.1, rr.2);
                    }
                    let cy = rr.1 + rr.3 / 2.0;
                    if s.podcast {
                        icons::mic(cv, rr.0 + 8.0, cy, 16.0, muted);
                    } else {
                        icons::broadcast(cv, rr.0 + 8.0, cy, 16.0, muted);
                    }
                    text.draw_fit(cv, &s.title, rr.0 + 28.0, (cy + 13.5 * 0.36).round(), 13.5, Weight::Regular, fg, rr.2 - 28.0 - 44.0);
                    let bx = rr.0 + rr.2 - 17.0;
                    let h = fx.get(Hit::Suggest(i as u16));
                    if s.subscribed {
                        tool_button(cv, bx, cy, 32.0, icons::check, accent, 0.0);
                    } else if s.busy {
                        lite_ui::feedback::spinner(cv, bx, cy, 16.0, 0.0, muted);
                    } else {
                        tool_button(cv, bx, cy, 32.0, icons::plus, fg, h);
                    }
                }
            });
            return;
        }
        let current = self.art.as_ref().map(|a| a.item.id.clone());
        let sel = data::selected_fill();
        let line = th.color("control.separator");
        let danger = th.color("palette.danger");
        let show_thumbs = self.settings.proxy_images;
        let Feeds { rows, list, text, fx, images, list_scroll, .. } = self;
        clipped(cv, b, |cv| {
            for &(i, r) in &vis {
                if !cv.visible(r.0, r.1, r.2, r.3) {
                    continue;
                }
                let row = &rows[i];
                let ll = &list.rows[i];
                if current.as_deref() == Some(row.id.as_str()) {
                    fill_rect(cv, r.0, r.1, r.2, r.3, sel);
                } else {
                    lite_ui::widgets::highlight(cv, r, 0.0, 0.06, fx.get(Hit::Row(i as u32)));
                }
                fill_rect(cv, r.0, r.1 + r.3 - 1.0, r.2, 1.0, line);
                let x = r.0 + PAD_X;
                let mut right = r.0 + r.2 - PAD_X;
                if row.media.is_some() {
                    right = r.0 + r.2 - ACTIONS_W - 8.0;
                }
                // The thumbnail.
                if !row.image.is_empty() {
                    let tr = (right - THUMB, r.1 + PAD_TOP, THUMB, THUMB);
                    match images.get(&(row.image.clone(), THUMB_FIT)).filter(|_| show_thumbs) {
                        Some(pm) => draw_picture(cv, &pm, tr),
                        None => fill_rrect(cv, tr.0, tr.1, tr.2, tr.3, 8.0, theme::current().color("control.search")),
                    }
                    right -= THUMB + 12.0;
                }
                let room = (right - x).max(10.0);
                // The meta line: the unread dot, the text, a star.
                let my = r.1 + PAD_TOP + META_H / 2.0;
                if !row.read {
                    fill_circle(cv, x + 3.5, my, 3.5, accent);
                }
                let mx = x + 7.0 + 6.0;
                let star = if row.starred { 18.0 } else { 0.0 };
                let end = text.draw_fit(cv, &ll.meta, mx, (my + META * 0.36).round(), META, Weight::Mono, muted, (room - 13.0 - star).max(0.0));
                if row.starred {
                    icons::star(cv, end + 12.0, my, 12.0, accent);
                }
                // Title and excerpt.
                let mut y = r.1 + PAD_TOP + META_H + GAP;
                let (weight, color) = if row.read { (Weight::Regular, fade(fg, 0.78)) } else { (Weight::Medium, fg) };
                for s in &ll.title {
                    text.draw(cv, s, x, (y + lite_ui::theme::line(TITLE_LH) / 2.0 + TITLE * 0.36).round(), TITLE, weight, color);
                    y += lite_ui::theme::line(TITLE_LH);
                }
                if !ll.excerpt.is_empty() {
                    y += GAP;
                    for s in &ll.excerpt {
                        text.draw(cv, s, x, (y + lite_ui::theme::line(EXCERPT_LH) / 2.0 + EXCERPT * 0.36).round(), EXCERPT, Weight::Regular, muted);
                        y += lite_ui::theme::line(EXCERPT_LH);
                    }
                }
                // An episode: progress, then Play and Download.
                if let Some(m) = &row.media {
                    if !m.played && m.position > 0.0 && m.duration > 0 {
                        let frac = (m.position / m.duration as f64).clamp(0.0, 1.0) as f32;
                        fill_rrect(cv, x, y + 3.0, room, 3.0, 1.5, line);
                        fill_rrect(cv, x, y + 3.0, (room * frac).max(3.0), 3.0, 1.5, accent);
                    }
                    let (p, d) = Feeds::row_buttons(r);
                    tool_button(cv, p.0 + 16.0, p.1 + 16.0, 32.0, icons::play, fg, fx.get(Hit::RowPlay(i as u32)));
                    let (icon, color): (lite_ui::icons::IconFn, _) = match m.dl_state.as_str() {
                        "downloading" | "queued" => (icons::stop, accent),
                        "done" => (icons::check, accent),
                        "error" => (icons::warning, danger),
                        _ => (icons::download, fg),
                    };
                    tool_button(cv, d.0 + 16.0, d.1 + 16.0, 32.0, icon, color, fx.get(Hit::RowDownload(i as u32)));
                    if matches!(m.dl_state.as_str(), "downloading" | "queued") {
                        // The progress as a ring's arc around the stop button.
                        lite_ui::feedback::progress(cv, (d.0 + 4.0, d.1 + d.3 - 3.0, d.2 - 8.0, 2.0), m.dl_progress as f32, false);
                    }
                }
            }
        });
        if list_scroll.scrolls() {
            list_scroll.paint_bar(cv, b);
        }
    }
}

/// The middle of a pane bar, from its top.
pub const BAR_MID: f32 = crate::BAR / 2.0;
