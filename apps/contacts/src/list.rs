//! The list pane: the strip of filters (everyone, favourites, each group) or the
//! selection bar, the contacts in alphabetical sections with sticky letter
//! headings, and the A to Z rail at the edge.

use lite_ui::canvas::{clipped, fill_rect};
use lite_ui::compact;
use lite_ui::data::{self, CHIP_H};
use lite_ui::editorial;
use lite_ui::field;
use lite_ui::{theme, Canvas, Weight, R};

use crate::model::{self, Filter, Row, Section};
use crate::{icons, t, Bar, Contacts, Hit};

pub const ROW_H: f32 = 52.0;
pub const HEAD_H: f32 = 28.0;
const RAIL_W: f32 = 22.0;
const SEL_H: f32 = 44.0;
const AVATAR: f32 = 36.0;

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
    /// Filter chips: label, filter, rectangle (empty when only "All" would show).
    pub chips: Vec<(String, Filter, R)>,
    pub secs: Vec<Section>,
    pub items: Vec<Item>,
    pub height: f32,
    /// "3 selected", in the selection bar.
    pub sel_count: String,
    pub sel_done: R,
}

impl ListLay {
    pub fn chip_filter(&self, i: usize) -> Option<Filter> {
        self.chips.get(i).map(|c| c.1.clone())
    }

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
                    found = Some((it.y - HEAD_H, it.y + ROW_H));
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
    pub fn layout_list(&mut self) {
        let l = self.lay.list;
        model::filter(&self.rows, self.search.text(), &self.filter, &mut self.shown);
        let mut ll = std::mem::take(&mut self.list);
        ll.chips.clear();
        let mut strip_h = 0.0;
        if self.selecting {
            strip_h = SEL_H;
            let cy = l.1 + SEL_H / 2.0;
            ll.sel_done = (l.0 + 8.0, cy - 16.0, 32.0, 32.0);
            let count = lite_ui::i18n::tp("plugin.contacts.count.selected", self.selection.len() as i64, &[]);
            let acts = self.sel_actions();
            let x0 = l.0 + 46.0 + self.text.width(&count, 11.0, Weight::Mono).min(110.0) + 8.0;
            let r = (x0, cy - 16.0, (l.0 + l.2 - 8.0 - x0).max(0.0), 32.0);
            self.sel_bar.layout(&self.text, &acts, r, compact::is_compact(self.w));
            let room = self.sel_bar.area().map(|a| a.0).unwrap_or(l.0 + l.2) - 8.0 - (l.0 + 46.0);
            ll.sel_count = self.text.fit(&count.to_uppercase(), 11.0, Weight::Mono, room.max(0.0));
        } else {
            let mut chips: Vec<(String, Filter)> = vec![(t("plugin.contacts.filter.all").to_string(), Filter::All)];
            if self.rows.iter().any(|r| r.favorite) {
                chips.push((t("plugin.contacts.filter.favorites").to_string(), Filter::Favorites));
            }
            for (name, n) in model::group_counts(&self.rows) {
                chips.push((format!("{name} · {n}"), Filter::Group(name)));
            }
            // "All" alone filters nothing: the strip shows once there is a choice.
            if chips.len() > 1 {
                let max_w = l.2 - 24.0;
                let widths: Vec<f32> = chips.iter().enumerate().map(|(i, (label, _))| data::chip_width(&self.text, label, i < 2, false)).collect();
                let mut rects = Vec::new();
                let bottom = data::flow(widths, l.0 + 12.0, l.1 + 8.0, max_w, CHIP_H, 6.0, &mut rects);
                strip_h = bottom - l.1 + 8.0;
                for ((label, f), r) in chips.into_iter().zip(rects) {
                    ll.chips.push((label, f, r));
                }
            }
        }
        self.lay.strip = (l.0, l.1, l.2, strip_h);
        let body = (l.0, l.1 + strip_h, l.2, (l.3 - strip_h).max(0.0));
        self.lay.body = body;
        let query = !self.search.text().trim().is_empty();
        ll.secs = model::sections(&self.rows, &self.shown, !query && self.filter == Filter::All);
        ll.items.clear();
        let mut y = 0.0;
        for (k, s) in ll.secs.iter().enumerate() {
            ll.items.push(Item { y, kind: ItemKind::Head(k) });
            y += HEAD_H;
            for &i in &s.items {
                ll.items.push(Item { y, kind: ItemKind::Row(i) });
                y += ROW_H;
            }
        }
        ll.height = y + 12.0;
        self.lay.rail = (!query && self.shown.len() >= 12).then_some((body.0 + body.2 - RAIL_W - 2.0, body.1 + 4.0, RAIL_W, (body.3 - 8.0).max(0.0)));
        self.list_scroll.layout(ll.height, body.3);
        self.list = ll;
    }

    /// The list pane's hits, from the layout alone: a repaint of another area
    /// keeps them all.
    pub fn list_hits(&self, hits: &mut Vec<(R, Hit)>) {
        if self.selecting {
            hits.push((self.list.sel_done, Hit::SelDone));
            for (r, a) in self.sel_bar.hits() {
                hits.push((r, a.map(Hit::Act).unwrap_or(Hit::More(Bar::Sel))));
            }
        } else {
            for (i, (_, _, r)) in self.list.chips.iter().enumerate() {
                hits.push((*r, Hit::Chip(i as u16)));
            }
        }
        if self.shown.is_empty() {
            return;
        }
        let body = self.lay.body;
        let off = self.list_scroll.offset();
        let trim = if self.lay.rail.is_some() { RAIL_W + 4.0 } else { 0.0 };
        for it in &self.list.items[self.list.first_at(off)..] {
            let y = body.1 + it.y - off;
            if y > body.1 + body.3 {
                break;
            }
            if let ItemKind::Row(i) = it.kind {
                let top = y.max(body.1);
                let bottom = (y + ROW_H).min(body.1 + body.3);
                if bottom > top {
                    hits.push(((body.0, top, body.2 - trim, bottom - top), Hit::Row(i as u32)));
                }
            }
        }
        if let Some(r) = self.lay.rail {
            hits.push((r, Hit::Rail));
        }
    }

    pub fn paint_list(&mut self, cv: &mut Canvas) {
        let l = self.lay.list;
        if !cv.visible(l.0, l.1, l.2, l.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        // The strip.
        let s = self.lay.strip;
        if self.selecting {
            let d = self.list.sel_done;
            lite_ui::button::tool_button(cv, d.0 + 16.0, d.1 + 16.0, 32.0, icons::close, fg, self.fx.get(Hit::SelDone));
            self.text.draw(cv, &self.list.sel_count, l.0 + 46.0, (s.1 + s.3 / 2.0 + 4.0).round(), 11.0, Weight::Mono, muted);
            let acts = self.sel_actions();
            let fx = &self.fx;
            self.sel_bar.paint(cv, &mut self.text, &acts, |a| fx.get(Hit::Act(a)), fx.get(Hit::More(Bar::Sel)));
        } else {
            for (i, (label, f, r)) in self.list.chips.iter().enumerate() {
                let icon: Option<lite_ui::icons::IconFn> = match f {
                    Filter::All => Some(icons::user),
                    Filter::Favorites => Some(icons::star),
                    Filter::Group(_) => None,
                };
                data::chip(cv, &mut self.text, *r, label, icon, *f == self.filter, self.fx.get(Hit::Chip(i as u16)), None);
            }
        }
        if s.3 > 0.0 {
            editorial::hairline(cv, l.0, s.1 + s.3 - 1.0, l.2);
        }
        // The rows.
        let body = self.lay.body;
        if self.shown.is_empty() {
            if self.loaded {
                let (icon, title, text): (lite_ui::icons::IconFn, &str, &str) = if self.rows.is_empty() {
                    (icons::user, t("plugin.contacts.empty.title"), t("plugin.contacts.empty.body"))
                } else {
                    (icons::search, t("plugin.contacts.empty.noMatch"), "")
                };
                let h = self.empty.layout(&self.text, text, body.2);
                let y = body.1 + 40.0f32.min((body.3 - h).max(0.0) / 2.0);
                self.empty.paint(cv, &mut self.text, (body.0, y, body.2, h), icon, title, text);
            }
            return;
        }
        let off = self.list_scroll.offset();
        let first = self.list.first_at(off);
        let rail = self.lay.rail;
        let right_pad = if rail.is_some() { 28.0 } else { 14.0 };
        let selected_fill = data::selected_fill();
        let panel = th.color("palette.panel");
        let Contacts { list, rows, text, fx, photos, db, selection, selecting, selected, .. } = self;
        clipped(cv, body, |cv| {
            for it in &list.items[first..] {
                let y = body.1 + it.y - off;
                if y > body.1 + body.3 {
                    break;
                }
                match it.kind {
                    ItemKind::Head(k) => paint_head(cv, text, body, y, &list.secs[k], panel, muted),
                    ItemKind::Row(i) => {
                        let r = (body.0, y, body.2, ROW_H);
                        let row = &rows[i];
                        let chosen = if *selecting { selection.contains(&row.id) } else { selected.as_deref() == Some(row.id.as_str()) };
                        if chosen {
                            fill_rect(cv, r.0, r.1, r.2, r.3 - 1.0, selected_fill);
                        }
                        data::row_hover(cv, (r.0 + 4.0, r.1 + 2.0, r.2 - 8.0, r.3 - 4.0), fx.get(Hit::Row(i as u32)));
                        let cy = r.1 + r.3 / 2.0;
                        let mut x = r.0 + 14.0;
                        if *selecting {
                            field::round_check(cv, x + 10.0, cy, 20.0, chosen, None, 1.5, 0.0);
                            x += 32.0;
                        }
                        let photo = if row.has_photo { photos.get(db, &row.id, row.photo_rev, AVATAR as u32) } else { None };
                        data::avatar(cv, text, x + AVATAR / 2.0, cy, AVATAR, &row.name, &row.initials, photo);
                        let tx = x + AVATAR + 12.0;
                        let star = if row.favorite { 20.0 } else { 0.0 };
                        let room = r.0 + r.2 - right_pad - star - tx;
                        let name = if row.name.is_empty() { t("plugin.contacts.noName") } else { row.name.as_str() };
                        if row.sub.is_empty() {
                            text.draw_fit(cv, name, tx, (cy + 14.0 * 0.36).round(), 14.0, Weight::Medium, fg, room);
                        } else {
                            text.draw_fit(cv, name, tx, (cy - 3.0).round(), 14.0, Weight::Medium, fg, room);
                            text.draw_fit(cv, &row.sub, tx, (cy + 14.0).round(), 12.0, Weight::Regular, muted, room);
                        }
                        if row.favorite {
                            icons::draw(cv, icons::Icon::Star, r.0 + r.2 - right_pad - 7.0, cy, 14.0, accent);
                        }
                        editorial::hairline(cv, tx, r.1 + r.3 - 1.0, r.0 + r.2 - tx);
                    }
                }
            }
            // The heading of the section at the top stays there, pushed up by the next one.
            if let Some(k) = list.items[..=first.min(list.items.len() - 1)].iter().rev().find_map(|it| match it.kind {
                ItemKind::Head(k) => Some(k),
                _ => None,
            }) {
                let next = list.items.iter().find(|it| matches!(it.kind, ItemKind::Head(n) if n > k)).map(|it| body.1 + it.y - off);
                let y = match next {
                    Some(ny) if ny < body.1 + HEAD_H => ny - HEAD_H,
                    _ => body.1,
                };
                paint_head(cv, text, body, y, &list.secs[k], panel, muted);
            }
        });
        if let Some(r) = rail {
            let n = model::INDEX_LETTERS.len() as f32;
            let step = r.3 / n;
            let present: Vec<char> = self.list.secs.iter().filter(|s| !s.favorites).map(|s| s.letter).collect();
            let dim = lite_ui::color::fade(muted, 0.5);
            let mut buf = [0u8; 4];
            for (k, &c) in model::INDEX_LETTERS.iter().enumerate() {
                let cy = r.1 + step * (k as f32 + 0.5);
                let col = if present.contains(&c) { accent } else { dim };
                let s = c.encode_utf8(&mut buf);
                self.text.draw_center(cv, s, r.0 + r.2 / 2.0, (cy + 10.0 * 0.36).round(), 10.0, Weight::Mono, col);
            }
        }
        if self.list_scroll.scrolls() {
            self.list_scroll.paint_bar(cv, body);
        }
    }
}

/// A section heading: the letter (or "Favourites") over the panel color, so it
/// can stay on top of the rows that scroll under it.
fn paint_head(cv: &mut Canvas, text: &mut lite_ui::Text, body: R, y: f32, s: &Section, bg: lite_ui::tiny_skia::Color, muted: lite_ui::tiny_skia::Color) {
    fill_rect(cv, body.0, y, body.2, HEAD_H, bg);
    let mut buf = [0u8; 4];
    let label: String = if s.favorites { t("plugin.contacts.filter.favorites").to_uppercase() } else { s.letter.encode_utf8(&mut buf).to_string() };
    text.draw(cv, &label, body.0 + 16.0, (y + 19.0).round(), 10.5, Weight::Mono, muted);
}
