//! The reader: the article bar (Star, Read or unread, Open original, Load the
//! full article; for an episode Up next and Download) and the article as in
//! LiteAura's `feeds-doc`: at most 740 px wide and centred, the feed's name as
//! an eyebrow, the title, author and date, an episode card, then the body as
//! `lite_ui::richtext` (16 px). Pictures come from the pictures worker at the
//! size drawn; until then (or with pictures off) a placeholder holds their place.

use std::collections::HashMap;

use lite_feeds_core::store::Item;
use lite_ui::button::{Button, ButtonKind};
use lite_ui::canvas::{clipped, fill_rrect};
use lite_ui::richtext::{self, Block, Doc, Layout};
use lite_ui::{editorial, panes, theme, Canvas, Weight, R};

use crate::images::{Fit, Req};
use crate::list::{clamp_lines, media_label, Media, Row, BAR_MID};
use crate::model;
use crate::side::draw_picture;
use crate::{icons, t, Bar, Feeds, Hit, Pane};

/// Body text size (LiteAura: 16 px).
pub const BASE: f32 = 16.0;
const MAX_COL: f32 = 740.0;
const CARD_H: f32 = 96.0;
const ART: f32 = 72.0;
pub const ART_FIT: Fit = Fit::Cover { w: 72, h: 72, round: 8 };

pub struct Article {
    pub item: Item,
    pub doc: Doc,
    pub has_text: bool,
    /// The full text is being fetched.
    pub extracting: bool,
    pub lay: Layout,
    /// The column width `lay` was made for (0: not laid out).
    pub lay_col: f32,
    pub head: Head,
}

/// The article's header, laid out; positions from the top of the content.
#[derive(Default)]
pub struct Head {
    /// The column's left edge, from the pane's.
    pub x: f32,
    pub col: f32,
    pub title: Vec<String>,
    pub title_size: f32,
    pub title_y: f32,
    pub meta: String,
    pub meta_y: f32,
    /// The episode card.
    pub card: Option<R>,
    pub info: String,
    pub content_y: f32,
    pub height: f32,
}

fn doc_of(it: &Item) -> Doc {
    let base = if it.url.is_empty() { it.feed_site.as_str() } else { it.url.as_str() };
    article::to_doc(it.body_html(), base)
}

use crate::article;

impl Article {
    pub fn new(item: Item) -> Article {
        let doc = doc_of(&item);
        Article { has_text: !doc.is_empty(), doc, item, extracting: false, lay: Layout::default(), lay_col: 0.0, head: Head::default() }
    }

    /// The same article read again (its flags changed, or its full text arrived).
    pub fn update_item(&mut self, it: Item) {
        if it.body_html() != self.item.body_html() {
            *self = Article { extracting: self.extracting, ..Article::new(it) };
        } else {
            self.item = it;
        }
    }

    /// Gives the pictures their natural sizes, once known. True when one changed.
    pub fn apply_sizes(&mut self, sizes: &HashMap<String, (u32, u32)>) -> bool {
        let mut changed = false;
        for b in &mut self.doc.blocks {
            if let Block::Image { index, w, h, .. } = b {
                if let Some(&(nw, nh)) = self.doc.images.get(*index as usize).and_then(|u| sizes.get(u)) {
                    if (*w, *h) != (nw, nh) {
                        (*w, *h) = (nw, nh);
                        changed = true;
                    }
                }
            }
        }
        if changed {
            self.lay_col = 0.0;
        }
        changed
    }

    pub fn media(&self) -> Option<Media> {
        Row::from_item(&self.item).media
    }
}

impl Feeds {
    pub fn layout_article(&mut self) {
        let b = self.lay.art_body;
        let Some(a) = &mut self.art else {
            self.art_scroll.layout(0.0, b.3);
            return;
        };
        let pad = (b.2 * 0.05).clamp(16.0, 48.0);
        let col = (b.2 - 2.0 * pad).clamp(120.0, MAX_COL).floor();
        let mut h = Head { x: ((b.2 - col) / 2.0).round(), col, ..Head::default() };
        let mut y = 10.0 + 14.0 + 8.0;
        h.title_size = (b.2 * 0.042).clamp(22.0, 30.0).round();
        let title = if a.item.title.trim().is_empty() { t("plugin.feeds.untitled") } else { a.item.title.as_str() };
        h.title = clamp_lines(&self.text, title, h.title_size, Weight::Medium, col, 12);
        h.title_y = y;
        y += h.title.len() as f32 * (h.title_size * 1.2).round();
        let date = model::format_full_date(a.item.published_at.as_deref().unwrap_or(&a.item.sort_at));
        h.meta = [a.item.author.trim(), date.as_str()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" · ").to_uppercase();
        if !h.meta.is_empty() {
            y += 8.0;
            h.meta_y = y;
            y += 14.0;
        }
        if let Some(m) = Row::from_item(&a.item).media {
            y += 18.0;
            h.card = Some((h.x, y, col, CARD_H));
            h.info = media_label(&m);
            y += CARD_H;
        }
        y += 22.0;
        h.content_y = y;
        if a.lay_col != col {
            a.lay = richtext::layout(&a.doc, BASE, col, &self.text);
            a.lay_col = col;
        }
        let body_h = if a.has_text { a.lay.height } else { 28.0 };
        h.height = (y + body_h + 72.0).ceil();
        a.head = h;
        self.art_scroll.layout(a.head.height, b.3);
    }

    pub fn article_images(&self, reqs: &mut Vec<Req>) {
        if !self.panes.shows(Pane::Article) {
            return;
        }
        let Some(a) = &self.art else { return };
        let b = self.lay.art_body;
        let off = self.art_scroll.offset();
        let private_ok = self.feeds.iter().find(|f| f.id == a.item.feed_id).is_some_and(|f| Feeds::private_feed(&f.url));
        if let Some(card) = a.head.card {
            let img = if a.item.image_url.is_empty() { a.item.feed_icon.clone() } else { a.item.image_url.clone() };
            if !img.is_empty() && card.1 - off < b.3 {
                reqs.push(Req { url: img, fit: ART_FIT, private_ok });
            }
        }
        if !self.settings.proxy_images {
            return;
        }
        let top = off - b.3;
        let bottom = off + 2.0 * b.3;
        for (index, r) in a.lay.images() {
            let y = a.head.content_y + r.1;
            if y + r.3 < top || y > bottom {
                continue;
            }
            if let Some(url) = a.doc.images.get(index as usize) {
                reqs.push(Req { url: url.clone(), fit: Fit::Width { room: a.head.col as u32, base: BASE as u32 }, private_ok });
            }
        }
    }

    pub fn paint_article(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let area = self.lay.art;
        let bar = self.lay.art_bar;
        let b = self.lay.art_body;
        let stacked = self.lay.stacked;
        if stacked {
            hits.push(((bar.0 + 4.0, bar.1 + 7.0, 44.0, 32.0), Hit::Back(Pane::Article)));
        }
        for (r, a) in self.art_bar.hits() {
            hits.push((r, a.map(Hit::Act).unwrap_or(Hit::More(Bar::Article))));
        }
        let off = self.art_scroll.offset();
        if let Some(a) = &self.art {
            hits.push((b, Hit::ArtText));
            if let Some(c) = a.head.card {
                let pr = Self::play_rect(c, &self.text, a.item.position > 0.0 && !a.item.played);
                let pr = (b.0 + pr.0, b.1 + pr.1 - off, pr.2, pr.3);
                if pr.1 >= b.1 && pr.1 + pr.3 <= b.1 + b.3 {
                    hits.push((pr, Hit::EpisodePlay));
                }
            }
        }
        if !cv.visible(area.0, area.1, area.2, area.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        if cv.visible(bar.0, bar.1, bar.2, bar.3) {
            if stacked {
                panes::back_button(cv, bar.0 + 26.0, bar.1 + BAR_MID, self.fx.get(Hit::Back(Pane::Article)));
            }
            let acts = self.art_actions();
            let fx = &self.fx;
            self.art_bar.paint(cv, &mut self.text, &acts, |a| fx.get(Hit::Act(a)), fx.get(Hit::More(Bar::Article)));
            editorial::hairline(cv, bar.0, bar.1 + bar.3 - 1.0, bar.2);
        }
        if !cv.visible(b.0, b.1, b.2, b.3) {
            return;
        }
        let show_pictures = self.settings.proxy_images;
        let Feeds { art, text, images, fx, empty, art_scroll, .. } = self;
        let Some(a) = art else {
            clipped(cv, b, |cv| {
                let body = t("plugin.feeds.empty.noArticleBody");
                let h = empty.layout(text, body, (b.2 - 32.0).max(40.0));
                let y = b.1 + ((b.3 - h) / 2.0).clamp(24.0, 120.0);
                empty.paint(cv, text, (b.0 + 16.0, y, b.2 - 32.0, h), icons::doc, t("plugin.feeds.empty.noArticle"), body);
            });
            return;
        };
        let h = &a.head;
        let (ox, oy) = (b.0 + h.x, b.1 - off);
        clipped(cv, b, |cv| {
            let eyebrow = a.item.feed_title.to_uppercase();
            if !eyebrow.is_empty() {
                editorial::eyebrow(cv, text, ox, (oy + 10.0 + 11.0).round(), &text.fit(&eyebrow, 10.5, Weight::Mono, h.col), None);
            }
            let lh = (h.title_size * 1.2).round();
            for (k, s) in h.title.iter().enumerate() {
                let y = oy + h.title_y + k as f32 * lh;
                text.draw(cv, s, ox, (y + lh / 2.0 + h.title_size * 0.36).round(), h.title_size, Weight::Medium, fg);
            }
            if !h.meta.is_empty() {
                text.draw_fit(cv, &h.meta, ox, (oy + h.meta_y + 7.0 + 10.5 * 0.36).round(), 10.5, Weight::Mono, muted, h.col);
            }
            if let Some(c) = h.card {
                let c = (b.0 + c.0, oy + c.1, c.2, c.3);
                let th = theme::current();
                fill_rrect(cv, c.0, c.1, c.2, c.3, 12.0, th.color("control.search"));
                let img = if a.item.image_url.is_empty() { a.item.feed_icon.clone() } else { a.item.image_url.clone() };
                let ar = (c.0 + 12.0, c.1 + 12.0, ART, ART);
                match images.get(&(img, ART_FIT)) {
                    Some(pm) => draw_picture(cv, &pm, ar),
                    None => crate::side::feed_icon(cv, text, ar.0, ar.1, ART, None, &model::initial(&a.item.feed_title)),
                }
                let resume = a.item.position > 0.0 && !a.item.played;
                let pr = Feeds::play_rect((c.0 - b.0, c.1 - oy, c.2, c.3), text, resume);
                let pr = (b.0 + pr.0, oy + pr.1, pr.2, pr.3);
                let label = t(if resume { "plugin.feeds.player.resume" } else { "plugin.feeds.player.play" });
                Button::new(label, ButtonKind::Primary).icon(icons::play).size(13.0).paint(cv, text, pr, fx.get(Hit::EpisodePlay));
                text.draw_fit(cv, &h.info, pr.0 + pr.2 + 14.0, (pr.1 + pr.3 / 2.0 + 11.5 * 0.36).round(), 11.5, Weight::Mono, muted, (c.0 + c.2 - 12.0 - pr.0 - pr.2 - 14.0).max(0.0));
            }
            let cy = oy + h.content_y;
            if a.has_text {
                let colors = richtext::Colors::current();
                let room = h.col as u32;
                richtext::paint(cv, text, &a.lay, (ox, cy), &colors, |cv, index, r| {
                    if !show_pictures {
                        return false;
                    }
                    let Some(url) = a.doc.images.get(index as usize) else { return false };
                    match images.get(&(url.clone(), Fit::Width { room, base: BASE as u32 })) {
                        Some(pm) => {
                            draw_picture(cv, &pm, r);
                            true
                        }
                        None => false,
                    }
                });
            } else {
                text.draw(cv, t("plugin.feeds.article.noText"), ox, (cy + 16.0).round(), 15.0, Weight::Italic, muted);
            }
        });
        if art_scroll.scrolls() {
            art_scroll.paint_bar(cv, b);
        }
    }

    /// The Play button of an episode card `c` (pane-relative).
    pub fn play_rect(c: R, text: &lite_ui::Text, resume: bool) -> R {
        let label = t(if resume { "plugin.feeds.player.resume" } else { "plugin.feeds.player.play" });
        let w = Button::new(label, ButtonKind::Primary).icon(icons::play).size(13.0).width(text);
        (c.0 + 12.0 + ART + 14.0, c.1 + (c.3 - 32.0) / 2.0, w, 32.0)
    }

    /// A press on the article's text: a link opens, a picture opens.
    pub fn press_article(&mut self, x: f32, y: f32) {
        let Some(a) = &self.art else { return };
        let b = self.lay.art_body;
        let off = self.art_scroll.offset();
        let (lx, ly) = (x - b.0 - a.head.x, y - b.1 + off - a.head.content_y);
        let target = match richtext::hit(&a.lay, lx, ly) {
            Some(richtext::Hit::Link(i)) => a.doc.links.get(i as usize),
            Some(richtext::Hit::Image(i)) => a.doc.images.get(i as usize),
            None => None,
        };
        if let Some(url) = target.cloned() {
            crate::open_external(&url);
        }
    }
}
