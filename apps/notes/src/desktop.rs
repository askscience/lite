//! Notes' desktop widgets: `lite-notes --widgets`, LiteAura's `widget.js`.
//!
//! ```text
//! note    2x2  one note: its title in the head, the note rendered below
//!         4x2  the same, wider
//!         4x4  the note on top, the latest other notes under it
//! recent  2x2  the latest notes, title and first line
//!         4x2  the same in two columns
//!         4x4  a longer list with the date at the end of each title
//! ```
//!
//! `note` shows the note chosen in the item's settings (`config.note`) or, by
//! default, the one changed last. Its checklist boxes tick the item in place
//! (`store::update`, then `refresh` to the Notes window); a click anywhere else
//! on the note opens it in Notes, where it is written (widgets take no
//! keyboard). Right click, or the head's list button, picks the note shown.
//!
//! One process draws every placed widget of the app, one surface each. It reads
//! the layout again on `reload` (sent by the widget manager) and ends when no
//! widget of it is left; it reads the notes again on `refresh` (sent by the
//! Notes window after its saves) and every minute, for the dates.

use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_core::widgets::{bus_name, open_app, paint_card, Host, Item, Layout};
use lite_notes_core::store::{self, ListQuery, Note, Patch};
use lite_notes_core::text as ntext;
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT, BTN_RIGHT};
use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::color::fade;
use lite_ui::tiny_skia::Color;
use lite_ui::{i18n, icons as uicons, inside, widgets, Canvas, Text, Weight, R};

use crate::{edit, fmt_date, icons, md, note_color, open_link, APP, USER};

const REFRESH: Duration = Duration::from_secs(60);
const LIST_LIMIT: i64 = 24;

/// Card padding (LiteAura's `.ui-widget`: 14px 16px, 8px between parts).
const PAD_X: f32 = 16.0;
const PAD_Y: f32 = 14.0;
const GAP: f32 = 8.0;
const HEAD_H: f32 = 18.0;
const BTN: f32 = 26.0;
/// List rows: with a first line, and without.
const ROW_H: f32 = 42.0;
const ROW_H1: f32 = 26.0;
const ROW_GAP: f32 = 2.0;
const CHOICE_H: f32 = 30.0;

pub fn run(db: Db) {
    app::run(&bus_name(APP), |cx: &mut Cx<Widgets>| {
        let mut me = Widgets { host: Host::default(), db, text: Text::new(), list: Vec::new(), cards: Vec::new(), loaded_at: Instant::now() };
        me.reload_notes();
        me.sync(cx);
        me
    });
}

/// A note of the list, with what the rows show.
struct Entry {
    note: Note,
    title: String,
    sub: String,
    date: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    /// Open the shown note in Notes.
    Open,
    /// Open or close the note chooser.
    Choose,
    New,
    /// The empty state's button: open Notes.
    OpenApp,
    /// A row: the index in the list.
    Row(u16),
    /// A choice: 0 is "most recent", `i + 1` the list's note `i`.
    Choice(u16),
    /// The rendered note, at a point.
    Doc,
}

/// One placed widget.
struct Card {
    sid: Id,
    item: Item,
    w: f32,
    h: f32,
    /// The note shown (`note`), with its head label and rendered body.
    note: Option<Note>,
    label: String,
    doc: Option<md::Doc>,
    lines: Vec<md::Line>,
    lines_w: f32,
    /// Where the note's lines start, for clicks.
    doc_at: (f32, f32),
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
    choosing: bool,
    choose_off: f32,
    choose_max: f32,
}

pub struct Widgets {
    host: Host,
    db: Db,
    text: Text,
    /// The latest notes, pinned first (the Notes view).
    list: Vec<Entry>,
    cards: Vec<Card>,
    loaded_at: Instant,
}

/// The content rectangle of a card painted on a `w`×`h` surface.
fn content(w: f32, h: f32) -> R {
    let f = lite_core::widgets::FRAME as f32;
    (f + PAD_X, f + PAD_Y, w - 2.0 * f - 2.0 * PAD_X, h - 2.0 * f - 2.0 * PAD_Y)
}

fn untitled() -> &'static str {
    i18n::t("plugin.notes.untitled")
}

fn title_of(n: &Note) -> String {
    let t = n.display_title();
    if t.trim().is_empty() {
        untitled().to_string()
    } else {
        t
    }
}

impl Widgets {
    /// Reads the layout again: new, moved and removed widgets.
    fn sync(&mut self, cx: &mut Cx<Self>) {
        let fresh = self.host.sync(cx, APP);
        if self.host.shown.is_empty() {
            return cx.quit();
        }
        let mut cards = Vec::with_capacity(self.host.shown.len());
        for (sid, item) in &self.host.shown {
            let old = self.cards.iter().position(|c| c.sid == *sid).map(|i| self.cards.swap_remove(i));
            let mut card = old.unwrap_or(Card {
                sid: *sid,
                item: item.clone(),
                w: 0.0,
                h: 0.0,
                note: None,
                label: String::new(),
                doc: None,
                lines: Vec::new(),
                lines_w: -1.0,
                doc_at: (0.0, 0.0),
                hits: Vec::new(),
                hover: None,
                choosing: false,
                choose_off: 0.0,
                choose_max: 0.0,
            });
            if card.item.config != item.config {
                card.choosing = false;
            }
            card.item = item.clone();
            cards.push(card);
        }
        self.cards = cards;
        for i in 0..self.cards.len() {
            self.pick_note(i);
        }
        for id in fresh {
            cx.mark(id);
        }
    }

    /// Reads the notes again (`GET /api/notes?view=notes` of the web widget).
    fn reload_notes(&mut self) {
        let q = ListQuery { view: Some("notes".into()), limit: Some(LIST_LIMIT), ..ListQuery::default() };
        self.list = store::list(&self.db, USER, &q)
            .unwrap_or_default()
            .into_iter()
            .map(|h| {
                let n = h.note;
                let title = title_of(&n);
                let mut sub = ntext::excerpt(&n.title, &n.body, 120);
                if sub.trim() == title {
                    sub.clear();
                }
                let date = fmt_date(&n.updated_at);
                Entry { note: n, title, sub, date }
            })
            .collect();
        self.loaded_at = Instant::now();
    }

    fn refresh(&mut self, cx: &mut Cx<Self>) {
        self.reload_notes();
        for i in 0..self.cards.len() {
            self.pick_note(i);
            cx.mark(self.cards[i].sid);
        }
    }

    /// The note a `note` widget shows: its chosen one, else the one changed last.
    fn pick_note(&mut self, i: usize) {
        let card = &self.cards[i];
        if card.item.widget != "note" {
            return;
        }
        let want = card.item.config.get("note").and_then(|v| v.as_str()).unwrap_or("");
        let chosen = (!want.is_empty()).then(|| store::get(&self.db, USER, want).ok().flatten()).flatten().filter(|n| n.trashed_at.is_none());
        let note = chosen.or_else(|| self.list.iter().max_by(|a, b| a.note.updated_at.cmp(&b.note.updated_at)).map(|e| e.note.clone()));
        let card = &mut self.cards[i];
        let changed = card.note.as_ref().map(|n| (&n.id, &n.title, &n.body)) != note.as_ref().map(|n| (&n.id, &n.title, &n.body));
        card.label = note.as_ref().map(|n| title_of(n).to_uppercase()).unwrap_or_default();
        if changed {
            card.doc = note.as_ref().map(|n| md::parse(&body_without_title(n)));
            card.lines_w = -1.0;
        }
        card.note = note;
    }

    fn card(&self, sid: Id) -> Option<usize> {
        self.cards.iter().position(|c| c.sid == sid)
    }

    // ---------- Actions ----------

    fn press(&mut self, cx: &mut Cx<Self>, i: usize, hit: Hit, x: f32, y: f32) {
        let card = &self.cards[i];
        match hit {
            Hit::Open => {
                if let Some(n) = &card.note {
                    open_app(APP, Some(&format!("open {}", n.id)));
                }
            }
            Hit::OpenApp => open_app(APP, None),
            Hit::New => open_app(APP, Some("new")),
            Hit::Row(r) => {
                if let Some(e) = self.list.get(r as usize) {
                    open_app(APP, Some(&format!("open {}", e.note.id)));
                }
            }
            Hit::Choose => {
                let card = &mut self.cards[i];
                card.choosing = !card.choosing;
                card.choose_off = 0.0;
                cx.mark(card.sid);
            }
            Hit::Choice(k) => {
                let id = if k == 0 { None } else { self.list.get(k as usize - 1).map(|e| e.note.id.clone()) };
                self.choose(cx, i, id);
            }
            Hit::Doc => self.doc_click(cx, i, x, y),
        }
    }

    /// Saves the chosen note in the item's settings.
    fn choose(&mut self, cx: &mut Cx<Self>, i: usize, note: Option<String>) {
        let config = match &note {
            Some(id) => serde_json::json!({ "note": id }),
            None => serde_json::json!({}),
        };
        let mut layout = Layout::load();
        if let Some(it) = layout.items.iter_mut().find(|it| it.id == self.cards[i].item.id) {
            it.config = config.clone();
            let _ = layout.save();
        }
        // The host keeps the item too, so the next sync sees no change.
        if let Some((_, it)) = self.host.shown.iter_mut().find(|(s, _)| *s == self.cards[i].sid) {
            it.config = config.clone();
        }
        let card = &mut self.cards[i];
        card.item.config = config;
        card.choosing = false;
        self.pick_note(i);
        cx.mark(self.cards[i].sid);
    }

    /// A click on the rendered note: a box ticks, a link opens, the rest opens the
    /// note in Notes.
    fn doc_click(&mut self, cx: &mut Cx<Self>, i: usize, x: f32, y: f32) {
        let card = &self.cards[i];
        let Some(note) = card.note.clone() else { return };
        let (ox, oy) = card.doc_at;
        match md::hit(&card.lines, x - ox, y - oy) {
            Some(md::Hit::Task(line)) => {
                let Some((a, b, s)) = edit::toggle_task_line(&note.body, line as usize, None) else { return };
                let body = format!("{}{}{}", &note.body[..a], s, &note.body[b..]);
                if store::update(&self.db, USER, &note.id, Patch { body: Some(body), ..Patch::default() }).is_ok() {
                    // An open Notes window shows the tick too.
                    lite_core::bus::send(APP, "refresh");
                }
                self.refresh(cx);
            }
            Some(md::Hit::Link(l)) => {
                if let Some(url) = card.doc.as_ref().and_then(|d| d.links.get(l as usize)) {
                    open_link(url);
                }
            }
            _ => open_app(APP, Some(&format!("open {}", note.id))),
        }
    }

    // ---------- Painting ----------

    fn paint_card(&mut self, i: usize, cv: &mut Canvas) {
        let (w, h) = (cv.width() as f32, cv.height() as f32);
        cv.fill(Color::TRANSPARENT);
        paint_card(cv, w, h);
        let r = content(w, h);
        let mut hits = std::mem::take(&mut self.cards[i].hits);
        hits.clear();
        let hover = self.cards[i].hover;
        let mut p = Painter { cv, text: &mut self.text, hits: &mut hits, hover };
        let card = &mut self.cards[i];
        if card.item.widget == "note" {
            paint_note(&mut p, card, &self.list, r);
        } else {
            paint_recent(&mut p, &self.list, card.item.w, card.item.h, r);
        }
        self.cards[i].hits = hits;
    }
}

/// The body without a first heading that repeats the title (the head shows it).
/// The line is blanked, not removed, so checklist lines keep their numbers.
fn body_without_title(n: &Note) -> String {
    let title = title_of(n);
    let mut lines: Vec<&str> = n.body.split('\n').collect();
    if let Some(first) = lines.iter().position(|l| !l.trim().is_empty()) {
        let l = lines[first].trim_start();
        let text = l.trim_start_matches('#');
        if l.starts_with('#') && l.len() - text.len() <= 6 && text.starts_with(' ') && text.trim() == title {
            lines[first] = "";
        }
    }
    lines.join("\n")
}

struct Painter<'a, 'b> {
    cv: &'a mut Canvas<'b>,
    text: &'a mut Text,
    hits: &'a mut Vec<(R, Hit)>,
    hover: Option<Hit>,
}

fn c(key: &str) -> Color {
    lite_ui::theme::current().color(key)
}

impl Painter<'_, '_> {
    fn hl(&mut self, r: R, hit: Hit, radius: f32) {
        self.hits.push((r, hit));
        if self.hover == Some(hit) {
            widgets::highlight(self.cv, r, radius, 0.06, 1.0);
        }
    }

    /// The head: icon, label, and buttons at the right (drawn by `buttons`).
    fn head(&mut self, r: R, icon: fn(&mut Canvas, f32, f32, f32, Color), icon_color: Color, label: &str, buttons: &[Hit]) {
        let cy = r.1 + HEAD_H / 2.0;
        let dim = c("widget.title");
        icon(self.cv, r.0 + 7.0, cy, 15.0, icon_color);
        let mut right = r.0 + r.2;
        for &b in buttons.iter().rev() {
            let br = (right - BTN + 6.0, cy - BTN / 2.0, BTN, BTN);
            right -= BTN;
            self.hl(br, b, BTN / 2.0);
            let (x, y) = (br.0 + BTN / 2.0, cy);
            match b {
                Hit::Open => icons::expand(self.cv, x, y, 16.0, dim),
                Hit::Choose => icons::menu(self.cv, x, y, 16.0, dim),
                Hit::New => uicons::plus(self.cv, x, y, 16.0, dim),
                _ => {}
            }
        }
        let room = right - (r.0 + 21.0) - 4.0;
        let s = self.text.fit(label, 11.5, Weight::Medium, room.max(10.0));
        self.text.draw(self.cv, &s, r.0 + 21.0, cy + 4.0, 11.5, Weight::Medium, dim);
    }

    /// The empty state: an icon, a line and the "Open Notes" button.
    fn empty(&mut self, r: R, msg: &str, icon: fn(&mut Canvas, f32, f32, f32, Color)) {
        let dim = c("palette.muted");
        let cx = r.0 + r.2 / 2.0;
        let mut y = r.1 + (r.3 - 84.0).max(0.0) / 2.0;
        icon(self.cv, cx, y + 12.0, 24.0, dim);
        y += 30.0;
        let s = self.text.fit(msg, 13.0, Weight::Regular, r.2);
        let tw = self.text.width(&s, 13.0, Weight::Regular);
        self.text.draw(self.cv, &s, (cx - tw / 2.0).round(), y + 13.0, 13.0, Weight::Regular, dim);
        y += 24.0;
        let label = self.text.fit(i18n::t("plugin.notes.widget.openNotes"), 13.0, Weight::Medium, r.2 - 28.0);
        let bw = self.text.width(&label, 13.0, Weight::Medium) + 28.0;
        let br = ((cx - bw / 2.0).round(), y, bw.round(), 30.0);
        if br.1 + br.3 <= r.1 + r.3 {
            self.hits.push((br, Hit::OpenApp));
            let bg = if self.hover == Some(Hit::OpenApp) { fade(c("palette.text"), 0.85) } else { c("palette.text") };
            fill_rrect(self.cv, br.0, br.1, br.2, br.3, 15.0, bg);
            self.text.draw(self.cv, &label, br.0 + 14.0, br.1 + 20.0, 13.0, Weight::Medium, c("palette.background"));
        }
    }

    /// Note rows in `r`, in one or two columns (filled row by row, as a grid);
    /// only whole rows show.
    fn rows(&mut self, list: &[Entry], skip: Option<&str>, r: R, columns: bool, date: bool) {
        let cols = if columns && r.2 > 400.0 - 2.0 * PAD_X { 2 } else { 1 };
        let gap = 12.0;
        let cw = ((r.2 - gap * (cols - 1) as f32) / cols as f32).floor();
        let shown: Vec<usize> = (0..list.len()).filter(|&i| skip != Some(list[i].note.id.as_str())).collect();
        let mut y = r.1;
        for line in shown.chunks(cols) {
            let rh = line.iter().map(|&i| if list[i].sub.is_empty() { ROW_H1 } else { ROW_H }).fold(0.0, f32::max);
            if y + rh > r.1 + r.3 {
                break;
            }
            for (col, &i) in line.iter().enumerate() {
                self.row(&list[i], i, (r.0 + col as f32 * (cw + gap), y, cw, rh), date);
            }
            y += rh + ROW_GAP;
        }
    }

    /// One row: the color bar, the pin, the title (and date), the first line.
    fn row(&mut self, e: &Entry, i: usize, (x, y, cw, rh): R, date: bool) {
        let (fg, dim) = (c("palette.text"), c("palette.muted"));
        self.hl((x - 6.0, y, cw + 6.0, rh), Hit::Row(i as u16), 8.0);
        let bar = note_color(&e.note.color).unwrap_or_else(|| fade(fg, 0.18));
        fill_rrect(self.cv, x - 6.0, y + 7.0, 3.0, rh - 14.0, 1.5, bar);
        let mut tx = x + 3.0;
        let ty = y + 4.0 + 13.5;
        if e.note.pinned {
            icons::pin(self.cv, tx + 5.0, ty - 4.5, 11.0, dim);
            tx += 15.0;
        }
        let mut room = x + cw - tx;
        if date && !e.date.is_empty() {
            let dw = self.text.width(&e.date, 11.5, Weight::Regular);
            self.text.draw(self.cv, &e.date, x + cw - dw, ty, 11.5, Weight::Regular, dim);
            room -= dw + 6.0;
        }
        let t = self.text.fit(&e.title, 13.5, Weight::Medium, room.max(10.0));
        self.text.draw(self.cv, &t, tx, ty, 13.5, Weight::Medium, fg);
        if !e.sub.is_empty() {
            let s = self.text.fit(&e.sub, 12.0, Weight::Regular, cw - 3.0);
            self.text.draw(self.cv, &s, x + 3.0, ty + 17.0, 12.0, Weight::Regular, dim);
        }
    }
}

fn paint_recent(p: &mut Painter, list: &[Entry], w: i32, h: i32, r: R) {
    let fg = c("widget.title");
    p.head(r, icons::doc, fg, &i18n::t("plugin.notes.widget.notes").to_uppercase(), &[Hit::New]);
    let body = (r.0, r.1 + HEAD_H + GAP, r.2, r.3 - HEAD_H - GAP);
    if list.is_empty() {
        return p.empty(body, i18n::t("plugin.notes.widget.empty"), icons::doc);
    }
    p.rows(list, None, body, w >= 4 && h < 4, h >= 4);
}

fn paint_note(p: &mut Painter, card: &mut Card, list: &[Entry], r: R) {
    let Some(note) = card.note.as_ref() else {
        let label = i18n::t("plugin.notes.widget.note.name").to_uppercase();
        p.head(r, icons::pencil, c("widget.title"), &label, &[]);
        let body = (r.0, r.1 + HEAD_H + GAP, r.2, r.3 - HEAD_H - GAP);
        return p.empty(body, i18n::t("plugin.notes.widget.empty"), icons::pencil);
    };
    let color = note_color(&note.color);
    let icon: fn(&mut Canvas, f32, f32, f32, Color) = if note.pinned { icons::pin } else { icons::pencil };
    p.head(r, icon, color.unwrap_or(c("widget.title")), &card.label, &[Hit::Choose, Hit::Open]);
    let top = r.1 + HEAD_H + GAP;
    let mut main = (r.0, top, r.2, r.1 + r.3 - top);
    // At 4x4 the note takes three fifths, the other notes the rest.
    let tall = card.item.h >= 4 && !card.choosing && list.iter().any(|e| e.note.id != note.id);
    let mut lower = None;
    if tall {
        let h = ((main.3 - GAP) * 0.6).round();
        lower = Some((r.0, top + h + GAP, r.2, main.3 - h - GAP));
        main.3 = h;
    }
    if card.choosing {
        return paint_chooser(p, card, list, main);
    }
    if let Some(col) = color {
        fill_rrect(p.cv, main.0, main.1 + 2.0, 3.0, main.3 - 4.0, 1.5, col);
        main.0 += 10.0;
        main.2 -= 10.0;
    }
    p.hits.push((main, Hit::Doc));
    if card.lines_w != main.2 {
        card.lines_w = main.2;
        card.lines = match &card.doc {
            Some(doc) => {
                let text = &*p.text;
                let mut m = |s: &str, size: f32, w: Weight| text.width(s, size, w);
                md::layout(doc, main.2, &mut m).0
            }
            None => Vec::new(),
        };
    }
    card.doc_at = (main.0, main.1);
    if card.lines.is_empty() {
        p.text.draw(p.cv, i18n::t("plugin.notes.widget.placeholder"), main.0, main.1 + 15.0, md::SIZE, Weight::Regular, c("palette.muted"));
    } else {
        // Whole lines only: a long note stops at the last line that fits.
        let n = card.lines.iter().take_while(|l| l.y + l.h <= main.3).count().max(1);
        md::paint(p.cv, p.text, &card.lines[..n], (main.0, main.1), main, main.2, &md::Colors::current());
    }
    if let Some(lr) = lower {
        let dim = c("palette.muted");
        fill_rect(p.cv, lr.0, lr.1, lr.2, 1.0, fade(c("palette.text"), 0.12));
        let label = i18n::t("plugin.notes.widget.recent.name").to_uppercase();
        p.text.draw(p.cv, &label, lr.0, lr.1 + 8.0 + 10.0, 11.0, Weight::Medium, dim);
        let rows = (lr.0 + 6.0, lr.1 + 26.0, lr.2 - 6.0, lr.3 - 26.0);
        p.rows(list, Some(&note.id), rows, false, true);
    }
}

/// The note chooser: "most recent", then the latest notes; the shown one ticked.
fn paint_chooser(p: &mut Painter, card: &mut Card, list: &[Entry], r: R) {
    let current = card.item.config.get("note").and_then(|v| v.as_str()).unwrap_or("");
    let (fg, accent) = (c("palette.text"), c("palette.accent"));
    card.choose_max = ((list.len() + 1) as f32 * CHOICE_H - r.3).max(0.0);
    card.choose_off = card.choose_off.clamp(0.0, card.choose_max);
    let mut y = r.1 - card.choose_off;
    let first = (i18n::t("plugin.notes.widget.mostRecent"), current.is_empty());
    let draw = |p: &mut Painter, k: usize, label: &str, on: bool, y: f32| {
        let rr = (r.0 - 6.0, y, r.2 + 6.0, CHOICE_H - 2.0);
        if rr.1 < r.1 - 0.5 || rr.1 + rr.3 > r.1 + r.3 + 0.5 {
            return;
        }
        p.hl(rr, Hit::Choice(k as u16), 8.0);
        if on {
            uicons::check(p.cv, rr.0 + rr.2 - 12.0, y + rr.3 / 2.0, 14.0, accent);
        }
        let s = p.text.fit(label, 13.0, if on { Weight::Medium } else { Weight::Regular }, r.2 - 24.0);
        p.text.draw(p.cv, &s, r.0, y + rr.3 / 2.0 + 4.5, 13.0, if on { Weight::Medium } else { Weight::Regular }, fg);
    };
    draw(p, 0, first.0, first.1, y);
    y += CHOICE_H;
    for (i, e) in list.iter().enumerate() {
        draw(p, i + 1, &e.title, current == e.note.id, y);
        y += CHOICE_H;
    }
}

impl App for Widgets {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if let Some(i) = self.card(id) {
            self.paint_card(i, cv);
        }
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        if let Some(i) = self.card(id) {
            let card = &mut self.cards[i];
            card.w = w as f32;
            card.h = h as f32;
            card.lines_w = -1.0;
        }
    }

    fn closed(&mut self, cx: &mut Cx<Self>, _id: Id) {
        // The output went away: place the surfaces again when it is back.
        self.host.shown.clear();
        self.cards.clear();
        self.sync(cx);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        let Some(i) = self.card(id) else { return };
        let at = |card: &Card, x: f32, y: f32| card.hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h);
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let card = &mut self.cards[i];
                // The rendered note is no button: it shows no hover.
                let h = at(card, x, y).filter(|h| *h != Hit::Doc);
                if h != card.hover {
                    card.hover = h;
                    cx.mark(id);
                }
            }
            Pointer::Leave => {
                let card = &mut self.cards[i];
                if card.hover.take().is_some() {
                    cx.mark(id);
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                if let Some(h) = at(&self.cards[i], x, y) {
                    self.press(cx, i, h, x, y);
                }
            }
            Pointer::Press { button: BTN_RIGHT, .. } if self.cards[i].item.widget == "note" => self.press(cx, i, Hit::Choose, 0.0, 0.0),
            Pointer::Scroll { dy } => {
                let card = &mut self.cards[i];
                if card.choosing {
                    let off = (card.choose_off + dy).clamp(0.0, card.choose_max);
                    if off != card.choose_off {
                        card.choose_off = off;
                        cx.mark(id);
                    }
                }
            }
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg.trim() {
            "reload" => self.sync(cx),
            "refresh" => self.refresh(cx),
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        if self.loaded_at.elapsed() >= REFRESH {
            self.refresh(cx);
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        Some(REFRESH.saturating_sub(self.loaded_at.elapsed()))
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        for card in &mut self.cards {
            card.lines_w = -1.0;
            cx.mark(card.sid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(title: &str, body: &str) -> Note {
        Note {
            id: "n".into(),
            title: title.into(),
            body: body.into(),
            tags: Vec::new(),
            extra_tags: Vec::new(),
            color: String::new(),
            pinned: false,
            archived: false,
            trashed_at: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn a_heading_that_repeats_the_title_is_blanked() {
        assert_eq!(body_without_title(&note("", "\n# Shopping\n- [ ] milk")), "\n\n- [ ] milk");
        assert_eq!(body_without_title(&note("Plan", "## Plan\nship")), "\nship");
        assert_eq!(body_without_title(&note("Plan", "## Other\nship")), "## Other\nship");
        assert_eq!(body_without_title(&note("Plan", "#Plan")), "#Plan");
    }
}
