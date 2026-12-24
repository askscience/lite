//! The grid view: the entries in cells of one size, the folder's picture or glyph on a
//! soft box and the name under it, as many in a row as the page takes. In the order of
//! the last change the files stand in groups instead, by the day (or the month), each
//! under its date.
//!
//! [`layout`] places every entry once per folder and width; painting then only
//! looks up the cells inside the scrolled view.

use chrono::{Datelike, Local, NaiveDate, TimeZone};

use crate::model::{Class, Entry};

/// What stands in the box of an entry: its picture, its first page, or a glyph.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Media,
    Page,
    Glyph,
    Folder,
}

pub fn kind_of(e: &Entry) -> Kind {
    match e.class {
        Class::Folder => Kind::Folder,
        Class::Image | Class::Video => Kind::Media,
        Class::Pdf => Kind::Page,
        _ => Kind::Glyph,
    }
}

const SLIDES: [&str; 4] = ["odp", "ppt", "pptx", "key"];

/// Width over height of the first page of a document: A4 upright, a slide 16:9.
pub fn aspect_of(e: &Entry) -> f32 {
    if SLIDES.contains(&e.ext.as_str()) {
        16.0 / 9.0
    } else {
        210.0 / 297.0
    }
}

/// When a group of files last changed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum When {
    Today,
    Yesterday,
    Week,
    Day(NaiveDate),
    /// The first of the month.
    Month(NaiveDate),
    Undated,
}

fn day_of(secs: i64) -> NaiveDate {
    Local.timestamp_opt(secs, 0).single().map(|d| d.date_naive()).unwrap_or_default()
}

/// Groups files (already newest first) by when they changed: by day for a
/// folder of pictures spanning a few days, else like a mailbox (today,
/// yesterday, this week, then one group per month). Returns (when, the
/// positions in `files` of its items).
pub fn group_by_date(entries: &[Entry], files: &[usize], today: NaiveDate) -> Vec<(When, Vec<usize>)> {
    let dated: Vec<&Entry> = files.iter().map(|&i| &entries[i]).filter(|e| e.modified > 0).collect();
    let mut days: Vec<NaiveDate> = dated.iter().map(|e| day_of(e.modified)).collect();
    days.sort();
    days.dedup();
    let span = match (dated.first(), dated.last()) {
        (Some(a), Some(b)) => (a.modified - b.modified).abs(),
        _ => 0,
    };
    let media = files.iter().filter(|&&i| kind_of(&entries[i]) == Kind::Media).count();
    let by_day = media * 2 >= files.len() && (days.len() <= 12 || span <= 45 * 86_400);
    let mut out: Vec<(When, Vec<usize>)> = Vec::new();
    for &i in files {
        let e = &entries[i];
        let when = if e.modified > 0 { describe(day_of(e.modified), today, by_day) } else { When::Undated };
        match out.last_mut() {
            Some((w, items)) if *w == when => items.push(i),
            _ => out.push((when, vec![i])),
        }
    }
    out
}

fn describe(day: NaiveDate, today: NaiveDate, by_day: bool) -> When {
    let ago = (today - day).num_days();
    if ago <= 0 {
        When::Today
    } else if ago == 1 {
        When::Yesterday
    } else if by_day {
        When::Day(day)
    } else if ago < 7 {
        When::Week
    } else {
        When::Month(day.with_day(1).unwrap_or(day))
    }
}

/// The space between two cells, and between two rows of them.
pub const GAP: f32 = 14.0;
/// The box with the picture of an entry, inside its cell.
pub const PAD_X: f32 = 8.0;
pub const PAD_Y: f32 = 12.0;
pub const BOX_H: f32 = 84.0;
/// From the box to the name, and a line of the name.
pub const NAME_GAP: f32 = 9.0;
pub const NAME_H: f32 = 19.0;
pub const NAME: f32 = 13.0;
/// The line of a date over its files.
pub const HEAD_H: f32 = 34.0;
/// Past this many entries a name's width is guessed from its letters: measuring them all
/// would be felt when the folder opens.
const MEASURED: usize = 2000;

/// One entry placed: its cell in content coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    /// Index into the folder's entries.
    pub idx: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub kind: Kind,
}

impl Cell {
    /// The whole item, name included, for hits and the selection.
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        (self.x, self.y, self.w, self.h)
    }

    /// The box of its picture.
    pub fn picture(&self) -> (f32, f32, f32, f32) {
        (self.x + PAD_X, self.y + PAD_Y, self.w - 2.0 * PAD_X, BOX_H)
    }
}

/// The grid of a folder laid out for a width.
#[derive(Default, Debug)]
pub struct Layout {
    pub cells: Vec<Cell>,
    /// The dates over the groups: (top, when).
    pub heads: Vec<(f32, When)>,
    pub height: f32,
}

impl Layout {
    /// The cells meeting rows `top..bottom` (cells are in reading order, so
    /// this is a binary search plus a short walk).
    pub fn visible(&self, top: f32, bottom: f32) -> impl Iterator<Item = &Cell> {
        let start = self.cells.partition_point(|c| c.y + c.h < top);
        self.cells[start..].iter().take_while(move |c| c.y <= bottom)
    }

    /// The entry under a point in content coordinates.
    pub fn hit(&self, x: f32, y: f32) -> Option<&Cell> {
        self.visible(y - 1.0, y + 1.0).find(|c| {
            let (cx, cy, w, h) = c.bounds();
            x >= cx && x < cx + w && y >= cy && y < cy + h
        })
    }
}

/// How many cells of at least `min` px stand in `w`, and their width.
pub fn columns(w: f32, min: f32) -> (usize, f32) {
    let n = (((w + GAP) / (min + GAP)).floor() as usize).max(1);
    (n, (w - (n - 1) as f32 * GAP) / n as f32)
}

/// Where the grid stands: from `x` and `top`, `w` px wide, cells of at least `min`.
#[derive(Clone, Copy, Debug)]
pub struct Area {
    pub x: f32,
    pub top: f32,
    pub w: f32,
    pub min: f32,
}

/// Lays out `order` in `a`; `today` groups the files by when they changed. `width` measures
/// a name.
pub fn layout(entries: &[Entry], order: &[usize], a: Area, today: Option<NaiveDate>, width: impl Fn(&str) -> f32) -> Layout {
    let mut out = Layout::default();
    let (n, w) = columns(a.w.max(1.0), a.min);
    let room = w - 2.0 * PAD_X;
    let measured = order.len() <= MEASURED;
    let two = |i: usize| {
        let name = &entries[i].name;
        let letters = name.chars().count() as f32;
        // Short names are not measured at all: no letter is wider than its size.
        letters * NAME > room && if measured { width(name) > room } else { letters * 6.6 > room }
    };
    let mut y = a.top;
    let mut rows = |out: &mut Layout, items: &[usize]| {
        for row in items.chunks(n) {
            let lines = if row.iter().any(|&i| two(i)) { 2.0 } else { 1.0 };
            let h = 2.0 * PAD_Y + BOX_H + NAME_GAP + lines * NAME_H;
            for (k, &i) in row.iter().enumerate() {
                out.cells.push(Cell { idx: i, x: a.x + k as f32 * (w + GAP), y, w, h, kind: kind_of(&entries[i]) });
            }
            y += h + GAP;
        }
        y
    };
    match today {
        None => _ = rows(&mut out, order),
        Some(today) => {
            // Folders come first in every order.
            let dirs = order.iter().take_while(|&&i| entries[i].dir).count();
            let mut at = rows(&mut out, &order[..dirs]);
            for (when, items) in group_by_date(entries, &order[dirs..], today) {
                out.heads.push((at, when));
                // The head takes a line of its own: the cells of the group go down by it.
                let from = out.cells.len();
                let k = out.heads.len() as f32;
                at = rows(&mut out, &items) + k * HEAD_H;
                for c in &mut out.cells[from..] {
                    c.y += k * HEAD_H;
                }
            }
            out.height = at - GAP + 30.0;
            return out;
        }
    }
    out.height = y - GAP + 30.0;
    out
}

/// Today in local time.
pub fn today() -> NaiveDate {
    Local::now().date_naive()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::fold;
    use std::path::Path;

    fn e(name: &str, modified: i64, dims: Option<(u32, u32)>) -> Entry {
        let p = Path::new(name);
        let dir = !name.contains('.');
        Entry {
            name: name.into(),
            rel: name.into(),
            dir,
            link: false,
            size: 1,
            modified,
            class: Class::of(p, dir),
            ext: lite_files_core::preview::ext_of(p),
            hidden: false,
            count: None,
            dims,
            key: fold(name),
        }
    }

    fn noon(d: NaiveDate) -> i64 {
        Local.from_local_datetime(&d.and_hms_opt(12, 0, 0).unwrap()).unwrap().timestamp()
    }

    #[test]
    fn groups_photos_by_day_and_documents_like_a_mailbox() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
        let d = |n: i64| noon(today - chrono::Duration::days(n));
        let photos = vec![e("a.jpg", d(0), None), e("b.jpg", d(1), None), e("c.jpg", d(5), None), e("d.jpg", d(5), None), e("x.jpg", 0, None)];
        let g = group_by_date(&photos, &[0, 1, 2, 3, 4], today);
        let whens: Vec<When> = g.iter().map(|(w, _)| *w).collect();
        assert_eq!(whens, [When::Today, When::Yesterday, When::Day(today - chrono::Duration::days(5)), When::Undated]);
        assert_eq!(g[2].1, [2, 3]);
        let docs = vec![e("a.pdf", d(3), None), e("b.txt", d(4), None), e("c.odt", d(40), None)];
        let g = group_by_date(&docs, &[0, 1, 2], today);
        let whens: Vec<When> = g.iter().map(|(w, _)| *w).collect();
        assert_eq!(whens, [When::Week, When::Month(NaiveDate::from_ymd_opt(2026, 11, 1).unwrap())]);
    }

    const WIDE: Area = Area { x: 244.0, top: 10.0, w: 902.0, min: 128.0 };

    fn wide(s: &str) -> f32 {
        s.chars().count() as f32 * 7.0
    }

    #[test]
    fn cells_fill_the_width_in_rows() {
        let v: Vec<Entry> = (0..10).map(|i| e(&format!("p{i}.jpg"), 1, None)).collect();
        let order: Vec<usize> = (0..v.len()).collect();
        let l = layout(&v, &order, WIDE, None, wide);
        assert_eq!(columns(902.0, 128.0).0, 6);
        assert_eq!(columns(350.0, 138.0), (2, 168.0));
        assert_eq!(l.cells.iter().filter(|c| c.y == 10.0).count(), 6);
        let last = l.cells[5];
        assert!((last.x + last.w - 1146.0).abs() < 0.1);
        assert_eq!((l.cells[0].h, l.cells[6].y), (136.0, 160.0));
        assert!(l.heads.is_empty());
        assert_eq!(l.hit(250.0, 170.0).map(|c| c.idx), Some(6));
        assert_eq!(l.hit(250.0, 150.0), None);
        assert_eq!(l.visible(0.0, 50.0).count(), 6);
    }

    #[test]
    fn a_long_name_makes_its_row_taller() {
        let v = vec![e("a.pdf", 1, None), e("a name that needs two lines.pdf", 1, None)];
        let l = layout(&v, &[0, 1], WIDE, None, wide);
        assert!(l.cells.iter().all(|c| c.h == 136.0 + NAME_H));
    }

    #[test]
    fn by_change_the_files_stand_under_their_dates() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
        let d = |n: i64| noon(today - chrono::Duration::days(n));
        let v = vec![e("Docs", d(9), None), e("a.jpg", d(0), None), e("b.jpg", d(1), None), e("c.jpg", d(1), None)];
        let l = layout(&v, &[0, 1, 2, 3], WIDE, Some(today), wide);
        assert_eq!(l.heads, [(160.0, When::Today), (160.0 + 150.0 + HEAD_H, When::Yesterday)]);
        let y: Vec<f32> = l.cells.iter().map(|c| c.y).collect();
        assert_eq!(y, [10.0, 160.0 + HEAD_H, 310.0 + 2.0 * HEAD_H, 310.0 + 2.0 * HEAD_H]);
        assert!(l.height > y[3] + 136.0);
    }
}
