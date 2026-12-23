//! The Library view: the video projects, then the recordings.

use std::collections::HashMap;

use lite_capture_core::editor::project;
use lite_capture_core::library;
use lite_ui::app::Cx;
use lite_ui::canvas::{clipped, fill_rrect};
use lite_ui::dialog::Confirm;
use lite_ui::imageview::{self, Quality};
use lite_ui::menu::{ContextMenu, Entry, Item};
use lite_ui::tiny_skia::Pixmap;
use lite_ui::{i18n, icon, inside, theme, video, Canvas, Weight, R};
use serde_json::Value;

use crate::{clock, home, size_label, title_of, when, Ask, Capturer, Hit, MenuFor, View, MENU_DELETE, MENU_EDIT, MENU_FOLDER, MENU_PLAY};

const ROW_H: f32 = 72.0;
const HEAD_H: f32 = 34.0;
const NOTE_H: f32 = 28.0;
const THUMB_W: f32 = 104.0;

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
    fn height(self) -> f32 {
        match self {
            Row::Projects | Row::Recordings => HEAD_H,
            Row::NoProjects | Row::NoRecordings => NOTE_H,
            Row::Film(_) | Row::Rec(_) => ROW_H,
        }
    }

    fn hit(self) -> Option<Hit> {
        match self {
            Row::Film(i) => Some(Hit::Film(i as u16)),
            Row::Rec(i) => Some(Hit::Row(i as u16)),
            _ => None,
        }
    }
}

/// The rows and where each begins.
pub fn rows(films: usize, recs: usize) -> Vec<(f32, Row)> {
    let mut v = vec![Row::Projects];
    if films == 0 {
        v.push(Row::NoProjects);
    }
    v.extend((0..films).map(Row::Film));
    v.push(Row::Recordings);
    if recs == 0 {
        v.push(Row::NoRecordings);
    }
    v.extend((0..recs).map(Row::Rec));
    let mut y = 4.0;
    v.into_iter()
        .map(|r| {
            let at = y;
            y += r.height();
            (at, r)
        })
        .collect()
}

impl Capturer {
    pub(crate) fn lay_out_shelf(&mut self) {
        self.rows = rows(self.films.len(), self.recs.len());
        let end = self.rows.last().map_or(0.0, |(y, r)| y + r.height());
        self.scroll.layout(end + 4.0, self.list.3);
    }

    fn shelf_rect(&self, y: f32, row: Row) -> R {
        let l = self.list;
        (l.0 + 8.0, l.1 + y - self.scroll.offset(), l.2 - 16.0, row.height() - 4.0)
    }

    pub(crate) fn shelf_at(&self, x: f32, y: f32) -> Option<Hit> {
        if self.view != View::Library || !inside(self.list, x, y) {
            return None;
        }
        self.rows.iter().find(|(top, r)| inside(self.shelf_rect(*top, *r), x, y)).and_then(|(_, r)| r.hit())
    }

    pub(crate) fn shelf_rect_of(&self, h: Hit) -> Option<R> {
        self.rows.iter().find(|(_, r)| r.hit() == Some(h)).map(|(y, r)| self.shelf_rect(*y, *r))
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

    pub(crate) fn paint_shelf(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let l = self.list;
        if self.recs.is_empty() && self.films.is_empty() {
            self.empty.paint_in(cv, &mut self.text, l, "ui/video", i18n::t("plugin.capture.library.empty"), i18n::t("plugin.capture.library.emptyHint"));
            return;
        }
        let shown: Vec<(Row, R)> = self.rows.iter().map(|(y, r)| (*r, self.shelf_rect(*y, *r))).filter(|(_, r)| cv.visible(r.0, r.1, r.2, r.3) && r.1 + r.3 > l.1 && r.1 < l.1 + l.3).collect();
        let pictures: HashMap<usize, Pixmap> = shown.iter().filter_map(|(r, _)| if let Row::Rec(i) = r { self.thumb(*i).cloned().map(|p| (*i, p)) } else { None }).collect();
        let (text, fx) = (&mut self.text, &self.fx);
        let (recs, films) = (&self.recs, &self.films);
        clipped(cv, l, |cv| {
            for (row, r) in shown {
                let (glyph, pic, title, sub, date) = match row {
                    Row::Projects | Row::Recordings => {
                        let name = if row == Row::Projects { "plugin.capture.library.projects" } else { "plugin.capture.library.recordings" };
                        text.draw_fit(cv, i18n::t(name), r.0 + 6.0, r.1 + 22.0, 13.0, Weight::Medium, muted, r.2 - 12.0);
                        continue;
                    }
                    Row::NoProjects | Row::NoRecordings => {
                        let name = if row == Row::NoProjects { "plugin.capture.library.noProjects" } else { "plugin.capture.library.empty" };
                        text.draw_fit(cv, i18n::t(name), r.0 + 6.0, r.1 + 16.0, 12.5, Weight::Regular, muted, r.2 - 12.0);
                        continue;
                    }
                    Row::Film(i) => {
                        let f = &films[i];
                        let sub = format!("{} \u{00b7} {}\u{00d7}{} \u{00b7} {} {}", clock(f.duration), f.size.0, f.size.1, f.clips, i18n::t("plugin.capture.library.clips"));
                        ("ui/scissors", None, f.title.clone(), sub, when(f.updated))
                    }
                    Row::Rec(i) => {
                        let rec = &recs[i];
                        let mut sub = Vec::new();
                        if let Some(d) = library::duration_s(rec) {
                            sub.push(clock(d));
                        }
                        sub.push(size_label(rec.bytes));
                        if let Some(w) = rec.meta.get("window").and_then(Value::as_str) {
                            sub.push(w.to_string());
                        }
                        ("ui/video", pictures.get(&i), title_of(rec), sub.join(" \u{00b7} "), when(rec.modified))
                    }
                };
                if let Some(h) = row.hit() {
                    lite_ui::widgets::highlight(cv, r, 10.0, 0.06, fx.get(h));
                }
                let tr = (r.0 + 6.0, r.1 + 6.0, THUMB_W, r.3 - 12.0);
                fill_rrect(cv, tr.0, tr.1, tr.2, tr.3, 6.0, th.color("control.button_secondary"));
                match pic {
                    Some(pm) => {
                        let dest = video::fit(tr, pm.width(), pm.height());
                        imageview::paint_scaled(cv, pm.as_ref(), dest, dest, Quality::Best);
                    }
                    None => {
                        icon::draw(cv, glyph, tr.0 + tr.2 / 2.0, tr.1 + tr.3 / 2.0, 20.0, muted);
                    }
                }
                let tx = tr.0 + tr.2 + 12.0;
                let tw = r.0 + r.2 - tx - 8.0;
                text.draw_fit(cv, &title, tx, r.1 + 24.0, 13.5, Weight::Medium, fg, tw);
                text.draw_fit(cv, &sub, tx, r.1 + 42.0, 11.5, Weight::Regular, muted, tw);
                text.draw_fit(cv, &date, tx, r.1 + 59.0, 11.5, Weight::Regular, muted, tw);
            }
        });
        self.scroll.paint_bar(cv, l);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_stand_under_each_other_with_a_note_for_an_empty_part() {
        let v = rows(0, 2);
        assert_eq!(v.iter().map(|r| r.1).collect::<Vec<_>>(), [Row::Projects, Row::NoProjects, Row::Recordings, Row::Rec(0), Row::Rec(1)]);
        for w in v.windows(2) {
            assert_eq!(w[1].0, w[0].0 + w[0].1.height());
        }
        assert_eq!(rows(1, 0).last().unwrap().1, Row::NoRecordings);
    }
}
