//! `Tip`: a small card with a text beside what it is about (a note on a cell, what a
//! field takes). The owner says when it shows; nothing in it is pressed.
//!
//! ```ignore
//! let mut tip = Tip::new("Ada", "Checked against the paper copy.");
//! tip.place(&text, cell_rect, view);
//! tip.paint(cv, &mut text);
//! ```

use crate::geom::{inflate, R};
use crate::text::{Metrics, Text, Weight};
use crate::{theme, widgets, Canvas};

const WIDE: f32 = 260.0;
const WIDEST: f32 = 440.0;
const PAD: f32 = 10.0;
const SIZE: f32 = 12.5;
const LINE: f32 = 17.0;
const GAP: f32 = 6.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tip {
    pub title: String,
    pub body: String,
    /// The card, once it is placed.
    pub rect: R,
    lines: Vec<(usize, usize)>,
    /// Lines were left out: there was no room for them.
    cut: bool,
}

impl Tip {
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Tip {
        Tip { title: title.into(), body: body.into(), ..Tip::default() }
    }

    /// Places the card right of `anchor`, or left of it, or under or over it, whichever
    /// has room first, inside `view`. A long text makes it wider, then ends in dots.
    pub fn place(&mut self, m: &impl Metrics, anchor: R, view: R) {
        let line = theme::line(LINE);
        let head = if self.title.is_empty() { 0.0 } else { line };
        let room = (view.3 - 16.0 - 2.0 * PAD - head).max(line);
        let most = (view.2 - 16.0).max(80.0);
        let mut wide = theme::line(WIDE).min(most);
        loop {
            crate::text::wrap(m, &self.body, SIZE, Weight::Regular, wide - 2.0 * PAD, &mut self.lines);
            let widest = theme::line(WIDEST).min(most);
            if self.lines.len() as f32 * line <= room || wide >= widest {
                break;
            }
            wide = widest;
        }
        let fits = (room / line).max(1.0) as usize;
        self.cut = self.lines.len() > fits;
        self.lines.truncate(fits);
        let text = self.lines.iter().map(|(a, b)| m.width(&self.body[*a..*b], SIZE, Weight::Regular)).fold(m.width(&self.title, SIZE, Weight::Medium), f32::max);
        let w = (text + 2.0 * PAD + 2.0).ceil().min(wide);
        let h = (head + self.lines.len() as f32 * line + 2.0 * PAD).ceil();
        let (left, right) = (view.0 + 8.0, view.0 + view.2 - 8.0);
        let (top, bottom) = (view.1 + 8.0, view.1 + view.3 - 8.0);
        let beside = (anchor.1 - 4.0).min(bottom - h).max(top);
        let (after, before) = (anchor.0 + anchor.2 + GAP, anchor.0 - GAP - w);
        let (x, y) = if after + w <= right {
            (after, beside)
        } else if before >= left {
            (before, beside)
        } else {
            let under = anchor.1 + anchor.3 + GAP;
            (anchor.0.min(right - w).max(left), if under + h <= bottom { under } else { (anchor.1 - GAP - h).max(top) })
        };
        self.rect = (x.round(), y.round(), w, h);
    }

    /// What to repaint when it comes, goes or changes.
    pub fn area(&self) -> R {
        inflate(self.rect, 16.0)
    }

    pub fn paint(&self, cv: &mut Canvas, text: &mut Text) {
        let (r, a) = (self.rect, self.area());
        if r.2 <= 0.0 || !cv.visible(a.0, a.1, a.2, a.3) {
            return;
        }
        let th = theme::current();
        widgets::card(cv, r, th.num("style.control_radius"), th.color("palette.panel"));
        let line = theme::line(LINE);
        let (x, max) = (r.0 + PAD, r.2 - 2.0 * PAD + 1.0);
        let mut y = r.1 + PAD + line * 0.75;
        if !self.title.is_empty() {
            text.draw_fit(cv, &self.title, x, y.round(), SIZE, Weight::Medium, th.color("palette.muted"), max);
            y += line;
        }
        let ink = th.color("palette.text");
        for (n, (a, b)) in self.lines.iter().enumerate() {
            let s = self.body[*a..*b].trim_end();
            if self.cut && n + 1 == self.lines.len() {
                text.draw_fit(cv, &format!("{s} {}", &self.body[*b..].trim_start().replace('\n', " ")), x, y.round(), SIZE, Weight::Regular, ink, max);
            } else {
                text.draw_fit(cv, s, x, y.round(), SIZE, Weight::Regular, ink, max);
            }
            y += line;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _: char, _: f32, _: Weight) -> f32 {
            7.0
        }
    }

    const VIEW: R = (0.0, 40.0, 600.0, 400.0);

    #[test]
    fn stands_beside_what_it_is_about() {
        let mut t = Tip::new("Ada", "a short note");
        t.place(&Fixed, (100.0, 100.0, 80.0, 24.0), VIEW);
        assert_eq!(t.rect.0, 186.0);
        // No room at the right: at the left.
        t.place(&Fixed, (500.0, 100.0, 80.0, 24.0), VIEW);
        assert_eq!(t.rect.0 + t.rect.2, 494.0);
        // None at either side: under it.
        t.place(&Fixed, (10.0, 100.0, 580.0, 24.0), VIEW);
        assert_eq!(t.rect.1, 130.0);
    }

    #[test]
    fn a_long_text_stays_in_the_view() {
        let mut t = Tip::new("", "many words of it ".repeat(400));
        t.place(&Fixed, (100.0, 420.0, 80.0, 24.0), VIEW);
        assert!(t.cut);
        assert!(t.rect.1 >= 48.0 && t.rect.1 + t.rect.3 <= 432.0, "{:?}", t.rect);
        assert!(t.rect.0 >= 8.0 && t.rect.0 + t.rect.2 <= 592.0, "{:?}", t.rect);
        let mut t = Tip::new("", "two\nlines");
        t.place(&Fixed, (100.0, 100.0, 80.0, 24.0), VIEW);
        assert_eq!(t.lines.len(), 2);
        assert!(!t.cut);
    }
}
