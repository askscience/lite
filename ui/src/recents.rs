//! The content of a "recent files" desktop widget, shared by the apps that open
//! documents (Word, Calc, Impress, PDF, the editor): the latest file large, with a
//! sheet that shows how it begins where there is room, the ones before it in rows.
//!
//! * 2x2: the latest file's name, two more files;
//! * 4x2: its first page at the left, standing on the card's edge; the name and the
//!   other files beside it;
//! * 4x4: the name, a wide sheet, the other files under it in two columns.
//!
//! ```ignore
//! let rec = Recents::layout(&text, card, (item.w, item.h), files.len(), true);
//! rec.paint(cv, &mut text, icon, empty_message, &|k| (name(k), when(k)), hover);
//! if let Some(r) = rec.page {
//!     recents::sheet(cv, r); // then the page itself, a device-size picture or text
//! }
//! match rec.hit(card, x, y) { Some(Hit::File(k)) => open(k), .. }
//! ```

use crate::canvas::{fill_circle, fill_rrect, shadow, Canvas};
use crate::color::{fade, over};
use crate::geom::{inside, R};
use crate::icons::{self, IconFn};
use crate::text::{Text, Weight};
use crate::theme;
use crate::widget::{self, Art, EmptyBox};

/// The corners of a sheet.
pub const SHEET_R: f32 = 8.0;
const PLUS: f32 = 30.0;
const SLIDE: f32 = 9.0 / 16.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    /// The card itself: the app.
    Card,
    /// The +: a new document.
    New,
    File(usize),
}

/// Where everything goes, for a number of files and a size.
#[derive(Clone, Debug, Default)]
pub struct Recents {
    /// The sheet of the latest file.
    pub page: Option<R>,
    /// Its name and the line under it.
    pub title: Option<R>,
    pub plus: Option<R>,
    pub rows: Vec<(usize, R)>,
    pub empty: Option<EmptyBox>,
    size: f32,
}

impl Recents {
    /// `slide`: the pages are wide (16:9), so the sheet is too.
    pub fn layout(text: &Text, card: R, (cw, ch): (i32, i32), n: usize, plus: bool, slide: bool) -> Recents {
        let b = widget::body(card);
        let mut out = Recents { plus: plus.then_some((b.0 + b.2 - PLUS + 4.0, b.1 - 4.0, PLUS, PLUS)), ..Recents::default() };
        if n == 0 {
            out.empty = Some(widget::empty_layout(text, b, None));
            return out;
        }
        let (wide, tall) = (cw >= 4, ch >= 4);
        out.size = if !wide { 16.0 } else if tall { 22.0 } else { 18.0 };
        let mut area = b;
        if wide && !tall {
            let pw = (b.2 * if slide { 0.44 } else { 0.31 }).round();
            let ph = card.1 + card.3 - b.1;
            out.page = Some((b.0, b.1, pw, if slide { (pw * SLIDE).round() } else { ph }));
            area = (b.0 + pw + 18.0, b.1, b.2 - pw - 18.0, b.3);
        }
        let lines = if tall { 1.0 } else { 2.0 };
        let th = lines * line(out.size) + theme::line(18.0);
        out.title = Some((area.0, area.1, area.2 - if plus { PLUS } else { 0.0 }, th));
        let mut y = area.1 + th + 8.0;
        let bottom = b.1 + b.3;
        let cols = if tall && wide { 2 } else { 1 };
        let left = n - 1;
        if tall && wide {
            // Two lines of rows at most, three under a wide page; the sheet has what
            // they leave.
            let rows = left.div_ceil(cols).min(if slide { 3 } else { 2 }) as f32;
            let foot = if rows > 0.0 { rows * (widget::ROW_H + widget::ROW_GAP) + 6.0 } else { 0.0 };
            y += 2.0;
            let ph = (bottom - foot - y).max(0.0);
            let ph = if slide { ph.min((area.2 * SLIDE).round()) } else { ph };
            out.page = Some((area.0, y, area.2, ph));
            y += ph + 6.0 + widget::ROW_GAP;
        }
        let gap = 12.0;
        let w = ((area.2 - gap * (cols - 1) as f32) / cols as f32).floor();
        let rows = if left == 0 || bottom - y < widget::ROW_H - 1.0 { 0 } else { widget::fit_rows(std::iter::repeat_n(widget::ROW_H, left.div_ceil(cols)), widget::ROW_GAP, bottom - y) };
        for k in 0..(rows * cols).min(left) {
            let r = (area.0 + (k % cols) as f32 * (w + gap), y + (k / cols) as f32 * (widget::ROW_H + widget::ROW_GAP), w, widget::ROW_H);
            out.rows.push((k + 1, r));
        }
        out
    }

    pub fn hit(&self, card: R, x: f32, y: f32) -> Option<Hit> {
        if self.plus.is_some_and(|r| inside(r, x, y)) {
            return Some(Hit::New);
        }
        if self.page.into_iter().chain(self.title).any(|r| inside(r, x, y)) {
            return Some(Hit::File(0));
        }
        self.rows.iter().find(|(_, r)| inside(*r, x, y)).map(|(k, _)| Hit::File(*k)).or(inside(card, x, y).then_some(Hit::Card))
    }

    /// Paints all but the sheet. `file(k)` gives the name of file `k` and the line
    /// under it.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, icon: IconFn, empty: &str, file: &dyn Fn(usize) -> (String, String), hover: Option<Hit>) {
        let th = theme::current();
        let (fg, muted, tint) = (th.color("palette.text"), th.color("palette.muted"), widget::tint());
        if let Some(e) = &self.empty {
            widget::empty(cv, text, e, icon, empty, None, false);
        }
        if let Some(t) = self.title {
            let (name, sub) = file(0);
            let lh = line(self.size);
            let max = if t.3 > 1.5 * lh + theme::line(18.0) { 2 } else { 1 };
            let color = if hover == Some(Hit::File(0)) { tint } else { fg };
            let n = widget::lines(cv, text, &name, t.0, t.1 + self.size * 0.9, t.2, self.size, lh, Weight::Medium, color, max);
            text.draw_fit(cv, &sub, t.0, (t.1 + self.size * 0.9 + (n.max(1) - 1) as f32 * lh + theme::line(18.0)).round(), 12.5, Weight::Regular, muted, t.2);
        }
        for &(k, r) in &self.rows {
            let (name, sub) = file(k);
            widget::row(cv, text, r, Some(Art::Icon(icon, None)), &name, &sub, 0.0, if hover == Some(Hit::File(k)) { 1.0 } else { 0.0 });
        }
        if let Some(r) = self.plus {
            let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
            fill_circle(cv, cx, cy, r.2 / 2.0, fade(tint, if hover == Some(Hit::New) { 0.34 } else { 0.2 }));
            icons::plus(cv, cx, cy, 15.0, tint);
        }
    }
}

fn line(size: f32) -> f32 {
    theme::line(size * 1.24)
}

/// The ground of a sheet: a soft shadow and a plate, for what is not drawn yet or
/// has no paper of its own.
pub fn sheet(cv: &mut Canvas, r: R) {
    let th = theme::current();
    if th.flag("style.shadows") {
        shadow(cv, r.0, r.1, r.2, r.3, SHEET_R, 5, 0.08, 3.0);
    }
    fill_rrect(cv, r.0, r.1, r.2, r.3, SHEET_R, over(th.color("palette.panel"), fade(widget::tint(), 0.12)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_has_its_place() {
        let t = Text::new();
        for (cells, w, h) in [((2, 2), 198.0, 198.0), ((4, 2), 410.0, 198.0), ((4, 4), 410.0, 410.0)] {
            let card = (12.0, 12.0, w, h);
            for (n, slide) in [1, 2, 3, 12].into_iter().flat_map(|n| [(n, false), (n, true)]) {
                let r = Recents::layout(&t, card, cells, n, true, slide);
                let title = r.title.unwrap();
                let mut all: Vec<R> = r.rows.iter().map(|x| x.1).chain(r.page).collect();
                all.push(title);
                for (i, a) in all.iter().enumerate() {
                    assert!(a.0 >= card.0 && a.1 >= card.1 && a.0 + a.2 <= card.0 + w && a.1 + a.3 <= card.1 + h + 0.5, "{cells:?} {n}: {a:?}");
                    assert!(all[i + 1..].iter().all(|b| a.0 + a.2 <= b.0 || b.0 + b.2 <= a.0 || a.1 + a.3 <= b.1 || b.1 + b.3 <= a.1), "{cells:?} {n}: {a:?} under another");
                }
                assert_eq!(r.page.is_some(), cells.0 == 4);
                assert_eq!(r.rows.len(), (n - 1).min(if cells != (4, 4) { 2 } else if slide { 6 } else { 4 }), "{cells:?} {n}");
                assert_eq!(r.hit(card, title.0 + 2.0, title.1 + 2.0), Some(Hit::File(0)));
            }
            assert!(Recents::layout(&t, card, cells, 0, false, false).empty.is_some());
        }
    }
}
