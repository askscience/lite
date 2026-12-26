//! The page of articles: a head with the first one (For you, Saved), then rows in two
//! columns, or one in a narrow page: the picture, the title and "source · age". Episodes
//! get Play and Download buttons, a line shows how far one was heard. In Sources a
//! heading names the feed, folder or view. With no subscriptions the page is the welcome,
//! with starter feeds to subscribe to.

use chrono::Utc;
use lite_feeds_core::store::Item;
use lite_ui::button::{tool_button, IconButton, ICON};
use lite_ui::canvas::{clipped, fill_rrect};
use lite_ui::color::fade;
use lite_ui::head::{Content, HeadAction, Kind};
use lite_ui::text::baseline;
use lite_ui::{data, editorial, media, parts, theme, top, Canvas, Text, Weight, R};

use crate::images::{Fit, Req};
use crate::model::{self, Scope};
use crate::side::draw_picture;
use crate::{icons, t, Feeds, Hit, Tab};

/// The picture of a row and what is after it.
const THUMB: (f32, f32) = (74.0, 56.0);
pub const THUMB_FIT: Fit = Fit::Cover { w: 74, h: 56, round: 10 };
/// The small picture of a page that is scrolled.
pub const MINI_FIT: Fit = Fit::Cover { w: 32, h: 32, round: 8 };
const ROW_H: f32 = 74.0;
const ROW_GAP: f32 = 2.0;
const COL_GAP: f32 = 40.0;
/// Two columns from this width of the page on.
const TWO: f32 = 760.0;
/// Where a page with no head begins.
const PAGE_TOP: f32 = 76.0;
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

/// The page as laid out: positions from its top.
#[derive(Default)]
pub struct ListLay {
    /// The first article of the rows (1 when the head shows one), where they begin, how
    /// many columns and how wide.
    pub first: usize,
    pub y: f32,
    pub cols: usize,
    pub col_w: f32,
    pub height: f32,
    /// The heading, and the line of tags.
    pub title_y: Option<f32>,
    pub tags_y: f32,
    /// "The Lantern · 5 h" of every row.
    pub lines: Vec<String>,
    /// The welcome's text and where its suggestions start.
    pub empty_y: f32,
    pub empty_h: f32,
    pub suggest_y: f32,
}

impl ListLay {
    /// Where row `i` is in the page: (top, bottom). The one in the head is at the top.
    pub fn row_span(&self, i: usize) -> Option<(f32, f32)> {
        if i >= self.lines.len() {
            return None;
        }
        let Some(k) = i.checked_sub(self.first) else { return Some((0.0, self.y)) };
        let y = self.y + (k / self.cols.max(1)) as f32 * (ROW_H + ROW_GAP);
        Some((y, y + ROW_H))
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
    /// Whether the head shows the first article of the page.
    pub fn hero(&self) -> bool {
        self.tab != Tab::Sources && self.query.trim().is_empty() && !self.rows.is_empty()
    }

    /// What the head of the page shows of its first article.
    fn layout_hero(&mut self, w: f32) {
        let r = &self.rows[0];
        let eyebrow = [r.feed_title.as_str(), &model::format_when(&r.when, Utc::now())].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" · ");
        let title = if r.title.trim().is_empty() { t("plugin.feeds.untitled") } else { r.title.as_str() };
        let main = match &r.media {
            Some(m) => HeadAction::Pill("ui/play", t(if m.position > 0.0 && !m.played { "plugin.feeds.player.resume" } else { "plugin.feeds.player.play" }).into()),
            None => HeadAction::Pill("", t("plugin.feeds.notify.read").into()),
        };
        let mut actions = vec![main, HeadAction::Round("ui/pin", t(if r.starred { "plugin.feeds.action.unstar" } else { "plugin.feeds.action.star" }).into(), r.starred)];
        if !r.url.is_empty() {
            actions.push(HeadAction::Round("ui/link", t("plugin.feeds.action.openOriginal").into(), false));
        }
        let kind = if self.head_art().is_empty() { Kind::Plain } else { Kind::Right };
        self.head.x = 0.0;
        self.head.layout(&self.text, w, &Content { kind, eyebrow: &eyebrow, title, title_size: 32.0, sub: &r.excerpt, actions, ..Content::default() });
    }

    pub fn layout_list(&mut self) {
        let body = self.lay.body;
        let now = Utc::now();
        let in_feed = matches!(self.scope, Scope::Feed(_));
        let pad = self.pad();
        let room = body.2 - 2.0 * pad;
        let mut ll = ListLay { cols: if body.2 >= TWO { 2 } else { 1 }, ..ListLay::default() };
        ll.col_w = ((room - COL_GAP * (ll.cols - 1) as f32) / ll.cols as f32).max(40.0);
        ll.lines = self
            .rows
            .iter()
            .map(|r| {
                let mut bits: Vec<String> = Vec::new();
                if !in_feed && !r.feed_title.is_empty() {
                    bits.push(r.feed_title.clone());
                }
                bits.push(model::format_when_short(&r.when, now));
                bits.extend(r.media.as_ref().map(media_label).filter(|l| !l.is_empty()));
                bits.join(" · ")
            })
            .collect();
        // An open article has the head of the page.
        let hero = self.hero();
        let mut y = PAGE_TOP;
        if hero {
            if self.art.is_none() {
                self.layout_hero(body.2);
                self.hero_h = self.head.h;
            }
            ll.first = 1;
            y = self.hero_h + if self.lay.narrow { 4.0 } else { 6.0 };
        } else if !self.feeds.is_empty() {
            ll.title_y = Some(y);
            y += 34.0;
        }
        let row = if self.lay.tags { self.tags.row_h() } else { 0.0 };
        ll.tags_y = y + 4.0;
        if row > 0.0 {
            y += row + 10.0;
        }
        ll.y = y;
        ll.height = y + (self.rows.len() - ll.first.min(self.rows.len())).div_ceil(ll.cols) as f32 * (ROW_H + ROW_GAP) + 30.0;
        if self.rows.is_empty() {
            let (_, _, body_text) = self.empty_texts();
            ll.empty_y = y + 24.0;
            ll.empty_h = self.empty.layout(&self.text, body_text, room);
            ll.suggest_y = ll.empty_y + ll.empty_h + 16.0;
            ll.height = if self.feeds.is_empty() { ll.suggest_y + self.suggestions.len() as f32 * SUGGEST_H + 24.0 } else { ll.empty_y + ll.empty_h + 40.0 };
        }
        self.list = ll;
        self.list_scroll.layout(self.list.height, body.3);
        self.place_tags();
    }

    /// The line of tags where the scroll has it.
    pub fn place_tags(&mut self) {
        let b = self.lay.body;
        let pad = self.pad();
        let shown = self.lay.tags && self.tags.row_h() > 0.0;
        let y = b.1 + self.list.tags_y - self.list_scroll.offset();
        self.tags.place(&self.text, if shown { (b.0 + pad, y, b.2 - 2.0 * pad, self.tags.row_h()) } else { R::default() });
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
        let b = self.lay.body;
        let l = &self.list;
        let off = self.list_scroll.offset();
        let step = ROW_H + ROW_GAP;
        let from = ((off - l.y) / step).floor().max(0.0) as usize * l.cols.max(1) + l.first;
        let mut out = Vec::new();
        for i in from..self.rows.len() {
            let k = i - l.first;
            let y = b.1 + l.y + (k / l.cols) as f32 * step - off;
            if y > b.1 + b.3 {
                break;
            }
            out.push((i, (b.0 + self.pad() + (k % l.cols) as f32 * (l.col_w + COL_GAP), y, l.col_w, ROW_H)));
        }
        out
    }

    fn private_row(&self, r: &Row) -> bool {
        self.feeds.iter().find(|f| f.id == r.feed_id).is_some_and(|f| Feeds::private_feed(&f.url))
    }

    pub fn list_images(&self, reqs: &mut Vec<Req>) {
        if !self.lay.list || !self.settings.proxy_images {
            return;
        }
        for (i, _) in self.list_visible() {
            let r = &self.rows[i];
            if !r.image.is_empty() {
                reqs.push(Req { url: r.image.clone(), fit: THUMB_FIT, private_ok: self.private_row(r) });
            }
        }
    }

    /// The buttons of an episode's row in `r`: play, download.
    fn row_buttons(r: R) -> (R, R) {
        let (x, y) = (r.0 + r.2 - ICON, r.1 + (r.3 - ICON) / 2.0);
        ((x - ICON - 2.0, y, ICON, ICON), (x, y, ICON, ICON))
    }

    pub fn paint_list(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let b = self.lay.body;
        let off = self.list_scroll.offset();
        let hero = self.hero();
        // Hits first, from the layout alone. What is under the bar is not there to press.
        let seen = if self.barred() { (b.0, b.1 + top::H, b.2, b.3 - top::H) } else { b };
        let cut = |r: R| {
            let (y0, y1) = (r.1.max(seen.1), (r.1 + r.3).min(seen.1 + seen.3));
            (y1 > y0).then_some((r.0, y0, r.2, y1 - y0))
        };
        if hero {
            hits.extend(cut((b.0, b.1 - off, b.2, self.head.h)).map(|r| (r, Hit::Row(0))));
            for (i, r) in self.head.actions.iter().enumerate() {
                hits.extend(cut((r.0, r.1 + b.1 - off, r.2, r.3)).map(|r| (r, Hit::HeadAct(i as u8))));
            }
        }
        let vis = self.list_visible();
        for &(i, r) in &vis {
            hits.extend(cut(r).map(|r| (r, Hit::Row(i as u32))));
            if self.rows[i].media.is_some() {
                let (p, d) = Self::row_buttons(r);
                hits.extend(cut(p).map(|r| (r, Hit::RowPlay(i as u32))));
                hits.extend(cut(d).map(|r| (r, Hit::RowDownload(i as u32))));
            }
        }
        let welcome = self.rows.is_empty() && self.feeds.is_empty();
        let suggest = |i: usize, l: &ListLay, pad: f32| (b.0 + pad, b.1 + l.suggest_y + i as f32 * SUGGEST_H - off, b.2 - 2.0 * pad, SUGGEST_H);
        if welcome {
            for i in 0..self.suggestions.len() {
                let r = suggest(i, &self.list, self.pad());
                hits.extend(cut((r.0 + r.2 - 34.0, r.1 + 3.0, 34.0, 34.0)).map(|r| (r, Hit::Suggest(i as u16))));
            }
        }
        self.list_scroll.pane(cv, b);
        if !cv.visible(b.0, b.1, b.2, b.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        if hero {
            self.paint_head(cv, b.1 - off);
        } else {
            lite_ui::head::tone_down(cv, (b.0, b.1 - off, b.2, 330.0));
        }
        let pad = self.pad();
        if let Some(y) = self.list.title_y {
            let y = b.1 + y - off;
            let n = self.scope_unread();
            let title = if self.tab == Tab::ForYou { t("plugin.feeds.view.all").to_string() } else { self.scope_title() };
            let mut right = b.0 + b.2 - pad;
            if n > 0 && self.query.trim().is_empty() {
                right = parts::row_note(cv, &mut self.text, (b.0, y, b.2, 24.0), right, &n.to_string()) - 10.0;
            }
            media::heading(cv, &mut self.text, b.0 + pad, baseline(y, 24.0, 19.0), &title, right - b.0 - pad);
        }
        if self.rows.is_empty() {
            if !self.loaded {
                return;
            }
            let (icon, title, body) = self.empty_texts();
            let Feeds { empty, text, suggestions, fx, list, .. } = self;
            let r = (b.0 + pad, b.1 + list.empty_y - off, b.2 - 2.0 * pad, list.empty_h);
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
                let rr = suggest(i, list, pad);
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
                text.draw_fit(cv, &s.title, rr.0 + 28.0, baseline(rr.1, rr.3, 14.0), 14.0, Weight::Regular, fg, rr.2 - 28.0 - 44.0);
                let bx = rr.0 + rr.2 - 17.0;
                if s.subscribed {
                    tool_button(cv, bx, cy, 32.0, icons::check, accent, 0.0);
                } else if s.busy {
                    lite_ui::feedback::spinner(cv, bx, cy, 16.0, 0.0, muted);
                } else {
                    tool_button(cv, bx, cy, 32.0, icons::plus, fg, fx.get(Hit::Suggest(i as u16)));
                }
            }
            return;
        }
        let show_thumbs = self.settings.proxy_images;
        let saved = self.tab == Tab::Saved;
        let radius = th.round(10.0);
        let Feeds { rows, list, text, fx, images, .. } = self;
        let fit = THUMB_FIT.at(cv.scale());
        clipped(cv, b, |cv| {
            for &(i, r) in &vis {
                if !cv.visible(r.0 - 12.0, r.1, r.2 + 24.0, r.3) {
                    continue;
                }
                let row = &rows[i];
                data::row_ground(cv, (r.0 - parts::ROW_PAD, r.1, r.2 + 2.0 * parts::ROW_PAD, r.3), false, fx.get(Hit::Row(i as u32)));
                let tr = (r.0, r.1 + (r.3 - THUMB.1) / 2.0, THUMB.0, THUMB.1);
                match images.get(&(row.image.clone(), fit)).filter(|_| show_thumbs && !row.image.is_empty()) {
                    Some(pm) => draw_picture(cv, &pm, tr),
                    None => {
                        fill_rrect(cv, tr.0, tr.1, tr.2, tr.3, radius, th.color("palette.soft"));
                        let icon = if row.media.is_some() { icons::mic } else { icons::broadcast };
                        icon(cv, tr.0 + tr.2 / 2.0, tr.1 + tr.3 / 2.0, 20.0, muted);
                    }
                }
                let x = tr.0 + tr.2 + 14.0;
                let right = if row.media.is_some() { Feeds::row_buttons(r).0 .0 - 8.0 } else { r.0 + r.2 };
                let room = (right - x).max(10.0);
                let title = if row.title.trim().is_empty() { t("plugin.feeds.untitled") } else { row.title.as_str() };
                // As in every row of two lines; one that is read stands back.
                let line = theme::line(20.3);
                let y = r.1 + (r.3 - 2.0 * line) / 2.0;
                text.draw_fit(cv, title, x, baseline(y, line, 14.0), 14.0, Weight::Medium, if row.read && !saved { fade(fg, 0.72) } else { fg }, room);
                let star = if row.starred && !saved { 18.0 } else { 0.0 };
                let by = baseline(y + line, line, 14.0);
                let end = text.draw_fit(cv, &list.lines[i], x, by, parts::SMALL, Weight::Regular, muted, (room - star).max(0.0));
                if star > 0.0 {
                    lite_ui::icon::draw(cv, "ui/pin", end + 12.0, by - 4.5, 12.0, accent);
                }
                let Some(m) = &row.media else { continue };
                if !m.played && m.position > 0.0 && m.duration > 0 {
                    let frac = (m.position / m.duration as f64).clamp(0.0, 1.0) as f32;
                    lite_ui::feedback::progress(cv, (x, r.1 + r.3 - 9.0, room.min(300.0), 3.0), frac, false);
                }
                let (p, d) = Feeds::row_buttons(r);
                IconButton::new("ui/play").paint(cv, p, fx.get(Hit::RowPlay(i as u32)));
                let (icon, on) = match m.dl_state.as_str() {
                    "downloading" | "queued" => ("ui/stop", true),
                    "done" => ("ui/check", true),
                    "error" => ("ui/warning", false),
                    _ => ("ui/download", false),
                };
                let mut button = IconButton::new(icon);
                if on {
                    button = button.color(accent);
                } else if icon == "ui/warning" {
                    button = button.color(th.color("palette.danger"));
                }
                button.paint(cv, d, fx.get(Hit::RowDownload(i as u32)));
                if matches!(m.dl_state.as_str(), "downloading" | "queued") {
                    lite_ui::feedback::progress(cv, (d.0 + 4.0, d.1 + d.3 - 3.0, d.2 - 8.0, 2.0), m.dl_progress as f32, false);
                }
            }
        });
    }
}
