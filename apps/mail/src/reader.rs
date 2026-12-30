//! The reader (LiteAura's `mail-reader`): the message with its subject as the
//! head and Reply, Forward, Archive, Delete, Star and More in it, To and Cc,
//! the remote-content bar while pictures from the web are held back, the
//! body as rich text (see `body`), the attachments with Open and Save to
//! Downloads, and the rest of the conversation, folded, under
//! "Conversation · n".

use std::collections::HashMap;
use std::rc::Rc;

use lite_mail_page::Page;
use lite_ui::button::{Button, ButtonKind, IconButton, ICON};
use lite_ui::canvas::{clipped, fill_rect};
use lite_ui::head::{self, Content, HeadAction, Kind};
use lite_ui::parts::{self, SMALL};
use lite_ui::richtext::{self, Block, Doc, Layout};
use lite_ui::text::baseline;
use lite_ui::tiny_skia::{Color, FillRule, PathBuilder, Pixmap, Transform};
use lite_ui::{i18n, media, theme, top, Canvas, Weight, R};
use serde_json::Value as Json;

use crate::body::{self, Body};
use crate::images::{Fit, Req};
use crate::model::{self, Row};
use crate::{icons, t, Act, Hit, Mail, Pane};

/// Body text size.
pub const BASE: f32 = 15.0;
const MAX_COL: f32 = 760.0;
const ATT_H: f32 = 48.0;
const ITEM_H: f32 = 60.0;
const BANNER_H: f32 = 48.0;
const GAP: f32 = 8.0;
/// The least height of the head.
const HEAD_H: f32 = 220.0;

#[derive(Clone, Debug)]
pub struct Attachment {
    pub index: usize,
    pub label: String,
}

/// Another message of the conversation.
pub struct ThreadItem {
    pub folder: String,
    pub id: String,
    pub from: String,
    pub date: String,
    pub snippet: String,
    pub open: bool,
    pub doc: Doc,
    pub lay: Layout,
    html: String,
    /// As its sender laid it out, once open.
    page: Option<Page>,
}

impl ThreadItem {
    fn height(&self) -> f32 {
        self.page.as_ref().map_or(self.lay.height, |p| p.height())
    }
}

/// The message's header and sections, laid out; positions from the top of
/// the content, x from the column's left.
#[derive(Default)]
pub struct Head {
    pub x: f32,
    pub col: f32,
    /// The subject, who it is from and what can be done with it.
    pub top: head::Head,
    /// What the head's buttons do.
    pub acts: Vec<Hit>,
    pub details_y: f32,
    pub banner_y: Option<f32>,
    /// The remote-content bar's height: one row, or two when its text and
    /// buttons do not fit side by side.
    pub banner_h: f32,
    pub body_y: f32,
    pub atts_y: f32,
    pub thread_y: f32,
    /// Top of each conversation item.
    pub items: Vec<f32>,
    pub height: f32,
}

pub struct Open {
    pub folder: String,
    pub id: String,
    pub subject: String,
    pub from: String,
    pub from_email: String,
    pub date: String,
    pub details: Vec<(&'static str, String)>,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    html: String,
    pub text: String,
    /// Pictures from the web shown.
    pub remote: bool,
    pub body: Option<Body>,
    pub attachments: Vec<Attachment>,
    pub thread: Vec<ThreadItem>,
    pub failed: Option<String>,
    /// The mail as its sender laid it out; none for one that is only words.
    pub page: Option<Page>,
    /// The pictures inside the message are here.
    pub inline: bool,
    /// The natural sizes of its pictures.
    sizes: HashMap<String, (f32, f32)>,
    pub lay: Layout,
    pub lay_col: f32,
    pub head: Head,
}

fn plain_of(m: &Json) -> Doc {
    let text = m["text"].as_str().unwrap_or("");
    if !text.trim().is_empty() {
        return body::from_text(text);
    }
    body::from_html(m["html"].as_str().unwrap_or(""), false).doc
}

impl Open {
    /// The row's header while the body is fetched.
    pub fn loading(folder: &str, id: &str, row: Option<&Row>) -> Open {
        let mut o = Open::empty(folder, id);
        if let Some(r) = row {
            o.subject = r.subject.clone();
            o.from = r.from.clone();
            o.from_email = r.from_email.clone();
            o.date = r.date.clone();
            o.seen = r.seen;
            o.flagged = r.flagged;
            o.answered = r.answered;
        }
        o
    }

    fn empty(folder: &str, id: &str) -> Open {
        Open {
            folder: folder.to_string(),
            id: id.to_string(),
            subject: String::new(),
            from: String::new(),
            from_email: String::new(),
            date: String::new(),
            details: Vec::new(),
            seen: true,
            flagged: false,
            answered: false,
            html: String::new(),
            text: String::new(),
            remote: false,
            body: None,
            attachments: Vec::new(),
            thread: Vec::new(),
            failed: None,
            page: None,
            inline: false,
            sizes: HashMap::new(),
            lay: Layout::default(),
            lay_col: 0.0,
            head: Head::default(),
        }
    }

    /// A full message (`cache::get`'s JSON); `trusted`: its sender's pictures load.
    pub fn new(folder: &str, id: &str, m: &Json, trusted: bool) -> Open {
        let mut o = Open::empty(folder, id);
        let first = m["from_addresses"].as_array().and_then(|a| a.first());
        o.from_email = first.and_then(|f| f["email"].as_str()).unwrap_or("").to_string();
        let name = first.and_then(|f| f["name"].as_str()).unwrap_or("").to_string();
        o.from = if !name.trim().is_empty() { name } else if !o.from_email.is_empty() { o.from_email.clone() } else { model::joined(&m["from"]) };
        o.subject = m["subject"].as_str().unwrap_or("").to_string();
        o.date = m["date"].as_str().unwrap_or("").to_string();
        o.seen = m["seen"].as_bool().unwrap_or(true);
        o.flagged = m["flagged"].as_bool().unwrap_or(false);
        o.answered = m["answered"].as_bool().unwrap_or(false);
        let to = model::joined(&m["to"]);
        if !to.is_empty() {
            o.details.push(("plugin.mail.reader.toLabel", to));
        }
        let cc = model::joined(&m["cc"]);
        if !cc.is_empty() {
            o.details.push(("plugin.mail.compose.cc", cc));
        }
        o.html = m["html"].as_str().unwrap_or("").to_string();
        o.text = m["text"].as_str().unwrap_or("").to_string();
        o.remote = trusted;
        o.attachments = m["attachments"]
            .as_array()
            .map(|a| {
                a.iter()
                    .enumerate()
                    // What its text shows is not one more file.
                    .filter(|(_, att)| !att["cid"].as_str().is_some_and(|c| !c.is_empty() && o.html.contains(&format!("cid:{}", c.trim_matches(['<', '>'])))))
                    .map(|(pos, att)| {
                        let name = att["filename"].as_str().filter(|s| !s.is_empty()).unwrap_or(t("plugin.mail.reader.attachment"));
                        let size = att["size"].as_u64().unwrap_or(0);
                        let label = if size > 0 { format!("{name} · {}", model::format_size(size)) } else { name.to_string() };
                        Attachment { index: att["index"].as_u64().map(|i| i as usize).unwrap_or(pos), label }
                    })
                    .collect()
            })
            .unwrap_or_default();
        o.build_body();
        o
    }

    fn build_body(&mut self) {
        self.body = Some(if !self.html.trim().is_empty() { body::from_html(&self.html, self.remote) } else { Body { doc: body::from_text(&self.text), blocked: 0 } });
        if self.page.is_none() && body::designed(&self.html) {
            self.page = Page::new(&self.html);
        }
        self.lay_col = 0.0;
    }

    /// Pictures came with it that its text shows.
    pub fn carries(&self) -> bool {
        self.page.is_some() && self.html.contains("cid:")
    }

    /// Whether the picture at `url` may be shown.
    fn shows(&self, url: &str) -> bool {
        if url.starts_with("cid:") { self.inline } else { self.remote && url.starts_with("http") }
    }

    /// The body is here (not loading, not failed).
    pub fn loaded(&self) -> bool {
        self.body.is_some()
    }

    /// Show the pictures from the web.
    pub fn allow_remote(&mut self) {
        if !self.remote {
            self.remote = true;
            if self.body.is_some() {
                self.build_body();
            }
        }
    }

    /// The conversation from `api::thread`: every message but this one.
    pub fn set_thread(&mut self, r: &Json) {
        let list = r["messages"].as_array().cloned().unwrap_or_default();
        self.thread = list
            .iter()
            .filter(|m| {
                let id = match &m["id"] {
                    Json::String(s) => s.clone(),
                    Json::Number(n) => n.to_string(),
                    _ => String::new(),
                };
                !(id == self.id && m["folder"].as_str().is_none_or(|f| f == self.folder))
            })
            .map(|m| {
                let row = Row::from_json(m);
                ThreadItem { folder: row.folder.clone(), id: row.id.clone(), from: row.from.clone(), date: row.date.clone(), snippet: row.snippet.clone(), open: false, doc: plain_of(m), lay: Layout::default(), html: m["html"].as_str().unwrap_or("").to_string(), page: None }
            })
            .collect();
        self.lay_col = 0.0;
    }

    pub fn toggle_thread_item(&mut self, i: usize) {
        if let Some(it) = self.thread.get_mut(i) {
            it.open = !it.open;
            it.page = if it.open && body::designed(&it.html) { Page::new(&it.html) } else { None };
            self.lay_col = 0.0;
        }
    }

    /// Gives the pictures their natural sizes, once known. True when one changed.
    pub fn apply_sizes(&mut self, sizes: &HashMap<String, (u32, u32)>) -> bool {
        if let Some(p) = &self.page {
            let mut changed = false;
            for u in p.pictures() {
                if let Some(&(w, h)) = sizes.get(u) {
                    let new = (w as f32, h as f32);
                    changed |= self.sizes.insert(u.clone(), new) != Some(new);
                }
            }
            if changed {
                self.lay_col = 0.0;
            }
            return changed;
        }
        let Some(b) = &mut self.body else { return false };
        let mut changed = false;
        for blk in &mut b.doc.blocks {
            if let Block::Image { index, w, h, .. } = blk {
                if let Some(&(nw, nh)) = b.doc.images.get(*index as usize).and_then(|u| sizes.get(u)) {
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

    fn blocked(&self) -> usize {
        match &self.page {
            Some(p) => p.remote,
            None => self.body.as_ref().map(|b| b.blocked).unwrap_or(0),
        }
    }
}

impl Mail {
    pub fn layout_reader(&mut self) {
        let b = self.lay.reader;
        let board = self.board;
        let actions = self.message_actions();
        let Some(o) = &mut self.open else {
            self.reader_scroll.layout(0.0, b.3);
            return;
        };
        let mut top = std::mem::take(&mut o.head.top);
        let subject = if o.subject.trim().is_empty() { t("plugin.mail.list.noSubject") } else { o.subject.as_str() };
        let from = if o.from.trim().is_empty() || o.from == o.from_email { o.from_email.clone() } else { format!("{} · {}", o.from, o.from_email) };
        let eyebrow = model::format_full_date(&o.date);
        top.x = b.0;
        let faces = actions.iter().enumerate().map(|(i, a)| if i == 0 { HeadAction::Key(a.1, a.2.to_string()) } else { HeadAction::Round(a.1, a.2.to_string(), a.3) }).collect();
        let title_size = if b.2 < 700.0 { 26.0 } else { 32.0 };
        // On a board the subject, the sender and what can be done are widgets.
        let pad = if board {
            top.h = 0.0;
            0.0
        } else {
            top.layout(&self.text, b.2, &Content { kind: Kind::Plain, eyebrow: &eyebrow, title: subject, title_size, sub: &from, actions: faces, min_height: HEAD_H, ..Content::default() });
            parts::page_pad(b.2)
        };
        // The scroll bar stands beside the paper, which is white like it.
        let bar = if board { 9.0 } else { 0.0 };
        let col = (b.2 - 2.0 * pad - bar).clamp(120.0, MAX_COL).floor();
        let mut y = top.h + 4.0;
        let mut h = Head { x: pad, col, details_y: y, acts: actions.iter().map(|a| Hit::Act(a.0)).collect(), top, ..Head::default() };
        if !board {
            y += o.details.len() as f32 * theme::line(parts::PAIR_ROW) + 10.0;
        }
        if o.blocked() > 0 && !o.remote {
            let msg = self.text.width(t("plugin.mail.reader.remoteBlocked"), 12.5, Weight::Regular);
            let show = Button::new(t("plugin.mail.reader.loadRemote"), ButtonKind::Secondary).size(12.5).width(&self.text);
            let trust = Button::new(t("plugin.mail.reader.trustSender"), ButtonKind::Ghost).size(12.5).width(&self.text);
            let two = 34.0 + msg + 16.0 + show + 6.0 + trust + 8.0 > col;
            h.banner_h = if two { BANNER_H + 34.0 } else { BANNER_H };
            h.banner_y = Some(y);
            y += h.banner_h + 14.0;
        }
        y += 4.0;
        h.body_y = y;
        if o.lay_col != col {
            if o.page.as_mut().is_some_and(|p| p.layout(col, &o.sizes).is_none()) {
                o.page = None;
            }
            if let (Some(body), None) = (&o.body, &o.page) {
                o.lay = richtext::layout(&body.doc, BASE, col, &self.text);
            }
            for it in &mut o.thread {
                if it.page.as_mut().is_some_and(|p| p.layout(col - 32.0, &HashMap::new()).is_none()) {
                    it.page = None;
                }
                if it.open {
                    it.lay = richtext::layout(&it.doc, 14.0, col - 32.0, &self.text);
                }
            }
            o.lay_col = col;
        }
        let body_h = match &o.body {
            Some(_) if o.page.is_some() => o.page.as_ref().map_or(0.0, |p| p.height()) + 6.0,
            Some(b) if !b.doc.is_empty() => o.lay.height,
            _ => 28.0,
        };
        y += body_h + 20.0;
        h.atts_y = y;
        if !board && !o.attachments.is_empty() {
            y += o.attachments.len() as f32 * (ATT_H + GAP) + 14.0;
        }
        h.thread_y = y;
        if !o.thread.is_empty() {
            y += 38.0;
            for it in &o.thread {
                h.items.push(y);
                y += ITEM_H;
                if it.open {
                    y += it.height() + 16.0;
                }
                y += GAP;
            }
        }
        h.height = (y + 48.0).ceil();
        o.head = h;
        let height = o.head.height;
        self.reader_scroll.layout(height, b.3);
    }

    pub fn reader_images(&self, reqs: &mut Vec<Req>) {
        if !self.lay.with_reader || !self.panes.shows(Pane::Reader) && self.lay.stacked {
            return;
        }
        let Some(o) = &self.open else { return };
        let b = self.lay.reader;
        let off = self.reader_scroll.offset();
        let (top, bottom) = (off - b.3, off + 2.0 * b.3);
        if let Some(p) = &o.page {
            for (url, r) in p.placed() {
                let y = o.head.body_y + r.1;
                if o.shows(&url) && y + r.3 >= top && y <= bottom {
                    // Its size is not known before the first time.
                    let known = o.sizes.contains_key(&url);
                    let (w, h) = if known { (r.2.max(1.0) as u32, r.3.max(1.0) as u32) } else { (64, 64) };
                    reqs.push(Req { url, fit: Fit::Exact { w, h } });
                }
            }
            return;
        }
        if !o.remote {
            return;
        }
        let Some(body) = &o.body else { return };
        for (index, r) in o.lay.images() {
            let y = o.head.body_y + r.1;
            if y + r.3 < top || y > bottom {
                continue;
            }
            if let Some(url) = body.doc.images.get(index as usize) {
                reqs.push(Req { url: url.clone(), fit: Fit::Width { room: o.head.col as u32, base: BASE as u32 } });
            }
        }
    }

    /// What the head of the open message can do, the main one first: what, icon, name, on.
    fn message_actions(&self) -> Vec<(Act, &'static str, &'static str, bool)> {
        let Some(o) = &self.open else { return Vec::new() };
        let mut v = vec![(Act::Reply, "ui/reply", t("plugin.mail.reader.reply"), false), (Act::Forward, "ui/forward", t("plugin.mail.reader.forward"), false)];
        if self.roles.role(&o.folder) != "archive" {
            v.push((Act::Archive, "ui/archive", t("plugin.mail.reader.archive"), false));
        }
        v.extend([
            (Act::Delete, "ui/trash", t("plugin.mail.reader.delete"), false),
            (Act::Star, "ui/star", t(if o.flagged { "plugin.mail.reader.unstar" } else { "plugin.mail.reader.star" }), o.flagged),
            (Act::More, "ui/more", t("plugin.mail.reader.more"), false),
        ]);
        v
    }

    /// The attachment buttons of row `r` (window coordinates): Open, Save.
    fn att_buttons(&self, r: R) -> (R, R) {
        let label = t("plugin.mail.reader.openAttachment");
        let w = Button::new(label, ButtonKind::Secondary).size(12.5).width(&self.text);
        let save = (r.0 + r.2 - 8.0 - ICON, r.1 + (r.3 - ICON) / 2.0, ICON, ICON);
        let open = (save.0 - 6.0 - w, r.1 + (r.3 - 32.0) / 2.0, w, 32.0);
        (open, save)
    }

    /// The remote-content bar's buttons (window coordinates): Show, Always.
    fn banner_buttons(&self, r: R) -> (R, R) {
        let a = Button::new(t("plugin.mail.reader.trustSender"), ButtonKind::Ghost).size(12.5).width(&self.text);
        let s = Button::new(t("plugin.mail.reader.loadRemote"), ButtonKind::Secondary).size(12.5).width(&self.text);
        // One row: centred; two rows: the buttons under the text.
        let by = if r.3 > BANNER_H { r.1 + r.3 - 8.0 - 30.0 } else { r.1 + (r.3 - 30.0) / 2.0 };
        let trust = (r.0 + r.2 - 8.0 - a, by, a, 30.0);
        let show = (trust.0 - 6.0 - s, trust.1, s, 30.0);
        (show, trust)
    }

    pub fn paint_reader(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let b = self.lay.reader;
        if b.2 < 1.0 {
            return;
        }
        let off = self.reader_scroll.offset();
        // Under the bar of a scrolled page there is nothing to press.
        let from = if self.barred { top::H } else { b.1 };
        let inside_body = |r: R| r.1 >= from - 0.5 && r.1 + r.3 <= b.1 + b.3 + 0.5;
        // Hits of the content, from the layout.
        let mut att_rows = Vec::new();
        let mut banner = None;
        let mut item_rows = Vec::new();
        if let Some(o) = &self.open {
            hits.push(((b.0, from, b.2, b.1 + b.3 - from), Hit::Body));
            for (r, h) in o.head.top.actions.iter().zip(&o.head.acts) {
                let r = (r.0, r.1 + b.1 - off, r.2, r.3);
                if inside_body(r) {
                    hits.push((r, *h));
                }
            }
            let (ox, oy) = (b.0 + o.head.x, b.1 - off);
            if let Some(by) = o.head.banner_y {
                let r = (ox, oy + by, o.head.col, o.head.banner_h);
                let (s, tr) = self.banner_buttons(r);
                for (rr, h) in [(s, Hit::ShowRemote), (tr, Hit::TrustSender)] {
                    if inside_body(rr) {
                        hits.push((rr, h));
                    }
                }
                banner = Some((r, s, tr));
            }
            for k in 0..if self.board { 0 } else { o.attachments.len() } {
                let r = (ox, oy + o.head.atts_y + k as f32 * (ATT_H + GAP), o.head.col, ATT_H);
                let (op, sv) = self.att_buttons(r);
                for (rr, h) in [(op, Hit::Attachment(k as u16, true)), (sv, Hit::Attachment(k as u16, false))] {
                    if inside_body(rr) {
                        hits.push((rr, h));
                    }
                }
                att_rows.push((r, op, sv));
            }
            for (k, &iy) in o.head.items.iter().enumerate() {
                let r = (ox, oy + iy, o.head.col, ITEM_H);
                if r.1 + r.3 > from && r.1 < b.1 + b.3 {
                    let top = r.1.max(from);
                    hits.push(((r.0, top, r.2, (r.1 + r.3).min(b.1 + b.3) - top), Hit::ThreadItem(k as u16)));
                }
                item_rows.push(r);
            }
        }
        self.reader_scroll.pane(cv, b);
        if !cv.visible(b.0, b.1, b.2, b.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let remote = self.open.as_ref().is_some_and(|o| o.remote);
        let board = self.board;
        let Mail { open, text, images, fx, empty, reader_scroll, .. } = self;
        let Some(o) = open else {
            clipped(cv, b, |cv| {
                empty.paint_in(cv, text, b, "ui/mail", t("plugin.mail.empty.selectTitle"), t("plugin.mail.empty.selectBody"));
            });
            return;
        };
        let h = &o.head;
        let (ox, oy) = (b.0 + h.x, b.1 - off);
        clipped(cv, b, |cv| {
            if !board {
                h.top.paint(cv, text, b.1 - off, None, |i| h.acts.get(i).map_or(0.0, |a| fx.get(*a)));
                let pairs: Vec<(&str, &str)> = o.details.iter().map(|(k, v)| (t(k), v.as_str())).collect();
                parts::pairs(cv, text, ox, oy + h.details_y, h.col, parts::PAIR_ROW, &pairs);
            }
            if let Some((r, s, tr)) = banner {
                parts::tile(cv, r);
                let two = r.3 > BANNER_H;
                let cy = r.1 + BANNER_H / 2.0;
                icons::image(cv, r.0 + 18.0, cy, 15.0, muted);
                let msg = t("plugin.mail.reader.remoteBlocked");
                let end = if two { r.0 + r.2 - 12.0 } else { s.0 - 8.0 };
                text.draw_fit(cv, msg, r.0 + 34.0, (cy + 12.5 * 0.36).round(), 12.5, Weight::Regular, fg, (end - r.0 - 34.0).max(0.0));
                Button::new(t("plugin.mail.reader.loadRemote"), ButtonKind::Secondary).size(12.5).paint(cv, text, s, fx.get(Hit::ShowRemote));
                Button::new(t("plugin.mail.reader.trustSender"), ButtonKind::Ghost).size(12.5).paint(cv, text, tr, fx.get(Hit::TrustSender));
            }
            let by = oy + h.body_y;
            match (&o.body, &o.failed) {
                (Some(_), _) if o.page.is_some() => {
                    let Some(page) = &o.page else { return };
                    let (ox, by) = (ox.round(), by.round());
                    let r = (ox, by, h.col, page.height());
                    // The paper its sender counts on, in every theme.
                    fill_rect(cv, r.0, r.1, r.2, r.3, Color::WHITE);
                    let mut held: HashMap<String, Rc<Pixmap>> = HashMap::new();
                    for (url, p) in page.placed() {
                        if !o.sizes.contains_key(&url) || !o.shows(&url) || !cv.visible(ox + p.0, by + p.1, p.2, p.3) {
                            continue;
                        }
                        let (w, tall) = (p.2.max(1.0) as u32, p.3.max(1.0) as u32);
                        if let Some(pm) = images.get(&(url.clone(), Fit::Exact { w, h: tall })).or_else(|| images.nearest(&url, w)) {
                            held.insert(url, pm);
                        }
                    }
                    clipped(cv, r, |cv| page.paint(cv, text, ox, by, &|u| held.get(u).map(|p| &**p)));
                    corners(cv, r, th.round(14.0), th.color("palette.panel"));
                }
                (Some(body), _) if !body.doc.is_empty() => {
                    let colors = richtext::Colors::current();
                    let room = h.col as u32;
                    richtext::paint(cv, text, &o.lay, (ox, by), &colors, |cv, index, r| {
                        if !remote {
                            return false;
                        }
                        let Some(url) = body.doc.images.get(index as usize) else { return false };
                        match images.get(&(url.clone(), Fit::Width { room, base: BASE as u32 })) {
                            Some(pm) => {
                                crate::images::draw_picture(cv, &pm, r);
                                true
                            }
                            None => false,
                        }
                    });
                }
                (Some(_), _) => {
                    text.draw(cv, t("plugin.mail.reader.emptyBody"), ox, (by + 16.0).round(), 14.0, Weight::Italic, muted);
                }
                (None, Some(e)) => {
                    text.draw_fit(cv, t("plugin.mail.empty.openFailed"), ox, (by + 16.0).round(), 14.0, Weight::Medium, fg, h.col);
                    text.draw_fit(cv, e, ox, (by + 38.0).round(), 12.5, Weight::Regular, muted, h.col);
                }
                (None, None) => {
                    let angle = lite_ui::feedback::spinner_angle(std::time::Duration::ZERO);
                    lite_ui::feedback::spinner(cv, ox + 9.0, by + 12.0, 16.0, angle, muted);
                    text.draw(cv, t("plugin.mail.empty.loading"), ox + 26.0, (by + 12.0 + 13.0 * 0.36).round(), 13.0, Weight::Regular, muted);
                }
            }
            for (k, &(r, open_r, save)) in att_rows.iter().enumerate() {
                if !cv.visible(r.0, r.1, r.2, r.3) {
                    continue;
                }
                parts::tile(cv, r);
                let cy = r.1 + r.3 / 2.0;
                icons::file(cv, r.0 + 21.0, cy, 17.0, muted);
                let label = t("plugin.mail.reader.openAttachment");
                text.draw_fit(cv, &o.attachments[k].label, r.0 + 38.0, (cy + 14.0 * 0.36).round(), 14.0, Weight::Medium, fg, (open_r.0 - 8.0 - r.0 - 38.0).max(0.0));
                Button::new(label, ButtonKind::Secondary).size(12.5).paint(cv, text, open_r, fx.get(Hit::Attachment(k as u16, true)));
                IconButton::new("ui/download").paint(cv, save, fx.get(Hit::Attachment(k as u16, false)));
            }
            if !o.thread.is_empty() {
                let ty = oy + h.thread_y;
                let label = i18n::tf("plugin.mail.reader.conversation", &[("count", &(o.thread.len() + 1).to_string())]);
                media::heading(cv, text, ox, (ty + 22.0).round(), &label, h.col);
                for (k, it) in o.thread.iter().enumerate() {
                    let r = item_rows[k];
                    let full = if it.open { (r.0, r.1, r.2, r.3 + it.height() + 16.0) } else { r };
                    if !cv.visible(full.0, full.1, full.2, full.3) {
                        continue;
                    }
                    parts::tile(cv, full);
                    lite_ui::widgets::highlight(cv, r, theme::current().round(16.0), 0.06, fx.get(Hit::ThreadItem(k as u16)));
                    let when = model::format_full_date(&it.date);
                    let x = r.0 + 16.0;
                    let right = text.draw_right(cv, &when, r.0 + r.2 - 16.0, baseline(r.1 + 10.0, 20.0, SMALL), SMALL, Weight::Regular, muted);
                    let from = if it.from.is_empty() { t("plugin.mail.list.unknownSender") } else { it.from.as_str() };
                    text.draw_fit(cv, from, x, baseline(r.1 + 10.0, 20.0, 14.0), 14.0, Weight::Medium, fg, (right - 10.0 - x).max(0.0));
                    if !it.open {
                        text.draw_fit(cv, &it.snippet, x, baseline(r.1 + 31.0, 20.0, SMALL), SMALL, Weight::Regular, muted, r.2 - 32.0);
                    } else {
                        fill_rect(cv, x, r.1 + r.3 - 6.0, r.2 - 32.0, 1.0, theme::current().color("control.separator"));
                        let at = (x, (r.1 + r.3 + 4.0).round());
                        if let Some(p) = &it.page {
                            fill_rect(cv, at.0, at.1, r.2 - 32.0, p.height(), Color::WHITE);
                            clipped(cv, (at.0, at.1, r.2 - 32.0, p.height()), |cv| p.paint(cv, text, at.0, at.1, &|_| None));
                        } else {
                            richtext::paint(cv, text, &it.lay, at, &richtext::Colors::current(), |_, _, _| false);
                        }
                    }
                }
            }
        });
        if reader_scroll.scrolls() {
            reader_scroll.paint_bar(cv, b);
        }
    }

    /// A press on the message: a link opens in the browser.
    pub fn press_body(&mut self, x: f32, y: f32) {
        let Some(o) = &mut self.open else { return };
        let b = self.lay.reader;
        let off = self.reader_scroll.offset();
        let (lx, ly) = (x - b.0 - o.head.x, y - b.1 + off - o.head.body_y);
        // In an open message of the conversation.
        for (it, iy) in o.thread.iter_mut().zip(&o.head.items).filter(|(it, _)| it.open) {
            let (tx, ty) = (lx - 16.0, ly + o.head.body_y - iy - ITEM_H - 4.0);
            if ty < 0.0 || ty > it.height() {
                continue;
            }
            let url = match &mut it.page {
                Some(p) => p.link(tx, ty),
                None => match richtext::hit(&it.lay, tx, ty) {
                    Some(richtext::Hit::Link(i)) => it.doc.links.get(i as usize).cloned(),
                    _ => None,
                },
            };
            if let Some(url) = url {
                crate::open_external(&url);
            }
            return;
        }
        if let Some(p) = &mut o.page {
            if let Some(url) = p.link(lx, ly) {
                crate::open_external(&url);
            }
            return;
        }
        let Some(body) = &o.body else { return };
        let target = match richtext::hit(&o.lay, lx, ly) {
            Some(richtext::Hit::Link(i)) => body.doc.links.get(i as usize),
            Some(richtext::Hit::Image(i)) => body.doc.images.get(i as usize).filter(|_| o.remote),
            None => None,
        };
        if let Some(url) = target.cloned() {
            crate::open_external(&url);
        }
    }
}

/// Rounds the corners of `r` by painting what is outside them.
fn corners(cv: &mut Canvas, r: R, k: f32, ground: Color) {
    let c = k * 0.4477;
    for (x, y, sx, sy) in [(r.0, r.1, 1.0, 1.0), (r.0 + r.2, r.1, -1.0, 1.0), (r.0, r.1 + r.3, 1.0, -1.0), (r.0 + r.2, r.1 + r.3, -1.0, -1.0)] {
        if !cv.visible(x.min(x + sx * k), y.min(y + sy * k), k, k) {
            continue;
        }
        let mut b = PathBuilder::new();
        b.move_to(x, y);
        b.line_to(x + sx * k, y);
        b.cubic_to(x + sx * c, y, x, y + sy * c, x, y + sy * k);
        b.close();
        if let Some(p) = b.finish() {
            cv.fill_path(&p, &lite_ui::canvas::paint(ground), FillRule::Winding, Transform::identity(), None);
        }
    }
}
