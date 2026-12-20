//! The dialogs: confirmations, prompts (group names, labels, file paths), the
//! CardDAV account form, and the modals of LiteAura's window: possible
//! duplicates, upcoming birthdays, settings (with the accounts) and the photo
//! crop.

use chrono::{Duration, Local};
use lite_contacts_core::{carddav, dupes, ops, store};
use lite_ui::app::Cx;
use lite_ui::button::{tool_button, Button, ButtonKind};
use lite_ui::canvas::{clipped, fill_circle};
use lite_ui::data;
use lite_ui::dialog::{DialogEvent, Form, FormPart};
use lite_ui::editorial;
use lite_ui::feedback::Empty;
use lite_ui::field::{self, ToggleRow, LABEL_GAP, LABEL_H};
use lite_ui::geom::inside;
use lite_ui::keys::code;
use lite_ui::overlay::Modal;
use lite_ui::scroll::Scroll;
use lite_ui::tiny_skia::{FillRule, FilterQuality, PathBuilder, Pattern, Pixmap, SpreadMode, Transform};
use lite_ui::{i18n, theme, widgets, Canvas, Key, Weight, R};
use serde_json::Value;

use crate::model;
use crate::{icons, sync, t, ConfirmFor, Contacts, Dialog, Drag, Filter, Hit, Popup, PromptFor, USER};

/// A part of a dialog a press can hit.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DHit {
    Close,
    Merge(u16),
    Row(u16),
    Reminders,
    Vcard4,
    Sort(u8),
    Sync(u16),
    Remove(u16),
    AddAccount,
    Stage,
    Zoom,
    CropCancel,
    CropUse,
    ConfirmCancel,
    ConfirmOk,
    PromptField,
    PromptCancel,
    PromptOk,
}

const ROW_H: f32 = 52.0;
const TOOL: f32 = 32.0;

/// A modal's body that scrolls.
#[derive(Default)]
pub struct Body {
    pub modal: Option<Modal>,
    pub scroll: Scroll,
    /// The body's hits from its last paint, kept by a repaint that skips the body
    /// (anything that moves them repaints it).
    pub hits: Vec<(R, Hit)>,
}

impl Body {
    fn place(&mut self, win: (f32, f32), wide: bool, content: f32) -> R {
        let m = Modal::place(win, wide, content);
        self.scroll.layout(content, m.body.3);
        self.modal = Some(m);
        m.body
    }

    fn modal(&self) -> Modal {
        self.modal.unwrap_or(Modal { card: (0.0, 0.0, 0.0, 0.0), close: (0.0, 0.0, 0.0, 0.0), title: (0.0, 0.0), body: (0.0, 0.0, 0.0, 0.0) })
    }
}

// ---------- Duplicates ----------

pub struct DupeContact {
    pub id: String,
    pub name: String,
    pub sub: String,
    pub has_photo: bool,
    pub rev: i64,
}

pub struct DupeGroup {
    pub reason: &'static str,
    pub contacts: Vec<DupeContact>,
}

pub struct Dupes {
    pub groups: Vec<DupeGroup>,
    pub body: Body,
    pub empty: Empty,
    /// Top of each group in the body's content.
    ys: Vec<f32>,
    content: f32,
}

// ---------- Birthdays ----------

pub struct BirthdayRow {
    pub id: String,
    pub when: String,
    pub name: String,
    pub meta: String,
}

pub struct Birthdays {
    pub rows: Vec<BirthdayRow>,
    pub reminders: ToggleRow,
    pub body: Body,
    pub empty: Empty,
    lead_w: f32,
}

// ---------- Settings ----------

pub struct AccountRow {
    pub id: String,
    pub label: String,
    pub sub: String,
    pub error: bool,
    pub meta: String,
}

pub struct Settings {
    pub reminders: ToggleRow,
    pub vcard4: ToggleRow,
    pub accounts: Vec<AccountRow>,
    /// The accounts changed: read them again at the next layout.
    pub dirty: bool,
    pub body: Body,
    sort_r: R,
    rem_y: f32,
    v4_y: f32,
    acc_y: f32,
    add_r: R,
}

// ---------- Crop ----------

/// Side of the round crop stage (LiteAura: 260 px).
const VIEW: f32 = 260.0;

pub struct Crop {
    /// The image as decoded (straight RGBA), for the result.
    rgba: Vec<u8>,
    w: u32,
    h: u32,
    /// The image scaled down for the screen (premultiplied), and its scale.
    shown: Option<Pixmap>,
    shown_k: f32,
    pub zoom: f32,
    pub pan: (f32, f32),
    pub body: Body,
    pub stage: R,
    pub slider: (f32, f32, f32),
    pub cancel: R,
    pub ok: R,
}

impl Crop {
    /// Opens image `bytes` for cropping (None when it cannot be read).
    pub fn open(bytes: &[u8]) -> Option<Crop> {
        let (mut rgba, mut w, mut h) = crate::photos::decode(bytes, 1024)?;
        // Very large images are brought down to 2048 px: enough for a 512 px result at 4x zoom.
        if w.max(h) > 2048 {
            let k = 2048.0 / w.max(h) as f32;
            let img = image::RgbaImage::from_raw(w, h, rgba)?;
            let (nw, nh) = (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1));
            let small = image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle);
            (w, h) = (nw, nh);
            rgba = small.into_raw();
        }
        if w == 0 || h == 0 {
            return None;
        }
        // On screen: the short side at twice the stage, decoded once.
        let k = ((VIEW * 2.0) / w.min(h) as f32).min(1.0);
        let (sw, sh) = (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1));
        let img = image::RgbaImage::from_raw(w, h, rgba.clone())?;
        let small = if k < 1.0 { image::imageops::resize(&img, sw, sh, image::imageops::FilterType::Triangle) } else { img };
        let mut pm = Pixmap::new(sw, sh)?;
        for (d, s) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(small.as_raw().as_chunks::<4>().0) {
            let a = s[3] as u16;
            d[0] = ((s[0] as u16 * a + 127) / 255) as u8;
            d[1] = ((s[1] as u16 * a + 127) / 255) as u8;
            d[2] = ((s[2] as u16 * a + 127) / 255) as u8;
            d[3] = s[3];
        }
        let zero = (0.0, 0.0, 0.0, 0.0);
        Some(Crop { rgba, w, h, shown: Some(pm), shown_k: k, zoom: 1.0, pan: (0.0, 0.0), body: Body::default(), stage: zero, slider: (0.0, 0.0, 0.0), cancel: zero, ok: zero })
    }

    fn rect(&self) -> model::Crop {
        model::crop_rect(self.w as f32, self.h as f32, VIEW, self.zoom, self.pan.0, self.pan.1)
    }

    /// The crop as a JPEG, at most 512 px square.
    pub fn result(&self) -> Option<Vec<u8>> {
        let r = self.rect();
        let img = image::RgbaImage::from_raw(self.w, self.h, self.rgba.clone())?;
        let side = r.side.round().max(1.0) as u32;
        let (sx, sy) = (r.sx.round().max(0.0) as u32, r.sy.round().max(0.0) as u32);
        let side = side.min(self.w - sx.min(self.w - 1)).min(self.h - sy.min(self.h - 1)).max(1);
        let sq = image::imageops::crop_imm(&img, sx, sy, side, side).to_image();
        let out = side.min(512);
        let sq = if out < side { image::imageops::resize(&sq, out, out, image::imageops::FilterType::Triangle) } else { sq };
        let rgb = image::DynamicImage::ImageRgba8(sq).to_rgb8();
        let mut bytes = Vec::new();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 90);
        enc.encode(rgb.as_raw(), rgb.width(), rgb.height(), image::ColorType::Rgb8).ok()?;
        Some(bytes)
    }
}

fn reason(r: &str) -> &'static str {
    match r {
        "email" => t("plugin.contacts.dupes.sameEmail"),
        "phone" => t("plugin.contacts.dupes.samePhone"),
        "name" => t("plugin.contacts.dupes.sameName"),
        _ => "",
    }
}

fn sync_status(a: &carddav::Account) -> String {
    if !a.last_error.is_empty() {
        return a.last_error.clone();
    }
    if a.last_sync.is_empty() {
        return t("plugin.contacts.accounts.never").to_string();
    }
    // A server UTC stamp shown in local time.
    let when = chrono::NaiveDateTime::parse_from_str(&a.last_sync, "%Y-%m-%d %H:%M:%S")
        .map(|t| {
            let local = chrono::TimeZone::from_utc_datetime(&Local, &t);
            format!("{} {}", model::format_day(local.date_naive()), local.format("%H:%M"))
        })
        .unwrap_or_else(|_| a.last_sync.clone());
    i18n::tf("plugin.contacts.accounts.lastSync", &[("when", &when)])
}

impl Contacts {
    pub fn open_dupes(&mut self, cx: &mut Cx<Self>) {
        let list = match store::list(&self.db, USER) {
            Ok(l) => l,
            Err(e) => return self.fail("plugin.contacts.toast.loadFailed", e),
        };
        let groups = dupes::suggestions(&list)
            .iter()
            .map(|g| DupeGroup {
                reason: reason(g["reason"].as_str().unwrap_or("")),
                contacts: g["contacts"]
                    .as_array()
                    .map(|cs| {
                        cs.iter()
                            .map(|c| {
                                let id = c["contact_id"].as_str().unwrap_or("").to_string();
                                let row = self.row_index(&id).map(|i| &self.rows[i]);
                                let s = |k: &str| c[k].as_str().unwrap_or("").to_string();
                                let sub = [s("email"), s("phone")].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                                let mut name = s("display_name");
                                if name.trim().is_empty() {
                                    name = t("plugin.contacts.noName").to_string();
                                }
                                DupeContact { id, name, sub, has_photo: row.is_some_and(|r| r.has_photo), rev: row.map(|r| r.photo_rev).unwrap_or(0) }
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            })
            .collect();
        self.push_dialog(cx, Dialog::Dupes(Dupes { groups, body: Body::default(), empty: Empty::default(), ys: Vec::new(), content: 0.0 }));
    }

    pub fn open_birthdays(&mut self, cx: &mut Cx<Self>) {
        let today = Local::now().date_naive();
        let rows = match ops::birthdays_between(&self.db, USER, today, today + Duration::days(90)) {
            Ok(r) => r,
            Err(e) => return self.fail("plugin.contacts.toast.loadFailed", e),
        };
        let today_s = today.format("%Y-%m-%d").to_string();
        let rows = rows
            .iter()
            .map(|b: &Value| {
                let date = b["date"].as_str().unwrap_or("");
                let when = if date == today_s {
                    t("plugin.contacts.birthdays.today").to_string()
                } else {
                    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").map(model::format_day).unwrap_or_default()
                };
                let meta = b["age"].as_i64().map(|a| i18n::tp("plugin.contacts.birthdays.turns", a, &[])).unwrap_or_default();
                BirthdayRow { id: b["contact_id"].as_str().unwrap_or("").to_string(), when, name: b["name"].as_str().unwrap_or("").to_string(), meta }
            })
            .collect();
        let reminders = ToggleRow::new(t("plugin.contacts.settings.reminders"), t("plugin.contacts.settings.remindersHint"));
        self.push_dialog(cx, Dialog::Birthdays(Birthdays { rows, reminders, body: Body::default(), empty: Empty::default(), lead_w: 0.0 }));
    }

    pub fn open_settings(&mut self, cx: &mut Cx<Self>) {
        let zero = (0.0, 0.0, 0.0, 0.0);
        let s = Settings {
            reminders: ToggleRow::new(t("plugin.contacts.settings.reminders"), t("plugin.contacts.settings.remindersHint")),
            vcard4: ToggleRow::new(t("plugin.contacts.settings.vcard4"), t("plugin.contacts.settings.vcard4Hint")),
            accounts: Vec::new(),
            dirty: true,
            body: Body::default(),
            sort_r: zero,
            rem_y: 0.0,
            v4_y: 0.0,
            acc_y: 0.0,
            add_r: zero,
        };
        self.push_dialog(cx, Dialog::Settings(s));
    }

    fn open_account_form(&mut self, cx: &mut Cx<Self>) {
        let mut f = Form::new(t("plugin.contacts.accounts.add"), t("plugin.contacts.accounts.connect"), t("plugin.contacts.action.cancel"))
            .text(t("plugin.contacts.accounts.url"), "https://", t("plugin.contacts.accounts.urlHint"))
            .text(t("plugin.contacts.accounts.username"), "", "")
            .password(t("plugin.contacts.accounts.password"), t("plugin.contacts.accounts.passwordHint"))
            .text(t("plugin.contacts.accounts.label"), "", "")
            .toggle(t("plugin.contacts.accounts.uploadLocal"), "", false);
        f.set_focus(Some(0));
        self.push_dialog(cx, Dialog::Account(f));
    }

    fn push_dialog(&mut self, cx: &mut Cx<Self>, d: Dialog) {
        self.close_menus();
        self.dialogs.push(d);
        self.layout_dialogs();
        self.fx.reset();
        cx.mark(self.id);
    }

    fn pop_dialog(&mut self, cx: &mut Cx<Self>) {
        self.dialogs.pop();
        self.drag = Drag::None;
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn layout_dialogs(&mut self) {
        let win = (self.w, self.h);
        if win.0 < 1.0 {
            return;
        }
        let text = &self.text;
        for d in &mut self.dialogs {
            match d {
                Dialog::Confirm(c, _) => c.layout(text, win.0, win.1),
                Dialog::Prompt(p, _) => p.layout(text, win.0, win.1),
                Dialog::Account(f) => f.layout(text, win.0, win.1),
                Dialog::Dupes(dd) => {
                    let bw = Modal::body_width(win.0, true);
                    dd.ys.clear();
                    let mut y = 0.0;
                    for g in &dd.groups {
                        dd.ys.push(y);
                        y += 40.0 + g.contacts.len() as f32 * ROW_H + 14.0;
                    }
                    dd.content = if dd.groups.is_empty() { dd.empty.layout(text, "", bw) + 20.0 } else { y - 14.0 };
                    dd.body.place(win, true, dd.content);
                }
                Dialog::Birthdays(b) => {
                    let bw = Modal::body_width(win.0, false);
                    let rh = b.reminders.layout(text, bw);
                    b.lead_w = b.rows.iter().map(|r| text.width(&r.when.to_uppercase(), 11.0, Weight::Mono)).fold(64.0, f32::max).min(bw * 0.4) + 12.0;
                    let list = if b.rows.is_empty() { b.empty.layout(text, "", bw) + 20.0 } else { b.rows.len() as f32 * ROW_H };
                    b.body.place(win, false, rh + 14.0 + list);
                }
                Dialog::Settings(s) => {
                    if s.dirty {
                        s.accounts = self
                            .accounts
                            .iter()
                            .map(|a| {
                                let n = a.to_json(&self.db, USER)["contacts"].as_i64().unwrap_or(0);
                                let status = sync_status(a);
                                AccountRow {
                                    id: a.id.clone(),
                                    label: a.label.clone(),
                                    sub: if a.username.is_empty() { status } else { format!("{} · {status}", a.username) },
                                    error: !a.last_error.is_empty(),
                                    meta: i18n::tp("plugin.contacts.count.contacts", n, &[]),
                                }
                            })
                            .collect();
                        s.dirty = false;
                    }
                    let bw = Modal::body_width(win.0, true);
                    let mut y = LABEL_H + LABEL_GAP;
                    s.sort_r = (0.0, y, bw.min(320.0), 34.0);
                    y += 34.0 + 14.0;
                    s.rem_y = y;
                    y += s.reminders.layout(text, bw) + 14.0;
                    s.v4_y = y;
                    y += s.vcard4.layout(text, bw) + 22.0;
                    s.acc_y = y + 18.0;
                    y = s.acc_y + s.accounts.len() as f32 * ROW_H + 12.0;
                    let bw_add = Button::new(t("plugin.contacts.accounts.add"), ButtonKind::Secondary).icon(icons::plus).size(13.5).width(text);
                    s.add_r = (0.0, y, bw_add, 34.0);
                    y += 34.0;
                    let body = s.body.place(win, true, y);
                    let _ = body;
                }
                Dialog::Crop(c) => {
                    let content = VIEW + 18.0 + LABEL_H + LABEL_GAP + 24.0 + 18.0 + 34.0;
                    let body = c.body.place(win, false, content);
                    let side = VIEW.min(body.2);
                    c.stage = ((body.0 + (body.2 - side) / 2.0).round(), body.1, side, side);
                    let sy = body.1 + side + 18.0 + LABEL_H + LABEL_GAP + 12.0;
                    c.slider = (body.0 + 9.0, body.0 + body.2 - 9.0, sy);
                    let ok_w = Button::new(t("plugin.contacts.photo.use"), ButtonKind::Primary).icon(icons::check).size(13.5).width(text);
                    let cancel_w = Button::new(t("plugin.contacts.action.cancel"), ButtonKind::Ghost).icon(icons::close).size(13.5).width(text);
                    let by = sy + 12.0 + 18.0;
                    c.ok = (body.0 + body.2 - ok_w, by, ok_w, 34.0);
                    c.cancel = (c.ok.0 - 8.0 - cancel_w, by, cancel_w, 34.0);
                }
            }
        }
    }

    pub fn paint_dialogs(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let n = self.dialogs.len();
        if n == 0 {
            return;
        }
        let win = (self.w, self.h);
        let full = (0.0, 0.0, win.0, win.1);
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let danger = th.color("palette.danger");
        let busy = self.worker.is_some();
        let settings = self.settings.clone();
        let vcard4 = self.vcard4;
        let Contacts { dialogs, text, fx, photos, db, .. } = self;
        for (k, d) in dialogs.iter_mut().enumerate() {
            let top = k + 1 == n;
            let mut local: Vec<(R, Hit)> = Vec::new();
            local.push((full, Hit::Modal));
            let h = |x: DHit| fx.get(Hit::Dlg(x));
            match d {
                Dialog::Confirm(c, _) => {
                    c.paint(cv, text, full, [h(DHit::ConfirmCancel), h(DHit::ConfirmOk)]);
                    local.push((c.cancel_r, Hit::Dlg(DHit::ConfirmCancel)));
                    local.push((c.ok_r, Hit::Dlg(DHit::ConfirmOk)));
                }
                Dialog::Prompt(p, _) => {
                    p.paint(cv, text, full, [h(DHit::PromptCancel), h(DHit::PromptOk)]);
                    local.push((p.card, Hit::Modal));
                    local.push((p.field_r, Hit::Dlg(DHit::PromptField)));
                    local.push((p.cancel_r, Hit::Dlg(DHit::PromptCancel)));
                    local.push((p.ok_r, Hit::Dlg(DHit::PromptOk)));
                }
                Dialog::Account(f) => {
                    f.paint(cv, text, full, |p| fx.get(Hit::Form(p)));
                    local.push((f.card, Hit::Modal));
                    for (r, p) in f.parts() {
                        local.push((r, Hit::Form(p)));
                    }
                }
                Dialog::Dupes(dd) => {
                    let m = dd.body.modal();
                    m.paint(cv, text, win, t("plugin.contacts.dupes.title"), h(DHit::Close));
                    local.push((m.card, Hit::Modal));
                    local.push((m.close, Hit::Dlg(DHit::Close)));
                    let off = dd.body.scroll.offset();
                    let b = m.body;
                    let mut inner = Vec::new();
                    let mut ran = false;
                    clipped(cv, b, |cv| {
                        ran = true;
                        if dd.groups.is_empty() {
                            dd.empty.paint(cv, text, (b.0, b.1 + 10.0, b.2, b.3), icons::check, t("plugin.contacts.dupes.none"), "");
                        }
                        for (gi, g) in dd.groups.iter().enumerate() {
                            let y = b.1 + dd.ys[gi] - off;
                            let label = t("plugin.contacts.action.merge");
                            let btn = Button::new(label, ButtonKind::Primary).icon(icons::link).size(13.0);
                            let bw = btn.width(text);
                            let r = (b.0 + b.2 - bw, y + 3.0, bw, 32.0);
                            inner.push((r, Hit::Dlg(DHit::Merge(gi as u16))));
                            if !cv.visible(b.0, y, b.2, 40.0 + g.contacts.len() as f32 * ROW_H) {
                                continue;
                            }
                            text.draw_fit(cv, &g.reason.to_uppercase(), b.0, (y + 20.0 + 4.0).round(), 10.5, Weight::Mono, muted, b.2 - 120.0);
                            btn.paint(cv, text, r, fx.get(Hit::Dlg(DHit::Merge(gi as u16))));
                            let mut ry = y + 40.0;
                            for c in &g.contacts {
                                let pm = if c.has_photo { photos.get(db, &c.id, c.rev, 28) } else { None };
                                data::avatar(cv, text, b.0 + 14.0, ry + ROW_H / 2.0, 28.0, &c.name, &data::initials(&c.name), pm);
                                editorial::two_lines(cv, text, b.0 + 40.0, ry, ROW_H, &c.name, &c.sub, fg, b.2 - 44.0);
                                editorial::hairline(cv, b.0, ry, b.2);
                                ry += ROW_H;
                            }
                        }
                    });
                    clip_hits(&mut local, &mut dd.body, ran, inner, b);
                    if dd.body.scroll.scrolls() {
                        dd.body.scroll.paint_bar(cv, b);
                    }
                }
                Dialog::Birthdays(bd) => {
                    let m = bd.body.modal();
                    m.paint(cv, text, win, t("plugin.contacts.birthdays.title"), h(DHit::Close));
                    local.push((m.card, Hit::Modal));
                    local.push((m.close, Hit::Dlg(DHit::Close)));
                    let off = bd.body.scroll.offset();
                    let b = m.body;
                    let mut inner = Vec::new();
                    let mut ran = false;
                    clipped(cv, b, |cv| {
                        ran = true;
                        let r = (b.0, b.1 - off, b.2, bd.reminders.h);
                        bd.reminders.paint(cv, text, r, if settings.birthday_reminders { 1.0 } else { 0.0 }, h(DHit::Reminders));
                        inner.push((r, Hit::Dlg(DHit::Reminders)));
                        let y0 = r.1 + r.3 + 14.0;
                        if bd.rows.is_empty() {
                            bd.empty.paint(cv, text, (b.0, y0 + 10.0, b.2, 120.0), icons::calendar, t("plugin.contacts.birthdays.none"), "");
                        }
                        for (i, row) in bd.rows.iter().enumerate() {
                            let rr = (b.0, y0 + i as f32 * ROW_H, b.2, ROW_H);
                            let hit = Hit::Dlg(DHit::Row(i as u16));
                            inner.push((rr, hit));
                            if !cv.visible(rr.0, rr.1, rr.2, rr.3) {
                                continue;
                            }
                            data::row_hover(cv, rr, fx.get(hit));
                            if i > 0 {
                                editorial::hairline(cv, rr.0, rr.1, rr.2);
                            }
                            let cy = (rr.1 + ROW_H / 2.0 + 11.0 * 0.36).round();
                            text.draw_fit(cv, &row.when.to_uppercase(), rr.0 + 8.0, cy, 11.0, Weight::Mono, muted, bd.lead_w - 8.0);
                            let mw = if row.meta.is_empty() { 0.0 } else { text.width(&row.meta.to_uppercase(), 10.5, Weight::Mono) + 12.0 };
                            text.draw_fit(cv, &row.name, rr.0 + 8.0 + bd.lead_w, (rr.1 + ROW_H / 2.0 + 14.5 * 0.36).round(), 14.5, Weight::Medium, fg, rr.2 - bd.lead_w - mw - 16.0);
                            if mw > 0.0 {
                                text.draw_right(cv, &row.meta.to_uppercase(), rr.0 + rr.2 - 8.0, cy, 10.5, Weight::Mono, muted);
                            }
                        }
                    });
                    clip_hits(&mut local, &mut bd.body, ran, inner, b);
                    if bd.body.scroll.scrolls() {
                        bd.body.scroll.paint_bar(cv, b);
                    }
                }
                Dialog::Settings(s) => {
                    let m = s.body.modal();
                    m.paint(cv, text, win, t("plugin.contacts.settings.title"), h(DHit::Close));
                    local.push((m.card, Hit::Modal));
                    local.push((m.close, Hit::Dlg(DHit::Close)));
                    let off = s.body.scroll.offset();
                    let b = m.body;
                    let (ox, oy) = (b.0, b.1 - off);
                    let mut inner = Vec::new();
                    let mut ran = false;
                    clipped(cv, b, |cv| {
                        ran = true;
                        field::label(cv, text, ox, oy, b.2, t("plugin.contacts.settings.sortBy"));
                        let sr = (ox + s.sort_r.0, oy + s.sort_r.1, s.sort_r.2, s.sort_r.3);
                        let labels = [t("plugin.contacts.settings.sortFamily"), t("plugin.contacts.settings.sortGiven")];
                        let sel = if settings.sort_order == "given" { 1 } else { 0 };
                        let rects = widgets::segmented(cv, text, sr, &labels, sel, |i| fx.get(Hit::Dlg(DHit::Sort(i as u8))));
                        for (i, r) in rects.into_iter().enumerate() {
                            inner.push((r, Hit::Dlg(DHit::Sort(i as u8))));
                        }
                        let rr = (ox, oy + s.rem_y, b.2, s.reminders.h);
                        s.reminders.paint(cv, text, rr, if settings.birthday_reminders { 1.0 } else { 0.0 }, h(DHit::Reminders));
                        inner.push((rr, Hit::Dlg(DHit::Reminders)));
                        let vr = (ox, oy + s.v4_y, b.2, s.vcard4.h);
                        s.vcard4.paint(cv, text, vr, if vcard4 { 1.0 } else { 0.0 }, h(DHit::Vcard4));
                        inner.push((vr, Hit::Dlg(DHit::Vcard4)));
                        editorial::eyebrow(cv, text, ox, (oy + s.acc_y - 8.0).round(), &t("plugin.contacts.accounts.title").to_uppercase(), None);
                        for (i, a) in s.accounts.iter().enumerate() {
                            let y = oy + s.acc_y + i as f32 * ROW_H;
                            editorial::hairline(cv, ox, y, b.2);
                            let trail = 2.0 * TOOL + 8.0;
                            let mw = text.width(&a.meta.to_uppercase(), 10.5, Weight::Mono) + 12.0;
                            let room = b.2 - trail - mw - 8.0;
                            let cy = y + ROW_H / 2.0;
                            text.draw_fit(cv, &a.label, ox + 4.0, (cy - 2.0).round(), 14.5, Weight::Medium, fg, room);
                            text.draw_fit(cv, &a.sub, ox + 4.0, (cy + 15.0).round(), 12.5, Weight::Regular, if a.error { danger } else { muted }, room);
                            text.draw_right(cv, &a.meta.to_uppercase(), ox + b.2 - trail - 4.0, (cy + 10.5 * 0.36).round(), 10.5, Weight::Mono, muted);
                            let sx = ox + b.2 - trail + 4.0 + TOOL / 2.0;
                            let sh = Hit::Dlg(DHit::Sync(i as u16));
                            let c = if busy { lite_ui::color::fade(muted, 0.4) } else { muted };
                            tool_button(cv, sx, cy, TOOL, icons::refresh, c, if busy { 0.0 } else { fx.get(sh) });
                            inner.push(((sx - TOOL / 2.0, cy - TOOL / 2.0, TOOL, TOOL), sh));
                            let rx = sx + TOOL + 4.0;
                            let rh = Hit::Dlg(DHit::Remove(i as u16));
                            tool_button(cv, rx, cy, TOOL, icons::trash, danger, fx.get(rh));
                            inner.push(((rx - TOOL / 2.0, cy - TOOL / 2.0, TOOL, TOOL), rh));
                        }
                        let ar = (ox + s.add_r.0, oy + s.add_r.1, s.add_r.2, s.add_r.3);
                        Button::new(t("plugin.contacts.accounts.add"), ButtonKind::Secondary).icon(icons::plus).size(13.5).paint(cv, text, ar, h(DHit::AddAccount));
                        inner.push((ar, Hit::Dlg(DHit::AddAccount)));
                    });
                    clip_hits(&mut local, &mut s.body, ran, inner, b);
                    if s.body.scroll.scrolls() {
                        s.body.scroll.paint_bar(cv, b);
                    }
                }
                Dialog::Crop(c) => {
                    let m = c.body.modal();
                    m.paint(cv, text, win, t("plugin.contacts.photo.cropTitle"), h(DHit::Close));
                    local.push((m.card, Hit::Modal));
                    local.push((m.close, Hit::Dlg(DHit::Close)));
                    let st = c.stage;
                    let rad = st.2 / 2.0;
                    let (cx, cy) = (st.0 + rad, st.1 + rad);
                    fill_circle(cv, cx, cy, rad, th.color("control.search"));
                    if let Some(pm) = &c.shown {
                        let r = c.rect();
                        let k = r.scale / c.shown_k * (st.2 / VIEW);
                        let tr = Transform::from_row(k, 0.0, 0.0, k, st.0 - r.sx * c.shown_k * k, st.1 - r.sy * c.shown_k * k);
                        let pat = Pattern::new(pm.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, 1.0, tr);
                        let paint = lite_ui::tiny_skia::Paint { shader: pat, anti_alias: true, ..Default::default() };
                        let mut pb = PathBuilder::new();
                        pb.push_circle(cx, cy, rad);
                        if let Some(path) = pb.finish() {
                            cv.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                        }
                    }
                    local.push((st, Hit::Dlg(DHit::Stage)));
                    let (x0, x1, sy) = c.slider;
                    field::label(cv, text, m.body.0, st.1 + st.3 + 18.0, m.body.2, t("plugin.contacts.photo.zoom"));
                    widgets::slider(cv, x0, x1, sy, (c.zoom - 1.0) / 3.0, h(DHit::Zoom) > 0.0);
                    local.push(((x0 - 9.0, sy - 14.0, x1 - x0 + 18.0, 28.0), Hit::Dlg(DHit::Zoom)));
                    Button::new(t("plugin.contacts.action.cancel"), ButtonKind::Ghost).icon(icons::close).size(13.5).paint(cv, text, c.cancel, h(DHit::CropCancel));
                    Button::new(t("plugin.contacts.photo.use"), ButtonKind::Primary).icon(icons::check).size(13.5).paint(cv, text, c.ok, h(DHit::CropUse));
                    local.push((c.cancel, Hit::Dlg(DHit::CropCancel)));
                    local.push((c.ok, Hit::Dlg(DHit::CropUse)));
                }
            }
            if top {
                hits.extend(local);
            }
        }
    }

    /// The top dialog's body scrolls.
    pub fn scroll_dialog(&mut self, cx: &mut Cx<Self>, dy: f32) {
        let moved = match self.dialogs.last_mut() {
            Some(Dialog::Dupes(d)) => d.body.scroll.by(dy),
            Some(Dialog::Birthdays(d)) => d.body.scroll.by(dy),
            Some(Dialog::Settings(d)) => d.body.scroll.by(dy),
            Some(Dialog::Account(f)) => f.scroll.by(dy),
            Some(Dialog::Crop(c)) => {
                let (x, y) = self.pointer;
                if inside(c.stage, x, y) {
                    c.zoom = (c.zoom * if dy < 0.0 { 1.08 } else { 1.0 / 1.08 }).clamp(1.0, 4.0);
                    self.fix_crop();
                    true
                } else {
                    false
                }
            }
            _ => false,
        };
        if moved {
            self.fx.reset();
            cx.mark(self.id);
        }
    }

    pub fn dialog_scrolling(&self) -> bool {
        self.dialogs.iter().any(|d| match d {
            Dialog::Dupes(d) => d.body.scroll.running(),
            Dialog::Birthdays(d) => d.body.scroll.running(),
            Dialog::Settings(d) => d.body.scroll.running(),
            Dialog::Account(f) => f.scroll.running(),
            _ => false,
        })
    }

    /// Keeps the crop's pan inside the image after a zoom or a drag.
    fn fix_crop(&mut self) {
        if let Some(Dialog::Crop(c)) = self.dialogs.last_mut() {
            let r = c.rect();
            c.pan = (r.pan_x, r.pan_y);
        }
    }

    /// The pointer moved while dragging the crop or its zoom.
    pub fn drag_crop(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        let drag = self.drag;
        let Some(Dialog::Crop(c)) = self.dialogs.last_mut() else { return };
        match drag {
            Drag::Crop { x: x0, y: y0, pan } => {
                let k = VIEW / c.stage.2.max(1.0);
                c.pan = (pan.0 + (x - x0) * k, pan.1 + (y - y0) * k);
            }
            Drag::Zoom => {
                let (x0, x1, _) = c.slider;
                c.zoom = 1.0 + 3.0 * ((x - x0) / (x1 - x0).max(1.0)).clamp(0.0, 1.0);
            }
            _ => return,
        }
        self.fix_crop();
        cx.mark(self.id);
    }

    pub fn press_form(&mut self, cx: &mut Cx<Self>, _part: FormPart, x: f32, y: f32) {
        let ev = match self.dialogs.last_mut() {
            Some(Dialog::Account(f)) => f.press(&self.text, x, y),
            _ => return,
        };
        self.form_event(cx, ev);
    }

    fn form_event(&mut self, cx: &mut Cx<Self>, ev: DialogEvent) {
        match ev {
            DialogEvent::Submit => self.submit_account(cx),
            DialogEvent::Cancel => self.pop_dialog(cx),
            DialogEvent::Changed | DialogEvent::None => cx.mark(self.id),
        }
    }

    fn submit_account(&mut self, cx: &mut Cx<Self>) {
        let Some(Dialog::Account(f)) = self.dialogs.last_mut() else { return };
        let url = f.value(0).trim().to_string();
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) || url.len() < 10 {
            f.error = t("plugin.contacts.accounts.urlRequired").to_string();
            f.layout(&self.text, self.w, self.h);
            cx.mark(self.id);
            return;
        }
        let job = sync::Job::Add { url, username: f.value(1).trim().to_string(), password: f.value(2).to_string(), label: f.value(3).trim().to_string(), upload_local: f.is_on(4) };
        f.error.clear();
        f.busy = true;
        f.layout(&self.text, self.w, self.h);
        if !self.start_job(cx, job) {
            if let Some(Dialog::Account(f)) = self.dialogs.last_mut() {
                f.busy = false;
            }
        }
        cx.mark(self.id);
    }

    pub fn press_dialog(&mut self, cx: &mut Cx<Self>, h: DHit, x: f32, y: f32) {
        match h {
            DHit::Close => self.pop_dialog(cx),
            DHit::ConfirmCancel => self.pop_dialog(cx),
            DHit::ConfirmOk => self.confirmed(cx),
            DHit::PromptField | DHit::PromptCancel | DHit::PromptOk => {
                let ev = match self.dialogs.last_mut() {
                    Some(Dialog::Prompt(p, _)) => p.press(&self.text, x, y),
                    _ => return,
                };
                self.prompt_event(cx, ev);
            }
            DHit::Merge(gi) => {
                let ids: Vec<String> = match self.dialogs.last() {
                    Some(Dialog::Dupes(d)) => d.groups.get(gi as usize).map(|g| g.contacts.iter().map(|c| c.id.clone()).collect()).unwrap_or_default(),
                    _ => return,
                };
                if ids.len() >= 2 && self.merge(cx, &ids) {
                    if let Some(Dialog::Dupes(d)) = self.dialogs.last_mut() {
                        if (gi as usize) < d.groups.len() {
                            d.groups.remove(gi as usize);
                        }
                    }
                    self.layout_dialogs();
                    self.fx.reset();
                    cx.mark(self.id);
                }
            }
            DHit::Row(i) => {
                let id = match self.dialogs.last() {
                    Some(Dialog::Birthdays(b)) => b.rows.get(i as usize).map(|r| r.id.clone()),
                    _ => None,
                };
                if let Some(id) = id {
                    self.pop_dialog(cx);
                    self.open_contact(cx, &id);
                }
            }
            DHit::Reminders => {
                let on = !self.settings.birthday_reminders;
                self.save_setting(cx, None, Some(on));
                cx.mark(self.id);
            }
            DHit::Vcard4 => {
                self.set_vcard4(!self.vcard4);
                cx.mark(self.id);
            }
            DHit::Sort(i) => {
                let v = if i == 1 { "given" } else { "family" };
                if self.settings.sort_order != v {
                    self.save_setting(cx, Some(v), None);
                }
                cx.mark(self.id);
            }
            DHit::Sync(i) => {
                if self.worker.is_some() {
                    return;
                }
                let id = match self.dialogs.last() {
                    Some(Dialog::Settings(s)) => s.accounts.get(i as usize).map(|a| a.id.clone()),
                    _ => None,
                };
                if let Some(id) = id {
                    self.start_job(cx, sync::Job::Sync { account: id });
                }
            }
            DHit::Remove(i) => {
                let acc = match self.dialogs.last() {
                    Some(Dialog::Settings(s)) => s.accounts.get(i as usize).map(|a| (a.id.clone(), a.label.clone())),
                    _ => None,
                };
                if let Some((id, label)) = acc {
                    let msg = i18n::tf("plugin.contacts.accounts.removeConfirm", &[("name", &label)]);
                    self.confirm(cx, msg, t("plugin.contacts.accounts.remove"), ConfirmFor::RemoveAccount(id));
                }
            }
            DHit::AddAccount => self.open_account_form(cx),
            DHit::Stage => {
                if let Some(Dialog::Crop(c)) = self.dialogs.last() {
                    self.drag = Drag::Crop { x, y, pan: c.pan };
                }
            }
            DHit::Zoom => {
                self.drag = Drag::Zoom;
                self.drag_crop(cx, x, y);
            }
            DHit::CropCancel => self.pop_dialog(cx),
            DHit::CropUse => self.use_crop(cx),
        }
    }

    fn use_crop(&mut self, cx: &mut Cx<Self>) {
        let bytes = match self.dialogs.last() {
            Some(Dialog::Crop(c)) => c.result(),
            _ => return,
        };
        self.pop_dialog(cx);
        match bytes {
            Some(b) => {
                if let Some(e) = &mut self.editor {
                    e.photo = Some(Some(b));
                    e.preview_dirty = true;
                }
                cx.mark_area(self.id, self.lay.dbody);
            }
            None => self.error(t("plugin.contacts.photo.unsupported").to_string()),
        }
    }

    /// The top confirmation was accepted.
    fn confirmed(&mut self, cx: &mut Cx<Self>) {
        let Some(Dialog::Confirm(_, what)) = self.dialogs.pop() else { return };
        self.fx.reset();
        cx.mark(self.id);
        match what {
            ConfirmFor::Delete(id) => {
                if self.delete_ids(cx, &[id]) {
                    self.info(t("plugin.contacts.toast.deleted").to_string());
                }
            }
            ConfirmFor::DeleteMany => {
                let ids: Vec<String> = self.selection.iter().cloned().collect();
                self.selecting = false;
                self.selection.clear();
                self.delete_ids(cx, &ids);
            }
            ConfirmFor::Merge(ids) => {
                self.merge(cx, &ids);
            }
            ConfirmFor::RemoveAccount(id) => {
                if let Err(e) = carddav::delete_account(&self.db, USER, &id, true) {
                    self.fail("plugin.contacts.toast.saveFailed", e);
                }
                if let Some(Dialog::Settings(s)) = self.dialogs.last_mut() {
                    s.dirty = true;
                }
                self.changed(cx);
                self.layout_dialogs();
            }
        }
    }

    fn prompt_event(&mut self, cx: &mut Cx<Self>, ev: DialogEvent) {
        match ev {
            DialogEvent::Submit => {
                let Some(Dialog::Prompt(p, what)) = self.dialogs.pop() else { return };
                self.fx.reset();
                cx.mark(self.id);
                self.prompt_done(cx, p.value().trim().to_string(), what);
            }
            DialogEvent::Cancel => self.pop_dialog(cx),
            DialogEvent::Changed | DialogEvent::None => cx.mark(self.id),
        }
    }

    fn prompt_done(&mut self, cx: &mut Cx<Self>, v: String, what: PromptFor) {
        match what {
            PromptFor::RenameGroup(old) => match store::rename_group(&self.db, USER, &old, &v) {
                Ok(_) => {
                    if self.filter == Filter::Group(old) {
                        self.filter = if v.is_empty() { Filter::All } else { Filter::Group(v) };
                    }
                    self.changed(cx);
                }
                Err(e) => self.fail("plugin.contacts.toast.saveFailed", e),
            },
            PromptFor::BulkGroup => {
                if v.is_empty() {
                    return;
                }
                let ids: Vec<String> = self.selection.iter().cloned().collect();
                match store::assign_group(&self.db, USER, &ids, &v, true) {
                    Ok(_) => {
                        self.info(i18n::tf("plugin.contacts.toast.grouped", &[("name", &v)]));
                        self.changed(cx);
                    }
                    Err(e) => self.fail("plugin.contacts.toast.saveFailed", e),
                }
            }
            PromptFor::CustomLabel(target) => {
                if let (Some(e), false) = (&mut self.editor, v.is_empty()) {
                    e.set_label(target, &v);
                }
                cx.mark_area(self.id, self.lay.dbody);
            }
            PromptFor::Import => {
                if !v.is_empty() {
                    self.import_from(cx, &v);
                }
            }
            PromptFor::Export(ids) => {
                if !v.is_empty() {
                    self.export_to(&ids, &v);
                }
            }
            PromptFor::Photo => {
                if v.is_empty() {
                    return;
                }
                let p = crate::expand(&v);
                let crop = std::fs::read(&p).ok().filter(|b| b.len() <= 15 * 1024 * 1024).and_then(|b| Crop::open(&b));
                match crop {
                    Some(c) => self.push_dialog(cx, Dialog::Crop(c)),
                    None => self.error(t("plugin.contacts.photo.unsupported").to_string()),
                }
            }
        }
    }

    pub fn key_dialog(&mut self, cx: &mut Cx<Self>, k: Key) {
        let ev = match self.dialogs.last_mut() {
            Some(Dialog::Prompt(p, _)) => {
                let ev = p.key(k);
                return self.prompt_event(cx, ev);
            }
            Some(Dialog::Account(f)) => f.key(k),
            Some(Dialog::Confirm(..)) => {
                match k.code {
                    code::ESC => self.pop_dialog(cx),
                    code::ENTER => self.confirmed(cx),
                    _ => {}
                }
                return;
            }
            Some(Dialog::Crop(_)) if k.code == code::ENTER => return self.use_crop(cx),
            Some(_) => {
                if k.code == code::ESC {
                    self.pop_dialog(cx);
                }
                return;
            }
            None => return,
        };
        self.form_event(cx, ev);
    }

    /// A row of the open drop-down was chosen.
    pub fn pick_popup(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(p) = self.popup.take() else { return };
        self.fx.reset();
        cx.mark(self.id);
        match p {
            Popup::Label { target, values, .. } => match values.get(i) {
                Some(v) if v.is_empty() => {
                    self.prompt(cx, t("plugin.contacts.label.customPrompt").to_string(), "", t("plugin.contacts.action.save"), PromptFor::CustomLabel(target));
                }
                Some(v) => {
                    if let Some(e) = &mut self.editor {
                        e.set_label(target, v);
                    }
                }
                None => {}
            },
            Popup::Account { ids, .. } => {
                if let (Some(e), Some(id)) = (&mut self.editor, ids.get(i)) {
                    e.account = id.clone();
                }
            }
            Popup::Date(_) => {}
        }
    }
}

/// Adds `inner` hits cut to the body `b` (what scrolled out of it is not hit).
/// Adds a dialog body's hits, cut to the body `b`: the ones just painted when the
/// body was (`ran`), else the kept ones.
fn clip_hits(out: &mut Vec<(R, Hit)>, body: &mut Body, ran: bool, inner: Vec<(R, Hit)>, b: R) {
    if ran {
        body.hits = inner;
    }
    for &(r, h) in &body.hits {
        let top = r.1.max(b.1);
        let bottom = (r.1 + r.3).min(b.1 + b.3);
        if bottom > top {
            out.push(((r.0, top, r.2, bottom - top), h));
        }
    }
}
