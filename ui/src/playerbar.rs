//! The bar of what plays, at the foot of a window: how far it is along its whole top
//! edge, the cover with title and artist at the left, the buttons in the middle with the
//! key button between previous and next, the time and the other buttons at the right. A
//! narrow window keeps the cover, the key button and next; the rest is on the page that
//! opens with a press on the bar.
//!
//! ```ignore
//! self.bar = PlayerBar::place(&self.text, (0.0, h - playerbar::H, w, playerbar::H), "1:25 / 3:20", 1, 1, 2);
//! // hits: bar.open (the cover and the titles), bar.prev, bar.key, bar.next, bar.seek, bar.before / after / side
//! self.bar.paint(cv, &mut text, &Playing { art, icon: "ui/music", title, artist, time, frac, playing }, [h_prev, h_key, h_next]);
//! // the app paints its own buttons in before, after and side with IconButton
//! ```
//!
//! While it plays only [`PlayerBar::progress_areas`] has to be painted again.

use resvg::tiny_skia::Pixmap;

use crate::access::{self, Info, Role};
use crate::button::{IconButton, ICON, KEY_SMALL};
use crate::canvas::{fill_rect, Canvas};
use crate::chrome::NARROW;
use crate::geom::R;
use crate::media::{self, Shape};
use crate::text::{baseline, Metrics, Text, Weight};
use crate::theme;

/// The bar's height. The line of how far it is lies on its top edge, half over the page.
pub const H: f32 = 76.0;
/// Side of the cover.
pub const ART: f32 = 50.0;
const PAD: f32 = 18.0;
const GAP: f32 = 6.0;
const SIDE_GAP: f32 = 10.0;
const TITLE: f32 = 14.0;
const SMALL: f32 = 12.5;
const LINE: f32 = 20.3;
const SEEK_H: f32 = 4.0;

/// What plays.
#[derive(Clone, Copy, Debug)]
pub struct Playing<'a> {
    /// The cover, [`ART`] px a side with its corners cut.
    pub art: Option<&'a Pixmap>,
    /// The catalog icon where there is none.
    pub icon: &'a str,
    pub title: &'a str,
    pub artist: &'a str,
    pub time: &'a str,
    pub frac: f32,
    pub playing: bool,
}

/// Where the parts are; what a narrow window leaves out is `None` or empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerBar {
    pub r: R,
    /// The cover and the titles: a press opens the page of what plays.
    pub open: R,
    pub art: R,
    titles: (f32, f32),
    pub prev: Option<R>,
    pub key: R,
    pub next: R,
    /// The app's own buttons left of previous, right of next and at the right end.
    pub before: Vec<R>,
    pub after: Vec<R>,
    pub side: Vec<R>,
    /// The line on the top edge; easier to press than it is tall.
    pub seek: R,
    line: R,
    /// Right edge and width of the time.
    time: Option<(f32, f32)>,
}

impl PlayerBar {
    /// Lays it out in `r` ([`H`] tall) with so many buttons of the app's own.
    /// `time` is the longest the time gets.
    pub fn place(m: &impl Metrics, r: R, time: &str, before: usize, after: usize, side: usize) -> PlayerBar {
        let narrow = r.2 <= NARROW;
        let cy = r.1 + r.3 / 2.0;
        let sq = |x: f32, s: f32| (x, cy - s / 2.0, s, s);
        let line = (r.0, r.1 - SEEK_H / 2.0, r.2, SEEK_H);
        let mut b = PlayerBar { r, art: (r.0 + PAD, cy - ART / 2.0, ART, ART), line, seek: (r.0, r.1 - 8.0, r.2, 16.0), ..PlayerBar::default() };
        let end = r.0 + r.2 - PAD;
        let step = ICON + GAP;
        let left;
        if narrow {
            b.next = sq(end - ICON, ICON);
            b.key = sq(b.next.0 - GAP - KEY_SMALL, KEY_SMALL);
            left = b.key.0;
        } else {
            let mut x = end;
            for _ in 0..side {
                x -= ICON;
                b.side.insert(0, sq(x, ICON));
                x -= SIDE_GAP;
            }
            let tw = m.width(time, SMALL, Weight::Regular).ceil();
            // The key button is in the middle of the window, whatever stands beside it.
            b.key = sq(r.0 + (r.2 - KEY_SMALL) / 2.0, KEY_SMALL);
            b.prev = Some(sq(b.key.0 - step, ICON));
            b.next = sq(b.key.0 + KEY_SMALL + GAP, ICON);
            b.before = (0..before).map(|i| sq(b.key.0 - step * (1 + before - i) as f32, ICON)).collect();
            b.after = (0..after).map(|i| sq(b.next.0 + step * (i + 1) as f32, ICON)).collect();
            left = b.before.first().or(b.prev.as_ref()).map_or(b.key.0, |p| p.0);
            let right = b.after.last().unwrap_or(&b.next);
            if x - tw > right.0 + right.2 + SIDE_GAP {
                b.time = Some((x, tw));
            }
        }
        let tx = b.art.0 + ART + 12.0;
        b.titles = (tx, (left - 16.0 - tx).max(0.0));
        b.open = (r.0, r.1 + 8.0, (left - 8.0 - r.0).max(ART), r.3 - 8.0);
        b
    }

    /// What changes while it plays: the line and the time.
    pub fn progress_areas(&self) -> impl Iterator<Item = R> {
        let time = self.time.map(|(x, w)| (x - w - 2.0, self.r.1 + 8.0, w + 4.0, self.r.3 - 16.0));
        std::iter::once(self.line).chain(time)
    }

    /// The bar's whole area with its line.
    pub fn area(&self) -> R {
        (self.r.0, self.line.1, self.r.2, self.r.3 + SEEK_H / 2.0)
    }

    /// How far along the line `x` is.
    pub fn frac(&self, x: f32) -> f32 {
        ((x - self.line.0) / self.line.2.max(1.0)).clamp(0.0, 1.0)
    }

    /// Paints it; `hover` is for previous, the key button and next.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, p: &Playing, hover: [f32; 3]) {
        let (r, a) = (self.r, self.area());
        // Its line reaches over the page.
        crate::slide::fixed(cv, a, false);
        if !cv.visible(a.0, a.1, a.2, a.3) {
            return;
        }
        let th = theme::current();
        fill_rect(cv, r.0, r.1, r.2, r.3, th.color("palette.tone"));
        let (tx, tw) = self.titles;
        access::add(cv, self.open, || Info::button(p.title));
        media::artwork(cv, self.art, p.art, p.icon, Shape::Square);
        let line = theme::line(LINE);
        // Two lines, half a pixel up as a browser has them.
        let y = r.1 + r.3 / 2.0 - line;
        text.draw_fit(cv, p.title, tx, baseline(y, line, TITLE), TITLE, Weight::Bold, th.color("palette.text"), tw);
        text.draw_fit(cv, p.artist, tx, baseline(y + line, line, TITLE), SMALL, Weight::Regular, th.color("palette.muted"), tw);
        if let Some((x, _)) = self.time {
            text.draw_right(cv, p.time, x, baseline(r.1, r.3, SMALL), SMALL, Weight::Regular, th.color("palette.muted"));
        }
        if let Some(b) = self.prev {
            IconButton::new("ui/skip-previous").paint(cv, b, hover[0]);
        }
        IconButton::play(p.playing).paint(cv, self.key, hover[1]);
        IconButton::new("ui/skip-next").paint(cv, self.next, hover[2]);
        self.paint_line(cv, p.frac);
    }

    fn paint_line(&self, cv: &mut Canvas, frac: f32) {
        let (l, th) = (self.line, theme::current());
        access::add(cv, self.seek, || Info::new(Role::Slider, "").value(frac.clamp(0.0, 1.0)));
        fill_rect(cv, l.0, l.1, l.2, l.3, th.color("palette.soft2"));
        let w = (l.2 * frac.clamp(0.0, 1.0)).round();
        if w > 0.0 {
            fill_rect(cv, l.0, l.1, w, l.3, th.color("palette.accent"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _: char, _: f32, _: Weight) -> f32 {
            6.0
        }
    }

    #[test]
    fn the_key_button_is_in_the_middle() {
        let b = PlayerBar::place(&Fixed, (0.0, 684.0, 1180.0, H), "1:25 / 3:20", 0, 0, 2);
        assert_eq!(b.art, (18.0, 697.0, 50.0, 50.0));
        assert_eq!(b.key, (569.0, 701.0, 42.0, 42.0));
        assert_eq!((b.prev.unwrap().0, b.next.0), (529.0, 617.0));
        assert_eq!((b.side[0].0, b.side[1].0), (1084.0, 1128.0));
        // More buttons do not move it, and nothing overlaps.
        let c = PlayerBar::place(&Fixed, (0.0, 0.0, 700.0, H), "1:25 / 3:20", 1, 1, 3);
        assert_eq!(c.key.0, 329.0);
        assert!(c.titles.0 + c.titles.1 <= c.before[0].0);
        assert!(c.after[0].0 + 34.0 <= c.side[0].0);
        assert!((c.frac(350.0) - 0.5).abs() < 1e-3);
    }

    #[test]
    fn a_narrow_one_keeps_what_matters() {
        let b = PlayerBar::place(&Fixed, (0.0, 0.0, 390.0, H), "1:25 / 3:20", 1, 1, 2);
        assert_eq!((b.key.0, b.next.0), (290.0, 338.0));
        assert!(b.prev.is_none() && b.side.is_empty() && b.time.is_none());
    }
}
