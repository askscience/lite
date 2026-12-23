//! The sheet on paper: A4 pages of what the grid shows, from A1 to the last cell or
//! chart in use. Hidden rows and columns are left out, frozen rows repeat on every page. A
//! wide sheet turns the paper, then shrinks to 60 %, then goes on over more pages. A file
//! that says what paper it goes on is printed as it says ([`Paper`]).

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use lite_calc_core::engine::{col_name, parse_ref, MAX_COLS};
use lite_calc_core::locale::Locale;
use lite_calc_core::setup::{Band, Letters, Paper, What as Said};
use lite_calc_core::workbook::Workbook;
use lite_impress::floats::Floats;
use lite_impress::stage::Stage;
use lite_office::pdf::Pdf;
use lite_ui::canvas::{fill_rect, Canvas};
use lite_ui::grid::Colors;
use lite_ui::text::{Text, Weight};
use lite_ui::tiny_skia::{Color, Pixmap};

use crate::doc::Doc;
use crate::view::{self, CELL_TEXT};

const PAPER: (f32, f32) = (595.0, 842.0);
const MARGIN: f32 = 36.0;
/// Points in one of the grid's pixels.
const PT: f32 = 0.75;
const LEAST: f32 = 0.6;
const DPI: f32 = 200.0;
const PAGES_MAX: usize = 500;

/// Which rows and columns go on which page.
#[derive(Debug, PartialEq)]
struct Plan {
    paper: (f32, f32),
    /// Left, top, right and bottom, in points.
    edge: [f32; 4],
    scale: f32,
    /// The rows and the columns of each page.
    pages: Vec<(Vec<usize>, Vec<usize>)>,
}

/// What is printed of a sheet: rows and columns that show, and those on every page.
struct What<'a> {
    widths: &'a [f32],
    heights: &'a [f32],
    areas: Vec<(Range<usize>, Range<usize>)>,
    each_rows: Range<usize>,
    each_cols: Range<usize>,
    breaks: (&'a BTreeSet<u32>, &'a BTreeSet<u32>),
}

/// Items in order, a page's worth at a time; `each` go first on every page after them.
fn split(items: &[usize], size: &[f32], room: f32, each: &Range<usize>, breaks: Option<&BTreeSet<u32>>) -> Vec<Vec<usize>> {
    let each: Vec<usize> = each.clone().filter(|i| size.get(*i).is_some_and(|s| *s > 0.0)).collect();
    let head: f32 = each.iter().map(|i| size[*i]).sum();
    // Lines as tall as the page would leave no room for the rest.
    let begin = |i: usize| if head < room / 2.0 && each.last().is_some_and(|l| *l < i) { (each.clone(), head) } else { (Vec::new(), 0.0) };
    let Some(first) = items.first() else { return vec![Vec::new()] };
    let (page, mut used) = begin(*first);
    let mut own = 0;
    let mut pages = vec![page];
    for i in items {
        let s = size[*i];
        if own > 0 && (used + s > room || breaks.is_some_and(|b| b.contains(&(*i as u32)))) {
            let (page, head) = begin(*i);
            pages.push(page);
            (used, own) = (head, 0);
        }
        used += s;
        own += 1;
        pages.last_mut().expect("a page").push(*i);
    }
    pages
}

const HEADS: (f32, f32) = (44.0, 24.0);

fn plan(w: &What, own: Option<&Paper>) -> Plan {
    let shows = |r: &Range<usize>, size: &[f32]| -> Vec<usize> { r.clone().filter(|i| size.get(*i).is_some_and(|s| *s > 0.0)).collect() };
    let parts: Vec<(Vec<usize>, Vec<usize>)> = w.areas.iter().map(|(r, c)| (shows(r, w.heights), shows(c, w.widths))).collect();
    let pt = |mm: f32| mm * 72.0 / 25.4;
    let (paper, edge) = own.map_or((PAPER, [MARGIN; 4]), |p| ((pt(p.size.0).max(72.0), pt(p.size.1).max(72.0)), p.margins.map(pt)));
    let heads = if own.is_some_and(|p| p.heads) { HEADS } else { (0.0, 0.0) };
    let on = |paper: (f32, f32), scale: f32, broken: bool| -> Vec<(Vec<Vec<usize>>, Vec<Vec<usize>>)> {
        let room = |side: f32, a: f32, b: f32, head: f32| ((side - a - b).max(20.0) / (PT * scale) + 0.5 - head).max(1.0);
        let (wide, high) = (room(paper.0, edge[0], edge[2], heads.0), room(paper.1, edge[1], edge[3], heads.1));
        parts.iter().map(|(r, c)| (split(r, w.heights, high, &w.each_rows, broken.then_some(w.breaks.0)), split(c, w.widths, wide, &w.each_cols, broken.then_some(w.breaks.1)))).collect()
    };
    let Some(p) = own else {
        // By itself: a wide sheet turns the paper, then shrinks.
        let wide: f32 = parts.iter().map(|(_, c)| c.iter().map(|c| w.widths[*c]).sum::<f32>()).fold(1.0, f32::max) * PT;
        let turned = (PAPER.1, PAPER.0);
        let fits = |p: (f32, f32)| (p.0 - 2.0 * MARGIN) / wide;
        let (paper, scale) = if fits(PAPER) >= 1.0 { (PAPER, 1.0) } else { (turned, fits(turned).clamp(LEAST, 1.0)) };
        let pages = on(paper, scale, true).into_iter().flat_map(|(rows, cols)| rows.into_iter().flat_map(move |r| cols.clone().into_iter().map(move |c| (r.clone(), c)))).collect();
        return Plan { paper, edge, scale, pages };
    };
    let scale = match (p.fit, p.scale) {
        (Some((x, y)), _) => {
            let fits = |s: u32| {
                let all = on(paper, s as f32 / 100.0, false);
                (x == 0 || all.iter().all(|a| a.1.len() <= x as usize)) && (y == 0 || all.iter().all(|a| a.0.len() <= y as usize))
            };
            // The largest that does.
            let (mut lo, mut hi) = (10, 100);
            while lo < hi {
                let mid = (lo + hi + 1) / 2;
                (lo, hi) = if fits(mid) { (mid, hi) } else { (lo, mid - 1) };
            }
            lo as f32 / 100.0
        }
        (_, Some(s)) => s as f32 / 100.0,
        _ => 1.0,
    };
    let mut pages = Vec::new();
    for (rows, cols) in on(paper, scale, p.fit.is_none()) {
        let (a, b) = if p.across { (rows.len(), cols.len()) } else { (cols.len(), rows.len()) };
        for i in 0..a {
            for j in 0..b {
                let (r, c) = if p.across { (i, j) } else { (j, i) };
                pages.push((rows[r].clone(), cols[c].clone()));
            }
        }
    }
    Plan { paper, edge, scale, pages }
}

/// What the words above and below pages stand for.
struct Words {
    page: u32,
    pages: usize,
    date: String,
    time: String,
    file: String,
    folder: String,
    sheet: String,
    /// The usual letters.
    size: f32,
    font: String,
}

/// Writes `b` from `y` down, or up to it; `u`: units for a point.
fn band(cv: &mut Canvas, text: &mut Text, b: &Band, w: &Words, (x0, x1): (f32, f32), y: f32, above: bool, u: f32) {
    for (i, part) in b.iter().enumerate() {
        let mut lines: Vec<Vec<(String, &Letters)>> = vec![Vec::new()];
        for p in part {
            let said = match &p.what {
                Said::Text(t) => t.clone(),
                Said::Page => w.page.to_string(),
                Said::Pages => w.pages.to_string(),
                Said::Date => w.date.clone(),
                Said::Time => w.time.clone(),
                Said::File => w.file.clone(),
                Said::Folder => w.folder.clone(),
                Said::Sheet => w.sheet.clone(),
            };
            for (n, l) in said.split('\n').enumerate() {
                if n > 0 {
                    lines.push(Vec::new());
                }
                lines.last_mut().expect("a line").push((l.replace('\t', "    "), &p.look));
            }
        }
        let size = |l: &Letters| l.size.unwrap_or(w.size) * u;
        let high = |l: &[(String, &Letters)]| l.iter().map(|r| size(r.1)).fold(0.0, f32::max).max(if l.is_empty() { w.size * u } else { 0.0 }) * 1.22;
        let mut at = if above { y } else { y - lines.iter().map(|l| high(l)).sum::<f32>() };
        for l in &lines {
            let face = |k: &Letters| Weight::of(k.font.as_deref().unwrap_or(&w.font), k.b, k.i);
            let small = |k: &Letters| size(k) * if k.raised == 0 { 1.0 } else { 0.6 };
            let wide: f32 = l.iter().map(|(t, k)| text.width(t, small(k), face(k))).sum();
            let mut x = match i {
                0 => x0,
                1 => (x0 + x1 - wide) / 2.0,
                _ => x1 - wide,
            };
            let base = at + high(l) * 0.8;
            for (t, k) in l {
                let ink = crate::view::hex(&k.color).unwrap_or(Color::BLACK);
                let y = base - f32::from(k.raised) * size(k) * if k.raised > 0 { 0.35 } else { 0.12 };
                let end = text.draw(cv, t, x, y, small(k), face(k), ink);
                for (on, up) in [(k.u, -0.12), (k.s, 0.3)] {
                    if on {
                        fill_rect(cv, x, y - small(k) * up, end - x, (small(k) / 14.0).max(0.5), ink);
                    }
                }
                x = end;
            }
            at += high(l);
        }
    }
}

/// The active sheet of `wb` as a PDF.
pub fn pdf(wb: Workbook, floats: Option<Arc<Floats>>, title: &str, path: Option<&Path>, loc: Locale) -> Result<Vec<u8>, String> {
    let _paper = lite_ui::theme::unscaled();
    let mut d = Doc::new(wb, title, loc);
    let s = d.sheet().clone();
    let (own_w, (own_h, hidden)) = (d.widths(), d.heights());
    let width = |c: usize| own_w.get(&c).copied().unwrap_or(crate::COL_W);
    let height = |r: usize| own_h.get(&r).copied().unwrap_or(crate::ROW_H);
    let (rows, cols) = s.used_extent();
    let (mut rows, mut cols) = ((rows as usize).max(1), (cols as usize).max(1));
    // Charts, pictures and shapes reach over cells of their own.
    let reach = |from: usize, len: f32, size: &dyn Fn(usize) -> f32, max: usize| {
        let (mut n, mut left) = (from, len);
        while left > 0.0 && n < max {
            left -= size(n);
            n += 1;
        }
        n
    };
    let mut drawn = Vec::new();
    for f in s.extras.floats.iter().filter(|_| floats.is_some()) {
        let Some(b) = f.now(&s, &hidden) else { continue };
        let (r0, c0) = (f.at.row as usize - 1, f.at.col as usize);
        rows = rows.max(reach(r0, b[1] + b[3], &height, s.rows as usize));
        cols = cols.max(reach(c0, b[0] + b[2], &width, MAX_COLS as usize));
        drawn.push((r0, c0, f.id, b));
    }
    let mut stage = Stage::default();
    let mut charts = Vec::new();
    for ch in &s.charts {
        let Some(p) = parse_ref(&ch.anchor) else { continue };
        let (r0, c0) = (p.row as usize - 1, p.col as usize);
        rows = rows.max(reach(r0, ch.height as f32, &height, s.rows as usize));
        cols = cols.max(reach(c0, ch.width as f32, &width, MAX_COLS as usize));
        charts.push((r0, c0, ch.clone()));
    }
    let widths: Vec<f32> = (0..cols).map(width).collect();
    let heights: Vec<f32> = (0..rows).map(height).collect();
    let (own, up) = (s.setup.paper.as_ref(), &s.setup);
    let range = |r: Option<(u32, u32)>| r.map_or(0..0, |r| r.0 as usize..r.1 as usize + 1);
    // What the file wants printed goes on past what is in use only where it says so.
    let mut areas: Vec<_> = up.areas.iter().map(|(a, b)| (a.row as usize - 1..(b.row as usize).min(rows), a.col as usize..(b.col as usize + 1).min(cols))).filter(|a| !a.0.is_empty() && !a.1.is_empty()).collect();
    if areas.is_empty() {
        areas.push((0..rows, 0..cols));
    }
    let each_rows = if own.is_none() && up.each_rows.is_none() { 0..s.freeze.rows as usize } else { range(up.each_rows) };
    let p = plan(&What { widths: &widths, heights: &heights, areas, each_rows, each_cols: range(up.each_cols), breaks: (&up.row_breaks, &up.col_breaks) }, own);
    if p.pages.len() > PAGES_MAX {
        return Err(format!("{} > {PAGES_MAX}", p.pages.len()));
    }
    let now = lite_office::files::now();
    let clock = |f: &str| lite_office::files::local_time(now, f);
    let day = |f: &str| clock(f).parse::<i64>().unwrap_or(1);
    let mut words = Words {
        page: 0,
        pages: p.pages.len(),
        date: loc.date(lite_calc_core::numfmt::serial_from_ymd(day("%Y"), day("%m"), day("%d"))),
        time: clock("%H:%M"),
        file: path.and_then(Path::file_name).map_or(title.to_string(), |n| n.to_string_lossy().into_owned()),
        folder: path.and_then(Path::parent).map_or(String::new(), |d| format!("{}/", d.display())),
        sheet: s.name.clone(),
        size: d.wb.font.as_ref().map_or(10.0, |f| f.1),
        font: d.wb.font.as_ref().map_or(String::new(), |f| f.0.clone()),
    };
    let (lines, heads, middle) = own.map_or((true, false, (false, false)), |p| (p.grid, p.heads, p.middle));
    let gray = |v: u8| Color::from_rgba8(v, v, v, 255);
    let k = Colors { ground: Color::WHITE, ink: gray(20), muted: gray(110), line: gray(205), head: gray(240), accent: gray(20) };
    let mut text = Text::new();
    let mut out = Pdf::new(title);
    // One of the grid's pixels in the picture's.
    let z = DPI / 72.0 * PT * p.scale;
    let paper = (p.paper.0 / (PT * p.scale), p.paper.1 / (PT * p.scale));
    let edge = p.edge.map(|e| e / (PT * p.scale));
    for (n, (page_rows, page_cols)) in p.pages.iter().enumerate() {
            let mut pm = Pixmap::new((paper.0 * z).round() as u32, (paper.1 * z).round() as u32).ok_or("no memory for a page")?;
            pm.fill(Color::WHITE);
            let mut cv = Canvas::scaled(pm.as_mut(), 0, 0, paper.0.ceil() as u32, paper.1.ceil() as u32, z);
            let head = if heads { HEADS } else { (0.0, 0.0) };
            let all = (page_cols.iter().map(|c| widths[*c]).sum::<f32>() + head.0, page_rows.iter().map(|r| heights[*r]).sum::<f32>() + head.1);
            let first = |on: bool, side: f32, a: f32, b: f32, all: f32| a + if on { ((side - a - b - all) / 2.0).max(0.0) } else { 0.0 };
            let left = first(middle.0, paper.0, edge[0], edge[2], all.0) + head.0;
            let top = first(middle.1, paper.1, edge[1], edge[3], all.1) + head.1;
            let starts = |items: &[usize], size: &[f32], from: f32| -> Vec<f32> {
                items.iter().scan(from, |at, i| { let was = *at; *at += size[*i]; Some(was) }).collect()
            };
            let (ys, xs) = (starts(page_rows, &heights, top), starts(page_cols, &widths, left));
            let right = page_cols.last().map_or(left, |c| xs[xs.len() - 1] + widths[*c]);
            let low = page_rows.last().map_or(top, |r| ys[ys.len() - 1] + heights[*r]);
            // On a sheet that runs to the left the first column is on the right.
            let turn = |x: f32, w: f32| if up.leftward { paper.0 - edge[2] - (x - edge[0]) - w } else { x };
            if lines || heads {
                for y in ys.iter().chain([&low]).filter(|_| lines) {
                    fill_rect(&mut cv, turn(left - 1.0, right - left + 1.0), y - 1.0, right - left + 1.0, 1.0, k.line);
                }
                for x in xs.iter().chain([&right]).filter(|_| lines) {
                    fill_rect(&mut cv, turn(x - 1.0, 1.0), top - 1.0, 1.0, low - top + 1.0, k.line);
                }
                for (c, x) in page_cols.iter().zip(&xs).filter(|_| heads) {
                    text.draw_center(&mut cv, &col_name(*c as u32), turn(*x, widths[*c]) + widths[*c] / 2.0, top - 8.0, 11.5, Weight::Regular, k.muted);
                }
                for (r, y) in page_rows.iter().zip(&ys).filter(|_| heads) {
                    text.draw_center(&mut cv, &(r + 1).to_string(), turn(left - head.0, head.0) + head.0 / 2.0, y + heights[*r] / 2.0 + 4.0, 11.5, Weight::Regular, k.muted);
                }
            }
            let span = |lo: usize, hi: usize, items: &[usize], at: &[f32], size: &[f32]| -> Option<(f32, f32)> {
                let mut on = items.iter().zip(at).filter(|(i, _)| (lo..=hi).contains(*i));
                let first = on.next()?;
                let last = on.next_back().unwrap_or(first);
                Some((*first.1, last.1 + size[*last.0] - first.1))
            };
            let mut over = Vec::new();
            for (a, b) in &s.merged {
                let (r0, c0) = (a.row as usize - 1, a.col as usize);
                if let (Some(y), Some(x)) = (span(r0, b.row as usize - 1, page_rows, &ys, &heights), span(c0, b.col as usize, page_cols, &xs, &widths)) {
                    let q = (turn(x.0, x.1), y.0, x.1, y.1);
                    if lines {
                        fill_rect(&mut cv, q.0, q.1, q.2 - 1.0, q.3 - 1.0, Color::WHITE);
                    }
                    view::cell(&mut cv, &mut text, &k, q, &d.shown(r0, c0), CELL_TEXT, 1.0, q.2);
                    over.push((r0..b.row as usize, c0..=b.col as usize));
                }
            }
            for (r, y) in page_rows.iter().zip(&ys) {
                for (n, (c, x)) in page_cols.iter().zip(&xs).enumerate() {
                    if over.iter().any(|(rows, cols)| rows.contains(r) && cols.contains(c)) {
                        continue;
                    }
                    let shown = d.shown(*r, *c);
                    if shown.is_bare() {
                        continue;
                    }
                    // A long text runs on over the empty cells after it.
                    let mut room = widths[*c];
                    if !up.leftward && shown.align == 0 && !shown.look.as_ref().is_some_and(|l| l.wrap) {
                        room += page_cols[n + 1..].iter().take_while(|c| d.shown(*r, **c).text.is_empty()).map(|c| widths[*c]).sum::<f32>();
                    }
                    view::cell(&mut cv, &mut text, &k, (turn(*x, widths[*c]), *y, widths[*c], heights[*r]), &shown, CELL_TEXT, 1.0, room);
                }
            }
            // Where the corner of a cell would be, from the first row and column of the page.
            let from = |i: usize, items: &[usize], at: &[f32], size: &[f32]| -> f32 {
                let k = items.iter().rposition(|x| *x <= i).filter(|k| items[*k] == i || *k + 1 == items.len());
                let Some(end) = items.last().copied() else { return 0.0 };
                match k {
                    Some(k) => at[k] + size[items[k]..i.max(items[k])].iter().sum::<f32>(),
                    None => at[at.len() - 1] - size[i.min(end)..end].iter().sum::<f32>(),
                }
            };
            for (r0, c0, id, b) in &drawn {
                let at = (from(*c0, page_cols, &xs, &widths), from(*r0, page_rows, &ys, &heights));
                if let Some(all) = floats.as_ref().filter(|_| at.0 + b[0] < right && at.1 + b[1] < low && at.0 + b[0] + b[2] > left && at.1 + b[1] + b[3] > top) {
                    all.paint(&mut stage, &mut cv, &mut text, *id, b.map(f64::from), (turn(at.0 + b[0], b[2]) - b[0], at.1), 1.0);
                }
            }
            for (r0, c0, ch) in &charts {
                let q = (from(*c0, page_cols, &xs, &widths), from(*r0, page_rows, &ys, &heights), ch.width as f32, ch.height as f32);
                if q.0 < right && q.1 < low && q.0 + q.2 > left && q.1 + q.3 > top {
                    let q = (turn(q.0, q.2), q.1, q.2, q.3);
                    view::chart(&mut cv, &mut text, &mut d, ch, q, &k, 1.0);
                }
            }
            if !drawn.is_empty() || !charts.is_empty() {
                // What goes on over the next page does not reach the margins.
                let (a, b) = (left - head.0 - 1.0, top - head.1 - 1.0);
                for (x, y, w, h) in [(0.0, 0.0, paper.0, b), (0.0, low + 1.0, paper.0, paper.1 - low), (0.0, 0.0, a, paper.1), (right + 1.0, 0.0, (paper.0 - right).max(0.0) + a, paper.1)] {
                    fill_rect(&mut cv, turn(x, w), y, w, h, Color::WHITE);
                }
            }
            if let Some(own) = own {
                // The words are of their own size.
                words.page = own.first.unwrap_or(1) + n as u32;
                let u = 1.0 / (PT * p.scale);
                for (above, y) in [(true, own.head), (false, own.foot)] {
                    let y = y * 72.0 / 25.4 * u;
                    if let Some(b) = own.band(above, n == 0, words.page) {
                        band(&mut cv, &mut text, b, &words, (edge[0], paper.0 - edge[2]), if above { y } else { paper.1 - y }, above, u);
                    }
                }
            }
            out.page(&pm, p.paper.0, p.paper.1)?;
    }
    Ok(out.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all<'a>(widths: &'a [f32], heights: &'a [f32], frozen: usize, none: &'a BTreeSet<u32>) -> What<'a> {
        What { widths, heights, areas: vec![(0..heights.len(), 0..widths.len())], each_rows: 0..frozen, each_cols: 0..0, breaks: (none, none) }
    }

    #[test]
    fn paper_turns_shrinks_and_splits() {
        let none = BTreeSet::new();
        let p = plan(&all(&[100.0; 5], &[24.0; 10], 0, &none), None);
        assert_eq!((p.paper, p.scale, p.pages.len()), (PAPER, 1.0, 1));
        let p = plan(&all(&[100.0; 9], &[24.0; 10], 0, &none), None);
        assert_eq!((p.paper, p.scale, p.pages.len()), ((842.0, 595.0), 1.0, 1));
        let p = plan(&all(&[100.0; 40], &[24.0; 10], 0, &none), None);
        assert_eq!(p.scale, LEAST);
        assert_eq!(p.pages.iter().flat_map(|p| p.1.clone()).collect::<Vec<_>>(), (0..40).collect::<Vec<_>>());
        // Hidden rows take no place, the frozen one repeats.
        let mut h = vec![24.0; 100];
        h[3] = 0.0;
        let p = plan(&all(&[100.0; 2], &h, 1, &none), None);
        assert!(p.pages.len() > 2 && p.pages.iter().all(|p| p.0[0] == 0 && !p.0.contains(&3)));
        assert_eq!(p.pages.iter().map(|p| p.0.len()).sum::<usize>(), 99 + p.pages.len() - 1);
    }

    #[test]
    fn a_file_says_how_it_is_printed() {
        let (none, breaks) = (BTreeSet::new(), BTreeSet::from([5]));
        let (w, h) = ([100.0; 20], [30.0; 60]);
        let paper = |f: fn(&mut Paper)| { let mut p = Paper::default(); f(&mut p); p };
        let count = |p: &Paper| plan(&all(&w, &h, 0, &none), Some(p)).pages.len();
        assert_eq!(count(&paper(|_| ())), 9);
        assert_eq!(count(&paper(|p| p.fit = Some((1, 0)))), 1);
        assert_eq!(count(&paper(|p| p.scale = Some(50))), 2);
        // Down before across, unless it says otherwise.
        let p = plan(&all(&w, &h, 0, &none), Some(&paper(|_| ())));
        assert!(p.pages[1].0[0] > 0 && p.pages[1].1[0] == 0);
        let p = plan(&all(&w, &h, 0, &none), Some(&paper(|p| p.across = true)));
        assert!(p.pages[1].0[0] == 0 && p.pages[1].1[0] > 0);
        // An area with a break in it, and lines before it on both its pages.
        let what = What { areas: vec![(3..8, 0..2)], each_rows: 0..1, breaks: (&breaks, &none), ..all(&w, &h, 0, &none) };
        let p = plan(&what, Some(&paper(|_| ())));
        assert_eq!(p.pages.iter().map(|p| p.0.clone()).collect::<Vec<_>>(), [vec![0, 3, 4], vec![0, 5, 6, 7]]);
    }

    #[test]
    fn a_page_has_words_above_and_below() {
        let mut wb = Workbook::default();
        wb.sheets[0].cells.insert("A1".into(), "x".into());
        let words = |t: Said| vec![lite_calc_core::setup::Piece { what: t, look: Letters { u: true, raised: 1, ..Default::default() } }];
        wb.sheets[0].setup.leftward = true;
        wb.sheets[0].setup.paper = Some(Paper { size: (100.0, 80.0), heads: true, grid: true, middle: (true, true), above: [Some([words(Said::Text("Left\nlow".into())), words(Said::Sheet), words(Said::Page)]), None, None], ..Default::default() });
        let b = pdf(wb, None, "Words", Some(Path::new("/tmp/words.ods")), Locale::of("en", "TRUE", "FALSE")).unwrap();
        if let Some(p) = std::env::var_os("LITE_CALC_PDF") {
            std::fs::write(Path::new(&p).with_extension("2.pdf"), &b).unwrap();
        }
        assert_eq!(b.windows(13).filter(|w| w == b"/Type /Page /").count(), 1);
    }

    #[test]
    fn a_sheet_prints_with_its_chart() {
        let mut wb = Workbook::default();
        for i in 1..90 {
            wb.sheets[0].cells.insert(format!("A{i}"), format!("Row {i}"));
            wb.sheets[0].cells.insert(format!("B{i}"), format!("{}", i * 3));
        }
        wb.sheets[0].charts.push(lite_calc_core::workbook::Chart { id: "c1".into(), kind: "column".into(), range: "A1:B6".into(), anchor: "D50".into(), width: 300, height: 200, ..Default::default() });
        let b = pdf(wb, None, "Rows", None, Locale::of("en", "TRUE", "FALSE")).unwrap();
        if let Some(p) = std::env::var_os("LITE_CALC_PDF") {
            std::fs::write(p, &b).unwrap();
        }
        assert!(b.starts_with(b"%PDF-1.4") && b.ends_with(b"%%EOF\n"));
        assert!(b.windows(13).filter(|w| w == b"/Type /Page /").count() >= 2);
    }
}
