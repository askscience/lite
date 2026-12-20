//! Surfaces: a card, a panel, a section header, a divider and a disclosure (a
//! head that opens and closes what is under it). LiteAura: `card.js` (`card`,
//! `panel`, `section`, `divider`, `disclosure`); `stack` and `row` are layout,
//! which a lite-ui app does with its own rectangles.
//!
//! ```ignore
//! card::card(cv, r);                                        // a soft surface with an edge
//! let h = card::section(cv, &mut text, x, y, w, &Section { eyebrow: "", title: "Accounts", subtitle: "" });
//! card::divider(cv, x, y, w);
//! let head = disc.head(x, y, w);                            // card::Disclosure, kept by the app
//! disc.paint_head(cv, &mut text, head, "Colour", hover);    // a press on `head`: disc.toggle()
//! if disc.open { /* paint the body under head */ }
//! ```

use crate::canvas::{fill_rect, fill_rrect, Canvas};
use crate::geom::R;
use crate::text::{Text, Weight};
use crate::theme;
use crate::widgets;

/// Padding of a card's body (LiteAura `.ui-card-body`).
pub const CARD_PAD: f32 = 20.0;
/// Height of a disclosure's head.
pub const DISCLOSURE_H: f32 = 30.0;

const EYEBROW: f32 = 11.0;
const TITLE: f32 = 20.0;
const SUBTITLE: f32 = 13.0;

/// A card: a soft surface (`control.button_secondary`) with a 1 px edge
/// (`style.edge`) and the theme's control corners.
pub fn card(cv: &mut Canvas, r: R) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let rad = th.num("style.control_radius") + 2.0;
    fill_rrect(cv, r.0, r.1, r.2, r.3, rad, th.color("style.edge"));
    fill_rrect(cv, r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, (rad - 1.0).max(0.0), th.color("palette.panel"));
    fill_rrect(cv, r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, (rad - 1.0).max(0.0), th.color("control.button_secondary"));
}

/// A panel: the raised surface of a window part, with its shadow and the
/// theme's panel corners ([`widgets::card`]).
pub fn panel(cv: &mut Canvas, r: R) {
    let th = theme::current();
    widgets::card(cv, r, th.num("style.radius"), th.color("palette.panel"));
}

/// A section header: an eyebrow (small capitals), a title and a subtitle, any
/// of them empty.
#[derive(Clone, Copy, Debug, Default)]
pub struct Section<'a> {
    pub eyebrow: &'a str,
    pub title: &'a str,
    pub subtitle: &'a str,
}

/// The height [`section`] takes.
pub fn section_height(s: &Section) -> f32 {
    let mut h: f32 = 0.0;
    let mut add = |line: f32| h += if h > 0.0 { 4.0 } else { 0.0 } + line;
    if !s.eyebrow.is_empty() {
        add(14.0);
    }
    if !s.title.is_empty() {
        add(24.0);
    }
    if !s.subtitle.is_empty() {
        add(19.0);
    }
    h
}

/// Paints a section header from (x, top), cut to `w`; returns its height. The
/// eyebrow is drawn as given (pass it upper-cased).
pub fn section(cv: &mut Canvas, text: &mut Text, x: f32, top: f32, w: f32, s: &Section) -> f32 {
    let th = theme::current();
    let mut y = top;
    let mut first = true;
    let mut step = |y: &mut f32, line: f32| {
        if !first {
            *y += 4.0;
        }
        first = false;
        let at = *y;
        *y += line;
        at
    };
    if !s.eyebrow.is_empty() {
        let at = step(&mut y, 14.0);
        text.draw_fit(cv, s.eyebrow, x, at + 11.0, EYEBROW, Weight::Medium, th.color("palette.muted"), w);
    }
    if !s.title.is_empty() {
        let at = step(&mut y, 24.0);
        text.draw_fit(cv, s.title, x, at + 19.0, TITLE, Weight::Medium, th.color("palette.text"), w);
    }
    if !s.subtitle.is_empty() {
        let at = step(&mut y, 19.0);
        text.draw_fit(cv, s.subtitle, x, at + 14.0, SUBTITLE, Weight::Regular, th.color("palette.muted"), w);
    }
    y - top
}

/// A 1 px line across `w` (LiteAura `divider`).
pub fn divider(cv: &mut Canvas, x: f32, y: f32, w: f32) {
    fill_rect(cv, x, y, w, 1.0, theme::current().color("control.separator"));
}

/// A collapsible section: a head in small capitals with a chevron, and whether
/// its body shows. The app lays the body out under the head when `open`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Disclosure {
    pub open: bool,
}

impl Disclosure {
    pub fn new(open: bool) -> Disclosure {
        Disclosure { open }
    }

    /// The head's rectangle at (x, y), `w` wide.
    pub fn head(&self, x: f32, y: f32, w: f32) -> R {
        (x, y, w, DISCLOSURE_H)
    }

    pub fn toggle(&mut self) -> bool {
        self.open = !self.open;
        self.open
    }

    /// Paints the head: a hairline over it, the chevron (pointing right when
    /// closed, down when open) and the title (pass it upper-cased).
    pub fn paint_head(&self, cv: &mut Canvas, text: &mut Text, r: R, title: &str, hover: f32) {
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let th = theme::current();
        divider(cv, r.0, r.1, r.2);
        if hover > 0.0 {
            widgets::highlight(cv, (r.0 - 4.0, r.1 + 1.0, r.2 + 8.0, r.3 - 1.0), 6.0, 0.05, hover);
        }
        let col = th.color("palette.muted");
        let cy = r.1 + r.3 / 2.0;
        if self.open {
            crate::icons::chevron_down(cv, r.0 + 5.0, cy, 10.0, col);
        } else {
            chevron_right(cv, r.0 + 5.0, cy, 10.0, col);
        }
        text.draw_fit(cv, title, r.0 + 16.0, (cy + 12.0 * 0.36).round(), 12.0, Weight::Medium, col, r.2 - 16.0);
    }
}

fn chevron_right(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: resvg::tiny_skia::Color) {
    use resvg::tiny_skia::{LineCap, LineJoin, PathBuilder, Stroke, Transform};
    let h = s * 0.25;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - h * 0.6, cy - h * 1.2);
    pb.line_to(cx + h * 0.6, cy);
    pb.line_to(cx - h * 0.6, cy + h * 1.2);
    if let Some(path) = pb.finish() {
        let st = Stroke { width: 1.5, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
        cv.stroke_path(&path, &crate::canvas::paint(color), &st, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_height_counts_its_lines() {
        assert_eq!(section_height(&Section::default()), 0.0);
        assert_eq!(section_height(&Section { title: "Accounts", ..Default::default() }), 24.0);
        let full = Section { eyebrow: "CALDAV", title: "Accounts", subtitle: "Two servers" };
        assert_eq!(section_height(&full), 14.0 + 4.0 + 24.0 + 4.0 + 19.0);
    }

    #[test]
    fn disclosure_toggles() {
        let mut d = Disclosure::new(false);
        assert!(d.toggle());
        assert!(!d.toggle());
        assert_eq!(d.head(10.0, 20.0, 200.0), (10.0, 20.0, 200.0, DISCLOSURE_H));
    }
}
