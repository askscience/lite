//! A timeline in beats and bars (LiteAura's `timeline.js`, `timeScale.js`,
//! Studio's arranger): the zoom about a point, the ruler with its numbers
//! thinning out as it shrinks, the grid behind the lanes, the playhead.
//!
//! Everything is in content pixels (beat 0 at x 0); the app scrolls.
//!
//! ```ignore
//! let mut s = Scale::new(56.0);                         // pixels per beat
//! let scroll = s.zoom(s.ppb * 1.5, pointer_x, scroll);  // the beat under the pointer stays
//! timeline::ruler(cv, &mut text, r, &s, &Marks { length: 32.0, looped, start: 4.0 });
//! timeline::grid(cv, lane, &s);
//! ```

use crate::canvas::{fill_rect, fill_rrect, Canvas};
use crate::color::fade;
use crate::geom::R;
use crate::text::{Text, Weight};
use crate::theme;

pub const MIN_PPB: f32 = 4.0;
pub const MAX_PPB: f32 = 240.0;
/// The ruler's height.
pub const RULER_H: f32 = 24.0;
const BAR: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    /// Pixels per beat.
    pub ppb: f32,
}

impl Scale {
    pub fn new(ppb: f32) -> Scale {
        Scale { ppb: ppb.clamp(MIN_PPB, MAX_PPB) }
    }

    pub fn x(&self, beat: f64) -> f32 {
        (beat * self.ppb as f64) as f32
    }

    pub fn beat(&self, x: f32) -> f64 {
        x as f64 / self.ppb as f64
    }

    /// Changes the zoom, keeping the beat at view position `at` still. The
    /// new scroll offset.
    pub fn zoom(&mut self, ppb: f32, at: f32, scroll: f32) -> f32 {
        let beat = self.beat(scroll + at);
        *self = Scale::new(ppb);
        (self.x(beat) - at).max(0.0)
    }

    /// The zoom that shows `beats` in `w` pixels.
    pub fn fit(beats: f64, w: f32) -> Scale {
        Scale::new(w / beats.max(1.0) as f32)
    }

    /// Every how many bars the ruler writes a number.
    pub fn numbered(&self) -> usize {
        let bar = self.ppb * BAR;
        [1, 2, 4, 8, 16, 32].into_iter().find(|n| *n as f32 * bar >= 44.0).unwrap_or(64)
    }

    /// What a dragged clip snaps to, in beats.
    pub fn snap(&self) -> f64 {
        if self.ppb >= 24.0 {
            1.0
        } else {
            4.0
        }
    }

    /// The bars from `x0` to `x1`, each with its place.
    fn bars(&self, x0: f32, x1: f32) -> impl Iterator<Item = (usize, f32)> + '_ {
        let bar = self.ppb * BAR;
        let first = (x0 / bar).floor().max(0.0) as usize;
        (first..).map(move |b| (b, b as f32 * bar)).take_while(move |(_, x)| *x < x1)
    }
}

/// What the ruler shows besides its numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Marks {
    /// The song's end, in beats.
    pub length: f64,
    /// It plays in a loop.
    pub looped: bool,
    /// Where playback starts.
    pub start: f64,
}

/// The ruler in `r` (content coordinates; only the visible part is drawn).
pub fn ruler(cv: &mut Canvas, text: &mut Text, r: R, s: &Scale, m: &Marks) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let (muted, line, accent) = (th.color("palette.muted"), th.color("control.separator"), th.color("palette.accent"));
    let clip = cv.clip();
    let (x0, x1) = (clip.0 - 60.0, clip.0 + clip.2);
    let bottom = r.1 + r.3;
    if m.looped {
        fill_rect(cv, r.0, bottom - 4.0, s.x(m.length).round(), 4.0, fade(accent, 0.5));
    }
    let every = s.numbered();
    for (b, x) in s.bars(x0 - r.0, x1 - r.0) {
        let x = r.0 + x;
        let major = b % every == 0;
        if !major && s.ppb * BAR < 12.0 {
            continue;
        }
        let h = if major { r.3 } else { 7.0 };
        fill_rect(cv, x.round(), bottom - h, 1.0, h, line);
        if major {
            text.draw(cv, &(b + 1).to_string(), x + 4.0, r.1 + 12.0, 10.0, Weight::Regular, muted);
        }
        if s.ppb >= 36.0 {
            for k in 1..4 {
                let bx = x + k as f32 * s.ppb;
                fill_rect(cv, bx.round(), bottom - 5.0, 1.0, 5.0, line);
                if s.ppb >= 70.0 {
                    text.draw(cv, &format!("{}.{}", b + 1, k + 1), bx + 3.0, r.1 + 12.0, 9.0, Weight::Regular, fade(muted, 0.7));
                }
            }
        }
    }
    // After the end: dimmed; the end itself can be dragged.
    let end = r.0 + s.x(m.length);
    fill_rect(cv, end.round(), r.1, (r.0 + r.2 - end.round()).max(0.0), r.3, fade(th.color("palette.panel"), 0.6));
    fill_rrect(cv, end - 2.0, r.1 + 2.0, 4.0, r.3 - 4.0, 2.0, muted);
    let x = r.0 + s.x(m.start);
    fill_rrect(cv, x - 3.0, r.1 + 2.0, 7.0, 7.0, 2.0, accent);
}

/// The grip of the song's end.
pub fn end_grip(r: R, s: &Scale, length: f64) -> R {
    (r.0 + s.x(length) - 6.0, r.1, 12.0, r.3)
}

/// The bar and beat lines behind a lane.
pub fn grid(cv: &mut Canvas, r: R, s: &Scale) {
    let th = theme::current();
    let line = th.color("control.separator");
    let clip = cv.clip();
    let (x0, x1) = (clip.0, clip.0 + clip.2);
    if s.ppb * BAR < 8.0 {
        return;
    }
    for (_, x) in s.bars(x0 - r.0 - s.ppb * BAR, x1 - r.0) {
        fill_rect(cv, (r.0 + x).round(), r.1, 1.0, r.3, line);
        if s.ppb >= 20.0 {
            for k in 1..4 {
                fill_rect(cv, (r.0 + x + k as f32 * s.ppb).round(), r.1, 1.0, r.3, fade(line, 0.4));
            }
        }
    }
}

/// The columns a playhead at `x` covers: what to repaint when it moves.
pub fn playhead_rect(x: f32, top: f32, h: f32) -> R {
    (x.round() - 1.0, top, 3.0, h)
}

pub fn playhead(cv: &mut Canvas, x: f32, top: f32, h: f32) {
    fill_rect(cv, x.round(), top, 1.0, h, theme::current().color("palette.accent"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zooming_keeps_the_beat_under_the_pointer() {
        let mut s = Scale::new(56.0);
        let scroll = 560.0;
        let beat = s.beat(scroll + 200.0);
        let to = s.zoom(112.0, 200.0, scroll);
        assert!((s.beat(to + 200.0) - beat).abs() < 1e-4);
        assert_eq!(s.zoom(1000.0, 0.0, 0.0), 0.0);
        assert_eq!(s.ppb, MAX_PPB);
        assert_eq!(Scale::fit(32.0, 640.0).ppb, 20.0);
    }

    #[test]
    fn numbers_thin_out() {
        assert_eq!([56.0, 8.0, 4.0].map(|p| Scale::new(p).numbered()), [1, 2, 4]);
        assert_eq!([56.0, 8.0].map(|p| Scale::new(p).snap()), [1.0, 4.0]);
        let s = Scale::new(10.0);
        assert_eq!(s.bars(35.0, 125.0).map(|b| b.0).collect::<Vec<_>>(), [0, 1, 2, 3]);
    }
}
