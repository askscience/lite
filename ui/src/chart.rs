//! Live charts: a history of samples in a ring buffer ([`Series`]), the sparkline
//! that draws it (a line with a soft area under it and a readout of the sample
//! under the pointer), bars that show the same history or one value per item
//! (cores), and a thin horizontal meter. LiteAura: the Monitor window's graphs
//! (`monitor-spark`, `monitor-meter`, `monitor-cores`), the desktop widgets' bar
//! sparklines, and `levelMeter.js` for the meter.
//!
//! ```ignore
//! let mut cpu = Series::new(chart::SLOTS);          // kept by the app
//! cpu.push(usage);                                  // a new reading: mark the chart's rect only
//! let max = chart::scale_max(net.iter(), false, 64.0 * 1024.0);
//! chart::sparkline(cv, r, &cpu, 100.0, chart::SLOTS, hover_index);
//! let i = chart::nearest(r, chart::SLOTS, cpu.len(), pointer_x);   // the readout's sample
//! let tip = chart::tip_rect(&text, r, chart::point_x(r, chart::SLOTS, cpu.len(), i), &label);
//! chart::tip(cv, &mut text, tip, &label);           // mark tip with the chart to repaint
//! chart::meter(cv, (x, y, w, chart::METER_H), used / total, chart::tone(pct, 101.0, 90.0));
//! chart::bars(cv, r, cpu.iter().map(|v| Some(v / 100.0)), 24, 3.0, 0.04, fill, track);
//! ```
//!
//! Colors come from the theme (`control.chart_*`, `control.meter_*`,
//! `control.warn`, `palette.danger`). Only the sparkline builds a path, of at most
//! `slots` points; everything else is plain rectangles. Repainting a chart after a
//! reading costs its rectangle, nothing else.

use resvg::tiny_skia::{Color, FillRule, GradientStop, LineCap, LineJoin, LinearGradient, PathBuilder, Point, SpreadMode, Stroke, Transform};

use crate::canvas::{fill_rect, fill_rrect, paint, Canvas};
use crate::color::fade;
use crate::geom::R;
use crate::text::{Text, Weight};
use crate::theme;

/// Samples a sparkline spans by default (90: a minute and a half at one a second).
pub const SLOTS: usize = 90;
/// Height of a [`meter`].
pub const METER_H: f32 = 4.0;
/// Text size of a [`tip`].
pub const TIP_SIZE: f32 = 10.5;
const TIP_H: f32 = 18.0;

// ---------- Series ----------

/// The last `capacity` samples, oldest first, in a ring buffer: a push never
/// allocates and never moves the others.
#[derive(Clone, Debug, Default)]
pub struct Series {
    buf: Vec<f32>,
    /// Index of the oldest sample.
    start: usize,
    len: usize,
}

impl Series {
    /// An empty series keeping at most `capacity` samples (at least one).
    pub fn new(capacity: usize) -> Series {
        Series { buf: vec![0.0; capacity.max(1)], start: 0, len: 0 }
    }

    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Adds a sample at the end; the oldest goes when the series is full. A value
    /// that is not finite counts as 0.
    pub fn push(&mut self, v: f32) {
        if self.buf.is_empty() {
            self.buf.push(0.0);
        }
        let v = if v.is_finite() { v } else { 0.0 };
        let cap = self.buf.len();
        if self.len < cap {
            self.buf[(self.start + self.len) % cap] = v;
            self.len += 1;
        } else {
            self.buf[self.start] = v;
            self.start = (self.start + 1) % cap;
        }
    }

    pub fn clear(&mut self) {
        self.start = 0;
        self.len = 0;
    }

    /// Replaces the samples with `values` (oldest first); only the newest
    /// `capacity` stay.
    pub fn assign(&mut self, values: impl IntoIterator<Item = f32>) {
        self.clear();
        for v in values {
            self.push(v);
        }
    }

    /// Sample `i`, 0 being the oldest.
    pub fn get(&self, i: usize) -> Option<f32> {
        (i < self.len).then(|| self.buf[(self.start + i) % self.buf.len()])
    }

    /// The newest sample.
    pub fn last(&self) -> Option<f32> {
        self.len.checked_sub(1).and_then(|i| self.get(i))
    }

    /// The samples, oldest first.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = f32> + '_ {
        (0..self.len).map(move |i| self.buf[(self.start + i) % self.buf.len()])
    }

    /// The largest sample (0 when empty).
    pub fn max(&self) -> f32 {
        self.iter().fold(0.0, f32::max)
    }
}

/// The top of a chart's scale: 100 for percentages, else a little above the peak
/// of `values` and never below `floor` (rates, temperatures).
pub fn scale_max(values: impl IntoIterator<Item = f32>, percent: bool, floor: f32) -> f32 {
    if percent {
        return 100.0;
    }
    values.into_iter().filter(|v| v.is_finite()).fold(floor, f32::max) * 1.15
}

// ---------- Geometry ----------

/// The x of sample `i` of `len` in a chart `r` spanning `slots` samples: the
/// newest is at the right edge, and a short history keeps the full window's
/// spacing (time runs at the same speed from the first sample).
pub fn point_x(r: R, slots: usize, len: usize, i: usize) -> f32 {
    let step = r.2 / slots.max(2).saturating_sub(1) as f32;
    r.0 + r.2 - step * len.saturating_sub(1).saturating_sub(i) as f32
}

/// The y of value `v` on a scale of `max` in a chart `r` (one pixel kept at the
/// top and the bottom for the line).
pub fn value_y(r: R, v: f32, max: f32) -> f32 {
    let top = if max > 0.0 { max } else { 1.0 };
    r.1 + r.3 - (v / top).clamp(0.0, 1.0) * (r.3 - 2.0) - 1.0
}

/// The sample nearest to `x` in a chart `r` of `len` samples spanning `slots`
/// (`None` when empty).
pub fn nearest(r: R, slots: usize, len: usize, x: f32) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let step = r.2 / slots.max(2).saturating_sub(1) as f32;
    let back = ((r.0 + r.2 - x) / step).round().max(0.0) as usize;
    Some(len - 1 - back.min(len - 1))
}

// ---------- Sparkline ----------

/// A sparkline of `s` in `r` on a scale of `max`: a soft line and the area under it
/// (`control.chart_*`). `cross`, the sample under the pointer, adds a vertical hairline
/// there; the caller draws its [`tip`].
pub fn sparkline(cv: &mut Canvas, r: R, s: &Series, max: f32, slots: usize, cross: Option<usize>) {
    area(cv, r, s, max, slots, None);
    if let Some(i) = cross.filter(|i| *i < s.len()) {
        self::cross(cv, r, s, slots, i);
    }
}

/// The hairline that marks sample `i` of `s` in a graph `r`.
pub fn cross(cv: &mut Canvas, r: R, s: &Series, slots: usize, i: usize) {
    let x = point_x(r, slots, s.len(), i).round() - 0.5;
    fill_rect(cv, x.max(r.0), r.1, 1.0, r.3, fade(theme::current().color("palette.muted"), 0.6));
}

/// The line of `s` and the area under it. With `from`, two places across `r` (0 to 1),
/// it comes out of nothing between them: a graph as the ground of a head, behind the
/// texts at its left ([`crate::head::Head::paint_chart`]).
pub fn area(cv: &mut Canvas, r: R, s: &Series, max: f32, slots: usize, from: Option<(f32, f32)>) {
    let n = s.len();
    if n == 0 || !cv.visible(r.0 - 2.0, r.1 - 2.0, r.2 + 4.0, r.3 + 4.0) {
        return;
    }
    let th = theme::current();
    // In plain greys: the line alone, beside the texts instead of coming out from under them.
    let grey = th.content_color() <= 0.0;
    let (r, from) = if grey && from.is_some() { ((r.0 + r.2 * 0.36, r.1, r.2 * 0.64, r.3), None) } else { (r, from) };
    let mut line = PathBuilder::new();
    let mut last = (0.0, 0.0);
    for (i, v) in s.iter().enumerate() {
        let (x, y) = (point_x(r, slots, n, i), value_y(r, v, max));
        if i == 0 {
            line.move_to(x, y);
        } else {
            // Level at every sample, so it never goes past one.
            let m = (last.0 + x) / 2.0;
            line.cubic_to(m, last.1, m, y, x, y);
        }
        last = (x, y);
    }
    if n == 1 {
        // One sample is a dot-sized segment, so it still shows.
        line.line_to(r.0 + r.2 - 0.5, last.1);
    }
    let Some(stroke_path) = line.clone().finish() else { return };
    line.line_to(r.0 + r.2, r.1 + r.3);
    line.line_to(point_x(r, slots, n, 0), r.1 + r.3);
    line.close();
    let fill = |c: Color| {
        let mut p = paint(c);
        if let Some((a, b)) = from {
            let stops = vec![GradientStop::new(a, fade(c, 0.0)), GradientStop::new(b, c)];
            if let Some(g) = LinearGradient::new(Point::from_xy(r.0, 0.0), Point::from_xy(r.0 + r.2, 0.0), stops, SpreadMode::Pad, Transform::identity()) {
                p.shader = g;
            }
        }
        p
    };
    if let Some(area) = line.finish().filter(|_| !grey) {
        cv.fill_path(&area, &fill(th.color("control.chart_area")), FillRule::Winding, Transform::identity(), None);
    }
    let st = Stroke { width: 2.0, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
    cv.stroke_path(&stroke_path, &fill(th.color("control.chart_line")), &st, Transform::identity(), None);
}

/// Where the readout of a sample at `x` of chart `r` goes: just above the chart,
/// centered on `x` (kept over the chart's width).
pub fn tip_rect(text: &Text, r: R, x: f32, label: &str) -> R {
    let w = (text.width(label, TIP_SIZE, Weight::Mono) + 12.0).ceil();
    let left = (x - w / 2.0).clamp(r.0 - w / 2.0, r.0 + r.2 - w / 2.0).round();
    (left, r.1 - TIP_H - 2.0, w, TIP_H)
}

/// The readout of the sample under the pointer, in `rect` from [`tip_rect`].
pub fn tip(cv: &mut Canvas, text: &mut Text, rect: R, label: &str) {
    if !cv.visible(rect.0, rect.1, rect.2, rect.3) {
        return;
    }
    let th = theme::current();
    let radius = 6.0_f32.min(th.num("style.control_radius"));
    fill_rrect(cv, rect.0 - 1.0, rect.1 - 1.0, rect.2 + 2.0, rect.3 + 2.0, radius + 1.0, th.color("control.chart_base"));
    fill_rrect(cv, rect.0, rect.1, rect.2, rect.3, radius, th.color("palette.panel"));
    let y = (rect.1 + rect.3 / 2.0 + TIP_SIZE * 0.36).round();
    text.draw(cv, label, rect.0 + 6.0, y, TIP_SIZE, Weight::Mono, th.color("palette.text"));
}

// ---------- Meter and bars ----------

/// How full a value reads: plain, getting high, or too high.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tone {
    #[default]
    Normal,
    Warn,
    Hot,
}

/// The tone of `v`: [`Tone::Hot`] from `hot`, [`Tone::Warn`] from `warn`.
pub fn tone(v: f32, warn: f32, hot: f32) -> Tone {
    if v >= hot {
        Tone::Hot
    } else if v >= warn {
        Tone::Warn
    } else {
        Tone::Normal
    }
}

/// The color of a tone, `normal` for [`Tone::Normal`].
pub fn tone_color(t: Tone, normal: Color) -> Color {
    let th = theme::current();
    match t {
        Tone::Normal => normal,
        Tone::Warn => th.color("control.warn"),
        Tone::Hot => th.color("palette.danger"),
    }
}

/// The filled width of a meter `w` wide at `frac` (0..=1), on whole pixels.
pub fn meter_fill(w: f32, frac: f32) -> f32 {
    let f = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.0 };
    (w * f).round()
}

/// A thin horizontal meter in `r` (usually [`METER_H`] high): a track filled to
/// `frac` from the left, in the tone's color.
pub fn meter(cv: &mut Canvas, r: R, frac: f32, t: Tone) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let radius = r.3 / 2.0;
    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, th.color("control.meter_track"));
    // Meters that change each second follow only where that costs nothing to speak of.
    let frac = if crate::motion::level() == crate::motion::Level::Rich && frac.is_finite() { crate::motion::follow(cv, r, 3, frac.clamp(0.0, 1.0), crate::motion::Follow::Amount) } else { frac };
    let w = meter_fill(r.2, frac);
    if w >= 1.0 {
        fill_rrect(cv, r.0, r.1, w.max(r.3), r.3, radius, tone_color(t, th.color("control.meter_fill")));
    }
}

/// Width of one of the [`cores`] and the space between two.
const CORE_W: f32 = 9.0;
const CORE_GAP: f32 = 5.0;
/// Their height in a head.
pub const CORES_H: f32 = 34.0;

/// Standing meters, one for each value (0 to 1): a processor's cores. From the left of
/// `r`, thinner when they do not all fit.
pub fn cores(cv: &mut Canvas, r: R, values: impl ExactSizeIterator<Item = f32>) {
    let n = values.len();
    if n == 0 || !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let k = (r.2 / (n as f32 * (CORE_W + CORE_GAP) - CORE_GAP)).min(1.0);
    let (w, step) = (CORE_W * k, (CORE_W + CORE_GAP) * k);
    let radius = 4.0_f32.min(w / 2.0);
    let th = theme::current();
    let (track, fill) = (th.color("palette.soft2"), th.color("palette.accent"));
    for (i, v) in values.enumerate() {
        let x = r.0 + i as f32 * step;
        // At least as much as its round foot needs to be seen.
        let h = (r.3 * v.clamp(0.09, 1.0)).round();
        fill_rrect(cv, x, r.1, w, r.3, radius, track);
        // Straight at the top, round at the foot.
        let (y0, y1, c) = (r.1 + r.3 - h, r.1 + r.3, radius.min(h));
        let mut b = PathBuilder::new();
        b.move_to(x, y0);
        b.line_to(x + w, y0);
        b.line_to(x + w, y1 - c);
        b.quad_to(x + w, y1, x + w - c, y1);
        b.line_to(x + c, y1);
        b.quad_to(x, y1, x, y1 - c);
        b.close();
        if let Some(path) = b.finish() {
            cv.fill_path(&path, &paint(fill), FillRule::Winding, Transform::identity(), None);
        }
    }
}

/// The rectangle of bar `i` of `n` in `r`, `gap` apart.
pub fn bar_rect(r: R, n: usize, gap: f32, i: usize) -> R {
    let n = n.max(1);
    let w = ((r.2 - gap * (n - 1) as f32) / n as f32).max(1.0);
    (r.0 + i as f32 * (w + gap), r.1, w, r.3)
}

/// `n` bars in `r`, each a full-height track (`track`) filled from the bottom to
/// its value (0..=1, at least `min` so a quiet bar still shows) in `fill`. The
/// values fill the last bars: a short history leaves the first ones empty, and a
/// `None` is an empty slot (the track alone, as LiteAura's `is-empty` bars).
#[allow(clippy::too_many_arguments)]
pub fn bars(cv: &mut Canvas, r: R, values: impl ExactSizeIterator<Item = Option<f32>>, n: usize, gap: f32, min: f32, fill: Color, track: Color) {
    if n == 0 || !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let skip = values.len().saturating_sub(n);
    let pad = n.saturating_sub(values.len());
    let radius = 2.0_f32.min((r.2 / n as f32) / 2.0);
    for i in 0..pad {
        let b = bar_rect(r, n, gap, i);
        fill_rrect(cv, b.0, b.1, b.2, b.3, radius, track);
    }
    for (k, v) in values.skip(skip).enumerate() {
        let b = bar_rect(r, n, gap, pad + k);
        let Some(v) = v else {
            fill_rrect(cv, b.0, b.1, b.2, b.3, radius, track);
            continue;
        };
        fill_rrect(cv, b.0, b.1, b.2, b.3, radius, track);
        let h = (b.3 * v.clamp(min, 1.0)).round().max(1.0);
        fill_rrect(cv, b.0, b.1 + b.3 - h, b.2, h, radius.min(h / 2.0), fill);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cores_stand_side_by_side_and_shrink_to_fit() {
        let mut pm = resvg::tiny_skia::Pixmap::new(120, 40).unwrap();
        cores(&mut Canvas::new(pm.as_mut(), 0, 0, 120, 40), (0.0, 0.0, 100.0, CORES_H), [1.0, 0.0].into_iter());
        let a = |x: u32, y: u32| pm.pixel(x, y).unwrap().alpha();
        assert!(a(4, 5) > 240 && a(18, 32) > 240, "the first is full, the second has a foot");
        assert!(a(18, 5) < 120 && a(11, 20) == 0, "a track, and nothing between two");
        let mut pm = resvg::tiny_skia::Pixmap::new(120, 40).unwrap();
        cores(&mut Canvas::new(pm.as_mut(), 0, 0, 120, 40), (0.0, 0.0, 100.0, CORES_H), vec![1.0; 64].into_iter());
        assert_eq!(pm.pixel(102, 20).unwrap().alpha(), 0, "never past its room");
    }

    #[test]
    fn series_is_a_ring() {
        let mut s = Series::new(3);
        assert!(s.is_empty());
        assert_eq!(s.last(), None);
        s.push(1.0);
        s.push(2.0);
        assert_eq!(s.iter().collect::<Vec<_>>(), [1.0, 2.0]);
        s.push(3.0);
        s.push(4.0);
        assert_eq!(s.len(), 3);
        assert_eq!(s.iter().collect::<Vec<_>>(), [2.0, 3.0, 4.0]);
        assert_eq!(s.get(0), Some(2.0));
        assert_eq!(s.get(3), None);
        assert_eq!(s.last(), Some(4.0));
        assert_eq!(s.max(), 4.0);
        s.push(f32::NAN);
        assert_eq!(s.last(), Some(0.0));
        s.assign([5.0, 6.0, 7.0, 8.0, 9.0]);
        assert_eq!(s.iter().collect::<Vec<_>>(), [7.0, 8.0, 9.0]);
        s.clear();
        assert_eq!(s.len(), 0);
        assert_eq!(Series::default().capacity(), 0);
        let mut d = Series::default();
        d.push(1.0);
        assert_eq!(d.last(), Some(1.0));
    }

    #[test]
    fn scale_follows_liteaura() {
        assert_eq!(scale_max([5.0, 400.0], true, 1.0), 100.0);
        assert!((scale_max([10.0, 200.0], false, 100.0) - 230.0).abs() < 1e-3);
        assert!((scale_max([1.0, f32::NAN], false, 100.0) - 115.0).abs() < 1e-3);
    }

    #[test]
    fn points_run_right_aligned() {
        let r = (0.0, 0.0, 89.0, 32.0);
        // The newest sample sits on the right edge whatever the length.
        assert_eq!(point_x(r, 90, 1, 0), 89.0);
        assert_eq!(point_x(r, 90, 10, 9), 89.0);
        assert_eq!(point_x(r, 90, 10, 0), 80.0);
        assert_eq!(point_x(r, 90, 90, 0), 0.0);
        assert_eq!(value_y(r, 100.0, 100.0), 1.0);
        assert_eq!(value_y(r, 0.0, 100.0), 31.0);
        assert_eq!(value_y(r, 500.0, 100.0), 1.0);
        assert_eq!(value_y(r, 5.0, 0.0), 1.0);
        assert_eq!(nearest(r, 90, 10, 89.0), Some(9));
        assert_eq!(nearest(r, 90, 10, 84.4), Some(4));
        assert_eq!(nearest(r, 90, 10, 0.0), Some(0));
        assert_eq!(nearest(r, 90, 10, 200.0), Some(9));
        assert_eq!(nearest(r, 90, 0, 10.0), None);
    }

    #[test]
    fn meters_and_bars() {
        assert_eq!(meter_fill(100.0, 0.426), 43.0);
        assert_eq!(meter_fill(100.0, 2.0), 100.0);
        assert_eq!(meter_fill(100.0, f32::NAN), 0.0);
        assert_eq!(tone(74.0, 75.0, 90.0), Tone::Normal);
        assert_eq!(tone(75.0, 75.0, 90.0), Tone::Warn);
        assert_eq!(tone(95.0, 75.0, 90.0), Tone::Hot);
        assert_eq!(bar_rect((10.0, 0.0, 100.0, 20.0), 4, 4.0, 0), (10.0, 0.0, 22.0, 20.0));
        assert_eq!(bar_rect((10.0, 0.0, 100.0, 20.0), 4, 4.0, 3), (88.0, 0.0, 22.0, 20.0));
    }
}
