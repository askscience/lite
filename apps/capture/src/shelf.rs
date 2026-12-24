//! The Library view: the newest recording as its head, the video projects, then the
//! recordings, as pictures.

use lite_capture_core::editor::project;
use lite_capture_core::library;
use lite_ui::app::Cx;
use lite_ui::dialog::Confirm;
use lite_ui::head::{self, Content, HeadAction, Kind};
use lite_ui::media::{self, Card, Shape, CARD_MIN_NARROW, GAP, LIFT, SHELF_HEAD_H};
use lite_ui::menu::{ContextMenu, Entry, Item};
use lite_ui::{chrome, i18n, inside, parts, top, Canvas, Weight, R};
use serde_json::Value;

use crate::{clock, home, load_thumb, size_label, title_of, when, Ask, Capturer, Hit, MenuFor, View, MENU_DELETE, MENU_EDIT, MENU_FOLDER, MENU_PLAY};

const NOTE_H: f32 = 28.0;
/// The least width of a card in a wide window.
const CARD_MIN: f32 = 240.0;
/// Space over the title of a part.
const APART: f32 = 24.0;

/// A project of the list.
pub struct Film {
    pub id: String,
    pub title: String,
    updated: u64,
    duration: f64,
    size: (u64, u64),
    clips: u64,
}

pub fn films() -> Vec<Film> {
    let n = |v: &Value, k: &str| v[k].as_u64().unwrap_or(0);
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
    project::list(&home()).iter().map(|v| Film { id: s(v, "id"), title: s(v, "title"), updated: n(v, "updated"), duration: v["duration"].as_f64().unwrap_or(0.0), size: (n(v, "width"), n(v, "height")), clips: n(v, "clips") }).collect()
}

/// A row of the view.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Row {
    Projects,
    NoProjects,
    Film(usize),
    Recordings,
    NoRecordings,
    Rec(usize),
}

impl Row {
    fn hit(self) -> Option<Hit> {
        match self {
            Row::Film(i) => Some(Hit::Film(i as u16)),
            Row::Rec(i) => Some(Hit::Row(i as u16)),
            _ => None,
        }
    }
}

/// The parts of a page `w` wide from `y` down, in the page's own coordinates, and where
/// they end.
pub fn rows(films: usize, recs: usize, w: f32, mut y: f32) -> (Vec<(R, Row)>, f32) {
    let pad = parts::page_pad(w);
    let cw = w - 2.0 * pad;
    let (cols, card) = media::grid(cw, if w <= chrome::NARROW { CARD_MIN_NARROW } else { CARD_MIN }, GAP);
    let tall = media::card_height_for(card, Shape::Wide);
    let mut v = Vec::new();
    let mut part = |title: Row, note: Row, n: usize, row: fn(usize) -> Row| {
        y += APART;
        v.push(((pad, y, cw, SHELF_HEAD_H), title));
        y += SHELF_HEAD_H;
        if n == 0 {
            v.push(((pad, y, cw, NOTE_H), note));
            y += NOTE_H;
        }
        v.extend((0..n).map(|i| ((media::grid_x(pad, cw, cols, GAP, i % cols), y + (i / cols) as f32 * (tall + GAP), card, tall), row(i))));
        y += n.div_ceil(cols) as f32 * (tall + GAP);
    };
    part(Row::Projects, Row::NoProjects, films, Row::Film);
    part(Row::Recordings, Row::NoRecordings, recs, Row::Rec);
    (v, y + APART)
}

impl Capturer {
    pub(crate) fn lay_out_shelf(&mut self) {
        let mut from = top::H;
        let mut h = std::mem::take(&mut self.head);
        h.h = 0.0;
        if let Some(rec) = self.recs.first() {
            let t = i18n::t;
            let actions = vec![
                HeadAction::Key("ui/play", t("plugin.capture.library.play").into()),
                HeadAction::Round("ui/scissors", t("plugin.capture.library.edit").into(), false),
                HeadAction::Round("ui/trash", t("plugin.capture.library.delete").into(), false),
            ];
            let (title, sub) = (title_of(rec), format!("{} \u{00b7} {}", when(rec.modified), about(rec)));
            h.layout(&self.text, self.w, &Content { kind: Kind::Right, eyebrow: t("plugin.capture.library.recordings"), title: &title, sub: &sub, actions, ..Content::default() });
            from = h.h;
        }
        self.head = h;
        let (rows, end) = rows(self.films.len(), self.recs.len(), self.w, from);
        self.rows = rows;
        self.scroll.layout(end, self.list.3);
    }

    fn scrolled(&self, r: R) -> R {
        (r.0, r.1 - self.scroll.offset(), r.2, r.3)
    }

    /// The buttons of the head.
    fn on_head(&self) -> impl Iterator<Item = (R, Hit)> + '_ {
        let n = if self.recs.is_empty() { 0 } else { self.head.actions.len() };
        self.head.actions.iter().take(n).enumerate().map(|(i, r)| (self.scrolled(*r), Hit::Head(i as u8)))
    }

    pub(crate) fn shelf_at(&self, x: f32, y: f32) -> Option<Hit> {
        if self.view != View::Library || !inside(self.list, x, y) || (y < top::H && top::scrolled(self.scroll.offset())) {
            return None;
        }
        let head = self.on_head().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| h);
        head.or_else(|| self.rows.iter().find(|(r, k)| k.hit().is_some() && inside(self.scrolled(*r), x, y)).and_then(|(_, k)| k.hit()))
    }

    pub(crate) fn shelf_rect_of(&self, h: Hit) -> Option<R> {
        if let Hit::Head(_) = h {
            return self.on_head().find(|(_, k)| *k == h).map(|(r, _)| r);
        }
        let r = self.rows.iter().find(|(_, k)| k.hit() == Some(h)).map(|(r, _)| self.scrolled(*r))?;
        Some((r.0, r.1 - LIFT, r.2, r.3 + LIFT))
    }

    pub(crate) fn shelf_menu(&mut self, cx: &mut Cx<Self>, h: Hit, x: f32, y: f32) {
        let t = i18n::t;
        let delete = Entry::Item(Item { danger: true, ..Item::new(MENU_DELETE, t("plugin.capture.library.delete"), "ui/trash") });
        let edit = Entry::Item(Item::new(MENU_EDIT, t("plugin.capture.library.edit"), "ui/scissors"));
        let (entries, of) = match h {
            Hit::Row(i) => (
                vec![
                    Entry::Item(Item::new(MENU_PLAY, t("plugin.capture.library.play"), "ui/play")),
                    edit,
                    Entry::Item(Item::new(MENU_FOLDER, t("plugin.capture.library.recordings"), "ui/folder-open")),
                    Entry::Separator,
                    delete,
                ],
                MenuFor::Row(i as usize),
            ),
            Hit::Film(i) => (vec![edit, Entry::Separator, delete], MenuFor::Film(i as usize)),
            _ => return,
        };
        self.menu = Some((ContextMenu::at(&self.text, entries, x, y, (self.w, self.h)), of));
        self.relayout(cx);
    }

    /// Asks before a project goes; its media stay where they are.
    pub(crate) fn ask_delete_film(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(f) = self.films.get(i) else { return };
        let msg = i18n::tf("plugin.capture.library.deleteAsk", &[("name", &f.title)]);
        let d = Confirm::new(msg, i18n::t("plugin.capture.library.delete"), i18n::t("plugin.capture.cancel"), true);
        self.dialog = Some((d, Ask::Film(f.id.clone())));
        self.relayout(cx);
    }

    /// The newest recording: its picture goes over into the page.
    fn paint_newest(&mut self, cv: &mut Canvas) {
        let off = -self.scroll.offset();
        let r = self.head.rect(off);
        let Some(rec) = self.recs.first() else {
            return head::tone_down(cv, (0.0, off, self.w, 280.0));
        };
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let spec = self.head.spec(cv.scale());
        let path = rec.path.clone();
        let id = format!("{} {}", rec.id, rec.modified);
        let made = self.backs.as_mut().and_then(|b| b.head(0, &id, &spec, move || Box::new(move || load_thumb(&path))));
        let fx = &self.fx;
        self.head.paint(cv, &mut self.text, off, made.as_deref(), |i| fx.get(Hit::Head(i as u8)));
    }

    pub(crate) fn paint_shelf(&mut self, cv: &mut Canvas) {
        let muted = lite_ui::theme::current().color("palette.muted");
        if self.recs.is_empty() && self.films.is_empty() {
            let r = (0.0, top::H, self.w, self.h - top::H);
            self.empty.paint_in(cv, &mut self.text, r, "ui/video", i18n::t("plugin.capture.library.empty"), i18n::t("plugin.capture.library.emptyHint"));
            return;
        }
        self.scroll.pane(cv, self.list);
        self.paint_newest(cv);
        let k = cv.scale();
        let rows = std::mem::take(&mut self.rows);
        for &(r, row) in &rows {
            let r = self.scrolled(r);
            if !cv.visible(r.0, r.1 - LIFT, r.2, r.3 + LIFT) {
                continue;
            }
            let hover = row.hit().map_or(0.0, |h| self.fx.get(h));
            let base = Card { shape: Shape::Wide, lifts: true, hover, ..Card::default() };
            match row {
                Row::Projects | Row::Recordings => {
                    let name = if row == Row::Projects { "plugin.capture.library.projects" } else { "plugin.capture.library.recordings" };
                    media::heading(cv, &mut self.text, r.0, r.1 + 19.0, i18n::t(name), r.2);
                }
                Row::NoProjects | Row::NoRecordings => {
                    let name = if row == Row::NoProjects { "plugin.capture.library.noProjects" } else { "plugin.capture.library.empty" };
                    self.text.draw_fit(cv, i18n::t(name), r.0, r.1 + 16.0, 14.0, Weight::Regular, muted, r.2);
                }
                Row::Film(i) => {
                    let f = &self.films[i];
                    let sub = format!("{}\u{00d7}{} \u{00b7} {} {} \u{00b7} {}", f.size.0, f.size.1, f.clips, i18n::t("plugin.capture.library.clips"), when(f.updated));
                    Card { icon: "ui/scissors", title: &f.title, sub: &sub, ..base }.paint(cv, &mut self.text, r);
                    if f.duration > 0.0 {
                        media::art_badge(cv, &mut self.text, lifted(r, hover), &clock(f.duration), None);
                    }
                }
                Row::Rec(i) => {
                    let a = media::art_rect_for(r, Shape::Wide);
                    let pic = self.thumb(i, (a.2 * k).round() as u32, (a.3 * k).round() as u32, Shape::Wide.radius(a.2) * k);
                    let rec = &self.recs[i];
                    let (title, sub) = (title_of(rec), format!("{} \u{00b7} {}", when(rec.modified), size_label(rec.bytes)));
                    Card { art: pic.as_deref(), icon: "ui/video", title: &title, sub: &sub, ..base }.paint(cv, &mut self.text, r);
                    if let Some(d) = library::duration_s(rec) {
                        media::art_badge(cv, &mut self.text, lifted(a, hover), &clock(d), None);
                    }
                }
            }
        }
        self.rows = rows;
        self.scroll.paint_bar(cv, self.list);
    }
}

/// The badge goes up with its card.
fn lifted(r: R, hover: f32) -> R {
    (r.0, r.1 - (LIFT * hover).round(), r.2, r.3)
}

/// The length, the size and the window of a recording.
fn about(rec: &library::Recording) -> String {
    let mut v = Vec::new();
    if let Some(d) = library::duration_s(rec) {
        v.push(clock(d));
    }
    v.push(size_label(rec.bytes));
    if let Some(w) = rec.meta.get("window").and_then(Value::as_str) {
        v.push(w.to_string());
    }
    v.join(" \u{00b7} ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_stand_under_each_other_with_a_note_for_an_empty_part() {
        let (v, end) = rows(0, 2, 1180.0, 330.0);
        assert_eq!(v.iter().map(|r| r.1).collect::<Vec<_>>(), [Row::Projects, Row::NoProjects, Row::Recordings, Row::Rec(0), Row::Rec(1)]);
        for w in v.windows(2) {
            let (a, b) = (w[0].0, w[1].0);
            assert!(b.1 >= a.1 + a.3 || b.0 >= a.0 + a.2, "{a:?} {b:?}");
        }
        assert!(v.iter().all(|(r, _)| r.1 + r.3 <= end && r.0 + r.2 <= 1180.0));
        assert_eq!(rows(1, 0, 390.0, 54.0).0.last().unwrap().1, Row::NoRecordings);
    }
}
