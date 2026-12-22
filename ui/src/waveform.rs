//! A sound's waveform and a level meter (LiteAura: `waveform`,
//! `levelMeter`): the Recorder's live view and player, and anything else that
//! shows audio.
//!
//! The waveform is drawn from peak buckets (`min`/`max` in -127..=127, as the
//! Recorder stores them): one bar per 3 px column, the max of the buckets
//! that fall in it, mirrored around the middle. Cheap enough for every frame
//! of a live view on the netbook: at most `w / 3` rectangles.
//!
//! ```ignore
//! waveform::paint(cv, r, &peaks.min, &peaks.max, 0..peaks.max.len(), Some(0.4), None);
//! waveform::meter(cv, (x, y, 160.0, 6.0), level);
//! ```

use std::ops::Range;

use resvg::tiny_skia::Color;

use crate::canvas::{fill_rect, fill_rrect, Canvas};
use crate::color::fade;
use crate::geom::R;
use crate::theme;

/// Column pitch and bar width, px.
const PITCH: f32 = 3.0;
const BAR: f32 = 2.0;

/// The bar heights (0..=1) for `cols` columns over `range` of the buckets.
pub fn columns(min: &[i8], max: &[i8], range: Range<usize>, cols: usize, out: &mut Vec<f32>) {
    out.clear();
    let n = min.len().min(max.len());
    let (a, b) = (range.start.min(n), range.end.min(n));
    if cols == 0 {
        return;
    }
    let span = b.saturating_sub(a) as f32;
    for c in 0..cols {
        let lo = a + (c as f32 * span / cols as f32) as usize;
        let hi = (a + ((c + 1) as f32 * span / cols as f32).ceil() as usize).clamp(lo, b);
        let v = (lo..hi.max(lo + 1).min(b)).map(|i| (max[i] as i32).max(-(min[i] as i32))).max().unwrap_or(0);
        out.push((v as f32 / 127.0).clamp(0.0, 1.0));
    }
}

/// Paints the waveform of `range` in `r`. `progress` (0..=1) colors the
/// part played; `sel` (0..=1, 0..=1) dims what lies outside a selection
/// (trimming).
pub fn paint(cv: &mut Canvas, r: R, min: &[i8], max: &[i8], range: Range<usize>, progress: Option<f32>, sel: Option<(f32, f32)>) {
    let th = theme::current();
    let accent = th.color("palette.accent");
    let muted = fade(th.color("palette.muted"), 0.55);
    let cols = (r.2 / PITCH).floor().max(0.0) as usize;
    let mut h = Vec::with_capacity(cols);
    columns(min, max, range, cols, &mut h);
    paint_columns(cv, r, &h, progress, sel, accent, muted);
}

/// Paints bar heights already computed (a live view keeps its own).
pub fn paint_columns(cv: &mut Canvas, r: R, heights: &[f32], progress: Option<f32>, sel: Option<(f32, f32)>, on: Color, off: Color) {
    let mid = r.1 + r.3 / 2.0;
    let n = heights.len().max(1) as f32;
    for (i, &v) in heights.iter().enumerate() {
        let t = (i as f32 + 0.5) / n;
        let x = r.0 + i as f32 * PITCH;
        let bh = (v * (r.3 - 2.0)).max(2.0);
        let played = progress.is_some_and(|p| t <= p);
        let out = sel.is_some_and(|(a, b)| t < a || t > b);
        let c = if out {
            fade(off, 0.35)
        } else if played || progress.is_none() && sel.is_none() {
            on
        } else {
            off
        };
        fill_rect(cv, x, (mid - bh / 2.0).round(), BAR, bh.round(), c);
    }
}

/// The columns a width holds.
pub fn columns_for(w: f32) -> usize {
    (w / PITCH).floor().max(0.0) as usize
}

/// A horizontal level meter: `level` 0..=1 (already shaped, e.g. a dB
/// scale), green to amber to red near the top.
pub fn meter(cv: &mut Canvas, r: R, level: f32) {
    let th = theme::current();
    let rad = r.3 / 2.0;
    fill_rrect(cv, r.0, r.1, r.2, r.3, rad, th.color("control.button_secondary"));
    let l = level.clamp(0.0, 1.0);
    if l <= 0.0 {
        return;
    }
    let c = if l > 0.9 {
        th.color("palette.danger")
    } else if l > 0.7 {
        Color::from_rgba8(0xf5, 0xa6, 0x23, 0xff)
    } else {
        th.color("palette.accent")
    };
    fill_rrect(cv, r.0, r.1, (r.2 * l).max(r.3), r.3, rad, c);
}

/// A sample block's level for [`meter`]: its peak on a -50..0 dB scale.
pub fn level_of(pcm: &[i16]) -> f32 {
    let peak = pcm.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0) as f32 / 32768.0;
    if peak <= 0.0 {
        return 0.0;
    }
    ((20.0 * peak.log10() + 50.0) / 50.0).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_take_the_loudest_bucket() {
        let min = [-10i8, -127, 0, 0];
        let max = [5i8, 20, 64, 0];
        let mut out = Vec::new();
        columns(&min, &max, 0..4, 2, &mut out);
        assert_eq!(out, vec![1.0, 64.0 / 127.0]);
        columns(&min, &max, 0..4, 8, &mut out);
        assert_eq!(out.len(), 8);
        columns(&min, &max, 2..2, 3, &mut out);
        assert!(out.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn levels_are_on_a_db_scale() {
        assert_eq!(level_of(&[0, 0]), 0.0);
        assert!((level_of(&[32767]) - 1.0).abs() < 0.01);
        let quiet = level_of(&[328]);
        assert!((quiet - 0.2).abs() < 0.01, "{quiet}"); // -40 dB
    }
}
