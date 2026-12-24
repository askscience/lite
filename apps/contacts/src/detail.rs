//! The contact that is open: its head (the photo, the name, what they do and where,
//! what one can do with them), then a row for each value, the groups and the notes.
//! While it is edited, the form is in its place ([`crate::editor`]).

use chrono::{Duration, Local};
use lite_contacts_core::birthdays;
use lite_contacts_core::model::{Contact, Labeled};
use lite_contacts_core::store;
use lite_ui::backdrop::{Backdrop, Whole};
use lite_ui::button::{IconButton, ICON};
use lite_ui::canvas::clipped;
use lite_ui::data::{self, CHIP_H};
use lite_ui::head::{self, Content, HeadAction, Kind};
use lite_ui::i18n;
use lite_ui::parts::{self, ROW_PAD, ROW_TWO, SMALL};
use lite_ui::text::{baseline, wrap};
use lite_ui::tint::Tint;
use lite_ui::{icon, theme, top, Canvas, Text, Weight, R};
use std::rc::Rc;

use crate::model;
use crate::{photos, t, Act, Contacts, Hit, Mode, OWN, USER};

/// The least height of a head, and the ground of a page that has none.
const HEAD_H: f32 = 360.0;
const GROUND_H: f32 = 260.0;
/// The size of a row's icon, and from it to the text.
const GLYPH: f32 = 20.0;
const GLYPH_GAP: f32 = 14.0;
const LINE: f32 = 20.3;
const TITLE: f32 = 14.0;
const NOTE_LINE: f32 = 22.0;

/// The name shown for a contact ("No name" when it has none).
pub fn display_name(c: &Contact) -> String {
    let n = c.display_name();
    if n.trim().is_empty() {
        t("plugin.contacts.noName").to_string()
    } else {
        n
    }
}

/// One value of the contact: what Copy puts on the clipboard, and a link to open.
#[derive(Default)]
pub struct Value {
    pub text: String,
    pub link: Option<String>,
    icon: &'static str,
    small: String,
    lines: Vec<(usize, usize)>,
    /// Its row, from the top of the page.
    r: R,
}

/// The contact as laid out, from the top left of its page, before scrolling.
#[derive(Default)]
pub struct DetailLay {
    pub head: head::Head,
    /// What the head's buttons do.
    pub acts: Vec<Hit>,
    pub values: Vec<Value>,
    /// Group chips: label, rectangle.
    pub groups: Vec<(String, R)>,
    notes: String,
    notes_lines: Vec<(usize, usize)>,
    notes_y: f32,
    account: String,
    account_y: f32,
    pub height: f32,
    /// The name.
    pub title: String,
    /// The contact's photo: what names it, and nothing without one.
    photo: String,
    pub mail: Option<String>,
    pub phone: Option<String>,
}

impl DetailLay {
    pub fn value_of(&self, n: usize) -> Option<String> {
        self.values.get(n).map(|v| v.text.clone())
    }

    pub fn link_of(&self, n: usize) -> Option<String> {
        self.values.get(n).and_then(|v| v.link.clone())
    }
}

/// "Email · Work": what a value is, and its label when it says more.
fn with_label(what: &str, label: &str) -> String {
    match label.trim().to_lowercase().as_str() {
        "" | "other" => what.to_string(),
        _ => format!("{what} · {}", model::label_text(label)),
    }
}

/// "Birthday, in 81 days", with the age where the year is known.
fn birthday_note(b: &str) -> String {
    let today = Local::now().date_naive();
    let next = birthdays::occurrences(b, today, today + Duration::days(366)).first().map(|o| (o.date - today).num_days());
    let mut s = match next {
        Some(0) => t("lite.contacts.birthday.today").to_string(),
        Some(n) => i18n::tp("lite.contacts.birthday.in", n, &[]),
        None => t("plugin.contacts.field.birthday").to_string(),
    };
    if let Some(age) = model::age(b, today).filter(|a| *a >= 0) {
        s.push_str(" · ");
        s.push_str(&i18n::tp("plugin.contacts.age", age as i64, &[]));
    }
    s
}

/// The line under the name: the nickname, what they do, where, their town.
fn work_line(c: &Contact) -> String {
    let mut v: Vec<String> = Vec::new();
    if !c.nickname.is_empty() && c.nickname != c.display_name() {
        v.push(format!("\"{}\"", c.nickname));
    }
    let org = [c.company.as_str(), c.department.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(", ");
    let city = c.addresses.iter().map(|a| a.city.trim()).find(|s| !s.is_empty()).unwrap_or_default();
    // A company called like its town says both.
    let city = if city.to_lowercase() == org.trim().to_lowercase() { "" } else { city };
    v.extend([c.title.as_str(), &org, city].into_iter().filter(|s| !s.is_empty()).map(str::to_string));
    v.join(" · ")
}

/// Lays out contact `c` on a page `w` wide that starts at `x`, its name `title_size` tall.
fn lay_contact(d: &mut DetailLay, text: &Text, c: &Contact, account: Option<&str>, x: f32, w: f32, title_size: f32) {
    let first = |l: &[Labeled]| l.iter().map(|p| p.value.trim().to_string()).find(|s| !s.is_empty());
    (d.mail, d.phone) = (first(&c.emails), first(&c.phones));
    d.photo = if c.has_photo { format!("{}:{}", c.id, c.photo_rev) } else { String::new() };
    // What one can do: the first is the main one.
    let mut todo: Vec<(Hit, &'static str, &str, bool)> = Vec::new();
    if d.mail.is_some() {
        todo.push((Hit::Mail, "ui/mail", t("lite.contacts.write"), false));
    }
    if d.phone.is_some() {
        todo.push((Hit::Phone, "ui/message-circle", t("plugin.contacts.field.phones"), false));
    }
    let favorite = t(if c.favorite { "plugin.contacts.action.unfavorite" } else { "plugin.contacts.action.favorite" });
    todo.push((Hit::Act(Act::Favorite), "ui/star", favorite, c.favorite));
    let edit = (Hit::Act(Act::Edit), "ui/pencil", t("plugin.contacts.action.edit"), false);
    todo.insert(if todo.len() == 1 { 0 } else { todo.len() }, edit);
    let actions = todo.iter().enumerate().map(|(i, (_, icon, name, on))| if i == 0 { HeadAction::Key(*icon, name.to_string()) } else { HeadAction::Round(*icon, name.to_string(), *on) }).collect();
    d.acts = todo.iter().map(|a| a.0).collect();
    d.title = display_name(c);
    let kind = if c.has_photo { Kind::Face } else { Kind::Plain };
    d.head.x = x;
    d.head.layout(text, w, &Content { kind, title: &d.title, sub: &work_line(c), actions, min_height: HEAD_H, title_size, ..Content::default() });

    // The values.
    let mut rows: Vec<(&'static str, String, String, Option<String>)> = Vec::new();
    for p in &c.emails {
        rows.push(("ui/mail", p.value.clone(), with_label(t("plugin.contacts.field.emails"), &p.label), Some(format!("mailto:{}", p.value.trim()))));
    }
    for p in &c.phones {
        let label = model::label_text(&p.label);
        let link = lite_core::open::opens_scheme("tel").then(|| format!("tel:{}", p.value.split_whitespace().collect::<String>()));
        rows.push(("ui/message-circle", p.value.clone(), if label.is_empty() { t("plugin.contacts.field.phones").to_string() } else { label }, link));
    }
    if !c.birthday.is_empty() {
        rows.push(("ui/gift", model::format_birthday(&c.birthday), birthday_note(&c.birthday), None));
    }
    for a in &c.addresses {
        let city = [a.postal_code.as_str(), a.city.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" ");
        let line = [a.street.as_str(), city.as_str(), a.region.as_str(), a.country.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
        let label = model::label_text(&a.label);
        rows.push(("ui/home", line, if label.is_empty() { t("plugin.contacts.field.addresses").to_string() } else { label }, None));
    }
    for u in &c.urls {
        let v = u.value.trim();
        let lower = v.to_ascii_lowercase();
        let href = if lower.starts_with("http://") || lower.starts_with("https://") { v.to_string() } else { format!("https://{v}") };
        rows.push(("ui/globe", v.to_string(), with_label(t("plugin.contacts.field.urls"), &u.label), Some(href)));
    }
    let pad = parts::page_pad(w);
    let (x0, inner) = (x + pad, (w - 2.0 * pad).max(40.0));
    let line = theme::line(LINE);
    let mut y = d.head.h + if pad < 30.0 { 4.0 } else { 6.0 };
    d.values.clear();
    for (icon, value, small, link) in rows {
        let mut lines = Vec::new();
        wrap(text, &value, TITLE, Weight::Medium, inner - GLYPH - GLYPH_GAP - ICON, &mut lines);
        let h = theme::line(ROW_TWO) + lines.len().saturating_sub(1) as f32 * line;
        d.values.push(Value { text: value, link, icon, small, lines, r: (x0 - ROW_PAD, y, inner + 2.0 * ROW_PAD, h) });
        y += h;
    }
    // The groups on one line; those that do not fit are behind "+N".
    d.groups.clear();
    if !c.groups.is_empty() {
        y += 14.0;
        let widths: Vec<f32> = c.groups.iter().map(|g| data::chip_width(text, g, false, false)).collect();
        let mut rects = Vec::new();
        let left = data::one_line(&widths, data::chip_width(text, "+99", false, false), x0, y, inner, CHIP_H, 6.0, &mut rects);
        let more = (left > 0).then(|| format!("+{left}"));
        d.groups.extend(c.groups[..c.groups.len() - left].iter().cloned().chain(more).zip(rects));
        y += CHIP_H;
    }
    d.notes.clear();
    d.notes_lines.clear();
    if !c.notes.trim().is_empty() {
        d.notes.push_str(c.notes.trim_end());
        d.notes_y = y + 20.0;
        wrap(text, &d.notes, TITLE, Weight::Regular, inner.min(640.0), &mut d.notes_lines);
        y = d.notes_y + d.notes_lines.len() as f32 * theme::line(NOTE_LINE);
    }
    d.account.clear();
    if let Some(name) = account {
        d.account = i18n::tf("plugin.contacts.syncedWith", &[("name", name)]);
        d.account_y = y + 20.0;
        y = d.account_y + line;
    }
    d.height = y + 30.0;
}

impl Contacts {
    pub fn layout_detail(&mut self) {
        let d = self.lay.detail;
        if self.mode != Mode::View {
            self.lay.dbody = (d.0, d.1 + top::H, d.2, (d.3 - top::H).max(0.0));
            return self.layout_editor();
        }
        self.lay.dbody = d;
        let account = self.detail.as_ref().and_then(|c| c.account_id.as_deref()).map(|id| self.accounts.iter().find(|a| a.id == id).map(|a| a.label.as_str()).unwrap_or("CardDAV"));
        if let Some(c) = &self.detail {
            lay_contact(&mut self.dlay, &self.text, c, account, d.0, d.2, parts::title_size(self.w));
        } else {
            self.dlay.height = 0.0;
        }
        self.detail_scroll.layout(self.dlay.height, d.3);
    }

    /// The detail pane's hits, from the layout alone: a repaint of another area
    /// keeps them all.
    pub fn detail_hits(&self, hits: &mut Vec<(R, Hit)>) {
        if self.mode != Mode::View {
            return self.editor_hits(hits);
        }
        if self.detail.is_none() {
            return;
        }
        let body = self.lay.dbody;
        let dy = -self.detail_scroll.offset();
        let d = &self.dlay;
        let mut add = |r: R, h: Hit| {
            let (top, bottom) = ((r.1 + dy).max(top::H), (r.1 + dy + r.3).min(body.1 + body.3));
            if bottom > top {
                hits.push(((r.0, top, r.2, bottom - top), h));
            }
        };
        for (r, h) in d.head.actions.iter().zip(&d.acts) {
            add(*r, *h);
        }
        for (i, v) in d.values.iter().enumerate() {
            add(v.r, Hit::Value(i as u16));
            add(copy_rect(v.r), Hit::Copy(i as u16));
        }
        for (i, (_, r)) in d.groups.iter().enumerate() {
            add(*r, Hit::HeroGroup(i as u16));
        }
    }

    pub fn paint_detail(&mut self, cv: &mut Canvas) {
        let d = self.lay.detail;
        if !cv.visible(d.0, d.1, d.2, d.3) {
            return;
        }
        if self.mode != Mode::View {
            head::still_tone(cv, (d.0, d.1, d.2, GROUND_H));
            self.detail_scroll.pane(cv, self.lay.dbody);
            return self.paint_editor(cv);
        }
        if self.detail.is_none() {
            head::tone_down(cv, (d.0, d.1, d.2, GROUND_H));
            if self.loaded {
                let title = if self.rows.is_empty() { t("plugin.contacts.empty.title") } else { t("plugin.contacts.empty.pick") };
                self.empty.paint_in(cv, &mut self.text, (d.0, d.1 + top::H, d.2, d.3 - top::H), "ui/user", title, "");
            }
            return;
        }
        self.detail_scroll.pane(cv, d);
        let off = self.detail_scroll.offset();
        let made = self.portrait(cv.scale());
        let Contacts { dlay, text, fx, .. } = self;
        clipped(cv, d, |cv| {
            dlay.head.paint(cv, text, -off, made.as_deref(), |i| dlay.acts.get(i).map_or(0.0, |h| fx.get(*h)));
            cv.shifted(0.0, -off, |cv| paint_values(cv, text, dlay, d.0, d.2, fx));
        });
        if self.detail_scroll.scrolls() {
            self.detail_scroll.paint_bar(cv, d);
        }
    }

    /// The photo in the head, made off the UI thread.
    fn portrait(&mut self, scale: f32) -> Option<Rc<Backdrop>> {
        let (Some(c), Some(backs)) = (&self.detail, &mut self.backs) else { return None };
        if self.dlay.photo.is_empty() {
            return None;
        }
        let db = &self.db;
        backs.head(0, &self.dlay.photo, &self.dlay.head.spec(scale), || {
            let bytes = store::get_photo(db, USER, &c.id).ok().flatten();
            Box::new(move || photos::picture(&bytes?)) as Whole
        })
    }

    /// Gives the window the tint of the person that is open.
    pub fn retint(&mut self, cx: &mut lite_ui::app::Cx<Self>) {
        let shown = if self.detail.is_some() { self.dlay.photo.as_str() } else { "" };
        if self.photo_shown != shown {
            self.photo_shown = shown.to_string();
            if let Some(b) = &mut self.backs {
                b.forget(0);
            }
        }
        let tint = match &self.detail {
            _ if !self.pane_live(crate::Pane::Detail) => OWN,
            Some(c) if self.dlay.photo.is_empty() => Tint::of_color(data::avatar_color(&display_name(c))),
            Some(_) => self.backs.as_ref().and_then(|b| b.tint(0)).unwrap_or(OWN),
            None => OWN,
        };
        cx.set_tint(self.id, Some(tint));
    }
}

/// The copy button of row `r`.
fn copy_rect(r: R) -> R {
    (r.0 + r.2 - ROW_PAD - ICON + 6.0, r.1 + (r.3 - ICON) / 2.0, ICON, ICON)
}

/// The rows of the contact, its groups and its notes, on a page from `x`, `w` wide.
fn paint_values(cv: &mut Canvas, text: &mut Text, d: &DetailLay, x: f32, w: f32, fx: &lite_ui::anim::Fades<Hit>) {
    let th = theme::current();
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    let line = theme::line(LINE);
    let pad = parts::page_pad(w);
    let (x0, inner) = (x + pad, w - 2.0 * pad);
    for (i, v) in d.values.iter().enumerate() {
        let r = v.r;
        if !cv.visible(r.0, r.1, r.2, r.3) {
            continue;
        }
        let copy = fx.get(Hit::Copy(i as u16));
        let hover = fx.get(Hit::Value(i as u16)).max(copy);
        data::row_hover(cv, r, hover);
        icon::draw(cv, v.icon, x0 + GLYPH / 2.0, r.1 + r.3 / 2.0, GLYPH, fg);
        let tx = x0 + GLYPH + GLYPH_GAP;
        let mut y = r.1 + (r.3 - (v.lines.len() + 1) as f32 * line) / 2.0;
        for &(a, b) in &v.lines {
            text.draw(cv, v.text[a..b].trim_end(), tx, baseline(y, line, TITLE), TITLE, Weight::Medium, fg);
            y += line;
        }
        text.draw_fit(cv, &v.small, tx, baseline(y, line, TITLE), SMALL, Weight::Regular, muted, x0 + inner - ICON - tx);
        if hover > 0.0 {
            IconButton::new("ui/copy").size(17.0).color(lite_ui::color::fade(muted, hover)).paint(cv, copy_rect(r), copy);
        }
    }
    for (i, (g, r)) in d.groups.iter().enumerate() {
        data::chip(cv, text, *r, g, None, false, fx.get(Hit::HeroGroup(i as u16)), None);
    }
    let line = theme::line(NOTE_LINE);
    let mut y = d.notes_y;
    for &(a, b) in &d.notes_lines {
        if cv.visible(x0, y, inner, line) {
            text.draw(cv, d.notes[a..b].trim_end(), x0, baseline(y, line, TITLE), TITLE, Weight::Regular, fg);
        }
        y += line;
    }
    if !d.account.is_empty() {
        let line = theme::line(LINE);
        text.draw_fit(cv, &d.account, x0, baseline(d.account_y, line, SMALL), SMALL, Weight::Regular, muted, inner);
    }
}
