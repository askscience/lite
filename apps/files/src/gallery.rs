//! The gallery (the grid view), LiteAura's `gallery.js` without the DOM: the
//! subfolders as a strip of big glyphs, then the files grouped by the day (or
//! the month) they last changed, newest first. A group made mostly of
//! pictures is a justified gallery: every row fills the width and every
//! picture keeps its shape. A group made mostly of documents names every
//! item under its page or its glyph instead.
//!
//! [`layout`] places every item once per folder and width; painting then only
//! looks up the cells inside the scrolled view.

use chrono::{Datelike, Local, NaiveDate, TimeZone};

use crate::model::{Class, Entry};

/// What a file is in the gallery: its picture, its page, or its glyph.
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
        Class::Pdf | Class::Office | Class::Text => Kind::Page,
        _ => Kind::Glyph,
    }
}

const SLIDES: [&str; 4] = ["odp", "ppt", "pptx", "key"];

/// Width over height of the box a file is drawn in: a picture its own shape
/// when known, a page A4 upright, a slide 16:9, a glyph square.
pub fn aspect_of(e: &Entry) -> f32 {
    match kind_of(e) {
        Kind::Media => match e.dims {
            Some((w, h)) if w > 0 && h > 0 => (w as f32 / h as f32).clamp(0.4, 3.2),
            _ if e.class == Class::Video => 16.0 / 9.0,
            _ => 4.0 / 3.0,
        },
        Kind::Page if SLIDES.contains(&e.ext.as_str()) => 16.0 / 9.0,
        Kind::Page => 210.0 / 297.0,
        _ => 1.0,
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

/// Sizes of the gallery for a content area `width` px wide.
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub media: f32,
    pub media_gap: f32,
    pub caption: f32,
    pub caption_gap: f32,
    pub caption_width: f32,
    pub narrow: bool,
}

pub fn metrics(width: f32) -> Metrics {
    if width < 560.0 {
        Metrics { media: 118.0, media_gap: 3.0, caption: 104.0, caption_gap: 10.0, caption_width: 100.0, narrow: true }
    } else {
        Metrics { media: 178.0, media_gap: 6.0, caption: 150.0, caption_gap: 18.0, caption_width: 132.0, narrow: false }
    }
}

/// One item placed: its slot (box) in content coordinates, and whether a name
/// goes under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    /// Index into the folder's entries.
    pub idx: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    /// The box's height (the name, when shown, goes below).
    pub h: f32,
    pub kind: Kind,
    pub caption: bool,
}

impl Cell {
    /// The whole item, name included, for hits and the selection ring.
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        let extra = if self.caption || self.kind == Kind::Folder { NAME_GAP + NAME_H } else { 0.0 };
        (self.x, self.y, self.w, self.h + extra)
    }
}

/// A row of items (justified or captioned), as the layout builds it.
struct Row {
    h: f32,
    items: Vec<(usize, f32)>,
}

/// Two lines of 12.5 px names.
pub const NAME_H: f32 = 33.0;
pub const NAME_GAP: f32 = 8.0;
/// A group heading's line.
pub const HEAD_H: f32 = 14.0;

/// The gallery of a folder laid out for a width.
#[derive(Default, Debug)]
pub struct Layout {
    pub cells: Vec<Cell>,
    /// Group headings: (top, when).
    pub heads: Vec<(f32, When)>,
    pub height: f32,
    pub width: f32,
    /// Glyph size in captioned rows.
    pub glyph: f32,
    /// Glyph size in the folder strip.
    pub folder_glyph: f32,
}

impl Layout {
    /// The cells meeting rows `top..bottom` (cells are in reading order, so
    /// this is a binary search plus a short walk).
    pub fn visible(&self, top: f32, bottom: f32) -> impl Iterator<Item = &Cell> {
        // `y` grows in reading order and no item is taller than 600 px.
        let start = self.cells.partition_point(|c| c.y + 600.0 < top);
        self.cells[start..].iter().take_while(move |c| c.y <= bottom).filter(move |c| {
            let (_, y, _, h) = c.bounds();
            y + h >= top && y <= bottom
        })
    }

    /// The item under a point in content coordinates.
    pub fn hit(&self, x: f32, y: f32) -> Option<&Cell> {
        self.visible(y - 1.0, y + 1.0).find(|c| {
            let (cx, cy, w, h) = c.bounds();
            x >= cx && x < cx + w && y >= cy && y < cy + h
        })
    }
}

/// Lays out `order` (folders first, then files newest first) for a content
/// area `width` px wide, starting at `pad_x`, `pad_top`.
pub fn layout(entries: &[Entry], order: &[usize], width: f32, pad_x: f32, pad_top: f32, today: NaiveDate) -> Layout {
    let w = width.floor().max(1.0);
    let m = metrics(w);
    let mut out = Layout { width: w, glyph: (m.caption * 0.42).round(), folder_glyph: if m.narrow { 52.0 } else { 64.0 }, ..Default::default() };
    let mut y = pad_top;
    let dirs: Vec<usize> = order.iter().copied().filter(|&i| entries[i].dir).collect();
    let files: Vec<usize> = order.iter().copied().filter(|&i| !entries[i].dir).collect();
    if !dirs.is_empty() {
        let fw = if m.narrow { 84.0 } else { 104.0 };
        let fh = out.folder_glyph + 8.0 + 6.0;
        let (gx, gy) = (8.0, 4.0);
        let mut x = 0.0;
        for &i in &dirs {
            if x > 0.0 && x + fw > w {
                x = 0.0;
                y += fh + 4.0 + NAME_H + 4.0 + gy;
            }
            out.cells.push(Cell { idx: i, x: pad_x + x, y, w: fw, h: fh, kind: Kind::Folder, caption: false });
            x += fw + gx;
        }
        y += fh + 4.0 + NAME_H + 4.0 + 4.0;
    }
    let groups = group_by_date(entries, &files, today);
    for (g, (when, items)) in groups.into_iter().enumerate() {
        y += if g == 0 && dirs.is_empty() { 6.0 } else if m.narrow { 14.0 } else { 18.0 };
        out.heads.push((y, when));
        y += HEAD_H + if m.narrow { 7.0 } else { 9.0 };
        let media = items.iter().filter(|&&i| kind_of(&entries[i]) == Kind::Media).count();
        let captions = media * 2 < items.len();
        let (flow, glyphs): (Vec<usize>, Vec<usize>) = if captions { (Vec::new(), items.clone()) } else { items.iter().partition(|&&i| kind_of(&entries[i]) != Kind::Glyph) };
        for row in justified(entries, &flow, w, &m) {
            let mut x = 0.0;
            for (i, iw) in &row.items {
                out.cells.push(Cell { idx: *i, x: pad_x + x, y, w: *iw, h: row.h, kind: kind_of(&entries[*i]), caption: false });
                x += iw + m.media_gap;
            }
            y += row.h + if m.narrow { 3.0 } else { 6.0 };
        }
        for row in caption_rows(entries, &glyphs, w, &m) {
            let mut x = 0.0;
            for (i, iw) in &row.items {
                out.cells.push(Cell { idx: *i, x: pad_x + x, y, w: *iw, h: row.h, kind: kind_of(&entries[*i]), caption: true });
                x += iw + m.caption_gap;
            }
            y += row.h + NAME_GAP + NAME_H + if m.narrow { 10.0 } else { 16.0 };
        }
    }
    out.height = y + 24.0;
    out
}

fn justified(entries: &[Entry], items: &[usize], w: f32, m: &Metrics) -> Vec<Row> {
    let gap_of = |n: usize| m.media_gap * n.saturating_sub(1) as f32;
    let mut rows = Vec::new();
    let mut row: Vec<usize> = Vec::new();
    let mut sum = 0.0f32;
    let flush = |row: &mut Vec<usize>, sum: &mut f32, full: bool, rows: &mut Vec<Row>| {
        if row.is_empty() {
            return;
        }
        // A full row is scaled to the width; the last one keeps the target
        // height unless it nearly fills the width anyway.
        let fits = *sum * m.media + gap_of(row.len()) >= w * 0.8;
        let fill = full || fits;
        let h = if fill { (w - gap_of(row.len())) / *sum } else { m.media };
        let height = h.round().max(1.0);
        let mut items: Vec<(usize, f32)> = row.iter().map(|&i| (i, (aspect_of(&entries[i]) * h).round().max(1.0))).collect();
        if fill {
            let total = (w - gap_of(row.len())).round();
            let drift = total - items.iter().map(|(_, iw)| iw).sum::<f32>();
            if let Some(last) = items.last_mut() {
                last.1 = (last.1 + drift).max(1.0);
            }
        }
        rows.push(Row { h: height, items });
        row.clear();
        *sum = 0.0;
    };
    for &i in items {
        row.push(i);
        sum += aspect_of(&entries[i]);
        if sum * m.media + gap_of(row.len()) >= w {
            flush(&mut row, &mut sum, true, &mut rows);
        }
    }
    flush(&mut row, &mut sum, false, &mut rows);
    rows
}

fn caption_rows(entries: &[Entry], items: &[usize], w: f32, m: &Metrics) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut row: Vec<(usize, f32)> = Vec::new();
    let mut used = 0.0;
    for &i in items {
        let e = &entries[i];
        let bx = if kind_of(e) == Kind::Glyph { m.caption_width } else { (aspect_of(e) * m.caption).round() };
        let slot = bx.max(m.caption_width);
        if !row.is_empty() && used + m.caption_gap + slot > w {
            rows.push(Row { h: m.caption, items: std::mem::take(&mut row) });
            used = 0.0;
        }
        used += if row.is_empty() { 0.0 } else { m.caption_gap } + slot;
        row.push((i, slot.min(w)));
    }
    if !row.is_empty() {
        rows.push(Row { h: m.caption, items: row });
    }
    rows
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
    fn aspects() {
        assert_eq!(aspect_of(&e("a.jpg", 1, Some((400, 200)))), 2.0);
        assert_eq!(aspect_of(&e("a.jpg", 1, Some((100, 1000)))), 0.4);
        assert_eq!(aspect_of(&e("a.jpg", 1, None)), 4.0 / 3.0);
        assert_eq!(aspect_of(&e("a.mp4", 1, None)), 16.0 / 9.0);
        assert_eq!(aspect_of(&e("a.pdf", 1, None)), 210.0 / 297.0);
        assert_eq!(aspect_of(&e("a.odp", 1, None)), 16.0 / 9.0);
        assert_eq!(aspect_of(&e("a.zip", 1, None)), 1.0);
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

    #[test]
    fn justified_rows_fill_the_width() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
        let t = noon(today);
        let v: Vec<Entry> = (0..9).map(|i| e(&format!("p{i}.jpg"), t, Some((400 + i * 50, 300)))).collect();
        let order: Vec<usize> = (0..v.len()).collect();
        let l = layout(&v, &order, 800.0, 22.0, 12.0, today);
        assert_eq!(l.cells.len(), 9);
        assert_eq!(l.heads.len(), 1);
        // Every full row ends exactly at the right edge.
        let mut rows: Vec<Vec<&Cell>> = Vec::new();
        for c in &l.cells {
            match rows.last_mut() {
                Some(r) if r[0].y == c.y => r.push(c),
                _ => rows.push(vec![c]),
            }
        }
        for r in &rows[..rows.len() - 1] {
            let last = r.last().unwrap();
            assert_eq!(last.x + last.w, 822.0);
            assert!(r.iter().all(|c| c.h == r[0].h && !c.caption));
        }
        assert!(l.hit(30.0, l.cells[0].y + 5.0).is_some_and(|c| c.idx == 0));
        assert!(l.visible(0.0, 50.0).count() < 9);
    }

    #[test]
    fn documents_get_captions_and_folders_lead() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
        let t = noon(today);
        let v = vec![e("Docs", t, None), e("Music", t, None), e("a.pdf", t, None), e("b.zip", t, None), e("c.jpg", t, None)];
        let l = layout(&v, &[0, 1, 2, 3, 4], 900.0, 0.0, 0.0, today);
        assert_eq!(l.cells[0].kind, Kind::Folder);
        assert_eq!(l.cells[1].kind, Kind::Folder);
        assert!(l.cells[2..].iter().all(|c| c.caption && c.y > l.cells[0].y));
        assert!(l.cells.iter().all(|c| c.w >= 100.0));
        // Narrow: smaller boxes.
        let n = layout(&v, &[0, 1, 2, 3, 4], 400.0, 0.0, 0.0, today);
        assert_eq!(n.cells[0].w, 84.0);
        assert_eq!(n.cells[2].h, 104.0);
    }
}
