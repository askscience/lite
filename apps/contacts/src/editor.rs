//! The contact editor, in the detail pane: the photo, the name parts and the
//! work fields in a grid, the lists of phones, emails, addresses and websites
//! (each item with its label), the birthday, the groups, the favourite switch,
//! the account and the notes.
//!
//! Everything is laid out in window coordinates as if the pane were not
//! scrolled, and painted moved up by the scroll offset.

use std::collections::BTreeMap;

use chrono::{Datelike, Local};
use lite_contacts_core::model::Contact;
use lite_contacts_core::{ops, text::fold};
use lite_ui::app::Cx;
use lite_ui::canvas::clipped;
use lite_ui::data::{self, CHIP_H};
use lite_ui::datepicker::{Date, DatePicker, Part};
use lite_ui::editorial;
use lite_ui::field::{self, FieldEvent, TextField, ToggleRow, LABEL_GAP, LABEL_H};
use lite_ui::filechooser::{Filter as FileFilter, Options};
use lite_ui::keys::code;
use lite_ui::menu::{Menu, Select};
use lite_ui::parts::{self, PageTitle};
use lite_ui::textarea::{TaEvent, TaStyle, TextArea};
use lite_ui::tiny_skia::Pixmap;
use lite_ui::{i18n, theme, Canvas, Key, Text, Weight, R};
use serde_json::{json, Value};

use crate::model::{self, Filter, OTHER_LABELS, PHONE_LABELS};
use crate::{icons, photos, t, ChooseFor, Contacts, Focus, Hit, Mode, Pane, Popup, USER};

const FIELD_H: f32 = 36.0;
const SIZE: f32 = 13.5;
const PHOTO: f32 = 88.0;
const TOOL: f32 = 34.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Phone,
    Email,
    Url,
    Address,
}

impl Kind {
    fn labels(self) -> &'static [&'static str] {
        match self {
            Kind::Phone => PHONE_LABELS,
            _ => OTHER_LABELS,
        }
    }
}

/// The label of item `idx` of a list.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct LabelTarget {
    pub kind: Kind,
    pub idx: u16,
}

/// A text field of the editor.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum EF {
    /// Given, family, middle, nickname, prefix, suffix, company, department, title.
    Name(u8),
    /// The value of a phone, email or website.
    Item(Kind, u16),
    /// Part of an address: street, postal code, city, region, country.
    Addr(u16, u8),
    Year,
    NewGroup,
    Notes,
}

/// A part of the editor a press can hit.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum EHit {
    Field(EF),
    Label(LabelTarget),
    Remove(LabelTarget),
    Add(Kind),
    PhotoChoose,
    PhotoRemove,
    Group(u16),
    GroupAdd,
    /// Opens the list of all groups.
    GroupList,
    Favorite,
    Account,
    Date,
    NoYear,
    ClearDate,
    /// A part of the open date picker.
    Pick(Part),
}

const NAME_KEYS: [&str; 9] = [
    "plugin.contacts.field.givenName",
    "plugin.contacts.field.familyName",
    "plugin.contacts.field.middleName",
    "plugin.contacts.field.nickname",
    "plugin.contacts.field.prefix",
    "plugin.contacts.field.suffix",
    "plugin.contacts.field.company",
    "plugin.contacts.field.department",
    "plugin.contacts.field.jobTitle",
];

const ADDR_KEYS: [&str; 5] = ["plugin.contacts.field.street", "plugin.contacts.field.postalCode", "plugin.contacts.field.city", "plugin.contacts.field.region", "plugin.contacts.field.country"];

pub struct Item {
    pub label: String,
    pub field: TextField,
}

pub struct Addr {
    pub label: String,
    pub f: [TextField; 5],
}

fn tf(s: &str, max: usize) -> TextField {
    let mut f = TextField::new(s);
    f.max_len = max;
    f
}

/// What the editor shows where, from `layout`.
#[derive(Default)]
struct Lay {
    fields: Vec<(EF, R)>,
    parts: Vec<(R, EHit)>,
    captions: Vec<(f32, f32, f32, &'static str)>,
    hairlines: Vec<(f32, f32, f32)>,
    avatar: (f32, f32),
    title: PageTitle,
    height: f32,
}

pub struct Editor {
    /// The contact edited (None for a new one).
    pub id: Option<String>,
    pub name_shown: String,
    pub name: [TextField; 9],
    pub phones: Vec<Item>,
    pub emails: Vec<Item>,
    pub urls: Vec<Item>,
    pub addrs: Vec<Addr>,
    /// (month, day) of the birthday.
    pub bday: Option<(u32, u32)>,
    pub year: TextField,
    pub no_year: bool,
    /// Every group to offer, by folded name, and the chosen ones.
    pub groups: BTreeMap<String, String>,
    pub chosen: BTreeMap<String, String>,
    pub new_group: TextField,
    pub favorite: bool,
    pub account: String,
    pub notes: TextArea,
    /// The photo: None unchanged, Some(None) removed, Some(Some(jpeg)) new.
    pub photo: Option<Option<Vec<u8>>>,
    pub had_photo: bool,
    pub photo_rev: i64,
    pub preview: Option<Pixmap>,
    pub preview_dirty: bool,
    pub fav_row: ToggleRow,
    lay: Lay,
}

impl Editor {
    fn base(c: &Contact, all: &[(String, usize)], text: &Text) -> Editor {
        // An item with no label shows (and saves) the first standard one, as LiteAura's select does.
        let or_first = |label: &str, std: &[&str]| if label.trim().is_empty() { std[0].to_string() } else { label.to_string() };
        let item = |l: &lite_contacts_core::model::Labeled, max, std: &[&str]| Item { label: or_first(&l.label, std), field: tf(&l.value, max) };
        let mut groups = BTreeMap::new();
        for (g, _) in all {
            groups.insert(fold(g), g.clone());
        }
        let mut chosen = BTreeMap::new();
        for g in &c.groups {
            groups.entry(fold(g)).or_insert_with(|| g.clone());
            chosen.insert(fold(g), g.clone());
        }
        let parts = model::birthday_parts(&c.birthday);
        let mut notes = TextArea::new(TaStyle::field(SIZE));
        notes.max_len = 10_000;
        notes.set_text(&c.notes, text);
        let mut year = tf(&parts.and_then(|p| p.2).map(|y| y.to_string()).unwrap_or_default(), 4);
        year.allow = Some(|c| c.is_ascii_digit());
        Editor {
            id: if c.id.is_empty() { None } else { Some(c.id.clone()) },
            name_shown: c.display_name(),
            name: [
                tf(&c.given_name, 200),
                tf(&c.family_name, 200),
                tf(&c.middle_name, 200),
                tf(&c.nickname, 200),
                tf(&c.prefix, 40),
                tf(&c.suffix, 40),
                tf(&c.company, 200),
                tf(&c.department, 200),
                tf(&c.title, 200),
            ],
            phones: c.phones.iter().map(|l| item(l, 60, PHONE_LABELS)).collect(),
            emails: c.emails.iter().map(|l| item(l, 320, OTHER_LABELS)).collect(),
            urls: c.urls.iter().map(|l| item(l, 1000, OTHER_LABELS)).collect(),
            addrs: c
                .addresses
                .iter()
                .map(|a| Addr { label: or_first(&a.label, OTHER_LABELS), f: [tf(&a.street, 200), tf(&a.postal_code, 40), tf(&a.city, 200), tf(&a.region, 200), tf(&a.country, 200)] })
                .collect(),
            bday: parts.map(|p| (p.0, p.1)),
            year,
            no_year: parts.is_some_and(|p| p.2.is_none()),
            groups,
            chosen,
            new_group: tf("", 60),
            favorite: c.favorite,
            account: c.account_id.clone().unwrap_or_default(),
            notes,
            photo: None,
            had_photo: c.has_photo,
            photo_rev: c.photo_rev,
            preview: None,
            preview_dirty: true,
            fav_row: ToggleRow::new(t("plugin.contacts.filter.favorites"), ""),
            lay: Lay::default(),
        }
    }

    /// The editor for a new contact: one empty phone and email, and the group
    /// shown in the list.
    pub fn new_contact(app: &Contacts) -> Editor {
        let mut c = Contact::default();
        if let Filter::Group(g) = &app.filter {
            c.groups = vec![g.clone()];
        }
        let mut e = Editor::base(&c, &model::group_counts(&app.rows), &app.text);
        e.phones.push(Item { label: "mobile".into(), field: tf("", 60) });
        e.emails.push(Item { label: "home".into(), field: tf("", 320) });
        e.id = None;
        e
    }

    pub fn edit(app: &Contacts, c: &Contact) -> Editor {
        Editor::base(c, &model::group_counts(&app.rows), &app.text)
    }

    fn items(&self, k: Kind) -> &Vec<Item> {
        match k {
            Kind::Phone => &self.phones,
            Kind::Email => &self.emails,
            _ => &self.urls,
        }
    }

    fn items_mut(&mut self, k: Kind) -> &mut Vec<Item> {
        match k {
            Kind::Phone => &mut self.phones,
            Kind::Email => &mut self.emails,
            _ => &mut self.urls,
        }
    }

    pub fn label(&self, t: LabelTarget) -> &str {
        match t.kind {
            Kind::Address => self.addrs.get(t.idx as usize).map(|a| a.label.as_str()).unwrap_or(""),
            k => self.items(k).get(t.idx as usize).map(|i| i.label.as_str()).unwrap_or(""),
        }
    }

    pub fn set_label(&mut self, t: LabelTarget, label: &str) {
        let slot = match t.kind {
            Kind::Address => self.addrs.get_mut(t.idx as usize).map(|a| &mut a.label),
            k => self.items_mut(k).get_mut(t.idx as usize).map(|i| &mut i.label),
        };
        if let Some(s) = slot {
            *s = model::label_value(label, t.kind.labels());
        }
    }

    pub fn field(&self, ef: EF) -> Option<&TextField> {
        match ef {
            EF::Name(i) => self.name.get(i as usize),
            EF::Item(k, i) => self.items(k).get(i as usize).map(|x| &x.field),
            EF::Addr(i, p) => self.addrs.get(i as usize).and_then(|a| a.f.get(p as usize)),
            EF::Year => Some(&self.year),
            EF::NewGroup => Some(&self.new_group),
            EF::Notes => None,
        }
    }

    pub fn field_mut(&mut self, ef: EF) -> Option<&mut TextField> {
        match ef {
            EF::Name(i) => self.name.get_mut(i as usize),
            EF::Item(k, i) => self.items_mut(k).get_mut(i as usize).map(|x| &mut x.field),
            EF::Addr(i, p) => self.addrs.get_mut(i as usize).and_then(|a| a.f.get_mut(p as usize)),
            EF::Year => Some(&mut self.year),
            EF::NewGroup => Some(&mut self.new_group),
            EF::Notes => None,
        }
    }

    pub fn blur(&mut self) {
        let fields: Vec<EF> = self.lay.fields.iter().map(|f| f.0).collect();
        for ef in fields {
            if let Some(f) = self.field_mut(ef) {
                f.focused = false;
            }
        }
        self.notes.focused = false;
    }

    pub fn focus(&mut self, ef: EF) {
        if ef == EF::Notes {
            self.notes.focused = true;
        } else if let Some(f) = self.field_mut(ef) {
            f.focused = true;
        }
    }

    pub fn paste(&mut self, ef: EF, s: &str, text: &Text) {
        if ef == EF::Notes {
            self.notes.insert(s, text);
        } else if let Some(f) = self.field_mut(ef) {
            f.insert(&s.replace(['\n', '\r'], " "));
        }
    }

    /// The rectangle of field `ef` (window coordinates at scroll 0).
    pub fn rect_of(&self, ef: EF) -> Option<R> {
        if ef == EF::Notes {
            return Some(self.notes.rect());
        }
        self.lay.fields.iter().find(|f| f.0 == ef).map(|f| f.1)
    }

    /// The field after (or before) `ef` in tab order.
    fn next_field(&self, ef: EF, back: bool) -> Option<EF> {
        let mut order: Vec<EF> = self.lay.fields.iter().map(|f| f.0).collect();
        order.push(EF::Notes);
        let i = order.iter().position(|&f| f == ef)?;
        let j = if back { i.checked_sub(1)? } else { i + 1 };
        order.get(j).copied()
    }

    pub fn toggle_group(&mut self, key: &str) {
        if self.chosen.remove(key).is_none() {
            if let Some(name) = self.groups.get(key).cloned() {
                self.chosen.insert(key.to_string(), name);
            }
        }
    }

    /// Adds the group typed in the new group field.
    fn add_group(&mut self) -> bool {
        let name = self.new_group.text().trim().to_string();
        if name.is_empty() {
            return false;
        }
        let key = fold(&name);
        let shown = self.groups.entry(key.clone()).or_insert(name).clone();
        self.chosen.insert(key, shown);
        self.new_group.set("");
        true
    }

    /// The birthday as stored.
    fn birthday(&self) -> String {
        let Some((m, d)) = self.bday else { return String::new() };
        let year = self.year.text().parse::<i32>().ok().filter(|y| (1000..=9999).contains(y));
        match year {
            Some(y) if !self.no_year => model::birthday_value(y, m, d, false),
            _ => model::birthday_value(0, m, d, true),
        }
    }

    /// The form as the core's input JSON.
    fn read(&mut self, with_account: bool) -> Value {
        self.add_group();
        let items = |list: &[Item]| list.iter().filter(|i| !i.field.text().trim().is_empty()).map(|i| json!({ "label": i.label, "value": i.field.text().trim() })).collect::<Vec<_>>();
        let addrs: Vec<Value> = self
            .addrs
            .iter()
            .filter(|a| a.f.iter().any(|f| !f.text().trim().is_empty()))
            .map(|a| {
                json!({ "label": a.label, "street": a.f[0].text().trim(), "postal_code": a.f[1].text().trim(),
                        "city": a.f[2].text().trim(), "region": a.f[3].text().trim(), "country": a.f[4].text().trim() })
            })
            .collect();
        let n = |i: usize| self.name[i].text().to_string();
        let mut v = json!({
            "given_name": n(0), "family_name": n(1), "middle_name": n(2), "nickname": n(3),
            "prefix": n(4), "suffix": n(5), "company": n(6), "department": n(7), "title": n(8),
            "phones": items(&self.phones), "emails": items(&self.emails), "urls": items(&self.urls),
            "addresses": addrs, "birthday": self.birthday(),
            "groups": self.chosen.values().collect::<Vec<_>>(),
            "favorite": self.favorite, "notes": self.notes.text(),
        });
        if with_account {
            v["account_id"] = json!(self.account);
        }
        v
    }

    /// Whether the form names nobody (LiteAura's check before saving).
    fn blank(&self) -> bool {
        (0..4).all(|i| self.name[i].text().trim().is_empty())
            && self.name[6].text().trim().is_empty()
            && self.phones.iter().all(|i| i.field.text().trim().is_empty())
            && self.emails.iter().all(|i| i.field.text().trim().is_empty())
    }

    /// Lays the form out in `b` (the pane's body, at scroll 0). Returns the height.
    fn layout(&mut self, text: &Text, b: R, accounts: bool) -> f32 {
        let mut l = std::mem::take(&mut self.lay);
        l.fields.clear();
        l.parts.clear();
        l.captions.clear();
        l.hairlines.clear();
        let pad = parts::page_pad(b.2);
        let x0 = b.0 + pad;
        let w = (b.2 - 2.0 * pad).clamp(40.0, 760.0);
        let narrow = b.2 <= 560.0;
        let title = t(if self.id.is_some() { "plugin.contacts.editContact" } else { "plugin.contacts.newContact" });
        l.title.layout(text, (x0, b.1 + parts::DETAILS_TOP - lite_ui::top::H, w), parts::title_size(b.2), title, "", 0);
        let mut y = b.1 + parts::DETAILS_TOP - lite_ui::top::H + l.title.h + 22.0;
        // Photo and name grid.
        let (gx, gw, gy);
        if narrow {
            l.avatar = (x0 + w / 2.0, y + PHOTO / 2.0);
            let by = y + PHOTO + 8.0;
            l.parts.push(((x0 + w / 2.0 - TOOL - 2.0, by, TOOL, TOOL), EHit::PhotoChoose));
            l.parts.push(((x0 + w / 2.0 + 2.0, by, TOOL, TOOL), EHit::PhotoRemove));
            gx = x0;
            gw = w;
            gy = by + TOOL + 18.0;
        } else {
            l.avatar = (x0 + PHOTO / 2.0, y + PHOTO / 2.0);
            let by = y + PHOTO + 8.0;
            l.parts.push(((x0 + PHOTO / 2.0 - TOOL - 2.0, by, TOOL, TOOL), EHit::PhotoChoose));
            l.parts.push(((x0 + PHOTO / 2.0 + 2.0, by, TOOL, TOOL), EHit::PhotoRemove));
            gx = x0 + PHOTO + 20.0;
            gw = w - PHOTO - 20.0;
            gy = y;
        }
        let cols = (((gw + 12.0) / (180.0 + 12.0)).floor() as usize).clamp(1, 9);
        let cw = ((gw - (cols - 1) as f32 * 12.0) / cols as f32).floor();
        let cell_h = LABEL_H + LABEL_GAP + FIELD_H;
        for (i, key) in NAME_KEYS.iter().enumerate() {
            let (c, r) = (i % cols, i / cols);
            let cx = gx + c as f32 * (cw + 12.0);
            let cy = gy + r as f32 * (cell_h + 10.0);
            l.captions.push((cx, cy, cw, t(key)));
            l.fields.push((EF::Name(i as u8), (cx, cy + LABEL_H + LABEL_GAP, cw, FIELD_H)));
        }
        let rows = NAME_KEYS.len().div_ceil(cols);
        let grid_bottom = gy + rows as f32 * (cell_h + 10.0) - 10.0;
        let photo_bottom = if narrow { gy } else { y + PHOTO + 8.0 + TOOL };
        y = grid_bottom.max(photo_bottom) + 18.0;
        let sel_w = (w * 0.28).clamp(96.0, 150.0).round();
        // Phones, emails, addresses, websites.
        for kind in [Kind::Phone, Kind::Email, Kind::Address, Kind::Url] {
            let title = match kind {
                Kind::Phone => "plugin.contacts.field.phones",
                Kind::Email => "plugin.contacts.field.emails",
                Kind::Address => "plugin.contacts.field.addresses",
                Kind::Url => "plugin.contacts.field.urls",
            };
            l.captions.push((x0, y + 8.0, w - TOOL - 8.0, t(title)));
            l.parts.push(((x0 + w - TOOL, y, TOOL, TOOL), EHit::Add(kind)));
            y += TOOL + 8.0;
            let n = if kind == Kind::Address { self.addrs.len() } else { self.items(kind).len() };
            for i in 0..n {
                let target = LabelTarget { kind, idx: i as u16 };
                l.parts.push(((x0, y, sel_w, FIELD_H), EHit::Label(target)));
                let fx = x0 + sel_w + 8.0;
                let fw = (w - sel_w - 8.0 - TOOL - 8.0).max(20.0);
                let ef = if kind == Kind::Address { EF::Addr(i as u16, 0) } else { EF::Item(kind, i as u16) };
                l.fields.push((ef, (fx, y, fw, FIELD_H)));
                l.parts.push(((x0 + w - TOOL, y + 1.0, TOOL, TOOL), EHit::Remove(target)));
                y += FIELD_H + 8.0;
                if kind == Kind::Address {
                    let acols = (((w + 8.0) / (140.0 + 8.0)).floor() as usize).clamp(1, 4);
                    let aw = ((w - (acols - 1) as f32 * 8.0) / acols as f32).floor();
                    for p in 1..5 {
                        let (c, r) = ((p - 1) % acols, (p - 1) / acols);
                        l.fields.push((EF::Addr(i as u16, p as u8), (x0 + c as f32 * (aw + 8.0), y + r as f32 * (FIELD_H + 8.0), aw, FIELD_H)));
                    }
                    y += 4usize.div_ceil(acols) as f32 * (FIELD_H + 8.0);
                    l.hairlines.push((x0, y, w));
                    y += 9.0;
                }
            }
            y += 10.0;
        }
        // Birthday.
        l.captions.push((x0, y, w, t("plugin.contacts.field.birthday")));
        y += LABEL_H + LABEL_GAP;
        let date_w = (w * 0.4).clamp(120.0, 220.0).round();
        l.parts.push(((x0, y, date_w, FIELD_H), EHit::Date));
        let mut x = x0 + date_w + 8.0;
        if !self.no_year {
            l.fields.push((EF::Year, (x, y, 72.0, FIELD_H)));
            x += 72.0 + 12.0;
        }
        let nw = 22.0 + text.width(t("plugin.contacts.field.noYear"), SIZE, Weight::Regular) + 4.0;
        let clear_x = x0 + w - TOOL;
        if x + nw > clear_x - 8.0 {
            // No room on the line: the switch goes under it.
            y += FIELD_H + 8.0;
            x = x0;
        }
        l.parts.push(((x, y + (FIELD_H - 22.0) / 2.0, nw, 22.0), EHit::NoYear));
        if self.bday.is_some() {
            l.parts.push(((clear_x, y + 1.0, TOOL, TOOL), EHit::ClearDate));
        }
        y += FIELD_H + 18.0;
        // Groups.
        l.captions.push((x0, y, w, t("plugin.contacts.field.groups")));
        y += LABEL_H + LABEL_GAP;
        // The contact's own groups, on one line; "+N" and the button after the
        // field open them all.
        if !self.chosen.is_empty() {
            let widths: Vec<f32> = self.chosen.values().map(|g| data::chip_width(text, g, false, true)).collect();
            let mut rects = Vec::new();
            let left = data::one_line(&widths, data::chip_width(text, "+99", false, false), x0, y, w, CHIP_H, 6.0, &mut rects);
            let shown = self.chosen.len() - left;
            for (i, r) in rects.into_iter().enumerate() {
                l.parts.push((r, if i < shown { EHit::Group(i as u16) } else { EHit::GroupList }));
            }
            y += CHIP_H + 8.0;
        }
        let more = if self.groups.is_empty() { 0.0 } else { TOOL + 4.0 };
        if more > 0.0 {
            l.parts.push(((x0 + (w - 2.0 * TOOL - 12.0).min(320.0) + 8.0 + TOOL + 4.0, y + 1.0, TOOL, TOOL), EHit::GroupList));
        }
        l.fields.push((EF::NewGroup, (x0, y, (w - TOOL - 8.0 - more).min(320.0), FIELD_H)));
        l.parts.push(((x0 + (w - TOOL - 8.0 - more).min(320.0) + 8.0, y + 1.0, TOOL, TOOL), EHit::GroupAdd));
        y += FIELD_H + 18.0;
        // Favourite.
        let fh = self.fav_row.layout(text, w);
        l.parts.push(((x0, y, w, fh), EHit::Favorite));
        y += fh + 18.0;
        // Account.
        if accounts {
            l.captions.push((x0, y, w, t("plugin.contacts.field.account")));
            y += LABEL_H + LABEL_GAP;
            l.parts.push(((x0, y, w.min(320.0), FIELD_H), EHit::Account));
            y += FIELD_H + 18.0;
        }
        // Notes.
        l.captions.push((x0, y, w, t("plugin.contacts.field.notes")));
        y += LABEL_H + LABEL_GAP;
        self.notes.set_rect((x0, y, w, 120.0), text);
        let nh = self.notes.height(4);
        self.notes.set_rect((x0, y, w, nh), text);
        y += nh + 32.0;
        l.height = y - b.1;
        self.lay = l;
        self.lay.height
    }
}

impl Contacts {
    pub fn start_new(&mut self, cx: &mut Cx<Self>) {
        self.close_menus();
        self.mode = Mode::New;
        self.detail = None;
        self.selected = None;
        self.editor = Some(Editor::new_contact(self));
        self.detail_scroll.reset();
        self.panes.show(Pane::Detail);
        self.relayout(cx);
        self.set_focus(cx, Focus::Ed(EF::Name(0)));
    }

    pub fn start_edit(&mut self, cx: &mut Cx<Self>) {
        let Some(c) = self.detail.clone() else { return };
        self.mode = Mode::Edit;
        self.editor = Some(Editor::edit(self, &c));
        self.detail_scroll.reset();
        self.relayout(cx);
    }

    pub fn cancel_edit(&mut self, cx: &mut Cx<Self>) {
        let was_new = self.mode == Mode::New;
        self.mode = Mode::View;
        self.editor = None;
        self.popup = None;
        if matches!(self.focus, Focus::Ed(_)) {
            self.focus = Focus::None;
        }
        if was_new && self.detail.is_none() {
            self.panes.back();
        }
        self.detail_scroll.reset();
        self.relayout(cx);
    }

    pub fn save_editor(&mut self, cx: &mut Cx<Self>) {
        let accounts = !self.accounts.is_empty();
        let Some(e) = &mut self.editor else { return };
        if e.blank() {
            self.error(t("plugin.contacts.toast.needName").to_string());
            cx.mark(self.id);
            return;
        }
        let body = e.read(accounts);
        let photo = e.photo.take();
        let res = match (self.mode, e.id.clone()) {
            (Mode::Edit, Some(id)) => ops::update(&self.db, USER, &id, &body),
            _ => ops::create(&self.db, USER, &body),
        };
        let saved = res.and_then(|c| match photo {
            Some(p) => ops::set_photo(&self.db, USER, &c.id, p),
            None => Ok(c),
        });
        match saved {
            Ok(c) => {
                self.mode = Mode::View;
                self.editor = None;
                if matches!(self.focus, Focus::Ed(_)) {
                    self.focus = Focus::None;
                }
                self.selected = Some(c.id.clone());
                self.detail = Some(c);
                self.detail_scroll.reset();
                self.info(t("plugin.contacts.toast.saved").to_string());
                self.changed(cx);
                self.reveal_selected();
            }
            Err(err) => {
                if let Some(e) = &mut self.editor {
                    e.preview_dirty = true;
                }
                self.fail("plugin.contacts.toast.saveFailed", err);
                cx.mark(self.id);
            }
        }
    }

    pub fn layout_editor(&mut self) {
        let b = self.lay.dbody;
        let accounts = !self.accounts.is_empty();
        let Some(e) = &mut self.editor else {
            self.detail_scroll.layout(0.0, b.3);
            return;
        };
        let h = e.layout(&self.text, b, accounts);
        self.detail_scroll.layout(h, b.3);
    }

    /// Moves the keyboard to editor field `ef`, scrolled into view.
    pub fn focus_editor(&mut self, cx: &mut Cx<Self>, ef: EF) {
        self.set_focus(cx, Focus::Ed(ef));
        if let Some(r) = self.editor.as_ref().and_then(|e| e.rect_of(ef)) {
            let top = r.1 - self.lay.dbody.1;
            if self.detail_scroll.reveal(top - 8.0, top + r.3.min(self.lay.dbody.3 - 16.0) + 8.0) {
                self.mark_detail(cx);
            }
        }
    }

    /// The editor's hits, from the layout alone: a repaint of another area keeps
    /// them all.
    pub fn editor_hits(&self, hits: &mut Vec<(R, Hit)>) {
        let Some(e) = &self.editor else { return };
        let b = self.lay.dbody;
        let off = self.detail_scroll.offset();
        let fields = e.lay.fields.iter().map(|&(ef, r)| (r, EHit::Field(ef)));
        let parts = e.lay.parts.iter().map(|&(r, h)| (r, h));
        for (r, h) in fields.chain(parts).chain(std::iter::once((e.notes.rect(), EHit::Field(EF::Notes)))) {
            let top = (r.1 - off).max(b.1);
            let bottom = (r.1 - off + r.3).min(b.1 + b.3);
            if bottom > top {
                hits.push(((r.0, top, r.2, bottom - top), Hit::Ed(h)));
            }
        }
    }

    pub fn paint_editor(&mut self, cv: &mut Canvas) {
        let b = self.lay.dbody;
        let off = self.detail_scroll.offset();
        let accounts = self.accounts.clone();
        let popup_target = match &self.popup {
            Some(Popup::Label { target, .. }) => Some(EHit::Label(*target)),
            Some(Popup::Account { .. }) => Some(EHit::Account),
            Some(Popup::Groups { .. }) => Some(EHit::GroupList),
            Some(Popup::Date(_)) => Some(EHit::Date),
            None => None,
        };
        let Contacts { editor, text, fx, photos, db, .. } = self;
        let Some(e) = editor else { return };
        if e.preview_dirty {
            e.preview = match &e.photo {
                Some(Some(jpeg)) => photos::decode(jpeg, PHOTO as u32).and_then(|(px, w, h)| data::avatar_photo(&px, w, h, PHOTO as u32)),
                _ => None,
            };
            e.preview_dirty = false;
        }
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        clipped(cv, b, |cv| {
            cv.shifted(0.0, -off, |cv| {
                e.lay.title.paint(cv, text, 0.0);
                // Photo.
                let (ax, ay) = e.lay.avatar;
                let pm = match &e.photo {
                    Some(Some(_)) => e.preview.as_ref(),
                    Some(None) => None,
                    None if e.had_photo => e.id.as_deref().and_then(|id| photos.get(db, id, e.photo_rev, PHOTO as u32)),
                    None => None,
                };
                let initials = data::initials(&e.name_shown);
                data::avatar(cv, text, ax, ay, PHOTO, &e.name_shown, &initials, pm);
                for &(x, y, w, s) in &e.lay.captions {
                    field::label(cv, text, x, y, w, s);
                }
                for &(x, y, w) in &e.lay.hairlines {
                    editorial::hairline(cv, x, y, w);
                }
                for &(ef, r) in &e.lay.fields {
                    if !cv.visible(r.0, r.1, r.2, r.3) {
                        continue;
                    }
                    let ph = match ef {
                        EF::Item(Kind::Url, _) => "https://",
                        EF::Addr(_, p) => t(ADDR_KEYS[p as usize]),
                        EF::Year => "1990",
                        EF::NewGroup => t("plugin.contacts.group.newPlaceholder"),
                        _ => "",
                    };
                    if let Some(f) = e.field(ef) {
                        f.paint(cv, text, r, SIZE, ph);
                    }
                }
                let has_photo = match &e.photo {
                    Some(p) => p.is_some(),
                    None => e.had_photo,
                };
                let group_names: Vec<&String> = e.chosen.values().collect();
                let shown = e.lay.parts.iter().filter(|(_, h)| matches!(h, EHit::Group(_))).count();
                for &(r, h) in &e.lay.parts {
                    let hit = Hit::Ed(h);
                    if !cv.visible(r.0 - 4.0, r.1 - 4.0, r.2 + 8.0, r.3 + 8.0) {
                        continue;
                    }
                    let hv = fx.get(hit);
                    let center = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
                    match h {
                        EHit::PhotoChoose => lite_ui::button::tool_button(cv, center.0, center.1, TOOL, icons::image, muted, hv),
                        EHit::PhotoRemove => {
                            let c = if has_photo { muted } else { lite_ui::color::fade(muted, 0.4) };
                            lite_ui::button::tool_button(cv, center.0, center.1, TOOL, icons::trash, c, if has_photo { hv } else { 0.0 });
                        }
                        EHit::Add(_) | EHit::GroupAdd => lite_ui::button::tool_button(cv, center.0, center.1, TOOL, icons::plus, muted, hv),
                        EHit::Remove(_) | EHit::ClearDate => lite_ui::button::tool_button(cv, center.0, center.1, TOOL, icons::trash, muted, hv),
                        EHit::Label(target) => {
                            let label = e.label(target);
                            let shown = if label.is_empty() { t("plugin.contacts.field.label").to_string() } else { model::label_text(label) };
                            Select::new(&shown).open(popup_target == Some(h)).paint(cv, text, r, hv);
                        }
                        EHit::Account => {
                            let shown = if e.account.is_empty() {
                                t("plugin.contacts.account.local").to_string()
                            } else {
                                accounts.iter().find(|a| a.id == e.account).map(|a| a.label.clone()).unwrap_or_else(|| "CardDAV".into())
                            };
                            Select::new(&shown).open(popup_target == Some(h)).paint(cv, text, r, hv);
                        }
                        EHit::Date => {
                            let shown = e.bday.map(|(m, d)| day_month(m, d)).unwrap_or_default();
                            Select::new(&shown).open(popup_target == Some(h)).paint(cv, text, r, hv);
                        }
                        EHit::NoYear => {
                            field::checkbox(cv, (r.0, r.1 + 2.0, 18.0, 18.0), e.no_year, hv);
                            text.draw(cv, t("plugin.contacts.field.noYear"), r.0 + 26.0, (center.1 + SIZE * 0.36).round(), SIZE, Weight::Regular, fg);
                        }
                        EHit::Group(i) => {
                            if let Some(name) = group_names.get(i as usize) {
                                data::chip(cv, text, r, name, None, true, hv, Some(hv));
                            }
                        }
                        EHit::GroupList if r.3 == CHIP_H => data::chip(cv, text, r, &format!("+{}", group_names.len() - shown), None, false, hv, None),
                        EHit::GroupList => lite_ui::button::tool_button(cv, center.0, center.1, TOOL, lite_ui::icons::list, muted, hv),
                        EHit::Favorite => e.fav_row.paint(cv, text, r, if e.favorite { 1.0 } else { 0.0 }, hv),
                        EHit::Field(_) | EHit::Pick(_) => {}
                    }
                }
                e.notes.paint(cv, text, "");
                let _ = accent;
            });
        });
        if self.detail_scroll.scrolls() {
            self.detail_scroll.paint_bar(cv, b);
        }
    }

    /// A press on editor part `h` at window point (x, y).
    pub fn press_editor(&mut self, cx: &mut Cx<Self>, h: EHit, x: f32, y: f32) {
        let off = self.detail_scroll.offset();
        let bounds = (self.w, self.h);
        let anchor_of = |me: &Contacts, h: EHit| me.hits.iter().find(|(_, x)| *x == Hit::Ed(h)).map(|(r, _)| *r);
        match h {
            EHit::Field(EF::Notes) => {
                self.set_focus(cx, Focus::Ed(EF::Notes));
                if let Some(e) = &mut self.editor {
                    e.notes.press(x, y + off, false, &self.text);
                }
                cx.mark_area(self.id, self.lay.dbody);
            }
            EHit::Field(ef) => {
                self.focus_editor(cx, ef);
                let off = self.detail_scroll.offset();
                if let Some(e) = &mut self.editor {
                    if let Some(r) = e.rect_of(ef) {
                        let r = (r.0, r.1 - off, r.2, r.3);
                        if let Some(f) = e.field_mut(ef) {
                            f.click(&self.text, r, x, SIZE);
                        }
                    }
                }
                cx.mark_area(self.id, self.lay.dbody);
            }
            EHit::Label(target) => {
                let Some(e) = &self.editor else { return };
                let std = target.kind.labels();
                let cur = e.label(target).to_string();
                let mut values: Vec<String> = std.iter().map(|s| s.to_string()).collect();
                if !cur.is_empty() && !std.contains(&cur.to_lowercase().as_str()) {
                    values.push(cur.clone());
                }
                let mut items: Vec<String> = values.iter().map(|v| model::label_text(v)).collect();
                items.push(t("plugin.contacts.label.custom").to_string());
                values.push(String::new());
                let sel = values.iter().position(|v| !cur.is_empty() && v.eq_ignore_ascii_case(&cur));
                let Some(anchor) = anchor_of(self, h) else { return };
                let menu = Menu::open(&self.text, &items, sel, anchor, bounds);
                self.popup = Some(Popup::Label { target, menu, values });
                self.fx.reset();
                cx.mark(self.id);
            }
            EHit::GroupList => {
                let Some(e) = &self.editor else { return };
                let keys: Vec<String> = e.groups.keys().cloned().collect();
                let on: Vec<bool> = e.groups.keys().map(|k| e.chosen.contains_key(k)).collect();
                let items: Vec<String> = e.groups.values().cloned().collect();
                // "+N" and the button both open it: under the one pressed.
                let Some(anchor) = self.hits.iter().find(|(r, x)| *x == Hit::Ed(h) && lite_ui::inside(*r, self.pointer.0, self.pointer.1)).map(|(r, _)| *r) else { return };
                let menu = Menu::open_with_icons(&self.text, &items, anchor, bounds);
                self.popup = Some(Popup::Groups { menu, keys, on });
                self.fx.reset();
                cx.mark(self.id);
            }
            EHit::Account => {
                let mut ids = vec![String::new()];
                let mut items = vec![t("plugin.contacts.account.local").to_string()];
                for a in &self.accounts {
                    ids.push(a.id.clone());
                    items.push(a.label.clone());
                }
                let cur = self.editor.as_ref().map(|e| e.account.clone()).unwrap_or_default();
                let sel = ids.iter().position(|i| *i == cur);
                let Some(anchor) = anchor_of(self, h) else { return };
                let menu = Menu::open(&self.text, &items, sel, anchor, bounds);
                self.popup = Some(Popup::Account { menu, ids });
                self.fx.reset();
                cx.mark(self.id);
            }
            EHit::Date => {
                let Some(e) = &self.editor else { return };
                let now = Local::now().date_naive();
                let today = Date::new(now.year(), now.month(), now.day()).unwrap_or(Date { year: 2000, month: 1, day: 1 });
                let year = e.year.text().parse::<i32>().ok().filter(|y| (1000..=9999).contains(y)).unwrap_or(now.year());
                let sel = e.bday.and_then(|(m, d)| Date::new(year, m, d).or_else(|| Date::new(2000, m, d)));
                let Some(anchor) = anchor_of(self, h) else { return };
                let mut dp = DatePicker::open(&self.text, sel, today, anchor, bounds, Vec::new());
                dp.title = month_title(dp.month);
                self.popup = Some(Popup::Date(dp));
                self.fx.reset();
                cx.mark(self.id);
            }
            EHit::Pick(part) => {
                let mut picked = None;
                if let Some(Popup::Date(dp)) = &mut self.popup {
                    match part {
                        Part::Prev | Part::Next => {
                            dp.step(if part == Part::Next { 1 } else { -1 });
                            dp.title = month_title(dp.month);
                            let r = dp.rect;
                            cx.mark_area(self.id, lite_ui::geom::inflate(r, 14.0));
                        }
                        Part::Day(d) => picked = Some(d),
                        Part::Shortcut(_) => {}
                    }
                }
                if let Some(d) = picked {
                    if let Some(e) = &mut self.editor {
                        e.bday = Some((d.month, d.day));
                    }
                    self.popup = None;
                    self.layout_editor();
                    self.fx.reset();
                    cx.mark(self.id);
                }
            }
            _ => {
                let Some(e) = &mut self.editor else { return };
                match h {
                    EHit::PhotoChoose => {
                        let opts = Options::open(false).title(t("plugin.contacts.photo.choose")).filter(FileFilter::images()).start(crate::home_folder("Pictures"));
                        self.choose(cx, opts, ChooseFor::Photo);
                        return;
                    }
                    EHit::PhotoRemove => {
                        let has = match &e.photo {
                            Some(p) => p.is_some(),
                            None => e.had_photo,
                        };
                        if has {
                            e.photo = Some(None);
                            e.preview_dirty = true;
                        }
                    }
                    EHit::Add(kind) => {
                        let ef = match kind {
                            Kind::Address => {
                                e.addrs.push(Addr { label: "home".into(), f: [tf("", 200), tf("", 40), tf("", 200), tf("", 200), tf("", 200)] });
                                EF::Addr(e.addrs.len() as u16 - 1, 0)
                            }
                            k => {
                                let (label, max) = match k {
                                    Kind::Phone => ("mobile", 60),
                                    Kind::Email => ("home", 320),
                                    _ => ("home", 1000),
                                };
                                let list = e.items_mut(k);
                                list.push(Item { label: label.into(), field: tf("", max) });
                                EF::Item(k, list.len() as u16 - 1)
                            }
                        };
                        self.layout_editor();
                        self.focus_editor(cx, ef);
                        cx.mark(self.id);
                        return;
                    }
                    EHit::Remove(target) => {
                        let i = target.idx as usize;
                        match target.kind {
                            Kind::Address if i < e.addrs.len() => {
                                e.addrs.remove(i);
                            }
                            Kind::Address => {}
                            k => {
                                let list = e.items_mut(k);
                                if i < list.len() {
                                    list.remove(i);
                                }
                            }
                        }
                        if matches!(self.focus, Focus::Ed(EF::Item(..) | EF::Addr(..))) {
                            self.focus = Focus::None;
                            if let Some(e) = &mut self.editor {
                                e.blur();
                            }
                        }
                    }
                    EHit::Group(i) => {
                        if let Some(key) = e.chosen.keys().nth(i as usize).cloned() {
                            e.toggle_group(&key);
                        }
                    }
                    EHit::GroupAdd => {
                        e.add_group();
                    }
                    EHit::Favorite => e.favorite = !e.favorite,
                    EHit::NoYear => e.no_year = !e.no_year,
                    EHit::ClearDate => {
                        e.bday = None;
                        e.year.set("");
                        e.no_year = false;
                    }
                    _ => {}
                }
                self.layout_editor();
                cx.mark_area(self.id, self.lay.dbody);
            }
        }
    }

    pub fn key_editor(&mut self, cx: &mut Cx<Self>, ef: EF, k: Key) {
        let Some(e) = &mut self.editor else { return };
        if k.code == code::TAB {
            match e.next_field(ef, k.shift) {
                Some(n) => self.focus_editor(cx, n),
                None => self.set_focus(cx, Focus::None),
            }
            return;
        }
        if k.code == code::ESC {
            return self.set_focus(cx, Focus::None);
        }
        if ef == EF::Notes {
            let before = e.notes.height(4);
            match e.notes.key(k, &self.text) {
                TaEvent::Changed => {
                    if (e.notes.height(4) - before).abs() > 0.5 {
                        self.layout_editor();
                    }
                    cx.mark_area(self.id, self.lay.dbody);
                }
                TaEvent::Moved => cx.mark_area(self.id, self.lay.dbody),
                TaEvent::Copy(s) | TaEvent::Cut(s) => {
                    if let Some(c) = &mut self.clip {
                        c.set(s);
                    }
                    self.layout_editor();
                    cx.mark_area(self.id, self.lay.dbody);
                }
                TaEvent::Paste => {
                    if let Some(s) = self.clip.as_mut().and_then(|c| c.request()) {
                        self.paste(cx, &s);
                    }
                }
                TaEvent::Submit | TaEvent::Ignored => {}
            }
            return;
        }
        let Some(f) = e.field_mut(ef) else { return };
        match f.key(k) {
            FieldEvent::Changed | FieldEvent::Moved => cx.mark_area(self.id, self.lay.dbody),
            FieldEvent::Submit if ef == EF::NewGroup => {
                if e.add_group() {
                    self.layout_editor();
                    cx.mark_area(self.id, self.lay.dbody);
                }
            }
            FieldEvent::Submit => self.save_editor(cx),
            FieldEvent::Ignored => {}
        }
    }
}

/// "7 March" in the user's language.
fn day_month(m: u32, d: u32) -> String {
    let month = i18n::t("plugin.contacts.date.monthsLong").split(',').nth(m.saturating_sub(1) as usize).unwrap_or("").trim().to_string();
    i18n::t("plugin.contacts.date.dayMonth").replace("{day}", &d.to_string()).replace("{month}", &month)
}

/// The date picker's title: "March 1990".
fn month_title(first: Date) -> String {
    let month = i18n::t("plugin.contacts.date.monthsLong").split(',').nth(first.month.saturating_sub(1) as usize).unwrap_or("").trim().to_string();
    format!("{month} {}", first.year)
}
