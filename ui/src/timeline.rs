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
//!
//! A film's timeline runs in seconds instead: [`Seconds`] with its ruler and
//! timecodes, and [`clip`] for what lies on the tracks.

use resvg::tiny_skia::{Color, PixmapRef};

use crate::canvas::{clipped, fill_rect, fill_rrect, Canvas};
use crate::color::fade;
use crate::geom::R;
use crate::imageview::{paint_scaled, Quality};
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

// ---------- a timeline in seconds ----------

/// Pixels a second at the ends of the zoom.
pub const MIN_PPS: f32 = 1.0;
pub const MAX_PPS: f32 = 600.0;
/// Room between two numbers of the seconds' ruler, at least.
const MAJOR: f32 = 84.0;
const STEPS: [f64; 17] = [0.04, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0];
/// How near a clip's end the pointer takes the end instead of the clip.
pub const EDGE: f32 = 7.0;

/// A timeline in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seconds {
    /// Pixels a second.
    pub pps: f32,
}

impl Seconds {
    pub fn new(pps: f32) -> Seconds {
        Seconds { pps: pps.clamp(MIN_PPS, MAX_PPS) }
    }

    pub fn x(&self, t: f64) -> f32 {
        (t * self.pps as f64) as f32
    }

    pub fn at(&self, x: f32) -> f64 {
        x as f64 / self.pps as f64
    }

    /// Changes the zoom, keeping the moment at view position `at` still. The
    /// new scroll offset.
    pub fn zoom(&mut self, pps: f32, at: f32, scroll: f32) -> f32 {
        let t = self.at(scroll + at);
        *self = Seconds::new(pps);
        (self.x(t) - at).max(0.0)
    }

    /// The zoom that shows `secs` in `w` pixels.
    pub fn fit(secs: f64, w: f32) -> Seconds {
        Seconds::new(w / secs.max(1.0) as f32)
    }

    /// Seconds between two numbers of the ruler, and the lines between them.
    fn steps(&self) -> (f64, u32) {
        let major = STEPS.into_iter().find(|s| *s as f32 * self.pps >= MAJOR).unwrap_or(STEPS[16]);
        let minor = match major {
            m if m >= 60.0 => {
                if m % 300.0 == 0.0 {
                    5
                } else {
                    4
                }
            }
            0.2 | 2.0 => 4,
            _ => 5,
        };
        (major, minor)
    }

    /// The ruler's lines from `x0` to `x1`: where, and the time of a numbered one.
    fn ticks(&self, x0: f32, x1: f32) -> impl Iterator<Item = (f32, Option<f64>)> {
        let ((major, n), pps) = (self.steps(), self.pps as f64);
        let minor = major / n as f64;
        let first = (x0.max(0.0) as f64 / pps / minor).floor() as u64;
        (first..).map(move |k| ((k as f64 * minor * pps) as f32, (k % n as u64 == 0).then(|| k as f64 * minor))).take_while(move |(x, _)| *x < x1)
    }
}

/// `m:ss` or `h:mm:ss`, with `digits` decimals of a second.
pub fn timecode(t: f64, digits: usize) -> String {
    let unit = 10u64.pow(digits as u32);
    let v = (t.abs() * unit as f64).round() as u64;
    let (s, part) = (v / unit, v % unit);
    let head = if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) };
    let sign = if t < 0.0 && v > 0 { "-" } else { "" };
    if digits == 0 {
        format!("{sign}{head}")
    } else {
        format!("{sign}{head}.{part:0digits$}")
    }
}

/// `t`, or the nearest of `points` when it is within `reach` of it.
pub fn snap_to(t: f64, points: &[f64], reach: f64) -> f64 {
    points.iter().copied().filter(|p| (p - t).abs() <= reach).min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs())).unwrap_or(t)
}

/// The ruler in seconds, in `r` (content coordinates).
pub fn seconds_ruler(cv: &mut Canvas, text: &mut Text, r: R, s: &Seconds) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let (muted, line) = (th.color("palette.muted"), th.color("control.separator"));
    let digits = match s.steps().0 {
        m if m < 0.1 => 2,
        m if m < 1.0 => 1,
        _ => 0,
    };
    let (clip, bottom) = (cv.clip(), r.1 + r.3);
    for (x, major) in s.ticks(clip.0 - r.0 - 80.0, clip.0 + clip.2 - r.0) {
        let x = r.0 + x;
        let h = if major.is_some() { r.3 } else { 5.0 };
        fill_rect(cv, x.round(), bottom - h, 1.0, h, line);
        if let Some(t) = major {
            text.draw(cv, &timecode(t, digits), x + 4.0, r.1 + 12.0, 10.0, Weight::Regular, muted);
        }
    }
}

/// The lines of the numbered seconds behind a lane.
pub fn seconds_grid(cv: &mut Canvas, r: R, s: &Seconds) {
    let line = fade(theme::current().color("control.separator"), 0.6);
    let clip = cv.clip();
    for (x, major) in s.ticks(clip.0 - r.0, clip.0 + clip.2 - r.0) {
        if major.is_some() {
            fill_rect(cv, (r.0 + x).round(), r.1, 1.0, r.3, line);
        }
    }
}

/// An end of a clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Edge {
    Start,
    End,
}

/// The end of the clip at `r` that a pointer at `x` takes. A narrow clip
/// keeps a middle to move it by.
pub fn edge_at(r: R, x: f32) -> Option<Edge> {
    let reach = EDGE.min(r.2 / 3.0);
    if x - r.0 < reach {
        Some(Edge::Start)
    } else if r.0 + r.2 - x < reach {
        Some(Edge::End)
    } else {
        None
    }
}

/// How a clip on a track looks.
#[derive(Clone, Copy, Debug)]
pub struct ClipLook<'a> {
    pub label: &'a str,
    pub color: Color,
    pub selected: bool,
    /// Only proposed: an outline.
    pub ghost: bool,
    /// Its track is silent, hidden or locked.
    pub dim: bool,
    /// 0 to 1.
    pub hover: f32,
    /// Where the tracks start to show: the name of a clip that began before
    /// stays there.
    pub left: f32,
}

/// Room for the name of a clip.
pub const CLIP_LABEL: f32 = 15.0;

/// A clip in `r`: its card, `body` under the name, its ends while the pointer is
/// on it.
pub fn clip(cv: &mut Canvas, text: &mut Text, r: R, look: &ClipLook, body: impl FnOnce(&mut Canvas, R)) {
    card(cv, text, r, look, false, body);
}

/// The same filled with its color, its name dark on it: on a board ([`crate::loom`]).
pub fn solid_clip(cv: &mut Canvas, text: &mut Text, r: R, look: &ClipLook, body: impl FnOnce(&mut Canvas, R)) {
    card(cv, text, r, look, true, body);
}

fn card(cv: &mut Canvas, text: &mut Text, r: R, look: &ClipLook, filled: bool, body: impl FnOnce(&mut Canvas, R)) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let k = if look.dim { 0.45 } else { 1.0 };
    let solid = filled && !look.ghost;
    let rad = if filled { 8.0f32.min(r.3 / 3.0) } else { 5.0 }.min(r.2 / 2.0);
    if look.selected {
        fill_rrect(cv, r.0 - 1.5, r.1 - 1.5, r.2 + 3.0, r.3 + 3.0, rad + 1.5, th.color("palette.text"));
        fill_rrect(cv, r.0, r.1, r.2, r.3, rad, th.color("palette.panel"));
    } else if look.ghost {
        fill_rrect(cv, r.0, r.1, r.2, r.3, rad, fade(look.color, 0.8));
        fill_rrect(cv, r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, (rad - 1.0).max(0.0), th.color("palette.panel"));
    }
    fill_rrect(cv, r.0, r.1, r.2, r.3, rad, fade(look.color, if look.ghost { 0.14 } else if solid { k } else { 0.34 * k }));
    let inner = (r.0 + 2.0, r.1 + CLIP_LABEL, r.2 - 4.0, r.3 - CLIP_LABEL - 2.0);
    if inner.2 > 3.0 && r.3 >= 36.0 {
        body(cv, inner);
    } else if solid && inner.2 > 3.0 && r.3 >= 16.0 {
        // Too low for a line of its own: behind the name.
        body(cv, (r.0 + 2.0, r.1 + 2.0, r.2 - 4.0, r.3 - 4.0));
    }
    crate::widgets::highlight(cv, r, rad, 0.08, look.hover);
    if look.hover > 0.0 && r.2 > 14.0 {
        let c = fade(th.color("palette.text"), 0.7 * look.hover);
        for x in [r.0 + 1.5, r.0 + r.2 - 3.5] {
            fill_rrect(cv, x, r.1 + r.3 * 0.3, 2.0, r.3 * 0.4, 1.0, c);
        }
    }
    // The name stays in sight while part of the clip is.
    let from = r.0.max(look.left);
    let room = r.0 + r.2 - from - 8.0;
    if room > 14.0 && !look.label.is_empty() {
        // Alone on a low track it stands in the middle.
        let y = if r.3 < 36.0 { r.1 + r.3 / 2.0 + 3.5 } else { r.1 + 11.5 };
        if solid && r.3 < 36.0 {
            // Over the pictures or the waves it keeps a ground of its own.
            let w = text.width(look.label, 10.5, Weight::Medium).min(room) + 9.0;
            fill_rrect(cv, from, r.1, w, r.3, rad, look.color);
        }
        text.draw_fit(cv, look.label, from + 5.0, y, 10.5, Weight::Medium, if solid { crate::loom::hex(0x15161a) } else { fade(th.color("palette.text"), k) }, room);
    }
}

/// The part `from..to` (0 to 1 of the whole media; `from` past `to` runs
/// backwards) of a film in `r`: pictures side by side, each the nearest in time
/// of the `n` that `strip` holds in a row. Only what shows is drawn.
pub fn film(cv: &mut Canvas, r: R, strip: PixmapRef, n: u32, from: f64, to: f64) {
    let (n, sw, sh) = (n.max(1), strip.width() as f32, strip.height() as f32);
    if sw < 1.0 || sh < 1.0 || r.3 < 1.0 {
        return;
    }
    let cell = (r.3 * sw / n as f32 / sh).max(4.0);
    let clip = cv.clip();
    let (x0, x1) = (r.0.max(clip.0), (r.0 + r.2).min(clip.0 + clip.2));
    let mut i = ((x0 - r.0) / cell).floor().max(0.0);
    while r.0 + i * cell < x1 {
        let x = r.0 + i * cell;
        let t = from + (to - from) * ((i + 0.5) * cell / r.2).min(1.0) as f64;
        let k = (t * n as f64).floor().clamp(0.0, n as f64 - 1.0) as f32;
        let part = (x, r.1, cell.min(r.0 + r.2 - x), r.3);
        paint_scaled(cv, strip, (x - k * cell, r.1, cell * n as f32, r.3), part, Quality::Fast);
        i += 1.0;
    }
}

/// The columns of peaks `a..b` (buckets, as fractions of one) of a sound, filling
/// `r`; `gain` as it plays. Only what shows is drawn.
#[allow(clippy::too_many_arguments)]
pub fn sound(cv: &mut Canvas, r: R, min: &[i8], max: &[i8], a: f64, b: f64, gain: f32, color: Color) {
    let n = min.len().min(max.len());
    if n == 0 || r.2 < 1.0 || b <= a {
        return;
    }
    let clip = cv.clip();
    let (x0, x1) = (r.0.max(clip.0).floor(), (r.0 + r.2).min(clip.0 + clip.2));
    let (mid, per) = (r.1 + r.3 / 2.0, (b - a) / r.2 as f64);
    // On a grid of its own, so that a part painted again fits the rest.
    let mut x = r.0 + ((x0 - r.0) / 2.0).floor() * 2.0;
    while x < x1 {
        let i = ((a + (x - r.0) as f64 * per).max(0.0) as usize).min(n);
        let j = ((a + (x - r.0 + 2.0) as f64 * per).ceil().max(0.0) as usize).clamp(i, n);
        let v = (i.min(n)..j.max(i + 1).min(n)).map(|k| (max[k] as i32).max(-(min[k] as i32))).max().unwrap_or(0);
        let h = (v as f32 / 127.0 * gain).clamp(0.0, 1.0) * r.3;
        if h >= 0.5 {
            fill_rect(cv, x, mid - h / 2.0, 1.5, h.max(1.0), color);
        }
        x += 2.0;
    }
}

/// A key of an animated value, on a clip.
pub fn key_mark(cv: &mut Canvas, x: f32, y: f32, color: Color) {
    crate::icon::draw(cv, "ui/diamond", x, y, 9.0, color);
}

/// Runs `draw` with only `r` showing: the lanes beside the track heads.
pub fn lanes(cv: &mut Canvas, r: R, draw: impl FnOnce(&mut Canvas)) {
    clipped(cv, r, draw);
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

    #[test]
    fn timecodes_round_and_carry() {
        assert_eq!(timecode(75.5, 1), "1:15.5");
        assert_eq!(timecode(59.96, 1), "1:00.0");
        assert_eq!(timecode(3661.0, 0), "1:01:01");
        assert_eq!(timecode(-2.25, 2), "-0:02.25");
        assert_eq!(timecode(-0.001, 0), "0:00");
    }

    #[test]
    fn seconds_keep_their_place_and_their_numbers_apart() {
        let mut s = Seconds::new(40.0);
        let to = s.zoom(80.0, 100.0, 300.0);
        assert!((s.at(to + 100.0) - 10.0).abs() < 1e-4);
        for pps in [1.0, 7.0, 40.0, 95.0, 600.0] {
            let s = Seconds::new(pps);
            let numbered: Vec<f32> = s.ticks(0.0, 2000.0).filter(|t| t.1.is_some()).map(|t| t.0).collect();
            assert!(numbered.windows(2).all(|w| w[1] - w[0] >= MAJOR - 0.1), "{pps}: {numbered:?}");
            assert_eq!(s.ticks(0.0, 10.0).next().unwrap().1, Some(0.0));
        }
    }

    #[test]
    fn a_clip_has_ends_and_a_middle() {
        let r = (100.0, 0.0, 60.0, 40.0);
        assert_eq!([edge_at(r, 103.0), edge_at(r, 130.0), edge_at(r, 158.0)], [Some(Edge::Start), None, Some(Edge::End)]);
        assert_eq!(edge_at((100.0, 0.0, 9.0, 40.0), 104.5), None);
        assert_eq!(snap_to(4.9, &[0.0, 5.0, 4.0], 0.2), 5.0);
        assert_eq!(snap_to(4.5, &[0.0, 5.0], 0.2), 4.5);
    }

    #[test]
    fn a_sound_shorter_than_its_clip() {
        let mut pm = resvg::tiny_skia::Pixmap::new(300, 40).unwrap();
        let mut cv = Canvas::new(pm.as_mut(), 0, 0, 300, 40);
        sound(&mut cv, (0.0, 0.0, 300.0, 40.0), &[-90; 100], &[90; 100], 0.0, 300.0, 1.0, Color::BLACK);
        sound(&mut cv, (0.0, 0.0, 300.0, 40.0), &[-90; 100], &[90; 100], 200.0, 300.0, 1.0, Color::BLACK);
        let there = |x: u32| pm.pixel(x, 20).unwrap().alpha() > 0;
        assert!(there(50) && !there(150));
    }
}
