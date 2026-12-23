//! `lite-mail --widgets`: the "Inbox" desktop widget (LiteAura's `widget.js`).
//!
//! One process draws every placed `inbox` widget on its own bottom-layer
//! surface (`lite_core::widgets::Host`). Sizes as in LiteAura: 2x1 the unread
//! count with the New message button; 2x2 the count with the faces of those who
//! wrote, then one line per latest message (sender, subject); 4x2 the count and
//! faces on the left, the latest messages on the right; 4x4 the latest messages
//! with face, sender, subject and time. The count is the INBOX unread of the verified accounts (or of
//! `config.account`), the messages the newest of their INBOX, from the local
//! cache: no network here. A tap on a message opens it in the window
//! (`open <account> <folder> <id>`), the pencil opens a new message
//! (`compose`), the rest opens the app.
//!
//! The window tells the widgets when mail changed (`refresh`); otherwise the
//! cache is read again every two minutes (the times move).

use std::time::{Duration, Instant};

use chrono::Utc;
use lite_compat::Db;
use lite_core::widgets::{self as lw, Host, Item};
use lite_mail_core::cache::{self, Filter};
use lite_mail_core::mail;
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::button::tool_button;
use lite_ui::data::avatar;
use lite_ui::widget::{self as wui, EmptyBox};
use lite_ui::{i18n, inside, theme, Canvas, Text, Weight, R};

use crate::model::{self, Row};
use crate::{icons, APP, USER};

const RELOAD: Duration = Duration::from_secs(120);
const KEEP: usize = 24;
const MAX_ACCOUNTS: usize = 4;
const LINE_H: f32 = 20.0;
/// The senders' faces: in a row of the list, and overlapping beside the count.
const FACE: f32 = 34.0;
const CROWD: f32 = 30.0;
const CROWD_STEP: f32 = 21.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Open,
    Compose,
    Item(usize),
    Empty,
}

#[derive(Clone, Debug)]
struct Msg {
    account: String,
    row: Row,
}

/// The mail of one account choice ("" for all verified accounts).
struct Data {
    pick: String,
    unread: i64,
    messages: Vec<Msg>,
    /// No verified account.
    none: bool,
}

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    /// The count's box, the list's box.
    stat: Option<R>,
    list: Option<R>,
    lines: Vec<(usize, R)>,
    compose: Option<R>,
    empty: Option<(EmptyBox, String, Option<String>)>,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
}

struct Widgets {
    host: Host,
    db: Db,
    text: Text,
    data: Vec<Data>,
    failed: bool,
    surfs: Vec<Surf>,
    next_reload: Instant,
}

fn pick_of(item: &Item) -> String {
    item.config["account"].as_str().unwrap_or("").to_string()
}

/// Unread count, newest rows (with their account email) and "no account".
pub type Inbox = (i64, Vec<(String, Row)>, bool);

/// The unread count and newest INBOX messages of the accounts `pick` names.
pub fn read_inbox(db: &Db, pick: &str) -> Result<Inbox, String> {
    let accounts = mail::list_accounts(db, USER).map_err(|e| e.to_string())?;
    let mut verified: Vec<_> = accounts.into_iter().filter(|a| a.verified).collect();
    if let Some(one) = verified.iter().position(|a| a.id == pick) {
        verified = vec![verified.swap_remove(one)];
    } else {
        verified.truncate(MAX_ACCOUNTS);
    }
    if verified.is_empty() {
        return Ok((0, Vec::new(), true));
    }
    let mut unread = 0;
    let mut out = Vec::new();
    for a in &verified {
        unread += cache::unread(db, USER, &a.id, "INBOX").unwrap_or(0);
        for v in cache::list_filtered(db, USER, &a.id, "INBOX", Filter::All, KEEP, 0).unwrap_or_default() {
            out.push((a.id.clone(), Row::from_json(&v)));
        }
    }
    out.sort_by(|a, b| b.1.date.cmp(&a.1.date));
    out.truncate(KEEP);
    Ok((unread, out, false))
}

impl Widgets {
    fn load(&mut self) {
        let mut picks: Vec<String> = self.surfs.iter().map(|s| pick_of(&s.item)).collect();
        picks.sort();
        picks.dedup();
        self.failed = false;
        self.data.clear();
        for pick in picks {
            match read_inbox(&self.db, &pick) {
                Ok((unread, list, none)) => self.data.push(Data { pick, unread, none, messages: list.into_iter().map(|(account, row)| Msg { account, row }).collect() }),
                Err(e) => {
                    eprintln!("{APP} widgets: {e}");
                    self.failed = true;
                }
            }
        }
    }

    fn data_of(&self, pick: &str) -> Option<&Data> {
        self.data.iter().find(|d| d.pick == pick)
    }

    fn layout_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.layout(i);
            cx.mark(self.surfs[i].id);
        }
    }

    fn layout(&mut self, i: usize) {
        let pick = pick_of(&self.surfs[i].item);
        let (none, n) = self.data_of(&pick).map(|d| (d.none, d.messages.len())).unwrap_or((true, 0));
        let failed = self.failed;
        let text = &self.text;
        let s = &mut self.surfs[i];
        s.hits.clear();
        s.lines.clear();
        s.empty = None;
        s.stat = None;
        s.list = None;
        s.compose = None;
        if s.w <= 0.0 {
            return;
        }
        let f = lw::FRAME as f32;
        let card = (f, f, s.w - 2.0 * f, s.h - 2.0 * f);
        let b = wui::body(card);
        if failed || none {
            let msg = i18n::t(if failed { "plugin.mail.widget.unavailable" } else { "plugin.mail.widget.noAccount" }).to_string();
            let action = (s.item.h > 1).then(|| i18n::t("plugin.mail.widget.openMail").to_string());
            let e = wui::empty_layout(text, b, action.as_deref());
            s.hits.push((card, Hit::Open));
            if let Some(btn) = e.button {
                s.hits.push((btn, Hit::Empty));
            }
            s.empty = Some((e, msg, action));
            return;
        }
        s.hits.push((card, Hit::Open));
        if s.item.h == 1 {
            // The count, and the pencil at the right.
            let c = (b.0 + b.2 - 32.0, b.1 + b.3 / 2.0 - 16.0, 32.0, 32.0);
            s.compose = Some(c);
            s.hits.push((c, Hit::Compose));
            s.stat = Some((b.0, b.1, b.2 - 40.0, b.3));
            return;
        }
        let c = (b.0 + b.2 - 28.0, b.1 + wui::HEAD_H / 2.0 - 14.0, 28.0, 28.0);
        s.compose = Some(c);
        s.hits.push((c, Hit::Compose));
        let top = b.1 + wui::HEAD_H + wui::GAP;
        let area = (b.0, top, b.2, b.1 + b.3 - top);
        let big = s.item.w >= 4 && s.item.h >= 4;
        let list = if s.item.w < 4 {
            let stat_h = wui::stat_size(card.3) + 20.0;
            s.stat = Some((area.0, area.1, area.2, stat_h));
            (area.0, area.1 + stat_h + wui::GAP, area.2, (area.3 - stat_h - wui::GAP).max(0.0))
        } else if big {
            area
        } else {
            let sw = (area.2 * 0.36).round();
            s.stat = Some((area.0, area.1, sw, area.3));
            (area.0 + sw + 12.0, area.1, area.2 - sw - 12.0, area.3)
        };
        s.list = Some(list);
        let row_h = if s.item.w < 4 { LINE_H } else { wui::ROW_H };
        let gap = if s.item.w < 4 { 2.0 } else { wui::ROW_GAP };
        let mut y = list.1;
        for k in 0..n {
            if y + row_h > list.1 + list.3 + 0.5 {
                break;
            }
            let r = (list.0, y, list.2, row_h);
            s.lines.push((k, r));
            s.hits.push((r, Hit::Item(k)));
            y += row_h + gap;
        }
        // Keep the pencil above the rows.
        s.hits.push((c, Hit::Compose));
    }

    fn hit_at(&self, i: usize, x: f32, y: f32) -> Option<Hit> {
        self.surfs[i].hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn set_hover(&mut self, cx: &mut Cx<Self>, i: usize, h: Option<Hit>) {
        let s = &mut self.surfs[i];
        if s.hover != h {
            s.hover = h;
            cx.mark(s.id);
        }
    }

    fn sync(&mut self, cx: &mut Cx<Self>) {
        let fresh = self.host.sync(cx, APP);
        if self.host.shown.is_empty() {
            cx.quit();
            return;
        }
        self.surfs.retain(|s| self.host.item(s.id).is_some());
        for (id, item) in &self.host.shown {
            match self.surfs.iter_mut().find(|s| s.id == *id) {
                Some(s) => s.item = item.clone(),
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, stat: None, list: None, lines: Vec::new(), compose: None, empty: None, hits: Vec::new(), hover: None }),
            }
        }
        self.load();
        for id in fresh {
            if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
                self.layout(i);
                cx.mark(id);
            }
        }
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        let th = theme::current();
        let (fg, muted, tint) = (th.color("palette.text"), th.color("palette.muted"), wui::tint());
        cv.fill(lite_ui::tiny_skia::Color::TRANSPARENT);
        let (w, h) = (self.surfs[i].w, self.surfs[i].h);
        let card = lw::paint_card(cv, w, h);
        let b = wui::body(card);
        let pick = pick_of(&self.surfs[i].item);
        let (unread, messages) = self.data_of(&pick).map(|d| (d.unread, d.messages.clone())).unwrap_or((0, Vec::new()));
        let s = &self.surfs[i];
        if let Some((e, msg, action)) = &s.empty {
            wui::empty(cv, &mut self.text, e, icons::mail, msg, action.as_deref(), s.hover == Some(Hit::Empty));
            return;
        }
        let label = String::from(i18n::t("plugin.mail.widget.inbox.name"));
        let big = s.item.w >= 4 && s.item.h >= 4;
        if s.item.h > 1 {
            let trailing = if big { unread.to_string() } else { String::new() };
            wui::head(cv, &mut self.text, (b.0, b.1, b.2 - 34.0, b.3), Some(icons::mail), &label, &trailing, s.hover == Some(Hit::Open));
        }
        if let Some(c) = s.compose {
            tool_button(cv, c.0 + c.2 / 2.0, c.1 + c.3 / 2.0, c.2, icons::pencil, fg, if s.hover == Some(Hit::Compose) { 1.0 } else { 0.0 });
        }
        if let Some(st) = s.stat {
            let size = if s.item.h == 1 { (st.3 * 0.5).clamp(22.0, 34.0) } else { wui::stat_size(card.3) };
            let top = if s.item.h == 1 { st.1 + (st.3 - size - 18.0) / 2.0 } else { st.1 };
            wui::stat(cv, &mut self.text, st.0, top, st.2, size, &unread.to_string(), i18n::t("plugin.mail.widget.unread"), Some(icons::mail));
            // Who wrote, each once: to the right of the count, or at the bottom.
            let mut faces: Vec<&str> = Vec::new();
            for m in messages.iter().filter(|m| !m.row.seen && !m.row.from.trim().is_empty()) {
                if faces.len() < 4 && !faces.contains(&m.row.from.as_str()) {
                    faces.push(&m.row.from);
                }
            }
            let used = self.text.width(&unread.to_string(), size, Weight::Medium);
            let wide = s.item.w >= 4;
            let room = if wide { st.2 } else { st.2 - used - 10.0 };
            faces.truncate((((room - CROWD) / CROWD_STEP).floor() + 1.0).max(0.0) as usize);
            let span = CROWD + CROWD_STEP * faces.len().saturating_sub(1) as f32;
            let x0 = if wide { st.0 } else { st.0 + st.2 - span };
            let cy = if wide { st.1 + st.3 - CROWD / 2.0 } else { top + size * 0.5 };
            for (k, from) in faces.iter().enumerate() {
                let cx = x0 + CROWD / 2.0 + CROWD_STEP * k as f32;
                lite_ui::canvas::fill_circle(cv, cx, cy, CROWD / 2.0 + 2.0, th.color("palette.panel"));
                avatar(cv, &mut self.text, cx, cy, CROWD, from, &wui::initials(from), None);
            }
        }
        if s.list.is_some() && messages.is_empty() {
            if let Some(l) = s.list {
                self.text.draw_fit(cv, i18n::t("plugin.mail.widget.empty"), l.0, (l.1 + 16.0).round(), 12.5, Weight::Regular, muted, l.2);
            }
            return;
        }
        let small = s.item.w < 4;
        let now = Utc::now();
        for &(k, r) in &s.lines {
            let Some(m) = messages.get(k) else { continue };
            let row = &m.row;
            let hover = s.hover == Some(Hit::Item(k));
            let unread_row = !row.seen;
            let from = if row.from.trim().is_empty() { i18n::t("plugin.mail.list.unknownSender") } else { row.from.as_str() };
            let subject = if row.subject.trim().is_empty() { i18n::t("plugin.mail.list.noSubject") } else { row.subject.as_str() };
            let weight = if unread_row { Weight::Medium } else { Weight::Regular };
            if hover {
                lite_ui::widgets::highlight(cv, (r.0 - 4.0, r.1 - 1.0, r.2 + 8.0, r.3 + 2.0), 8.0, 0.06, 1.0);
            }
            if small {
                let y = (r.1 + r.3 / 2.0 + 12.5 * 0.36).round();
                let mut x = r.0;
                if unread_row {
                    lite_ui::canvas::fill_circle(cv, x + 3.0, r.1 + r.3 / 2.0, 3.0, tint);
                    x += 10.0;
                }
                let fw = (r.2 * 0.42).min(self.text.width(from, 12.5, weight));
                let end = self.text.draw_fit(cv, from, x, y, 12.5, weight, fg, fw);
                self.text.draw_fit(cv, subject, end + 8.0, y, 12.5, Weight::Regular, muted, (r.0 + r.2 - end - 8.0).max(0.0));
            } else {
                let when = model::format_when(&row.date, now);
                let top = r.1 + r.3 / 2.0 - 16.0;
                let right = self.text.draw_right(cv, &when, r.0 + r.2, (top + 13.0).round(), 11.5, Weight::Regular, if unread_row { tint } else { muted });
                avatar(cv, &mut self.text, r.0 + FACE / 2.0, r.1 + r.3 / 2.0, FACE, from, &wui::initials(from), None);
                let x = r.0 + FACE + 10.0;
                self.text.draw_fit(cv, from, x, (top + 13.0).round(), 13.5, weight, fg, (right - 8.0 - x).max(0.0));
                let mut end = r.0 + r.2;
                if unread_row {
                    lite_ui::canvas::fill_circle(cv, end - 4.0, top + 26.0, 4.0, tint);
                    end -= 16.0;
                }
                self.text.draw_fit(cv, subject, x, (top + 30.0).round(), 12.0, Weight::Regular, if unread_row { fg } else { muted }, (end - x).max(0.0));
            }
        }
    }
}

impl App for Widgets {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
            self.paint_surf(i, cv);
        }
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        let s = &mut self.surfs[i];
        if (s.w, s.h) == (w as f32, h as f32) {
            return;
        }
        s.w = w as f32;
        s.h = h as f32;
        self.layout(i);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.hit_at(i, x, y);
                self.set_hover(cx, i, h);
            }
            Pointer::Leave => self.set_hover(cx, i, None),
            Pointer::Release { button: BTN_LEFT, x, y } => match self.hit_at(i, x, y) {
                Some(Hit::Open) | Some(Hit::Empty) => lw::open_app(APP, None),
                Some(Hit::Compose) => lw::open_app(APP, Some("compose")),
                Some(Hit::Item(k)) => {
                    let pick = pick_of(&self.surfs[i].item);
                    if let Some(m) = self.data_of(&pick).and_then(|d| d.messages.get(k)) {
                        let folder = if m.row.folder.is_empty() { "INBOX" } else { m.row.folder.as_str() };
                        lw::open_app(APP, Some(&format!("open {} {} {}", m.account, folder, m.row.id)));
                    }
                }
                None => {}
            },
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "reload" => self.sync(cx),
            "refresh" => {
                self.load();
                self.layout_all(cx);
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        if now >= self.next_reload {
            self.next_reload = now + RELOAD;
            self.load();
            self.layout_all(cx);
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        Some(self.next_reload.saturating_duration_since(Instant::now()) + Duration::from_millis(5))
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.layout_all(cx);
    }
}

/// Runs the widget process until no `inbox` widget is placed.
pub fn run(db: Db) {
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    wui::character(wui::Hue::Sky);
    app::run(&lw::bus_name(APP), |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), db, text: Text::new(), data: Vec::new(), failed: false, surfs: Vec::new(), next_reload: Instant::now() + RELOAD };
        w.sync(cx);
        w
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_account_reads_as_none() {
        let db = Db::open(":memory:").unwrap();
        db.migrate(lite_mail_core::MIGRATIONS).unwrap();
        let (unread, list, none) = read_inbox(&db, "").unwrap();
        assert_eq!((unread, list.len(), none), (0, 0, true));
    }
}
