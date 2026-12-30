//! A mixer's fader and its level meter (LiteAura's Studio console and
//! `levelMeter.js`): an audio taper where 0 dB sits near the top, a scale in
//! decibels, a peak meter with a hold mark and a clip light that stays on
//! until it is pressed.
//!
//! ```ignore
//! let g = fader::gain_at(r, y);                         // a press or a drag on the track
//! meter.update(peak, now);                              // when new peaks arrive
//! if meter.moved() { cx.mark_area(id, fader::meter_rect(r)) }
//! fader::paint(cv, &mut text, r, gain, Some(&meter), hover);
//! fader::paint_meter(cv, bar, &meter, false);           // a meter on its own
//! ```

use std::time::{Duration, Instant};

use resvg::tiny_skia::Color;

use crate::access::{self, Info, Role};
use crate::canvas::{fill_circle, fill_rect, fill_rrect, Canvas};
use crate::color::{fade, rgba};
use crate::geom::R;
use crate::text::{Text, Weight};
use crate::theme;

/// The narrowest a fader reads well at (scale, track, meter).
pub const W: f32 = 52.0;
/// The loudest a fader goes: +6 dB.
pub const MAX: f32 = 2.0;
/// Room under the track for the value.
const VALUE_H: f32 = 18.0;
const THUMB_H: f32 = 12.0;
const FLOOR_DB: f32 = -60.0;
const HOLD: Duration = Duration::from_millis(1500);
/// Decibels a meter falls a second.
const FALL: f32 = 30.0;

pub fn to_db(gain: f32) -> f32 {
    20.0 * gain.max(1e-9).log10()
}

pub fn from_db(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Place on the track (0 at the bottom, 1 at the top) of a gain.
pub fn place(gain: f32) -> f32 {
    (gain.clamp(0.0, MAX) / MAX).cbrt()
}

pub fn gain(place: f32) -> f32 {
    place.clamp(0.0, 1.0).powi(3) * MAX
}

/// "+1.5", "−6.0", "−∞".
pub fn label(gain: f32) -> String {
    let db = to_db(gain);
    if db < FLOOR_DB {
        return "\u{2212}\u{221e}".into();
    }
    let r = (db * 10.0).round() / 10.0;
    let sign = if r > 0.0 { "+" } else if r < 0.0 { "\u{2212}" } else { "" };
    format!("{sign}{:.1}", r.abs())
}

/// Where the thumb travels.
pub fn track(r: R) -> R {
    (r.0 + r.2 / 2.0 - 2.0, r.1 + THUMB_H / 2.0, 4.0, (r.3 - VALUE_H - THUMB_H).max(1.0))
}

/// The meter beside the track.
pub fn meter_rect(r: R) -> R {
    (r.0 + r.2 - 9.0, r.1, 7.0, r.3 - VALUE_H)
}

/// The gain under height `y`.
pub fn gain_at(r: R, y: f32) -> f32 {
    let t = track(r);
    gain(1.0 - (y - t.1) / t.3)
}

/// The gain after a fine drag of `dy` pixels (down) from `from`.
pub fn gain_fine(from: f32, dy: f32) -> f32 {
    gain(place(from) - dy / 600.0)
}

/// A meter's fall, hold and clip light.
#[derive(Clone, Debug)]
pub struct Meter {
    peak: f32,
    hold: f32,
    held: Option<Instant>,
    at: Option<Instant>,
    pub clip: bool,
    /// What was last painted, in steps too small to see.
    seen: (u8, u8, bool),
}

impl Default for Meter {
    fn default() -> Meter {
        Meter { peak: 0.0, hold: 0.0, held: None, at: None, clip: false, seen: (0, 0, false) }
    }
}

/// Place on a meter (0 to 1) of a peak: -60 to +6 dBFS.
pub fn meter_place(peak: f32) -> f32 {
    ((to_db(peak) - FLOOR_DB) / (6.0 - FLOOR_DB)).clamp(0.0, 1.0)
}

impl Meter {
    /// The highest peak since the last call.
    pub fn update(&mut self, peak: f32, now: Instant) {
        let dt = self.at.map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f32()).min(1.0);
        self.at = Some(now);
        self.peak = peak.max(self.peak * from_db(-FALL * dt));
        if self.peak < 1e-4 {
            self.peak = 0.0;
        }
        if self.peak >= self.hold || self.held.is_none_or(|t| now.saturating_duration_since(t) > HOLD) {
            self.hold = self.peak;
            self.held = Some(now);
        }
        self.clip |= peak >= 0.999;
    }

    /// How loud it is now (1 is full).
    pub fn peak(&self) -> f32 {
        self.peak
    }

    fn steps(&self) -> (u8, u8, bool) {
        ((meter_place(self.peak) * 200.0) as u8, (meter_place(self.hold) * 200.0) as u8, self.clip)
    }

    /// Whether it looks different since the last time this said so.
    pub fn moved(&mut self) -> bool {
        let s = self.steps();
        let moved = s != self.seen;
        self.seen = s;
        moved
    }

    /// Nothing plays: down at once (the clip light stays).
    pub fn rest(&mut self) {
        (self.peak, self.hold, self.held) = (0.0, 0.0, None);
    }

    /// Still falling.
    pub fn is_up(&self) -> bool {
        self.peak > 0.0 || self.hold > 0.0
    }
}

/// A level meter filling `r`, bottom to top or left to right.
pub fn paint_meter(cv: &mut Canvas, r: R, m: &Meter, vertical: bool) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let danger = th.color("palette.danger");
    let short = r.2.min(r.3);
    // The clip light takes the loud end.
    let light = (short * 0.9).max(3.0);
    let bar = if vertical { (r.0, r.1 + light + 2.0, r.2, r.3 - light - 2.0) } else { (r.0, r.1, r.2 - light - 2.0, r.3) };
    let lamp = if vertical { (r.0, r.1, r.2, light) } else { (r.0 + r.2 - light, r.1, light, r.3) };
    let rad = (short / 2.0).min(2.0);
    fill_rrect(cv, bar.0, bar.1, bar.2, bar.3, rad, th.color("control.meter_track"));
    fill_rrect(cv, lamp.0, lamp.1, lamp.2, lamp.3, rad, if m.clip { danger } else { th.color("control.meter_track") });
    // Three stretches: up to -12 dB, up to 0 dB, over.
    let f = meter_place(m.peak);
    let mut from = 0.0;
    for (db, c) in [(-12.0, th.color("palette.accent")), (0.0, th.color("control.warn")), (6.0, danger)] {
        let to = meter_place(from_db(db)).min(f);
        if to > from {
            stretch(cv, bar, from, to, vertical, c);
        }
        from = from.max(to);
    }
    let h = meter_place(m.hold);
    if h > 0.01 {
        let px = 1.5 / if vertical { bar.3 } else { bar.2 };
        stretch(cv, bar, (h - px).max(0.0), h, vertical, th.color("palette.text"));
    }
}

fn stretch(cv: &mut Canvas, r: R, a: f32, b: f32, vertical: bool, c: Color) {
    // Half pixels are fine enough, and nothing thinner is left to draw.
    let snap = |x: f32| (x * 2.0).round() / 2.0;
    let (long, from) = if vertical { (r.3, r.1) } else { (r.2, r.0) };
    let (p, q) = if vertical { (snap(from + long * (1.0 - b)), snap(from + long * (1.0 - a))) } else { (snap(from + long * a), snap(from + long * b)) };
    if q - p < 0.5 {
        return;
    }
    if vertical {
        fill_rect(cv, r.0, p, r.2, q - p, c);
    } else {
        fill_rect(cv, p, r.1, q - p, r.3, c);
    }
}

/// The fader in `r`: scale, track, thumb, meter, value.
pub fn paint(cv: &mut Canvas, text: &mut Text, r: R, value: f32, meter: Option<&Meter>, hover: f32) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
    crate::touch::grabs(cv, r);
    let t = track(r);
    let pad = crate::nav::SLIDER_PAD;
    access::add(cv, (r.0, t.1 - pad, r.2, t.3 + 2.0 * pad), || Info::new(Role::Slider, "").value(place(value)));
    for db in [6.0f32, 0.0, -6.0, -12.0, -24.0, -48.0] {
        let y = (t.1 + t.3 * (1.0 - place(from_db(db)))).round();
        fill_rect(cv, t.0 - 7.0, y, 5.0, 1.0, fade(muted, 0.5));
        text.draw_right(cv, &format!("{}", db.abs() as i32), t.0 - 9.0, y + 3.0, 8.0, Weight::Regular, muted);
    }
    fill_rrect(cv, t.0, t.1, t.2, t.3, 2.0, th.color("control.meter_track"));
    let y = t.1 + t.3 * (1.0 - place(value));
    fill_rrect(cv, t.0, y, t.2, t.1 + t.3 - y, 2.0, accent);
    let w = 18.0;
    fill_rrect(cv, t.0 + 2.0 - w / 2.0, (y - THUMB_H / 2.0).round(), w, THUMB_H, 3.0, crate::color::mix(fg, rgba(255, 255, 255, 1.0), 0.2 * hover));
    fill_rect(cv, t.0 + 4.0 - w / 2.0, y.round(), w - 4.0, 1.0, th.color("palette.panel"));
    if let Some(m) = meter {
        paint_meter(cv, meter_rect(r), m, true);
    }
    text.draw_center(cv, &label(value), r.0 + r.2 / 2.0, r.1 + r.3 - 4.0, 10.5, Weight::Regular, if value == 1.0 { muted } else { fg });
}

/// A colored dot naming a track, as in a mixer's strip head.
pub fn dot(cv: &mut Canvas, x: f32, cy: f32, color: Color) {
    fill_circle(cv, x + 4.0, cy, 4.0, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_taper_puts_0_db_near_the_top() {
        assert!((place(1.0) - 0.794).abs() < 0.001);
        assert_eq!((gain(1.0), gain(0.0)), (2.0, 0.0));
        for g in [0.01, 0.5, 1.0, 1.9] {
            assert!((gain(place(g)) - g).abs() < 1e-4);
        }
        let r = (0.0, 0.0, W, 160.0);
        let t = track(r);
        assert!((gain_at(r, t.1) - 2.0).abs() < 1e-4 && gain_at(r, 900.0) == 0.0);
        assert!(gain_fine(1.0, 60.0) < 1.0);
        assert_eq!([label(1.0), label(2.0), label(0.5), label(0.0)], ["0.0", "+6.0", "\u{2212}6.0", "\u{2212}\u{221e}"]);
    }

    #[test]
    fn meters_jump_up_fall_and_hold() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut m = Meter::default();
        assert!(!m.moved());
        m.update(0.5, ms(0));
        assert!(m.moved() && !m.moved());
        m.update(0.0, ms(500));
        // Half a second at 30 dB a second.
        assert!((to_db(m.peak) - to_db(0.5) + 15.0).abs() < 0.1);
        assert_eq!(m.hold, 0.5);
        m.update(0.0, ms(1600));
        assert!(m.hold < 0.5 && !m.clip);
        m.update(1.2, ms(1700));
        m.rest();
        assert!(m.clip && !m.is_up());
    }
}
