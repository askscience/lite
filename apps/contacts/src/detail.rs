//! The detail pane: its bar (Back while stacked, the title, the contact's or
//! the editor's actions) and, viewing a contact, the hero (photo, name, work
//! line, groups) and the sections of labelled values with copy buttons.

use chrono::Local;
use lite_compat::Db;
use lite_contacts_core::model::Contact;
use lite_ui::canvas::clipped;
use lite_ui::data::{self, KeyValue, CHIP_H};
use lite_ui::editorial;
use lite_ui::i18n;
use lite_ui::panes;
use lite_ui::text::wrap;
use lite_ui::{compact, theme, Canvas, Text, Weight, R};

use crate::model;
use crate::{icons, t, Bar, Contacts, Hit, Mode, Pane, DBAR};

const COPY_W: f32 = 36.0;
const AVATAR: f32 = 96.0;
const NOTE_SIZE: f32 = 13.5;
const NOTE_LINE: f32 = 20.0;

/// The name shown for a contact ("No name" when it has none).
pub fn display_name(c: &Contact) -> String {
    let n = c.display_name();
    if n.trim().is_empty() {
        t("plugin.contacts.noName").to_string()
    } else {
        n
    }
}

/// A section of the detail: its title and its rows.
#[derive(Default)]
pub struct Section {
    pub title: &'static str,
    pub y: f32,
    pub kv: KeyValue,
    /// Index of the section's first row in `DetailLay::values`.
    pub first: usize,
    /// The rows have copy buttons.
    pub copy: bool,
}

/// One value of the detail: what Copy puts on the clipboard, and a link to open.
pub struct Value {
    pub text: String,
    pub link: Option<String>,
}

/// The contact as laid out, in content coordinates (from the top left of the
/// pane's body, before scrolling).
#[derive(Default)]
pub struct DetailLay {
    pub pad: f32,
    pub centered: bool,
    pub avatar: (f32, f32),
    pub name: String,
    pub name_size: f32,
    pub name_lines: Vec<(usize, usize)>,
    pub name_y: f32,
    pub meta: String,
    pub meta_y: f32,
    /// Group chips: label, rectangle.
    pub groups: Vec<(String, R)>,
    pub sections: Vec<Section>,
    pub values: Vec<Value>,
    pub notes: String,
    pub notes_lines: Vec<(usize, usize)>,
    pub notes_y: f32,
    pub account: String,
    pub account_y: f32,
    pub height: f32,
    /// The bar's title.
    pub title: String,
}

impl DetailLay {
    pub fn value_of(&self, n: usize) -> Option<String> {
        self.values.get(n).map(|v| v.text.clone())
    }

    pub fn link_of(&self, n: usize) -> Option<String> {
        self.values.get(n).and_then(|v| v.link.clone())
    }
}

/// Lays out contact `c` for a body `w` wide.
fn lay_contact(d: &mut DetailLay, text: &Text, c: &Contact, account: Option<&str>, w: f32) {
    d.pad = (w * 0.04).clamp(14.0, 40.0).round();
    let inner = (w - 2.0 * d.pad).max(40.0);
    d.centered = w <= 560.0;
    d.name = display_name(c);
    d.name_size = (w * 0.05).clamp(22.0, 30.0).round();
    let mut work: Vec<String> = Vec::new();
    if !c.nickname.is_empty() && c.nickname != c.display_name() {
        work.push(format!("\"{}\"", c.nickname));
    }
    if !c.title.is_empty() {
        work.push(c.title.clone());
    }
    let org = [c.company.as_str(), c.department.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(", ");
    if !org.is_empty() {
        work.push(org);
    }
    d.meta = work.join(" · ");
    let top = 20.0;
    // The hero: avatar and text side by side, or stacked and centered.
    let text_w = if d.centered { inner } else { (inner - AVATAR - 20.0).max(40.0) };
    wrap(text, &d.name, d.name_size, Weight::Medium, text_w, &mut d.name_lines);
    let name_h = d.name_lines.len().max(1) as f32 * (d.name_size * 1.15).round();
    let meta_h = if d.meta.is_empty() { 0.0 } else { 6.0 + 16.0 };
    let widths: Vec<f32> = c.groups.iter().map(|g| data::chip_width(text, g, false, false)).collect();
    let mut rects = Vec::new();
    let chips_h = if c.groups.is_empty() { 0.0 } else { 6.0 + data::flow(widths, 0.0, 0.0, text_w, CHIP_H, 6.0, &mut rects) };
    let block_h = name_h + meta_h + chips_h;
    let (tx, ty, hero_h);
    if d.centered {
        d.avatar = (w / 2.0, top + AVATAR / 2.0);
        tx = d.pad;
        ty = top + AVATAR + 14.0;
        hero_h = AVATAR + 14.0 + block_h;
    } else {
        d.avatar = (d.pad + AVATAR / 2.0, top + (AVATAR.max(block_h)) / 2.0);
        tx = d.pad + AVATAR + 20.0;
        ty = top + ((AVATAR - block_h) / 2.0).max(0.0);
        hero_h = AVATAR.max(block_h);
    }
    d.name_y = ty;
    d.meta_y = ty + name_h + 6.0;
    let chips_y = ty + name_h + meta_h + 6.0;
    d.groups.clear();
    // Centered: each line of chips centered (flow placed them from x = 0).
    let mut line_w: Vec<(f32, f32)> = Vec::new();
    for r in &rects {
        match line_w.last_mut() {
            Some((y, right)) if *y == r.1 => *right = r.0 + r.2,
            _ => line_w.push((r.1, r.0 + r.2)),
        }
    }
    for (g, r) in c.groups.iter().zip(rects) {
        let dx = if d.centered { line_w.iter().find(|l| l.0 == r.1).map(|l| (text_w - l.1) / 2.0).unwrap_or(0.0) } else { 0.0 };
        d.groups.push((g.clone(), ((tx + r.0 + dx).round(), chips_y + r.1, r.2, r.3)));
    }
    let mut y = top + hero_h + 18.0;
    // Sections of labelled values.
    d.values.clear();
    let mut secs = std::mem::take(&mut d.sections);
    let mut n = 0;
    let mut add = |title: &'static str, rows: Vec<(String, String, Option<String>)>, copy: bool, y: &mut f32, d: &mut DetailLay| {
        if rows.is_empty() {
            return;
        }
        if n == secs.len() {
            secs.push(Section::default());
        }
        let s = &mut secs[n];
        n += 1;
        s.title = title;
        s.copy = copy;
        s.first = d.values.len();
        s.y = *y + 18.0;
        let trail = if copy { COPY_W } else { 0.0 };
        s.kv.layout(text, rows.iter().map(|(k, v, _)| (k.as_str(), v.as_str())), inner, trail);
        *y = s.y + s.kv.height;
        for (_, v, link) in rows {
            d.values.push(Value { text: v, link });
        }
    };
    let labeled = |items: &[lite_contacts_core::model::Labeled]| items.iter().map(|p| (model::label_text(&p.label), p.value.clone(), None)).collect::<Vec<_>>();
    add(t("plugin.contacts.field.phones"), labeled(&c.phones), true, &mut y, d);
    add(t("plugin.contacts.field.emails"), labeled(&c.emails), true, &mut y, d);
    let addrs = c
        .addresses
        .iter()
        .map(|a| {
            let city = [a.postal_code.as_str(), a.city.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" ");
            let lines: Vec<&str> = [a.street.as_str(), city.as_str(), a.region.as_str(), a.country.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
            (model::label_text(&a.label), lines.join("\n"), None)
        })
        .collect();
    add(t("plugin.contacts.field.addresses"), addrs, true, &mut y, d);
    let urls = c
        .urls
        .iter()
        .map(|u| {
            let v = u.value.trim();
            let lower = v.to_ascii_lowercase();
            let href = if lower.starts_with("http://") || lower.starts_with("https://") { v.to_string() } else { format!("https://{v}") };
            (model::label_text(&u.label), u.value.clone(), Some(href))
        })
        .collect();
    add(t("plugin.contacts.field.urls"), urls, true, &mut y, d);
    if !c.birthday.is_empty() {
        let mut v = model::format_birthday(&c.birthday);
        if let Some(age) = model::age(&c.birthday, Local::now().date_naive()) {
            v = format!("{v} · {}", i18n::tp("plugin.contacts.age", age as i64, &[]));
        }
        add(t("plugin.contacts.field.birthday"), vec![(String::new(), v, None)], false, &mut y, d);
    }
    secs.truncate(n);
    d.sections = secs;
    d.notes.clear();
    d.notes_lines.clear();
    if !c.notes.is_empty() {
        d.notes.push_str(&c.notes);
        d.notes_y = y + 18.0 + 18.0 + 6.0;
        wrap(text, &d.notes, NOTE_SIZE, Weight::Regular, inner, &mut d.notes_lines);
        y = d.notes_y + d.notes_lines.len() as f32 * NOTE_LINE;
    }
    d.account.clear();
    if let Some(name) = account {
        d.account = i18n::tf("plugin.contacts.syncedWith", &[("name", name)]);
        d.account_y = y + 24.0;
        y = d.account_y + 16.0;
    }
    d.height = y + 32.0;
}

impl Contacts {
    pub fn layout_detail(&mut self) {
        let d = self.lay.detail;
        let compact = compact::is_compact(self.w);
        self.lay.dbar = (d.0, d.1, d.2, DBAR);
        self.lay.dbody = (d.0, d.1 + DBAR, d.2, (d.3 - DBAR).max(0.0));
        let mut left = d.0 + 12.0;
        if self.lay.stacked {
            left = d.0 + 8.0 + panes::BACK + 8.0;
        }
        self.dlay.title = match (self.mode, &self.detail) {
            (Mode::New, _) => t("plugin.contacts.newContact").to_string(),
            (Mode::Edit, _) => t("plugin.contacts.editContact").to_string(),
            (Mode::View, Some(c)) => display_name(c),
            _ => String::new(),
        };
        let acts = self.detail_actions();
        let cy = d.1 + DBAR / 2.0;
        // The title keeps at least a little room; the bar takes the rest.
        let title_min = if self.dlay.title.is_empty() { 0.0 } else { 60.0 };
        let bx = left + title_min;
        self.detail_bar.layout(&self.text, &acts, (bx, cy - 16.0, (d.0 + d.2 - 10.0 - bx).max(0.0), 32.0), compact);
        if self.mode == Mode::View {
            let account = self.detail.as_ref().and_then(|c| c.account_id.as_deref()).map(|id| self.accounts.iter().find(|a| a.id == id).map(|a| a.label.as_str()).unwrap_or("CardDAV"));
            if let Some(c) = &self.detail {
                lay_contact(&mut self.dlay, &self.text, c, account, self.lay.dbody.2);
            } else {
                self.dlay.height = 0.0;
            }
            self.detail_scroll.layout(self.dlay.height, self.lay.dbody.3);
        } else {
            self.layout_editor();
        }
    }

    /// The detail pane's hits, from the layout alone: a repaint of another area
    /// keeps them all.
    pub fn detail_hits(&self, hits: &mut Vec<(R, Hit)>) {
        let bar = self.lay.dbar;
        if self.lay.stacked {
            let cy = bar.1 + bar.3 / 2.0;
            hits.push(((bar.0 + 8.0, cy - panes::BACK / 2.0, panes::BACK, panes::BACK), Hit::Back));
        }
        for (r, a) in self.detail_bar.hits() {
            hits.push((r, a.map(Hit::Act).unwrap_or(Hit::More(Bar::Detail))));
        }
        if self.mode != Mode::View {
            return self.editor_hits(hits);
        }
        if self.detail.is_none() {
            return;
        }
        let body = self.lay.dbody;
        let o = (body.0, body.1 - self.detail_scroll.offset());
        let mut local = Vec::new();
        contact_hits(&self.dlay, o, body.2, &mut local);
        for (r, h) in local {
            let top = r.1.max(body.1);
            let bottom = (r.1 + r.3).min(body.1 + body.3);
            if bottom > top {
                hits.push(((r.0, top, r.2, bottom - top), h));
            }
        }
    }

    pub fn paint_detail(&mut self, cv: &mut Canvas) {
        let d = self.lay.detail;
        if !cv.visible(d.0, d.1, d.2, d.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        // The bar.
        let bar = self.lay.dbar;
        let cy = bar.1 + bar.3 / 2.0;
        let mut x = bar.0 + 16.0;
        if self.lay.stacked {
            let r = (bar.0 + 8.0, cy - panes::BACK / 2.0, panes::BACK, panes::BACK);
            panes::back_button(cv, r.0 + r.2 / 2.0, cy, self.fx.get(Hit::Back));
            x = r.0 + r.2 + 8.0;
        }
        let right = self.detail_bar.area().map(|a| a.0 - 8.0).unwrap_or(bar.0 + bar.2 - 10.0);
        if !self.dlay.title.is_empty() {
            self.text.draw_fit(cv, &self.dlay.title, x, (cy + 15.0 * 0.36).round(), 15.0, Weight::Medium, fg, (right - x).max(0.0));
        }
        let acts = self.detail_actions();
        let fx = &self.fx;
        self.detail_bar.paint(cv, &mut self.text, &acts, |a| fx.get(Hit::Act(a)), fx.get(Hit::More(Bar::Detail)));
        if self.mode != Mode::View {
            return self.paint_editor(cv);
        }
        let body = self.lay.dbody;
        let Some(c) = &self.detail else {
            if self.loaded && self.pane_live(Pane::Detail) {
                let title = if self.rows.is_empty() { t("plugin.contacts.empty.title") } else { t("plugin.contacts.empty.pick") };
                let h = self.empty.layout(&self.text, "", body.2);
                let y = body.1 + (body.3 * 0.12).round();
                self.empty.paint(cv, &mut self.text, (body.0, y, body.2, h), icons::user, title, "");
            }
            return;
        };
        let off = self.detail_scroll.offset();
        let (ox, oy) = (body.0, body.1 - off);
        let Contacts { dlay, text, fx, photos, db, .. } = self;
        let (id, rev, has_photo) = (c.id.as_str(), c.photo_rev, c.has_photo);
        clipped(cv, body, |cv| paint_contact(cv, text, dlay, photos, db, (id, rev, has_photo), (ox, oy), body.2, fx));
        if self.detail_scroll.scrolls() {
            self.detail_scroll.paint_bar(cv, body);
        }
        let _ = muted;
    }
}

/// The hits of a contact laid out by `d` at origin `o`, `w` wide.
fn contact_hits(d: &DetailLay, o: (f32, f32), w: f32, hits: &mut Vec<(R, Hit)>) {
    for (i, (_, r)) in d.groups.iter().enumerate() {
        hits.push(((o.0 + r.0, o.1 + r.1, r.2, r.3), Hit::HeroGroup(i as u16)));
    }
    let inner = w - 2.0 * d.pad;
    let x = o.0 + d.pad;
    for s in &d.sections {
        let sy = o.1 + s.y;
        for i in 0..s.kv.rows.len() {
            let n = (s.first + i) as u16;
            let r = s.kv.row_rect(i, x, sy, inner);
            if d.values[s.first + i].link.is_some() {
                hits.push(((r.0, r.1, r.2 - s.kv.trail, r.3), Hit::Value(n)));
            }
            if s.copy {
                let (cx, cy) = s.kv.trail_center(i, x, sy, inner);
                hits.push(((cx - 16.0, cy - 16.0, 32.0, 32.0), Hit::Copy(n)));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_contact(
    cv: &mut Canvas,
    text: &mut Text,
    d: &DetailLay,
    photos: &mut crate::photos::Photos,
    db: &Db,
    photo: (&str, i64, bool),
    o: (f32, f32),
    w: f32,
    fx: &lite_ui::anim::Fades<Hit>,
) {
    let th = theme::current();
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    let inner = w - 2.0 * d.pad;
    // Hero.
    let (ax, ay) = (o.0 + d.avatar.0, o.1 + d.avatar.1);
    let pm = if photo.2 { photos.get(db, photo.0, photo.1, AVATAR as u32) } else { None };
    data::avatar(cv, text, ax, ay, AVATAR, &d.name, &lite_ui::data::initials(&d.name), pm);
    let tx = if d.centered { o.0 + d.pad } else { o.0 + d.pad + AVATAR + 20.0 };
    let tw = if d.centered { inner } else { inner - AVATAR - 20.0 };
    let lh = (d.name_size * 1.15).round();
    let mut y = o.1 + d.name_y;
    for &(a, b) in &d.name_lines {
        let line = &d.name[a..b];
        let base = (y + d.name_size * 0.9).round();
        if d.centered {
            text.draw_center(cv, line, tx + tw / 2.0, base, d.name_size, Weight::Medium, fg);
        } else {
            text.draw(cv, line, tx, base, d.name_size, Weight::Medium, fg);
        }
        y += lh;
    }
    if !d.meta.is_empty() {
        let base = (o.1 + d.meta_y + 12.0).round();
        let s = text.fit(&d.meta, 13.0, Weight::Regular, tw);
        if d.centered {
            text.draw_center(cv, &s, tx + tw / 2.0, base, 13.0, Weight::Regular, muted);
        } else {
            text.draw(cv, &s, tx, base, 13.0, Weight::Regular, muted);
        }
    }
    for (i, (g, r)) in d.groups.iter().enumerate() {
        let r = (o.0 + r.0, o.1 + r.1, r.2, r.3);
        let h = Hit::HeroGroup(i as u16);
        data::chip(cv, text, r, g, None, false, fx.get(h), None);
    }
    // Sections.
    let x = o.0 + d.pad;
    for s in &d.sections {
        let sy = o.1 + s.y;
        if !cv.visible(x, sy - 18.0, inner, s.kv.height + 18.0) {
            continue;
        }
        editorial::eyebrow(cv, text, x, (sy - 6.0).round(), &s.title.to_uppercase(), None);
        let first = s.first;
        s.kv.paint(cv, text, x, sy, inner, |i| fx.get(Hit::Value((first + i) as u16)).max(fx.get(Hit::Copy((first + i) as u16))) * 0.6, |_| fg);
        for i in 0..s.kv.rows.len() {
            let n = (first + i) as u16;
            if s.copy {
                let (cx, cy) = s.kv.trail_center(i, x, sy, inner);
                lite_ui::button::tool_button(cv, cx, cy, 32.0, icons::copy, muted, fx.get(Hit::Copy(n)));
            }
        }
    }
    if !d.notes.is_empty() {
        editorial::eyebrow(cv, text, x, (o.1 + d.notes_y - 12.0).round(), &t("plugin.contacts.field.notes").to_uppercase(), None);
        let mut y = o.1 + d.notes_y;
        for &(a, b) in &d.notes_lines {
            if cv.visible(x, y, inner, NOTE_LINE) {
                text.draw(cv, &d.notes[a..b], x, (y + 14.0).round(), NOTE_SIZE, Weight::Regular, fg);
            }
            y += NOTE_LINE;
        }
    }
    if !d.account.is_empty() {
        text.draw_fit(cv, &d.account.to_uppercase(), x, (o.1 + d.account_y + 11.0).round(), 10.5, Weight::Mono, muted, inner);
    }
}
