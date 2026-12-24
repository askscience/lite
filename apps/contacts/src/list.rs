//! The column of contacts: the search (or, while contacts are chosen, what to do with
//! them), the line of tags (the filter in use and the pinned ones) and the contacts. A
//! long list goes by letter, with the A to Z at its edge.

use lite_ui::button::IconButton;
use lite_ui::canvas::clipped;
use lite_ui::data;
use lite_ui::field;
use lite_ui::head;
use lite_ui::parts::{self, ROW_PAD, SIDE_PAD};
use lite_ui::pinned::{TagGroup, Tag};
use lite_ui::slide;
use lite_ui::{theme, Canvas, Weight, R};

use crate::model::{self, Filter, Row, Section};
use crate::{t, Contacts, Hit};

pub const ROW_H: f32 = 56.0;
pub const HEAD_H: f32 = 33.8;
const RAIL_W: f32 = 18.0;
const SEL_H: f32 = 40.0;
const AVATAR: f32 = 38.0;
/// From the edges of the column to the search, and the space under it.
const FIND_X: f32 = 16.0;
const FIND_GAP: f32 = 10.0;
/// With as many contacts as this the list has its letters, at its side too.
const LETTERS_FROM: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ItemKind {
    /// The heading of section `n`.
    Head(usize),
    /// A contact: its index in the rows.
    Row(usize),
}

#[derive(Clone, Copy, Debug)]
pub struct Item {
    /// Top, from the top of the list content.
    pub y: f32,
    pub kind: ItemKind,
}

/// The list as laid out: the strip's chips, the sections and their items.
#[derive(Default)]
pub struct ListLay {
    pub secs: Vec<Section>,
    pub items: Vec<Item>,
    pub height: f32,
    /// "3 selected", in the selection bar.
    pub sel_count: String,
    pub sel_done: R,
}

impl ListLay {
    /// The top of the section a tap on `letter` of the rail jumps to.
    pub fn jump(&self, letter: char) -> Option<f32> {
        let k = model::jump_target(&self.secs, letter)?;
        self.items.iter().find(|it| it.kind == ItemKind::Head(k)).map(|it| it.y)
    }

    /// Where contact `id` is in the list (its first row, below the favourites
    /// when it is in its letter's section too).
    pub fn row_span(&self, rows: &[Row], id: &str) -> Option<(f32, f32)> {
        let mut found = None;
        for it in &self.items {
            if let ItemKind::Row(i) = it.kind {
                if rows[i].id == id {
                    found = Some(((it.y - HEAD_H).max(0.0), it.y + ROW_H));
                    if !rows[i].favorite {
                        break;
                    }
                }
            }
        }
        found
    }

    /// The contacts in list order, each once.
    pub fn order(&self) -> Vec<usize> {
        let mut seen = std::collections::HashSet::new();
        self.items
            .iter()
            .filter_map(|it| match it.kind {
                ItemKind::Row(i) if seen.insert(i) => Some(i),
                _ => None,
            })
            .collect()
    }

    /// The first item at or under `y` (content coordinates).
    fn first_at(&self, y: f32) -> usize {
        self.items.partition_point(|it| it.y + if matches!(it.kind, ItemKind::Head(_)) { HEAD_H } else { ROW_H } <= y)
    }
}

impl Contacts {
    /// The menu of the tags button: favourites, then the groups.
    pub fn tag_groups(&self) -> Vec<TagGroup> {
        model::tag_groups(&self.rows)
    }

    fn active_tag(&self) -> Option<Tag> {
        match &self.filter {
            Filter::All => None,
            Filter::Favorites => Some(model::favorites_tag()),
            Filter::Group(g) => Some(model::group_tag(g)),
        }
    }

    pub fn layout_list(&mut self) {
        let l = self.lay.list;
        model::filter(&self.rows, self.search.text(), &self.filter, &mut self.shown);
        let mut ll = std::mem::take(&mut self.list);
        let find = (l.0 + FIND_X, l.1 + parts::SIDE_TOP, l.2 - 2.0 * FIND_X, SEL_H);
        self.lay.search = if self.selecting { R::default() } else { find };
        if self.selecting {
            let cy = find.1 + SEL_H / 2.0;
            ll.sel_done = (find.0 - 4.0, cy - 17.0, 34.0, 34.0);
            let count = lite_ui::i18n::tp("plugin.contacts.count.selected", self.selection.len() as i64, &[]);
            let acts = self.sel_actions();
            let x0 = ll.sel_done.0 + 40.0;
            let end = find.0 + find.2 + 4.0;
            // The words keep their room; the actions that have none are under More.
            let x1 = (x0 + self.text.width(&count, 14.0, Weight::Medium) + 8.0).min(end - 38.0);
            self.sel_bar.layout(&self.text, &acts, (x1, cy - 17.0, (end - x1).max(0.0), 34.0), true);
            let room = self.sel_bar.area().map(|a| a.0).unwrap_or(end) - 8.0 - x0;
            ll.sel_count = self.text.fit(&count, 14.0, Weight::Medium, room.max(0.0));
        } else {
            // Favourites and the groups are tags: a line with the one in use and
            // the pinned ones, nothing when there is none.
            let groups = self.tag_groups();
            self.tags.know(&groups);
            let active = self.active_tag();
            self.tags.set_active(active.into_iter().collect());
        }
        let row = if self.selecting { 0.0 } else { self.tags.row_h() };
        let y0 = find.1 + find.3 + FIND_GAP;
        self.tags.place(&self.text, (find.0, y0, if row > 0.0 { find.2 } else { 0.0 }, row));
        let body = (l.0, y0 + row, l.2, (l.1 + l.3 - y0 - row).max(0.0));
        self.lay.body = body;
        let query = !self.search.text().trim().is_empty();
        let letters = !query && self.shown.len() >= LETTERS_FROM;
        ll.secs = model::sections(&self.rows, &self.shown, letters && self.filter == Filter::All);
        ll.items.clear();
        let mut y = 0.0;
        for (k, s) in ll.secs.iter().enumerate() {
            if letters {
                ll.items.push(Item { y, kind: ItemKind::Head(k) });
                y += HEAD_H;
            }
            for &i in &s.items {
                ll.items.push(Item { y, kind: ItemKind::Row(i) });
                y += ROW_H;
            }
        }
        ll.height = y + 12.0;
        self.lay.rail = letters.then_some((body.0 + body.2 - RAIL_W - 4.0, body.1 + 4.0, RAIL_W, (body.3 - 12.0).max(0.0)));
        self.list_scroll.layout(ll.height, body.3);
        self.list = ll;
    }

    /// The list pane's hits, from the layout alone: a repaint of another area
    /// keeps them all.
    pub fn list_hits(&self, hits: &mut Vec<(R, Hit)>) {
        if self.selecting {
            hits.push((self.list.sel_done, Hit::SelDone));
            for (r, a) in self.sel_bar.hits() {
                hits.push((r, a.unwrap_or(Hit::SelMore)));
            }
        }
        if !self.selecting {
            hits.push((self.lay.search, Hit::Search));
            hits.extend(field::search_parts(self.lay.search, !self.search.is_empty()).clear.map(|r| (r, Hit::SearchClear)));
        }
        if self.shown.is_empty() {
            return;
        }
        let body = self.lay.body;
        let off = self.list_scroll.offset();
        let (x, w) = self.row_x();
        for it in &self.list.items[self.list.first_at(off)..] {
            let y = body.1 + it.y - off;
            if y > body.1 + body.3 {
                break;
            }
            if let ItemKind::Row(i) = it.kind {
                let top = y.max(body.1);
                let bottom = (y + ROW_H).min(body.1 + body.3);
                if bottom > top {
                    hits.push(((x, top, w, bottom - top), Hit::Row(i as u32)));
                }
            }
        }
        if let Some(r) = self.lay.rail {
            hits.push((r, Hit::Rail));
        }
    }

    /// The left edge and the width of a row.
    fn row_x(&self) -> (f32, f32) {
        let b = self.lay.body;
        (b.0 + SIDE_PAD, b.2 - 2.0 * SIDE_PAD - if self.lay.rail.is_some() { RAIL_W - 2.0 } else { 0.0 })
    }

    pub fn paint_list(&mut self, cv: &mut Canvas) {
        let l = self.lay.list;
        if !cv.visible(l.0, l.1, l.2, l.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.accent_ink());
        if self.lay.stacked {
            head::still_tone(cv, (l.0, l.1, l.2, 190.0));
        } else {
            parts::side_ground(cv, l);
        }
        let fx = &self.fx;
        if self.selecting {
            let d = self.list.sel_done;
            IconButton::new("ui/close").paint(cv, d, fx.get(Hit::SelDone));
            self.text.draw(cv, &self.list.sel_count, d.0 + 40.0, lite_ui::text::baseline(d.1, d.3, 14.0), 14.0, Weight::Medium, fg);
            let acts = self.sel_actions();
            self.sel_bar.paint(cv, &mut self.text, &acts, |a| fx.get(a), fx.get(Hit::SelMore));
        } else {
            field::search_bar(cv, &mut self.text, self.lay.search, &self.search, t("plugin.contacts.search.placeholder"), fx.get(Hit::Search), fx.get(Hit::SearchClear));
            self.tags.paint_row(cv, &mut self.text);
        }
        // The rows.
        let body = self.lay.body;
        if self.shown.is_empty() {
            if self.loaded {
                let (icon, title, text) = if self.rows.is_empty() {
                    ("ui/users", t("plugin.contacts.empty.title"), t("plugin.contacts.empty.body"))
                } else {
                    ("ui/search", t("plugin.contacts.empty.noMatch"), "")
                };
                self.empty.paint_in(cv, &mut self.text, body, icon, title, text);
            }
            return;
        }
        self.list_scroll.pane(cv, body);
        let off = self.list_scroll.offset();
        let first = self.list.first_at(off);
        let rail = self.lay.rail;
        let (rx, rw) = self.row_x();
        // A search says why a contact is there.
        let subs = !self.search.text().trim().is_empty();
        let Contacts { list, rows, text, fx, photos, db, selection, selecting, selected, .. } = self;
        // The letter of the section at the top stays there, pushed up by the next one.
        let sticky = list.items[..=first.min(list.items.len() - 1)].iter().rev().find_map(|it| match it.kind {
            ItemKind::Head(k) => Some(k),
            _ => None,
        });
        let top = sticky.map(|k| {
            let next = list.items.iter().find(|it| matches!(it.kind, ItemKind::Head(n) if n > k)).map(|it| body.1 + it.y - off);
            (k, next.filter(|y| *y < body.1 + HEAD_H).map_or(body.1, |y| y - HEAD_H))
        });
        let cut = top.map_or(body.1, |(_, y)| y + HEAD_H);
        clipped(cv, (body.0, cut, body.2, body.1 + body.3 - cut), |cv| {
            for it in &list.items[first..] {
                let y = body.1 + it.y - off;
                if y > body.1 + body.3 {
                    break;
                }
                match it.kind {
                    ItemKind::Head(k) => paint_head(cv, text, rx, y, &list.secs[k], muted),
                    ItemKind::Row(i) => {
                        let r = (rx, y, rw, ROW_H);
                        if !cv.visible(r.0, r.1, r.2, r.3) {
                            continue;
                        }
                        let row = &rows[i];
                        let chosen = if *selecting { selection.contains(&row.id) } else { selected.as_deref() == Some(row.id.as_str()) };
                        data::row_ground(cv, r, chosen, fx.get(Hit::Row(i as u32)));
                        let cy = r.1 + r.3 / 2.0;
                        let mut x = r.0 + ROW_PAD;
                        if *selecting {
                            field::round_check(cv, x + 10.0, cy, 20.0, chosen, None, 1.5, 0.0);
                            x += 30.0;
                        }
                        let photo = if row.has_photo { photos.get(db, &row.id, row.photo_rev, AVATAR as u32) } else { None };
                        data::avatar(cv, text, x + AVATAR / 2.0, cy, AVATAR, &row.name, &row.initials, photo);
                        let tx = x + AVATAR + 14.0;
                        let star = if row.favorite { 20.0 } else { 0.0 };
                        let name = if row.name.is_empty() { t("plugin.contacts.noName") } else { row.name.as_str() };
                        parts::row_text(cv, text, r, tx, r.0 + r.2 - ROW_PAD - star - tx, name, if subs { &row.sub } else { "" }, chosen);
                        if row.favorite {
                            lite_ui::icons::star(cv, r.0 + r.2 - ROW_PAD - 6.0, cy, 14.0, accent);
                        }
                    }
                }
            }
        });
        if let Some((k, y)) = top {
            slide::fixed(cv, (body.0, body.1, body.2, HEAD_H), false);
            clipped(cv, (body.0, body.1, body.2, HEAD_H), |cv| paint_head(cv, text, rx, y, &list.secs[k], muted));
        }
        if let Some(r) = rail {
            slide::fixed(cv, r, false);
            let n = model::INDEX_LETTERS.len() as f32;
            let step = r.3 / n;
            let present: Vec<char> = self.list.secs.iter().filter(|s| !s.favorites).map(|s| s.letter).collect();
            let dim = lite_ui::color::fade(muted, 0.5);
            let mut buf = [0u8; 4];
            for (k, &c) in model::INDEX_LETTERS.iter().enumerate() {
                let cy = r.1 + step * (k as f32 + 0.5);
                let col = if present.contains(&c) { accent } else { dim };
                let s = c.encode_utf8(&mut buf);
                self.text.draw_center(cv, s, r.0 + r.2 / 2.0, (cy + 10.0 * 0.36).round(), 10.0, Weight::Medium, col);
            }
        }
        if self.list_scroll.scrolls() {
            self.list_scroll.paint_bar(cv, body);
        }
    }
}

/// The name of a section over its contacts: a letter, or "Favourites".
fn paint_head(cv: &mut Canvas, text: &mut lite_ui::Text, x: f32, y: f32, s: &Section, muted: lite_ui::tiny_skia::Color) {
    let mut buf = [0u8; 4];
    let label = if s.favorites { t("plugin.contacts.filter.favorites") } else { &*s.letter.encode_utf8(&mut buf) };
    text.draw(cv, label, x + ROW_PAD, lite_ui::text::baseline(y + 12.0, 16.8, 12.0), 12.0, Weight::Regular, muted);
}
