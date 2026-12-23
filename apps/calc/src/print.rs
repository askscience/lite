//! The sheet on paper: A4 pages of what the grid shows, from A1 to the last cell or
//! chart in use. Hidden rows and columns are left out, frozen rows repeat on every page. A
//! wide sheet turns the paper, then shrinks to 60 %, then goes on over more pages.

use std::sync::Arc;

use lite_calc_core::engine::{parse_ref, MAX_COLS};
use lite_calc_core::locale::Locale;
use lite_calc_core::workbook::Workbook;
use lite_impress::floats::Floats;
use lite_impress::stage::Stage;
use lite_office::pdf::Pdf;
use lite_ui::canvas::{fill_rect, Canvas};
use lite_ui::grid::Colors;
use lite_ui::text::Text;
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
    scale: f32,
    rows: Vec<Vec<usize>>,
    cols: Vec<Vec<usize>>,
}

/// Items in order, a page's worth at a time; `each` go first on every later page.
fn split(items: &[usize], size: impl Fn(usize) -> f32, room: f32, each: &[usize]) -> Vec<Vec<usize>> {
    let head: f32 = each.iter().map(|i| size(*i)).sum();
    let mut pages: Vec<Vec<usize>> = vec![Vec::new()];
    let mut used = 0.0;
    for i in items {
        let s = size(*i);
        let page = pages.last_mut().expect("a page");
        if used + s > room && !page.is_empty() {
            // Frozen rows as tall as the page would leave no room for the rest.
            let repeat = if head < room / 2.0 { each.to_vec() } else { Vec::new() };
            used = repeat.iter().map(|i| size(*i)).sum();
            pages.push(repeat);
        }
        used += s;
        pages.last_mut().expect("a page").push(*i);
    }
    pages
}

fn plan(widths: &[f32], heights: &[f32], frozen: usize) -> Plan {
    let wide: f32 = widths.iter().sum::<f32>() * PT;
    let turned = (PAPER.1, PAPER.0);
    let fits = |p: (f32, f32)| (p.0 - 2.0 * MARGIN) / wide.max(1.0);
    let (paper, scale) = if fits(PAPER) >= 1.0 { (PAPER, 1.0) } else { (turned, fits(turned).clamp(LEAST, 1.0)) };
    let room = |side: f32| (side - 2.0 * MARGIN) / (PT * scale) + 0.5;
    let rows: Vec<usize> = (0..heights.len()).filter(|r| heights[*r] > 0.0).collect();
    let each: Vec<usize> = rows.iter().copied().filter(|r| *r < frozen).collect();
    let cols: Vec<usize> = (0..widths.len()).filter(|c| widths[*c] > 0.0).collect();
    Plan { paper, scale, rows: split(&rows, |r| heights[r], room(paper.1), &each), cols: split(&cols, |c| widths[c], room(paper.0), &[]) }
}

/// The active sheet of `wb` as a PDF.
pub fn pdf(wb: Workbook, floats: Option<Arc<Floats>>, title: &str, loc: Locale) -> Result<Vec<u8>, String> {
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
    let p = plan(&widths, &heights, s.freeze.rows as usize);
    if p.rows.len() * p.cols.len() > PAGES_MAX {
        return Err(format!("{} > {PAGES_MAX}", p.rows.len() * p.cols.len()));
    }
    let gray = |v: u8| Color::from_rgba8(v, v, v, 255);
    let k = Colors { ground: Color::WHITE, ink: gray(20), muted: gray(110), line: gray(205), head: gray(240), accent: gray(20) };
    let mut text = Text::new();
    let mut out = Pdf::new(title);
    // One of the grid's pixels in the picture's.
    let z = DPI / 72.0 * PT * p.scale;
    let paper = (p.paper.0 / (PT * p.scale), p.paper.1 / (PT * p.scale));
    let edge = MARGIN / (PT * p.scale);
    for page_rows in &p.rows {
        for page_cols in &p.cols {
            let mut pm = Pixmap::new((paper.0 * z).round() as u32, (paper.1 * z).round() as u32).ok_or("no memory for a page")?;
            pm.fill(Color::WHITE);
            let mut cv = Canvas::scaled(pm.as_mut(), 0, 0, paper.0.ceil() as u32, paper.1.ceil() as u32, z);
            let starts = |items: &[usize], size: &[f32]| -> Vec<f32> {
                items.iter().scan(edge, |at, i| { let was = *at; *at += size[*i]; Some(was) }).collect()
            };
            let (ys, xs) = (starts(page_rows, &heights), starts(page_cols, &widths));
            let right = page_cols.last().map_or(edge, |c| xs[xs.len() - 1] + widths[*c]);
            let low = page_rows.last().map_or(edge, |r| ys[ys.len() - 1] + heights[*r]);
            for y in ys.iter().chain([&low]) {
                fill_rect(&mut cv, edge - 1.0, y - 1.0, right - edge + 1.0, 1.0, k.line);
            }
            for x in xs.iter().chain([&right]) {
                fill_rect(&mut cv, x - 1.0, edge - 1.0, 1.0, low - edge + 1.0, k.line);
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
                    let q = (x.0, y.0, x.1, y.1);
                    fill_rect(&mut cv, q.0, q.1, q.2 - 1.0, q.3 - 1.0, Color::WHITE);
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
                    if shown.align == 0 && !shown.look.as_ref().is_some_and(|l| l.wrap) {
                        room += page_cols[n + 1..].iter().take_while(|c| d.shown(*r, **c).text.is_empty()).map(|c| widths[*c]).sum::<f32>();
                    }
                    view::cell(&mut cv, &mut text, &k, (*x, *y, widths[*c], heights[*r]), &shown, CELL_TEXT, 1.0, room);
                }
            }
            // Where the corner of a cell would be, from the first row and column of the page.
            let from = |i: usize, items: &[usize], at: &[f32], size: &[f32]| -> f32 {
                let k = items.iter().rposition(|x| *x <= i).filter(|k| items[*k] == i || *k + 1 == items.len());
                match k {
                    Some(k) => at[k] + size[items[k]..i.max(items[k])].iter().sum::<f32>(),
                    None => at[at.len() - 1] - size[i.min(items[items.len() - 1])..items[items.len() - 1]].iter().sum::<f32>(),
                }
            };
            for (r0, c0, id, b) in &drawn {
                let at = (from(*c0, page_cols, &xs, &widths), from(*r0, page_rows, &ys, &heights));
                if let Some(all) = floats.as_ref().filter(|_| at.0 + b[0] < right && at.1 + b[1] < low && at.0 + b[0] + b[2] > edge && at.1 + b[1] + b[3] > edge) {
                    all.paint(&mut stage, &mut cv, &mut text, *id, b.map(f64::from), at, 1.0);
                }
            }
            for (r0, c0, ch) in &charts {
                let q = (from(*c0, page_cols, &xs, &widths), from(*r0, page_rows, &ys, &heights), ch.width as f32, ch.height as f32);
                if q.0 < right && q.1 < low && q.0 + q.2 > edge && q.1 + q.3 > edge {
                    view::chart(&mut cv, &mut text, &mut d, ch, q, &k, 1.0);
                }
            }
            out.page(&pm, p.paper.0, p.paper.1)?;
        }
    }
    Ok(out.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paper_turns_shrinks_and_splits() {
        let p = plan(&[100.0; 5], &[24.0; 10], 0);
        assert_eq!((p.paper, p.scale, p.rows.len(), p.cols.len()), (PAPER, 1.0, 1, 1));
        let p = plan(&[100.0; 9], &[24.0; 10], 0);
        assert_eq!((p.paper, p.scale, p.cols.len()), ((842.0, 595.0), 1.0, 1));
        let p = plan(&[100.0; 40], &[24.0; 10], 0);
        assert_eq!(p.scale, LEAST);
        assert_eq!(p.cols.iter().flatten().copied().collect::<Vec<_>>(), (0..40).collect::<Vec<_>>());
        // Hidden rows take no place, the frozen one repeats.
        let mut h = vec![24.0; 100];
        h[3] = 0.0;
        let p = plan(&[100.0; 2], &h, 1);
        assert!(p.rows.len() > 2 && p.rows.iter().all(|r| r[0] == 0 && !r.contains(&3)));
        assert_eq!(p.rows.iter().map(|r| r.len()).sum::<usize>(), 99 + p.rows.len() - 1);
    }

    #[test]
    fn a_sheet_prints_with_its_chart() {
        let mut wb = Workbook::default();
        for i in 1..90 {
            wb.sheets[0].cells.insert(format!("A{i}"), format!("Row {i}"));
            wb.sheets[0].cells.insert(format!("B{i}"), format!("{}", i * 3));
        }
        wb.sheets[0].charts.push(lite_calc_core::workbook::Chart { id: "c1".into(), kind: "column".into(), range: "A1:B6".into(), anchor: "D50".into(), width: 300, height: 200, ..Default::default() });
        let b = pdf(wb, None, "Rows", Locale::of("en", "TRUE", "FALSE")).unwrap();
        if let Some(p) = std::env::var_os("LITE_CALC_PDF") {
            std::fs::write(p, &b).unwrap();
        }
        assert!(b.starts_with(b"%PDF-1.4") && b.ends_with(b"%%EOF\n"));
        assert!(b.windows(13).filter(|w| w == b"/Type /Page /").count() >= 2);
    }
}
