//! The Calendars panel (LiteAura's `buildPanel`, `calendarRow`, `accountRow`)
//! and the CalDAV account form (`openAccountForm`).
//!
//! The panel is a wide modal: tools (new calendar, import, add a CalDAV
//! account, sync now), one row per calendar (shown or hidden, its colour with
//! the palette under it, its name, rename, export and delete) and the CalDAV
//! accounts (sync, edit, remove).

use chrono::{DateTime, Local};

use lite_calendar_core::caldav::{self, Account};
use lite_calendar_core::store::{self, Calendar};
use lite_ui::app::Cx;
use lite_ui::button::{self, Button, ButtonKind};
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_ring, fill_rrect};
use lite_ui::color::{fade, mix};
use lite_ui::dialog::Confirm;
use lite_ui::field::{self, FieldEvent, TextField};
use lite_ui::menu;
use lite_ui::overlay::Modal;
use lite_ui::scroll::Scroll;
use lite_ui::tiny_skia::Color;
use lite_ui::{i18n, keys, theme, Canvas, Key, Text, Weight, R};

use crate::model;
use crate::sync::Job;
use crate::{icons, Asked, Cal, ChooseFor, Confirmed, Hit, LHit, Layer, MenuFor, USER};

const ROW_H: f32 = 52.0;
const SWATCH: f32 = 24.0;
const SECTION_H: f32 = 36.0;
const INTERVALS: [i64; 5] = [5, 15, 30, 60, 180];

// Tools.
const T_NEW: u8 = 0;
const T_IMPORT: u8 = 1;
const T_ACCOUNT: u8 = 2;
const T_SYNC: u8 = 3;
const TOOLS: [u8; 4] = [T_NEW, T_IMPORT, T_ACCOUNT, T_SYNC];

// Parts of a row.
const P_VISIBLE: u8 = 0;
const P_SWATCH: u8 = 1;
const P_FIRST: u8 = 2;
const P_SECOND: u8 = 3;
const P_DELETE: u8 = 4;

struct RowLay {
    y: f32,
    h: f32,
    meta: String,
    error: String,
    colors: Vec<Color>,
    hexes: Vec<String>,
}

#[derive(Default)]
pub struct Panel {
    /// The calendar whose palette is open.
    palette: Option<usize>,
    rows: Vec<RowLay>,
    accounts_y: Option<f32>,
    accounts_label: String,
    modal: Option<Modal>,
    h: f32,
    pub scroll: Scroll,
}

fn host_of(url: &str) -> String {
    url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or(url).to_string()
}

/// When an account last synced: the time today, else the day and the time.
fn sync_time(iso: &str) -> String {
    let Ok(t) = DateTime::parse_from_rfc3339(iso) else { return iso.to_string() };
    let t = t.with_timezone(&Local);
    if t.date_naive() == Local::now().date_naive() {
        t.format("%H:%M").to_string()
    } else {
        use chrono::Datelike;
        format!("{} {} {}", t.day(), model::month_name(t.month()), t.format("%H:%M"))
    }
}

impl Panel {
    pub fn layout(&mut self, text: &Text, win: (f32, f32), cals: &[Calendar], accounts: &[Account]) {
        let w = Modal::body_width(win.0, true);
        self.rows.clear();
        if self.accounts_label.is_empty() {
            self.accounts_label = i18n::t("plugin.calendar.accounts.title").to_uppercase();
        }
        let mut y = 32.0 + 12.0;
        for (i, c) in cals.iter().enumerate() {
            let mut meta = Vec::new();
            if c.is_remote() {
                meta.push(accounts.iter().find(|a| a.id == c.account_id).map(|a| a.name.clone()).unwrap_or_else(|| "CalDAV".into()));
            }
            if c.read_only {
                meta.push(i18n::t("plugin.calendar.calendars.readOnly").to_string());
            }
            if c.is_default {
                meta.push(i18n::t("plugin.calendar.calendars.default").to_string());
            }
            let mut hexes: Vec<String> = model::PALETTE.iter().map(|s| s.to_string()).collect();
            if !hexes.iter().any(|h| h.eq_ignore_ascii_case(&c.color)) {
                hexes.push(c.color.clone());
            }
            let open = self.palette == Some(i);
            let h = ROW_H + if open { SWATCH + 10.0 } else { 0.0 };
            self.rows.push(RowLay { y, h, meta: meta.join(" · ").to_uppercase(), error: String::new(), colors: hexes.iter().map(|h| model::parse_color(h)).collect(), hexes });
            y += h;
        }
        self.accounts_y = None;
        if !accounts.is_empty() {
            y += 12.0;
            self.accounts_y = Some(y);
            y += SECTION_H;
            for a in accounts {
                let mut meta = vec![if a.username.is_empty() { host_of(&a.url) } else { format!("{} · {}", a.username, host_of(&a.url)) }];
                if caldav::is_syncing(&a.id) {
                    meta.push(i18n::t("plugin.calendar.accounts.syncing").to_string());
                } else if !a.last_sync.is_empty() {
                    meta.push(i18n::tf("plugin.calendar.accounts.lastSync", &[("time", &sync_time(&a.last_sync))]));
                }
                let error = text.fit(&a.last_error, 12.0, Weight::Regular, w - 30.0 - 3.0 * 38.0);
                let h = ROW_H + if error.is_empty() { 0.0 } else { 16.0 };
                self.rows.push(RowLay { y, h, meta: meta.join(" · "), error, colors: Vec::new(), hexes: Vec::new() });
                y += h;
            }
        }
        self.h = y;
        let m = Modal::place(win, true, y);
        self.scroll.layout(y, m.body.3);
        self.modal = Some(m);
    }

    fn y(&self, m: &Modal, y: f32) -> f32 {
        m.body.1 + y - self.scroll.offset()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text, win: (f32, f32), hits: &mut Vec<(R, Hit)>, hover: &dyn Fn(LHit) -> f32, cals: &[Calendar], accounts: &[Account]) {
        let Some(m) = self.modal else { return };
        hits.push((m.card, Hit::L(LHit::Card)));
        m.paint(cv, text, win, i18n::t("plugin.calendar.calendars.title"), hover(LHit::Close));
        hits.push((m.close, Hit::L(LHit::Close)));
        let b = m.body;
        let w = b.2;
        let clip = |r: R| -> Option<R> {
            let y0 = r.1.max(b.1);
            let y1 = (r.1 + r.3).min(b.1 + b.3);
            (y1 > y0).then_some((r.0, y0, r.2, y1 - y0))
        };
        // Hits first (clipped to the body), then the paint.
        let top = self.y(&m, 0.0);
        for (k, t) in TOOLS.iter().enumerate() {
            if let Some(r) = clip((b.0 + k as f32 * 36.0, top, 32.0, 32.0)) {
                hits.push((r, Hit::L(LHit::Button(*t))));
            }
        }
        for (i, row) in self.rows.iter().enumerate() {
            let y = self.y(&m, row.y);
            let cy = y + ROW_H / 2.0;
            let account = i >= cals.len();
            let x_end = b.0 + w;
            // The default calendar cannot be deleted: its tools move right.
            let parts = [(x_end - 32.0, P_DELETE), (x_end - 70.0, P_SECOND), (x_end - 108.0, P_FIRST)];
            let (skip, shift) = if !account && cals[i].is_default { (1, 38.0) } else { (0, 0.0) };
            for &(x, p) in &parts[skip..] {
                let x = x + shift;
                if let Some(r) = clip((x, cy - 16.0, 32.0, 32.0)) {
                    hits.push((r, Hit::L(LHit::Row(i as u16, p))));
                }
            }
            if !account {
                if let Some(r) = clip((b.0 - 4.0, cy - 14.0, 28.0, 28.0)) {
                    hits.push((r, Hit::L(LHit::Row(i as u16, P_VISIBLE))));
                }
                if let Some(r) = clip((b.0 + 26.0, cy - 12.0, 24.0, 24.0)) {
                    hits.push((r, Hit::L(LHit::Row(i as u16, P_SWATCH))));
                }
                if self.palette == Some(i) {
                    for k in 0..row.colors.len() {
                        if let Some(r) = clip((b.0 + 30.0 + k as f32 * (SWATCH + 8.0), y + ROW_H, SWATCH, SWATCH)) {
                            hits.push((r, Hit::L(LHit::Color(i as u16, k as u8))));
                        }
                    }
                }
            }
        }
        if self.scroll.scrolls() {
            clipped(cv, b, |cv| self.paint_body(cv, text, &m, hover, cals, accounts));
            self.scroll.paint_bar(cv, (m.card.0, b.1, m.card.2 - 4.0, b.3));
        } else {
            self.paint_body(cv, text, &m, hover, cals, accounts);
        }
    }

    fn paint_body(&self, cv: &mut Canvas, text: &mut Text, m: &Modal, hover: &dyn Fn(LHit) -> f32, cals: &[Calendar], accounts: &[Account]) {
        let th = theme::current();
        let fg = th.color("palette.text");
        let muted = th.color("palette.muted");
        let danger = th.color("palette.danger");
        let line = th.color("control.separator");
        let b = m.body;
        let w = b.2;
        let top = self.y(m, 0.0);
        let tool_icons: [lite_ui::icons::IconFn; 4] = [icons::plus, icons::upload, icons::network, icons::refresh];
        for (k, t) in TOOLS.iter().enumerate() {
            button::tool_button(cv, b.0 + k as f32 * 36.0 + 16.0, top + 16.0, 32.0, tool_icons[k], fg, hover(LHit::Button(*t)));
        }
        for (i, row) in self.rows.iter().enumerate() {
            let y = self.y(m, row.y);
            if !cv.visible(b.0 - 8.0, y, w + 16.0, row.h) {
                continue;
            }
            let cy = y + ROW_H / 2.0;
            let tool = |cv: &mut Canvas, x: f32, icon: lite_ui::icons::IconFn, part: u8, red: bool| {
                let hv = hover(LHit::Row(i as u16, part));
                let col = if red { mix(muted, danger, hv) } else { muted };
                button::tool_button(cv, x + 16.0, cy, 32.0, icon, col, hv);
            };
            let x_end = b.0 + w;
            if let Some(c) = cals.get(i) {
                let color = model::parse_color(&c.color);
                // Shown: a box filled in the calendar's colour with a tick.
                let vb = (b.0, cy - 10.0, 20.0, 20.0);
                fill_rrect(cv, vb.0, vb.1, vb.2, vb.3, 5.0, color);
                if c.hidden {
                    fill_rrect(cv, vb.0 + 2.0, vb.1 + 2.0, 16.0, 16.0, 3.0, th.color("palette.panel"));
                } else {
                    icons::check(cv, vb.0 + 10.0, cy, 12.0, lite_ui::rgba(255, 255, 255, 1.0));
                }
                fill_circle(cv, b.0 + 38.0, cy, 7.0, color);
                let hv = hover(LHit::Row(i as u16, P_SWATCH));
                if hv > 0.0 {
                    fill_ring(cv, (b.0 + 31.0 - 3.0, cy - 10.0, 20.0, 20.0, 10.0), (b.0 + 31.0 - 1.5, cy - 8.5, 17.0, 17.0, 8.5), fade(color, 0.5 * hv));
                }
                let tx = b.0 + 56.0;
                let room = x_end - 3.0 * 38.0 - tx;
                let name = model::calendar_name(c);
                if row.meta.is_empty() {
                    text.draw_fit(cv, name, tx, (cy + 5.0).round(), 14.0, Weight::Regular, fg, room);
                } else {
                    text.draw_fit(cv, name, tx, (cy - 2.0).round(), 14.0, Weight::Regular, fg, room);
                    text.draw_fit(cv, &row.meta, tx, (cy + 14.0).round(), 10.5, Weight::Mono, muted, room);
                }
                let shift = if c.is_default { 38.0 } else { 0.0 };
                tool(cv, x_end - 108.0 + shift, icons::pencil, P_FIRST, false);
                tool(cv, x_end - 70.0 + shift, icons::download, P_SECOND, false);
                if !c.is_default {
                    tool(cv, x_end - 32.0, icons::trash, P_DELETE, true);
                }
                if self.palette == Some(i) {
                    for (k, col) in row.colors.iter().enumerate() {
                        let x = b.0 + 30.0 + k as f32 * (SWATCH + 8.0);
                        let sy = y + ROW_H;
                        let on = row.hexes[k].eq_ignore_ascii_case(&c.color);
                        if on {
                            fill_circle(cv, x + SWATCH / 2.0, sy + SWATCH / 2.0, SWATCH / 2.0 + 2.0, fg);
                            fill_circle(cv, x + SWATCH / 2.0, sy + SWATCH / 2.0, SWATCH / 2.0, th.color("palette.panel"));
                        }
                        let hv = hover(LHit::Color(i as u16, k as u8));
                        fill_circle(cv, x + SWATCH / 2.0, sy + SWATCH / 2.0, SWATCH / 2.0 - if on { 2.5 } else { 1.0 - hv }, *col);
                    }
                }
            } else if let Some(a) = accounts.get(i - cals.len()) {
                icons::network(cv, b.0 + 10.0, cy, 14.0, mix(fg, muted, 0.4));
                let tx = b.0 + 30.0;
                let room = x_end - 3.0 * 38.0 - tx;
                text.draw_fit(cv, &a.name, tx, (cy - 2.0).round(), 14.0, Weight::Regular, fg, room);
                text.draw_fit(cv, &row.meta, tx, (cy + 14.0).round(), 12.0, Weight::Regular, muted, room);
                if !row.error.is_empty() {
                    text.draw(cv, &row.error, tx, (cy + 30.0).round(), 12.0, Weight::Regular, danger);
                }
                tool(cv, x_end - 108.0, icons::refresh, P_FIRST, false);
                tool(cv, x_end - 70.0, icons::pencil, P_SECOND, false);
                tool(cv, x_end - 32.0, icons::trash, P_DELETE, true);
            }
            fill_rect(cv, b.0, y + row.h - 1.0, w, 1.0, line);
        }
        if let Some(ay) = self.accounts_y {
            let y = self.y(m, ay);
            text.draw(cv, &self.accounts_label, b.0, (y + 22.0).round(), 10.5, Weight::Mono, muted);
        }
    }
}

/// A CalDAV account to add or to edit.
pub struct AccountForm {
    /// The account edited; `None` to add one.
    account: Option<String>,
    fields: [TextField; 4],
    interval: usize,
    focus: Option<usize>,
    modal: Option<Modal>,
    rects: [R; 6],
    pub scroll: Scroll,
    /// The chosen interval as shown ("15 min").
    interval_text: String,
}

const A_NAME: usize = 0;
const A_URL: usize = 1;
const A_USER: usize = 2;
const A_PASS: usize = 3;
const A_LABELS: [&str; 5] = [
    "plugin.calendar.accounts.name",
    "plugin.calendar.accounts.url",
    "plugin.calendar.accounts.username",
    "plugin.calendar.accounts.password",
    "plugin.calendar.accounts.interval",
];

fn interval_label(m: i64) -> String {
    if m < 60 {
        i18n::tf("plugin.calendar.accounts.minutes", &[("count", &m.to_string())])
    } else {
        i18n::tf("plugin.calendar.accounts.hours", &[("count", &(m / 60).to_string())])
    }
}

impl AccountForm {
    pub fn new(acc: Option<&Account>) -> AccountForm {
        let mut fields = [TextField::new(""), TextField::new(""), TextField::new(""), TextField::new("")];
        fields[A_NAME].max_len = 100;
        fields[A_PASS].secret = true;
        if let Some(a) = acc {
            fields[A_NAME].set(&a.name);
            fields[A_URL].set(&a.url);
            fields[A_USER].set(&a.username);
        }
        fields[A_NAME].focused = true;
        let interval = INTERVALS.iter().position(|m| Some(*m) == acc.map(|a| a.sync_minutes)).unwrap_or(1);
        let interval_text = interval_label(INTERVALS[interval]);
        AccountForm { account: acc.map(|a| a.id.clone()), fields, interval, focus: Some(A_NAME), modal: None, rects: [(0.0, 0.0, 0.0, 0.0); 6], scroll: Scroll::default(), interval_text }
    }

    fn editable(&self, f: usize) -> bool {
        self.account.is_none() || matches!(f, A_NAME | A_PASS)
    }

    pub fn layout(&mut self, win: (f32, f32)) {
        let w = Modal::body_width(win.0, false);
        let step = field::LABEL_H + field::LABEL_GAP + 36.0 + 16.0;
        let h = 5.0 * step + 34.0;
        let m = Modal::place(win, false, h);
        self.scroll.layout(h, m.body.3);
        for i in 0..5 {
            self.rects[i] = (0.0, i as f32 * step + field::LABEL_H + field::LABEL_GAP, w, 36.0);
        }
        self.rects[5] = (0.0, 5.0 * step, w, 34.0);
        self.modal = Some(m);
    }

    fn screen(&self, r: R) -> R {
        let b = self.modal.map(|m| m.body).unwrap_or_default();
        (b.0 + r.0, b.1 + r.1 - self.scroll.offset(), r.2, r.3)
    }

    fn buttons(&self, text: &Text) -> (R, R) {
        let r = self.screen(self.rects[5]);
        let ok = self.submit_button();
        let cancel = cancel_button();
        let wo = ok.width(text);
        let wc = cancel.width(text);
        let ok_r = (r.0 + r.2 - wo, r.1, wo, r.3);
        (ok_r, (ok_r.0 - 8.0 - wc, r.1, wc, r.3))
    }

    fn submit_button(&self) -> Button<'static> {
        let label = if self.account.is_some() { i18n::t("plugin.calendar.accounts.save") } else { i18n::t("plugin.calendar.accounts.connect") };
        Button::new(label, ButtonKind::Primary).icon(icons::check).size(13.5)
    }

    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text, win: (f32, f32), hits: &mut Vec<(R, Hit)>, hover: &dyn Fn(LHit) -> f32) {
        let Some(m) = self.modal else { return };
        hits.push((m.card, Hit::L(LHit::Card)));
        let title = if self.account.is_some() { i18n::t("plugin.calendar.accounts.edit") } else { i18n::t("plugin.calendar.accounts.add") };
        m.paint(cv, text, win, title, hover(LHit::Close));
        hits.push((m.close, Hit::L(LHit::Close)));
        // Only the part inside the scrolled body takes presses.
        let body = m.body;
        let push = |hits: &mut Vec<(R, Hit)>, r: R, h: LHit| {
            let y0 = r.1.max(body.1);
            let y1 = (r.1 + r.3).min(body.1 + body.3);
            if y1 > y0 {
                hits.push(((r.0, y0, r.2, y1 - y0), Hit::L(h)));
            }
        };
        for i in 0..4 {
            push(hits, self.screen(self.rects[i]), LHit::Field(i as u8));
        }
        push(hits, self.screen(self.rects[4]), LHit::Select(0));
        let (ok_r, cancel_r) = self.buttons(text);
        push(hits, cancel_r, LHit::Button(0));
        push(hits, ok_r, LHit::Button(1));
        let paint = |cv: &mut Canvas, text: &mut Text| {
            let th = theme::current();
            for (i, key) in A_LABELS.iter().enumerate() {
                let r = self.screen(self.rects[i]);
                field::label(cv, text, r.0, r.1 - field::LABEL_H - field::LABEL_GAP, r.2, i18n::t(key));
            }
            for i in 0..4 {
                let r = self.screen(self.rects[i]);
                let placeholder = match i {
                    A_NAME => i18n::t("plugin.calendar.accounts.namePlaceholder"),
                    A_URL => "https://cloud.example.org/remote.php/dav",
                    A_PASS if self.account.is_some() => i18n::t("plugin.calendar.accounts.passwordKeep"),
                    _ => "",
                };
                if self.editable(i) {
                    self.fields[i].paint(cv, text, r, 13.5, placeholder);
                } else {
                    fill_rrect(cv, r.0, r.1, r.2, r.3, th.num("style.control_radius").min(18.0), th.color("control.button_secondary"));
                    text.draw_fit(cv, self.fields[i].text(), r.0 + 10.0, (r.1 + 23.0).round(), 13.5, Weight::Regular, th.color("palette.muted"), r.2 - 20.0);
                }
            }
            let r = self.screen(self.rects[4]);
            let (ax, ay) = menu::select_button(cv, text, r, &self.interval_text, hover(LHit::Select(0)), false);
            icons::chevron_down(cv, ax, ay, 16.0, th.color("palette.muted"));
            cancel_button().paint(cv, text, cancel_r, hover(LHit::Button(0)));
            self.submit_button().paint(cv, text, ok_r, hover(LHit::Button(1)));
        };
        if self.scroll.scrolls() {
            clipped(cv, m.body, |cv| paint(cv, text));
            self.scroll.paint_bar(cv, (m.card.0, m.body.1, m.card.2 - 4.0, m.body.3));
        } else {
            paint(cv, text);
        }
    }

    fn set_focus(&mut self, f: Option<usize>) {
        self.focus = f;
        for (i, field) in self.fields.iter_mut().enumerate() {
            field.focused = f == Some(i);
        }
    }

    pub fn menu_pick(&mut self, i: usize) {
        self.interval = i.min(INTERVALS.len() - 1);
        self.interval_text = interval_label(INTERVALS[self.interval]);
    }
}

fn cancel_button() -> Button<'static> {
    Button::new(i18n::t("plugin.calendar.dialog.cancel"), ButtonKind::Ghost).icon(icons::close).size(13.5)
}

fn panel(c: &mut Cal) -> Option<&mut Panel> {
    match c.layers.last_mut() {
        Some(Layer::Panel(p)) => Some(p),
        _ => None,
    }
}

pub fn press_panel(c: &mut Cal, cx: &mut Cx<Cal>, h: LHit) {
    match h {
        LHit::Close => return c.close_layer(cx),
        LHit::Button(T_NEW) => {
            let p = lite_ui::dialog::Prompt::new(i18n::t("plugin.calendar.calendars.namePrompt").to_string(), "", i18n::t("plugin.calendar.accounts.save"), i18n::t("plugin.calendar.dialog.cancel"));
            c.layers.push(Layer::Prompt(p, Asked::NewCalendar));
            c.layout_layers();
        }
        LHit::Button(T_IMPORT) => c.ask_import(cx),
        LHit::Button(T_ACCOUNT) => {
            c.layers.push(Layer::Account(Box::new(AccountForm::new(None))));
            c.layout_layers();
        }
        LHit::Button(T_SYNC) => {
            if c.accounts.is_empty() {
                c.show_toast(i18n::t("plugin.calendar.accounts.none").to_string(), false);
            } else {
                let ids = c.accounts.iter().map(|a| a.id.clone()).collect();
                c.sync.start(Job::Sync { accounts: ids, quiet: false });
                c.layout_layers();
            }
        }
        LHit::Row(i, part) => {
            let i = i as usize;
            let ncal = c.calendars.len();
            if i < ncal {
                let cal = c.calendars[i].clone();
                match part {
                    P_VISIBLE => match store::update_calendar(&c.db, USER, &cal.id, None, None, Some(!cal.hidden)) {
                        Ok(_) => c.changed(cx),
                        Err(e) => c.fail("plugin.calendar.toast.saveFailed", e),
                    },
                    P_SWATCH => {
                        if let Some(p) = panel(c) {
                            p.palette = if p.palette == Some(i) { None } else { Some(i) };
                        }
                        c.layout_layers();
                    }
                    P_FIRST => {
                        let name = model::calendar_name(&cal);
                        let p = lite_ui::dialog::Prompt::new(i18n::t("plugin.calendar.calendars.namePrompt").to_string(), name, i18n::t("plugin.calendar.accounts.save"), i18n::t("plugin.calendar.dialog.cancel"));
                        c.layers.push(Layer::Prompt(p, Asked::Rename(cal.id.clone())));
                        c.layout_layers();
                    }
                    P_SECOND => c.ask_export(cx, ChooseFor::ExportCalendar(cal.id.clone())),
                    P_DELETE if !cal.is_default => {
                        let q = i18n::tf("plugin.calendar.calendars.confirmDelete", &[("name", model::calendar_name(&cal))]);
                        let d = Confirm::new(q, i18n::t("plugin.calendar.detail.delete"), i18n::t("plugin.calendar.dialog.cancel"), true);
                        c.layers.push(Layer::Confirm(d, Confirmed::DeleteCalendar(cal.id.clone())));
                        c.layout_layers();
                    }
                    _ => {}
                }
            } else if let Some(acc) = c.accounts.get(i - ncal).cloned() {
                match part {
                    P_FIRST => {
                        c.sync.start(Job::Sync { accounts: vec![acc.id.clone()], quiet: false });
                        c.layout_layers();
                    }
                    P_SECOND => {
                        c.layers.push(Layer::Account(Box::new(AccountForm::new(Some(&acc)))));
                        c.layout_layers();
                    }
                    P_DELETE => {
                        let q = i18n::tf("plugin.calendar.accounts.confirmRemove", &[("name", &acc.name)]);
                        let d = Confirm::new(q, i18n::t("plugin.calendar.accounts.remove"), i18n::t("plugin.calendar.dialog.cancel"), true);
                        c.layers.push(Layer::Confirm(d, Confirmed::RemoveAccount(acc.id.clone())));
                        c.layout_layers();
                    }
                    _ => {}
                }
            }
        }
        LHit::Color(i, k) => {
            let hex = match c.layers.last() {
                Some(Layer::Panel(p)) => p.rows.get(i as usize).and_then(|r| r.hexes.get(k as usize)).cloned(),
                _ => None,
            };
            if let (Some(hex), Some(cal)) = (hex, c.calendars.get(i as usize).cloned()) {
                match store::update_calendar(&c.db, USER, &cal.id, None, Some(&hex), None) {
                    Ok(_) => c.changed(cx),
                    Err(e) => c.fail("plugin.calendar.toast.saveFailed", e),
                }
            }
        }
        _ => {}
    }
    c.mark_all(cx);
}

fn form(c: &mut Cal) -> Option<&mut AccountForm> {
    match c.layers.last_mut() {
        Some(Layer::Account(a)) => Some(a),
        _ => None,
    }
}

/// Saves the account form: an edit at once, a new account in the sync thread
/// (it is added, then synced; it is removed again when the server says no).
fn submit(c: &mut Cal, cx: &mut Cx<Cal>) {
    let Some(f) = form(c) else { return };
    let v = |i: usize| f.fields[i].text().trim().to_string();
    let minutes = INTERVALS[f.interval];
    match f.account.clone() {
        Some(id) => {
            let pass = f.fields[A_PASS].text().to_string();
            let name = v(A_NAME);
            match caldav::update_account(&c.db, USER, &id, Some(&name), Some(&pass).filter(|p| !p.is_empty()).map(|s| s.as_str()), Some(minutes)) {
                Ok(_) => {
                    c.layers.pop();
                    c.changed(cx);
                }
                Err(e) => c.fail("plugin.calendar.toast.saveFailed", e),
            }
        }
        None => {
            if v(A_URL).is_empty() {
                c.show_toast(i18n::t("plugin.calendar.accounts.urlRequired").to_string(), true);
                return c.mark_all(cx);
            }
            let job = Job::Add { name: v(A_NAME), url: v(A_URL), username: v(A_USER), password: f.fields[A_PASS].text().to_string(), minutes };
            c.layers.pop();
            c.sync.start(job);
            c.layout_layers();
        }
    }
    c.mark_all(cx);
}

pub fn press_account(c: &mut Cal, cx: &mut Cx<Cal>, h: LHit, x: f32, _y: f32) {
    match h {
        LHit::Close | LHit::Button(0) => return c.close_layer(cx),
        LHit::Button(_) => return submit(c, cx),
        LHit::Field(i) => {
            let i = i as usize;
            let text = &c.text;
            let Some(Layer::Account(f)) = c.layers.last_mut() else { return };
            if !f.editable(i) {
                return;
            }
            let r = f.screen(f.rects[i]);
            f.set_focus(Some(i));
            f.fields[i].click(text, r, x, 13.5);
        }
        LHit::Select(_) => {
            let Some(Layer::Account(f)) = c.layers.last_mut() else { return };
            f.set_focus(None);
            let r = f.screen(f.rects[4]);
            let sel = f.interval;
            let items: Vec<String> = INTERVALS.iter().map(|m| interval_label(*m)).collect();
            c.open_menu_popup(MenuFor::Account, r, &items, Some(sel));
        }
        LHit::Card => {
            if let Some(f) = form(c) {
                f.set_focus(None);
            }
        }
        _ => {}
    }
    c.mark_all(cx);
}

pub fn key_account(c: &mut Cal, cx: &mut Cx<Cal>, k: Key) {
    use keys::code;
    if k.code == code::ESC {
        return c.close_layer(cx);
    }
    let Some(f) = form(c) else { return };
    if k.code == code::TAB {
        let order: Vec<usize> = (0..4).filter(|i| f.editable(*i)).collect();
        let at = f.focus.and_then(|x| order.iter().position(|o| *o == x));
        let next = match at {
            Some(i) if k.shift => order[(i + order.len() - 1) % order.len()],
            Some(i) => order[(i + 1) % order.len()],
            None => order[0],
        };
        f.set_focus(Some(next));
        return c.mark_all(cx);
    }
    let Some(i) = f.focus else {
        if k.code == code::ENTER {
            submit(c, cx);
        }
        return;
    };
    if f.fields[i].key(k) == FieldEvent::Submit {
        return submit(c, cx);
    }
    c.mark_all(cx);
}
