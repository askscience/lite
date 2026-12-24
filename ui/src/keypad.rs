//! The parts of an on-screen keyboard (LiteAura's `keyboard.css`): key caps, the
//! suggestion strip and the row of accents a long press opens.
//!
//! Soft keys with no border; a pressed or latched key turns ink (the text color, with the
//! background's color on it), and Enter is the key button, in the accent. [`Rows`] places
//! the keys of a row by weight, on whole pixels.
//!
//! ```ignore
//! let mut x = keypad::Rows::new((8.0, 40.0, 700.0, 38.0), 5.0, 11.5, 11);  // 11 keys
//! let r = x.next(1.0);
//! keypad::cap(cv, &mut text, r, &Cap::letter("a", 15.0), hover, pressed);
//! ```

use crate::access::{self, Info};
use crate::canvas::{fill_rect, fill_rrect, Canvas};
use crate::color::mix;
use crate::geom::{overlaps, R};
use crate::icon;
use crate::text::{Metrics, Text, Weight};
use crate::theme;
use crate::widgets::{card, highlight};

/// How a key looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// A letter, a digit, a sign, the space bar.
    Letter,
    /// Shift, Backspace, the language: smaller and muted.
    Function,
    /// Bare until hovered (the row of desktop controls).
    Bare,
    /// Enter.
    Ink,
}

/// A key's face: a label, or an icon of the icon library.
#[derive(Clone, Copy, Debug)]
pub struct Cap<'a> {
    pub label: &'a str,
    pub icon: &'a str,
    pub look: Look,
    /// Text size; an icon is a little larger.
    pub size: f32,
}

impl<'a> Cap<'a> {
    pub fn letter(label: &'a str, size: f32) -> Cap<'a> {
        Cap { label, icon: "", look: Look::Letter, size }
    }

    pub fn icon(icon: &'a str, look: Look, size: f32) -> Cap<'a> {
        Cap { label: "", icon, look, size }
    }
}

/// Paints a key in `r`. `down`: pressed or latched.
pub fn cap(cv: &mut Canvas, text: &mut Text, r: R, c: &Cap, hover: f32, down: bool) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    access::add(cv, r, || Info::button(c.label).icon(c.icon).on(down));
    let _parts = access::quiet(cv);
    let radius = th.round(10.0).min(r.3 / 2.0);
    let ink = th.color("palette.text");
    let fg = match c.look {
        _ if down || c.look == Look::Ink => {
            if c.look == Look::Ink {
                fill_rrect(cv, r.0, r.1, r.2, r.3, radius, th.color("control.button"));
                highlight(cv, r, radius, if down { 0.3 } else { 0.14 }, if down { 1.0 } else { hover });
                th.color("control.button_text")
            } else {
                fill_rrect(cv, r.0, r.1, r.2, r.3, radius, ink);
                solid(th.color("palette.background"))
            }
        }
        Look::Bare => {
            highlight(cv, r, radius, 0.10, hover);
            mix(th.color("palette.muted"), ink, hover)
        }
        look => {
            fill_rrect(cv, r.0, r.1, r.2, r.3, radius, th.color(if look == Look::Letter { "control.button_secondary" } else { "palette.soft" }));
            highlight(cv, r, radius, 0.08, hover);
            if look == Look::Letter { ink } else { th.color("palette.muted") }
        }
    };
    let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
    if !c.icon.is_empty() {
        icon::draw(cv, c.icon, cx, cy, c.size, fg);
    } else if !c.label.is_empty() {
        text.draw_center(cv, c.label, cx, (cy + c.size * 0.36).round(), c.size, Weight::Medium, fg);
    }
}

/// `c` without its transparency: text on an ink fill.
fn solid(mut c: resvg::tiny_skia::Color) -> resvg::tiny_skia::Color {
    c.set_alpha(1.0);
    c
}

/// Places the keys of one row from left to right, each as wide as its weight.
#[derive(Clone, Copy, Debug)]
pub struct Rows {
    r: R,
    gap: f32,
    unit: f32,
    x: f32,
}

impl Rows {
    /// A row in `r` with keys weighing `total` in all, `n` keys apart by `gap`.
    pub fn new(r: R, gap: f32, total: f32, n: usize) -> Rows {
        let free = r.2 - gap * n.saturating_sub(1) as f32;
        Rows { r, gap, unit: free / total.max(0.1), x: r.0 }
    }

    /// The next key. Edges fall on whole pixels, so a row has no blurred sides
    /// and always ends where the others do.
    pub fn next(&mut self, weight: f32) -> R {
        let x0 = self.x.round();
        self.x += self.unit * weight;
        let x1 = self.x.round();
        self.x += self.gap;
        (x0, self.r.1, x1 - x0, self.r.3)
    }
}

/// One slot of the suggestion strip: plain text, a hairline at its left when
/// `line`. `best`: the middle one; `fix`: what the space bar puts in,
/// underlined.
#[derive(Clone, Copy, Debug, Default)]
pub struct Slot<'a> {
    pub word: &'a str,
    pub best: bool,
    pub fix: bool,
    pub line: bool,
}

const SLOT_TEXT: f32 = 15.0;

/// Paints a slot of the suggestion strip in `r`.
pub fn slot(cv: &mut Canvas, text: &mut Text, r: R, s: &Slot, hover: f32, down: bool) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    if s.line {
        fill_rect(cv, r.0, r.1 + (r.3 * 0.25).round(), 1.0, (r.3 * 0.5).round(), th.color("control.separator"));
    }
    if s.word.is_empty() {
        return;
    }
    access::add(cv, r, || Info::button(s.word));
    let _parts = access::quiet(cv);
    let ink = th.color("palette.text");
    let radius = th.num("style.control_radius").min(r.3 / 2.0);
    let fg = if down {
        fill_rrect(cv, r.0 + 1.0, r.1, r.2 - 1.0, r.3, radius, ink);
        solid(th.color("palette.background"))
    } else {
        highlight(cv, (r.0 + 1.0, r.1, r.2 - 1.0, r.3), radius, 0.08, hover);
        ink
    };
    let w = if s.best { Weight::Medium } else { Weight::Regular };
    let room = r.2 - 12.0;
    let tw = text.width(s.word, SLOT_TEXT, w).min(room);
    let x = (r.0 + (r.2 - tw) / 2.0).round();
    let y = (r.1 + r.3 / 2.0 + SLOT_TEXT * 0.36).round();
    text.draw_fit(cv, s.word, x, y, SLOT_TEXT, w, fg, room);
    if s.fix {
        fill_rect(cv, x, y + 4.0, tw.round(), 2.0, fg);
    }
}

const CELL_H: f32 = 40.0;
const CELL_W: f32 = 36.0;
const CELL_TEXT: f32 = 18.0;
const POP_PAD: f32 = 4.0;

/// The accents of a letter, in a row above its key while it is held: sliding
/// picks one, letting go types it, sliding far below picks none.
#[derive(Clone, Debug)]
pub struct Variants {
    pub items: Vec<String>,
    pub r: R,
    cells: Vec<R>,
    pub picked: Option<usize>,
    /// The bottom of the key.
    key_bottom: f32,
}

impl Variants {
    /// Opens over `key`, inside a surface `width` wide, the first item picked.
    pub fn open(m: &impl Metrics, key: R, width: f32, items: Vec<String>) -> Variants {
        let sizes: Vec<f32> = items.iter().map(|s| (m.width(s, CELL_TEXT, Weight::Regular) + 16.0).max(CELL_W).round()).collect();
        let w = sizes.iter().sum::<f32>() + 2.0 * (items.len().saturating_sub(1)) as f32 + 2.0 * POP_PAD;
        let h = CELL_H + 2.0 * POP_PAD;
        let x = (key.0 + key.2 / 2.0 - w / 2.0).min(width - w - 4.0).max(4.0).round();
        let y = (key.1 - h - 6.0).max(1.0).round();
        let mut cx = x + POP_PAD;
        let cells = sizes
            .iter()
            .map(|&s| {
                let r = (cx, y + POP_PAD, s, CELL_H);
                cx += s + 2.0;
                r
            })
            .collect();
        Variants { items, r: (x, y, w, h), cells, picked: Some(0), key_bottom: key.1 + key.3 }
    }

    /// The pointer slid to (x, y): picks the nearest column. True when it changed.
    pub fn slide(&mut self, x: f32, y: f32) -> bool {
        let dist = |r: &R| (r.0 - x).max(x - r.0 - r.2).max(0.0);
        let to = (y <= self.key_bottom + 24.0)
            .then(|| self.cells.iter().enumerate().min_by(|a, b| dist(a.1).total_cmp(&dist(b.1))).map(|(i, _)| i))
            .flatten();
        std::mem::replace(&mut self.picked, to) != to
    }

    /// What letting go types.
    pub fn chosen(&self) -> Option<&str> {
        self.items.get(self.picked?).map(String::as_str)
    }

    /// The area to repaint, shadow included.
    pub fn area(&self) -> R {
        crate::geom::inflate(self.r, crate::widgets::CARD_MARGIN)
    }

    pub fn paint(&self, cv: &mut Canvas, text: &mut Text) {
        if !overlaps(cv.clip(), self.area()) {
            return;
        }
        let th = theme::current();
        let radius = th.num("style.control_radius");
        card(cv, self.r, radius, solid(th.color("palette.panel")));
        for (i, (r, s)) in self.cells.iter().zip(&self.items).enumerate() {
            let fg = if self.picked == Some(i) {
                fill_rrect(cv, r.0, r.1, r.2, r.3, (radius - 3.0).max(0.0), th.color("palette.text"));
                solid(th.color("palette.background"))
            } else {
                th.color("palette.text")
            };
            text.draw_center(cv, s, r.0 + r.2 / 2.0, (r.1 + r.3 / 2.0 + CELL_TEXT * 0.36).round(), CELL_TEXT, Weight::Regular, fg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _: char, _: f32, _: Weight) -> f32 {
            10.0
        }
    }

    #[test]
    fn a_row_fills_its_width_on_whole_pixels() {
        let mut row = Rows::new((8.0, 0.0, 701.0, 38.0), 5.0, 11.5, 11);
        let mut keys: Vec<R> = (0..10).map(|_| row.next(1.0)).collect();
        keys.push(row.next(1.5));
        assert_eq!(keys[0].0, 8.0);
        let last = keys[10];
        assert_eq!(last.0 + last.2, 709.0);
        assert!(keys.iter().all(|r| r.0.fract() == 0.0 && r.2.fract() == 0.0));
        assert!(keys.windows(2).all(|k| (4.0..=6.0).contains(&(k[1].0 - k[0].0 - k[0].2))));
    }

    #[test]
    fn sliding_picks_by_column() {
        let key = (100.0, 200.0, 40.0, 38.0);
        let mut v = Variants::open(&Fixed, key, 700.0, vec!["è".into(), "é".into(), "ê".into()]);
        assert_eq!(v.chosen(), Some("è"));
        assert!(v.r.1 + v.r.3 <= key.1);
        assert!(v.slide(400.0, 210.0));
        assert_eq!(v.chosen(), Some("ê"));
        assert!(v.slide(120.0, 210.0));
        assert_eq!(v.chosen(), Some("é"));
        assert!(!v.slide(121.0, 170.0));
        assert!(v.slide(120.0, 300.0), "far below: none");
        assert_eq!(v.chosen(), None);
    }

    #[test]
    fn accents_stay_inside_the_keyboard() {
        let items = || ["à", "á", "â", "ä", "ã"].map(String::from).to_vec();
        let v = Variants::open(&Fixed, (8.0, 100.0, 40.0, 38.0), 400.0, items());
        assert_eq!(v.r.0, 4.0);
        let v = Variants::open(&Fixed, (352.0, 100.0, 40.0, 38.0), 400.0, items());
        assert_eq!(v.r.0 + v.r.2, 396.0);
    }
}
