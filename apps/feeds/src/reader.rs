//! An open article, a page of its own: its picture, title, source and date in the head
//! with what can be done with it (Star, Read or unread, Open original, Load the full
//! article; for an episode Play, Up next and Download), then the text as
//! `lite_ui::richtext` (16 px), at most 740 px wide and centred. Pictures come from the
//! pictures worker at the size drawn; until then (or with pictures off) a placeholder
//! holds their place.

use std::collections::HashMap;

use lite_feeds_core::store::Item;
use lite_ui::canvas::clipped;
use lite_ui::head::{Content, HeadAction, Kind};
use lite_ui::richtext::{self, Block, Doc, Layout};
use lite_ui::{theme, top, Canvas, Weight, R};

use crate::images::{Fit, Images, Req};
use crate::list::{media_label, Media, Row};
use crate::model;
use crate::side::draw_picture;
use crate::{t, Act, Feeds, Hit};

/// Body text size (LiteAura: 16 px).
pub const BASE: f32 = 16.0;
const MAX_COL: f32 = 740.0;

pub struct Article {
    pub item: Item,
    pub doc: Doc,
    pub has_text: bool,
    /// The full text is being fetched.
    pub extracting: bool,
    pub lay: Layout,
    /// The column width `lay` was made for (0: not laid out).
    pub lay_col: f32,
    pub place: Place,
}

/// Where the text of the article is; positions from the top of the page.
#[derive(Default)]
pub struct Place {
    /// The column's left edge and width.
    pub x: f32,
    pub col: f32,
    pub y: f32,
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
        Article { has_text: !doc.is_empty(), doc, item, extracting: false, lay: Layout::default(), lay_col: 0.0, place: Place::default() }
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

/// How far a begun episode was heard.
fn progress_of(m: Option<&Media>) -> Option<f32> {
    let m = m.filter(|m| !m.played && m.position > 0.0 && m.duration > 0)?;
    Some((m.position / m.duration as f64).clamp(0.0, 1.0) as f32)
}

impl Feeds {
    /// What the head's action `i` does: Play first for an episode, then the article's own.
    pub fn art_act(&self, i: usize) -> Option<Act> {
        let media = self.art.as_ref()?.item.is_media();
        let acts = self.art_actions();
        match i.checked_sub(media as usize) {
            None => Some(Act::Play),
            Some(i) => acts.get(i).filter(|a| !a.disabled).map(|a| a.id),
        }
    }

    pub fn layout_article(&mut self) {
        let b = self.lay.art;
        if self.art.is_none() {
            self.art_scroll.layout(0.0, b.3);
            return;
        }
        let rounds = self.art_actions();
        let kind = if self.head_art().is_empty() { Kind::Plain } else { Kind::Right };
        let Some(a) = &mut self.art else { return };
        let it = &a.item;
        let info = Row::from_item(it).media;
        let mut actions = Vec::with_capacity(rounds.len() + 1);
        if let Some(m) = &info {
            actions.push(HeadAction::Pill("ui/play", t(if m.position > 0.0 && !m.played { "plugin.feeds.player.resume" } else { "plugin.feeds.player.play" }).into()));
        }
        actions.extend(rounds.iter().map(|x| HeadAction::Round(x.glyph, x.label.into(), x.active)));
        let title = if it.title.trim().is_empty() { t("plugin.feeds.untitled") } else { it.title.as_str() };
        let date = model::format_full_date(it.published_at.as_deref().unwrap_or(&it.sort_at));
        let length = info.as_ref().map(media_label).unwrap_or_default();
        let sub = [it.author.trim(), date.as_str(), length.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" · ");
        let extra = if progress_of(info.as_ref()).is_some() { 22.0 } else { 0.0 };
        // Without a picture there is nothing to leave room for.
        let min_height = if kind == Kind::Plain { 220.0 } else { 0.0 };
        self.head.x = 0.0;
        self.head.layout(&self.text, b.2, &Content { kind, eyebrow: &it.feed_title, title, title_size: 32.0, sub: &sub, extra, actions, min_height, ..Content::default() });
        let col = (b.2 - 2.0 * lite_ui::parts::page_pad(b.2)).clamp(120.0, MAX_COL).floor();
        let mut p = Place { x: ((b.2 - col) / 2.0).round(), col, y: self.head.h + 22.0, height: 0.0 };
        if a.lay_col != col {
            a.lay = richtext::layout(&a.doc, BASE, col, &self.text);
            a.lay_col = col;
        }
        let body_h = if a.has_text { a.lay.height } else { 28.0 };
        p.height = (p.y + body_h + 72.0).ceil();
        a.place = p;
        self.art_scroll.layout(a.place.height, b.3);
    }

    pub fn article_images(&self, reqs: &mut Vec<Req>) {
        let Some(a) = &self.art else { return };
        if !self.settings.proxy_images {
            return;
        }
        let b = self.lay.art;
        let off = self.art_scroll.offset();
        let private_ok = self.feeds.iter().find(|f| f.id == a.item.feed_id).is_some_and(|f| Feeds::private_feed(&f.url));
        // Those that show, then the nearest within a view above and below, as many as the
        // cache can hold beside them.
        let mut near: Vec<(f32, u32, usize)> = Vec::new();
        for (index, r) in a.lay.images() {
            let y = a.place.y + r.1;
            let away = (off - y - r.3).max(y - off - b.3).max(0.0);
            if away <= b.3 {
                near.push((away, index as u32, (r.2 * r.3 * 4.0) as usize));
            }
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut room = Images::budget() * 3 / 4;
        for (away, index, bytes) in near {
            if away > 0.0 && bytes > room {
                break;
            }
            room = room.saturating_sub(bytes);
            if let Some(url) = a.doc.images.get(index as usize) {
                reqs.push(Req { url: url.clone(), fit: Fit::Width { room: a.place.col as u32, base: BASE as u32 }, private_ok });
            }
        }
    }

    pub fn paint_article(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let b = self.lay.art;
        let off = self.art_scroll.offset();
        let y0 = if self.barred() { top::H } else { 0.0 };
        hits.push(((b.0, y0, b.2, b.3 - y0), Hit::ArtText));
        for (i, r) in self.head.actions.iter().enumerate() {
            if r.1 - off + r.3 > y0 {
                hits.push(((r.0, r.1 - off, r.2, r.3), Hit::HeadAct(i as u8)));
            }
        }
        self.art_scroll.pane(cv, b);
        if !cv.visible(b.0, b.1, b.2, b.3) {
            return;
        }
        self.paint_head(cv, -off);
        let show_pictures = self.settings.proxy_images;
        let bar = self.head.extra;
        let Feeds { art, text, images, art_scroll, .. } = self;
        let Some(a) = art else { return };
        if let Some(frac) = progress_of(a.media().as_ref()) {
            lite_ui::feedback::progress(cv, (bar.0, bar.1 - off + 18.0, bar.2.min(300.0), 4.0), frac, false);
        }
        let p = &a.place;
        let (ox, cy) = (b.0 + p.x, b.1 - off + p.y);
        clipped(cv, b, |cv| {
            if a.has_text {
                let colors = richtext::Colors::current();
                let room = p.col as u32;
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
                let muted = theme::current().color("palette.muted");
                text.draw(cv, t("plugin.feeds.article.noText"), ox, (cy + 16.0).round(), 15.0, Weight::Italic, muted);
            }
        });
        art_scroll.paint_bar(cv, (b.0, y0, b.2, b.3 - y0));
    }

    /// A press on the article's text: a link opens, a picture opens.
    pub fn press_article(&mut self, x: f32, y: f32) {
        let Some(a) = &self.art else { return };
        let b = self.lay.art;
        let off = self.art_scroll.offset();
        let (lx, ly) = (x - b.0 - a.place.x, y - b.1 + off - a.place.y);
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
