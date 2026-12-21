//! The reader (LiteAura's `mail-reader`): the message bar (Reply, Forward,
//! Archive, Delete, Star, More, Close) and the message: MESSAGE as an
//! eyebrow, the subject, "sender · date", the From, To, Cc and Date rows,
//! the remote-content bar while pictures from the web are held back, the
//! body as rich text (see `body`), the attachments with Open and Save to
//! Downloads, and the rest of the conversation, folded, under
//! "Conversation · n".

use std::collections::HashMap;

use lite_ui::button::{tool_button, Button, ButtonKind};
use lite_ui::canvas::{clipped, fill_rect, fill_rrect};
use lite_ui::richtext::{self, Block, Doc, Layout};
use lite_ui::{editorial, i18n, panes, theme, Canvas, Text, Weight, R};
use serde_json::Value as Json;

use crate::body::{self, Body};
use crate::images::{Fit, Req};
use crate::model::{self, Row};
use crate::{icons, t, Bar, Hit, Mail, Pane};

/// Body text size.
pub const BASE: f32 = 15.0;
const MAX_COL: f32 = 760.0;
const DETAIL_H: f32 = 20.0;
const ATT_H: f32 = 40.0;
const ITEM_H: f32 = 54.0;
const BANNER_H: f32 = 44.0;
const BAR_MID: f32 = crate::BAR / 2.0;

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
}

/// The message's header and sections, laid out; positions from the top of
/// the content, x from the column's left.
#[derive(Default)]
pub struct Head {
    pub x: f32,
    pub col: f32,
    pub title: Vec<String>,
    pub title_size: f32,
    pub title_y: f32,
    pub meta_y: f32,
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
        let from_full = model::joined(&m["from"]);
        o.details.push(("plugin.mail.reader.fromLabel", from_full));
        let to = model::joined(&m["to"]);
        if !to.is_empty() {
            o.details.push(("plugin.mail.reader.toLabel", to));
        }
        let cc = model::joined(&m["cc"]);
        if !cc.is_empty() {
            o.details.push(("plugin.mail.compose.cc", cc));
        }
        let date = model::format_full_date(&o.date);
        if !date.is_empty() {
            o.details.push(("plugin.mail.reader.dateLabel", date));
        }
        o.html = m["html"].as_str().unwrap_or("").to_string();
        o.text = m["text"].as_str().unwrap_or("").to_string();
        o.remote = trusted;
        o.attachments = m["attachments"]
            .as_array()
            .map(|a| {
                a.iter()
                    .enumerate()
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
        self.lay_col = 0.0;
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
                ThreadItem { folder: row.folder.clone(), id: row.id.clone(), from: row.from.clone(), date: row.date.clone(), snippet: row.snippet.clone(), open: false, doc: plain_of(m), lay: Layout::default() }
            })
            .collect();
        self.lay_col = 0.0;
    }

    pub fn toggle_thread_item(&mut self, i: usize) {
        if let Some(it) = self.thread.get_mut(i) {
            it.open = !it.open;
            self.lay_col = 0.0;
        }
    }

    /// Gives the pictures their natural sizes, once known. True when one changed.
    pub fn apply_sizes(&mut self, sizes: &HashMap<String, (u32, u32)>) -> bool {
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
        self.body.as_ref().map(|b| b.blocked).unwrap_or(0)
    }
}

/// `s` wrapped in `max` px, at most `lines` lines.
fn wrap_lines(text: &Text, s: &str, size: f32, w: Weight, max: f32, lines: usize) -> Vec<String> {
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

impl Mail {
    pub fn layout_reader(&mut self) {
        let b = self.lay.reader_body;
        let Some(o) = &mut self.open else {
            self.reader_scroll.layout(0.0, b.3);
            return;
        };
        let pad = (b.2 * 0.05).clamp(16.0, 40.0);
        let col = (b.2 - 2.0 * pad).clamp(120.0, MAX_COL).floor();
        let mut h = Head { x: ((b.2 - col) / 2.0).round(), col, ..Head::default() };
        let mut y = 12.0 + 14.0 + 8.0;
        h.title_size = (b.2 * 0.04).clamp(19.0, 26.0).round();
        let subject = if o.subject.trim().is_empty() { t("plugin.mail.list.noSubject") } else { o.subject.as_str() };
        h.title = wrap_lines(&self.text, subject, h.title_size, Weight::Medium, col, 8);
        h.title_y = y;
        y += h.title.len() as f32 * (h.title_size * 1.25).round();
        y += 6.0;
        h.meta_y = y;
        y += 18.0 + 10.0;
        h.details_y = y;
        y += o.details.len() as f32 * DETAIL_H + 12.0;
        if o.blocked() > 0 && !o.remote {
            let msg = self.text.width(t("plugin.mail.reader.remoteBlocked"), 12.5, Weight::Regular);
            let show = Button::new(t("plugin.mail.reader.loadRemote"), ButtonKind::Secondary).size(12.5).width(&self.text);
            let trust = Button::new(t("plugin.mail.reader.trustSender"), ButtonKind::Ghost).size(12.5).width(&self.text);
            let two = 34.0 + msg + 16.0 + show + 6.0 + trust + 8.0 > col;
            h.banner_h = if two { BANNER_H + 34.0 } else { BANNER_H };
            h.banner_y = Some(y);
            y += h.banner_h + 14.0;
        }
        y += 8.0;
        h.body_y = y;
        if o.lay_col != col {
            if let Some(body) = &o.body {
                o.lay = richtext::layout(&body.doc, BASE, col, &self.text);
            }
            for it in &mut o.thread {
                if it.open {
                    it.lay = richtext::layout(&it.doc, 14.0, col - 24.0, &self.text);
                }
            }
            o.lay_col = col;
        }
        let body_h = match &o.body {
            Some(b) if !b.doc.is_empty() => o.lay.height,
            _ => 28.0,
        };
        y += body_h + 20.0;
        h.atts_y = y;
        if !o.attachments.is_empty() {
            y += o.attachments.len() as f32 * (ATT_H + 6.0) + 14.0;
        }
        h.thread_y = y;
        if !o.thread.is_empty() {
            y += 34.0;
            for it in &o.thread {
                h.items.push(y);
                y += ITEM_H;
                if it.open {
                    y += it.lay.height + 16.0;
                }
                y += 6.0;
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
        if !o.remote {
            return;
        }
        let Some(body) = &o.body else { return };
        let b = self.lay.reader_body;
        let off = self.reader_scroll.offset();
        let (top, bottom) = (off - b.3, off + 2.0 * b.3);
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

    /// The attachment buttons of row `r` (window coordinates): Open, Save.
    fn att_buttons(&self, r: R) -> (R, R) {
        let label = t("plugin.mail.reader.openAttachment");
        let w = Button::new(label, ButtonKind::Secondary).size(12.5).width(&self.text);
        let save = (r.0 + r.2 - 4.0 - 32.0, r.1 + (r.3 - 32.0) / 2.0, 32.0, 32.0);
        let open = (save.0 - 6.0 - w, r.1 + (r.3 - 30.0) / 2.0, w, 30.0);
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
        let area = self.lay.reader;
        let bar = self.lay.reader_bar;
        let b = self.lay.reader_body;
        let stacked = self.lay.stacked;
        if area.2 < 1.0 {
            return;
        }
        if stacked {
            hits.push(((bar.0 + 4.0, bar.1 + 7.0, 44.0, 32.0), Hit::Back(Pane::Reader)));
        }
        for (r, a) in self.reader_bar.hits() {
            hits.push((r, a.map(Hit::Act).unwrap_or(Hit::More(Bar::Reader))));
        }
        let off = self.reader_scroll.offset();
        let inside_body = |r: R| r.1 >= b.1 - 0.5 && r.1 + r.3 <= b.1 + b.3 + 0.5;
        // Hits of the content, from the layout.
        let mut att_rows = Vec::new();
        let mut banner = None;
        let mut item_rows = Vec::new();
        if let Some(o) = &self.open {
            hits.push((b, Hit::Body));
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
            for k in 0..o.attachments.len() {
                let r = (ox, oy + o.head.atts_y + k as f32 * (ATT_H + 6.0), o.head.col, ATT_H);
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
                if r.1 + r.3 > b.1 && r.1 < b.1 + b.3 {
                    let top = r.1.max(b.1);
                    hits.push(((r.0, top, r.2, (r.1 + r.3).min(b.1 + b.3) - top), Hit::ThreadItem(k as u16)));
                }
                item_rows.push(r);
            }
        }
        if !cv.visible(area.0, area.1, area.2, area.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        if cv.visible(bar.0, bar.1, bar.2, bar.3) {
            if stacked {
                panes::back_button(cv, bar.0 + 26.0, bar.1 + BAR_MID, self.fx.get(Hit::Back(Pane::Reader)));
            }
            let acts = self.reader_actions();
            let fx = &self.fx;
            self.reader_bar.paint(cv, &mut self.text, &acts, |a| fx.get(Hit::Act(a)), fx.get(Hit::More(Bar::Reader)));
            editorial::hairline(cv, bar.0, bar.1 + bar.3 - 1.0, bar.2);
        }
        if !cv.visible(b.0, b.1, b.2, b.3) {
            return;
        }
        let remote = self.open.as_ref().is_some_and(|o| o.remote);
        let Mail { open, text, images, fx, empty, reader_scroll, .. } = self;
        let Some(o) = open else {
            clipped(cv, b, |cv| {
                let body = t("plugin.mail.empty.selectBody");
                let h = empty.layout(text, body, (b.2 - 32.0).max(40.0));
                let y = b.1 + ((b.3 - h) / 2.0).clamp(24.0, 120.0);
                empty.paint(cv, text, (b.0 + 16.0, y, b.2 - 32.0, h), icons::mail, t("plugin.mail.empty.selectTitle"), body);
            });
            return;
        };
        let h = &o.head;
        let (ox, oy) = (b.0 + h.x, b.1 - off);
        let search = th.color("control.search");
        clipped(cv, b, |cv| {
            editorial::eyebrow(cv, text, ox, (oy + 12.0 + 11.0).round(), &t("plugin.mail.reader.eyebrow").to_uppercase(), None);
            let lh = (h.title_size * 1.25).round();
            for (k, s) in h.title.iter().enumerate() {
                let y = oy + h.title_y + k as f32 * lh;
                text.draw(cv, s, ox, (y + lh / 2.0 + h.title_size * 0.36).round(), h.title_size, Weight::Medium, fg);
            }
            let when = model::format_full_date(&o.date);
            let meta = [o.from.as_str(), when.as_str()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
            text.draw_fit(cv, &meta, ox, (oy + h.meta_y + 9.0 + 13.0 * 0.36).round(), 13.0, Weight::Medium, muted, h.col);
            let lw = o.details.iter().map(|(k, _)| text.width(t(k), 11.0, Weight::Mono)).fold(0.0, f32::max) + 12.0;
            for (k, (label, value)) in o.details.iter().enumerate() {
                let y = oy + h.details_y + k as f32 * DETAIL_H + DETAIL_H / 2.0;
                text.draw(cv, &t(label).to_uppercase(), ox, (y + 10.5 * 0.36).round(), 10.5, Weight::Mono, muted);
                text.draw_fit(cv, value, ox + lw, (y + 12.5 * 0.36).round(), 12.5, Weight::Regular, fg, (h.col - lw).max(0.0));
            }
            editorial::hairline(cv, ox, oy + h.details_y + o.details.len() as f32 * DETAIL_H + 6.0, h.col);
            if let Some((r, s, tr)) = banner {
                fill_rrect(cv, r.0, r.1, r.2, r.3, 10.0, search);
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
                fill_rrect(cv, r.0, r.1, r.2, r.3, 10.0, search);
                let cy = r.1 + r.3 / 2.0;
                icons::file(cv, r.0 + 18.0, cy, 15.0, muted);
                let label = t("plugin.mail.reader.openAttachment");
                text.draw_fit(cv, &o.attachments[k].label, r.0 + 34.0, (cy + 13.0 * 0.36).round(), 13.0, Weight::Medium, fg, (open_r.0 - 8.0 - r.0 - 34.0).max(0.0));
                Button::new(label, ButtonKind::Secondary).size(12.5).paint(cv, text, open_r, fx.get(Hit::Attachment(k as u16, true)));
                tool_button(cv, save.0 + 16.0, save.1 + 16.0, 32.0, icons::download, fg, fx.get(Hit::Attachment(k as u16, false)));
            }
            if !o.thread.is_empty() {
                let ty = oy + h.thread_y;
                let label = i18n::tf("plugin.mail.reader.conversation", &[("count", &(o.thread.len() + 1).to_string())]).to_uppercase();
                editorial::eyebrow(cv, text, ox, (ty + 18.0).round(), &label, None);
                for (k, it) in o.thread.iter().enumerate() {
                    let r = item_rows[k];
                    let full = if it.open { (r.0, r.1, r.2, r.3 + it.lay.height + 16.0) } else { r };
                    if !cv.visible(full.0, full.1, full.2, full.3) {
                        continue;
                    }
                    fill_rrect(cv, full.0, full.1, full.2, full.3, 10.0, search);
                    lite_ui::widgets::highlight(cv, r, 10.0, 0.06, fx.get(Hit::ThreadItem(k as u16)));
                    let when = model::format_full_date(&it.date);
                    let x = r.0 + 14.0;
                    let right = text.draw_right(cv, &when, r.0 + r.2 - 14.0, (r.1 + 19.0 + 11.0 * 0.36).round(), 11.0, Weight::Mono, muted);
                    let from = if it.from.is_empty() { t("plugin.mail.list.unknownSender") } else { it.from.as_str() };
                    text.draw_fit(cv, from, x, (r.1 + 19.0 + 13.5 * 0.36).round(), 13.5, Weight::Medium, fg, (right - 10.0 - x).max(0.0));
                    if !it.open {
                        text.draw_fit(cv, &it.snippet, x, (r.1 + 38.0 + 12.0 * 0.36).round(), 12.0, Weight::Regular, muted, r.2 - 28.0);
                    } else {
                        fill_rect(cv, x, r.1 + r.3 - 6.0, r.2 - 28.0, 1.0, theme::current().color("control.separator"));
                        let colors = richtext::Colors::current();
                        richtext::paint(cv, text, &it.lay, (x, r.1 + r.3 + 4.0), &colors, |_, _, _| false);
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
        let Some(o) = &self.open else { return };
        let b = self.lay.reader_body;
        let off = self.reader_scroll.offset();
        let (lx, ly) = (x - b.0 - o.head.x, y - b.1 + off - o.head.body_y);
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
