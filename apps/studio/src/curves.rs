//! The curves of SynthMe and WaveMe: what an oscillator, a filter, an envelope or an LFO
//! does with the knobs as they are, from the engine's own code where it can be asked.

use lite_studio_core::dsp::filter::FilterKind;
use lite_studio_core::dsp::lfo::{Lfo, LfoShape};
use lite_studio_core::dsp::osc::{Osc, Wave};
use lite_studio_core::scope;
use lite_ui::canvas::{fill_circle, fill_rrect, Canvas};
use lite_ui::color::{fade, mix};
use lite_ui::text::Text;
use lite_ui::tiny_skia::Color;
use lite_ui::{theme, Weight, R};

use crate::maker::{Shape, G};
use crate::paint::{bar, device, dot_color, polyline};
use crate::ui::P;
use crate::{Drag, Studio};

/// How much of an envelope's width its attack, its decay and its release can take.
pub const PART: f32 = 0.29;
/// The longest of them.
const LONG: f64 = 5.0;
/// Filters are drawn from this many decibels under to this many over.
const REACH: f32 = 24.0;

/// A time's share of its part: short ones have room too.
fn share(seconds: f64) -> f32 {
    ((1.0 + seconds.clamp(0.0, LONG) * 40.0).ln() / (1.0 + LONG * 40.0).ln()) as f32
}

/// The time at a share of the part.
pub fn seconds(share: f32) -> f64 {
    let s = ((1.0 + LONG * 40.0).powf(share.clamp(0.0, 1.0) as f64) - 1.0) / 40.0;
    let step = if s < 0.1 { 1000.0 } else { 100.0 };
    ((s * step).round() / step).clamp(0.001, LONG)
}

/// What a filter does to a tone `ratio` times its cutoff, in decibels.
pub fn filter_db(kind: FilterKind, ratio: f64, q: f64, poles: f64) -> f32 {
    let q = q.clamp(0.5, 24.0);
    let w2 = ratio * ratio;
    let gain = if kind == FilterKind::Ladder {
        // Four stages and the way back: k / ((1 + jw)^4 + k), as loud as the engine makes it.
        let k = (4.0 * (1.0 - 0.5 / q)).clamp(0.0, 3.95);
        let (re, im) = (1.0 - 6.0 * w2 + w2 * w2 + k, 4.0 * ratio - 4.0 * ratio * w2);
        (1.0 + 0.5 * k) / re.hypot(im)
    } else {
        let two = poles.round() >= 2.0;
        let q = if two { 0.5 + (q - 0.5) * 0.6 } else { q };
        let (re, im) = (1.0 - w2, ratio / q);
        let top = match kind {
            FilterKind::HighPass => w2,
            FilterKind::BandPass => im,
            FilterKind::Notch => (1.0 - w2).abs(),
            FilterKind::Peak => (1.0 + w2).hypot(0.0),
            _ => 1.0,
        };
        let one = top / re.hypot(im).max(1e-9);
        if two { one * one } else { one }
    };
    20.0 * gain.max(1e-6).log10() as f32
}

fn y_of(r: R, db: f32) -> f32 {
    r.1 + r.3 * (0.5 - db / (2.0 * REACH)).clamp(0.03, 0.97)
}

/// A wave over `turns` cycles, `n` values.
fn wave(i: f64, width: f64, turns: f32, n: usize) -> Vec<f32> {
    let mut o = Osc::new(Wave::from_index(i));
    o.pulse_width = width;
    // The Hammond's table starts an octave lower.
    let hz = turns as f64 * if o.wave == Wave::Hammond { 2.0 } else { 1.0 };
    (0..n).map(|_| o.tick(hz, n as f64)).collect()
}

fn swing(i: f64, turns: f32, n: usize) -> Vec<f32> {
    let mut l = Lfo::new(LfoShape::from_index(i), 7);
    (0..n).map(|_| l.tick(turns as f64, n as f64)).collect()
}

impl Studio {
    fn curve_color(&self, g: G) -> Color {
        dot_color(match g {
            G::Wave(1) => device("bitcrush"),
            G::Wave(_) => device("Oscillator"),
            G::Filter => device("filter"),
            G::Env(_) => device("Envelope"),
            G::Lfo | G::Turn(..) => device("LFO"),
            G::Module(i) => self.patch().and_then(|p| p.modules.get(i as usize)).map_or(device(""), |m| crate::maker::module_color(&m.kind)),
        })
    }

    /// The corners of an envelope in `r`: its peak, where it rests, where the key is let
    /// go, its end.
    pub fn env_dots(&self, g: G, r: R) -> [(f32, f32); 4] {
        let Some(Shape::Env { attack, decay, sustain, release, .. }) = self.shape(g) else { return [(0.0, 0.0); 4] };
        let part = r.2 * PART;
        let (top, low) = (r.1 + 8.0, r.1 + r.3 - 6.0);
        let level = low - (low - top) * self.value(sustain).clamp(0.0, 1.0) as f32;
        let a = r.0 + 6.0 + share(self.value(attack)) * part;
        let d = a + share(self.value(decay)) * part;
        let s = d + (r.2 * (1.0 - 3.0 * PART) - 12.0).max(6.0);
        [(a, top), (d, level), (s, level), (s + share(self.value(release)) * part, low)]
    }

    /// The dots that can be dragged; the third is the end of the release.
    pub fn curve_dots(&self, g: G, r: R) -> Vec<(f32, f32)> {
        match self.shape(g) {
            Some(Shape::Filter { kind, cutoff, res, poles, .. }) => {
                let db = filter_db(FilterKind::from_index(self.value(kind)), 1.0, self.value(res), self.value(poles));
                vec![(r.0 + r.2 * scope::place_of(self.value(cutoff)) as f32, y_of(r, db))]
            }
            Some(Shape::Env { .. }) => {
                let d = self.env_dots(g, r);
                vec![d[0], d[1], d[3]]
            }
            _ => Vec::new(),
        }
    }

    pub fn paint_graph(&self, cv: &mut Canvas, text: &mut Text, g: G, r: R, hover: f32) {
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        fill_rrect(cv, r.0, r.1, r.2, r.3, 7.0, fade(fg, 0.045 + 0.02 * hover));
        let (Some(shape), c) = (self.shape(g), self.curve_color(g)) else { return };
        let small = matches!(g, G::Module(_));
        let faint = fade(fg, 0.09);
        match shape {
            Shape::Wave { wave: w, width, turns } => {
                let n = (r.2 / 1.5).max(2.0) as usize;
                let i = self.value(w);
                let v = if matches!(g, G::Wave(_)) || width.is_some() { wave(i, width.map_or(0.5, |p| self.value(p)), turns, n) } else { swing(i, turns, n) };
                let top = v.iter().fold(0.05f32, |m, x| m.max(x.abs()));
                let (mid, half) = (r.1 + r.3 / 2.0, r.3 / 2.0 - 7.0);
                bar(cv, r.0 + 4.0, mid, r.2 - 8.0, 1.0, faint);
                let pts: Vec<(f32, f32)> = v.iter().enumerate().map(|(i, x)| (r.0 + 4.0 + i as f32 * (r.2 - 8.0) / (n - 1) as f32, mid - x / top * half)).collect();
                under(cv, &pts, mid, fade(c, 0.13));
                polyline(cv, &pts, 1.8, c);
            }
            Shape::Filter { kind, cutoff, res, poles, sweep } => {
                for (hz, l) in [(100.0, "100"), (1000.0, "1k"), (10_000.0, "10k")] {
                    let x = r.0 + r.2 * scope::place_of(hz) as f32;
                    bar(cv, x, r.1, 1.0, r.3, faint);
                    if !small {
                        text.draw_fit(cv, l, x + 4.0, r.1 + r.3 - 6.0, 9.5, Weight::Regular, fade(muted, 0.8), 40.0);
                    }
                }
                if !small {
                    self.paint_spectrum(cv, r, c);
                }
                let (k, q, slope) = (FilterKind::from_index(self.value(kind)), self.value(res), self.value(poles));
                let line = |at: f64| -> Vec<(f32, f32)> {
                    let n = (r.2 / 2.0) as usize;
                    (0..=n).map(|i| i as f32 / n.max(1) as f32).map(|t| (r.0 + t * r.2, y_of(r, filter_db(k, scope::hz_at(t as f64) / at, q, slope)))).collect()
                };
                let now = self.playing_value(cutoff).unwrap_or_else(|| self.value(cutoff));
                // How far its envelope opens it, dashed.
                if let Some(by) = sweep.map(|p| self.value(p)).filter(|v| *v != 0.0) {
                    let pts = line((now * 2f64.powf(by)).clamp(scope::LOW, scope::HIGH));
                    for d in pts.chunks(5) {
                        polyline(cv, &d[..d.len().min(4)], 1.3, fade(dot_color(device("Envelope")), 0.75));
                    }
                }
                let pts = line(now);
                under(cv, &pts, r.1 + r.3 - 1.0, fade(c, 0.1));
                polyline(cv, &pts, 1.8, c);
            }
            Shape::Env { bend, .. } => {
                let d = self.env_dots(g, r);
                let low = r.1 + r.3 - 6.0;
                let bend = bend.map_or(0.0, |p| self.value(p)).clamp(0.0, 1.0) as f32;
                let mut pts = vec![(r.0 + 6.0, low)];
                // The falls go straight or fast at first, as the engine is told to.
                let mut fall = |a: (f32, f32), b: (f32, f32)| {
                    let e = |t: f32| (1.0 - (-4.0 * t).exp()) / (1.0 - (-4.0f32).exp());
                    for i in 1..=12 {
                        let t = i as f32 / 12.0;
                        pts.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * (t + (e(t) - t) * bend)));
                    }
                };
                fall((r.0 + 6.0, low), d[0]);
                fall(d[0], d[1]);
                fall(d[1], d[2]);
                fall(d[2], d[3]);
                under(cv, &pts, low, fade(c, 0.12));
                polyline(cv, &pts, 1.8, c);
            }
        }
        let held = match self.drag {
            Some(Drag::Graph { g: x, dot, .. }) if x == g => Some(dot as usize),
            _ => None,
        };
        let size = if small { 3.0 } else { 4.5 };
        for (i, (x, y)) in self.curve_dots(g, r).into_iter().enumerate() {
            let more = if held == Some(i) { 2.0 } else { hover };
            fill_circle(cv, x, y, size + 1.6 + more, th.color("palette.panel"));
            fill_circle(cv, x, y, size + more * 0.7, if held == Some(i) { mix(c, fg, 0.3) } else { c });
        }
    }

    /// What the track plays, behind the filter's curve.
    fn paint_spectrum(&self, cv: &mut Canvas, r: R, c: Color) {
        let n = self.spectrum.levels.len().max(1);
        let w = r.2 / n as f32;
        for (i, l) in self.spectrum.levels.iter().enumerate().filter(|(_, l)| **l > scope::FLOOR) {
            let octaves = (scope::hz_at((i as f64 + 0.5) / n as f64) / 1000.0).log2() as f32;
            let h = ((l + 3.0 * octaves + 78.0) / 72.0).clamp(0.0, 1.0) * (r.3 - 4.0);
            if h > 0.5 {
                bar(cv, r.0 + i as f32 * w, r.1 + r.3 - h, w, h, fade(c, 0.2));
            }
        }
    }

    /// The head's look at the sound: its wave, then its frequencies.
    pub fn paint_scope(&self, cv: &mut Canvas, r: R) {
        let th = theme::current();
        let fg = th.color("palette.text");
        fill_rrect(cv, r.0, r.1, r.2, r.3, 8.0, fade(fg, 0.045));
        let c = th.color("palette.accent");
        let half = r.2 * 0.5;
        let (mid, tall) = (r.1 + r.3 / 2.0, r.3 / 2.0 - 4.0);
        let v = &self.maker.wave;
        if v.iter().any(|x| x.abs() > 1e-4) {
            // Quiet sounds are seen too.
            let top = v.iter().fold(0.12f32, |m, x| m.max(x.abs()));
            let pts: Vec<_> = v.iter().enumerate().map(|(i, x)| (r.0 + 8.0 + i as f32 * (half - 16.0) / (v.len() - 1).max(1) as f32, mid - x / top * tall)).collect();
            polyline(cv, &pts, 1.5, c);
        } else {
            bar(cv, r.0 + 8.0, mid, half - 16.0, 1.0, fade(c, 0.5));
        }
        bar(cv, r.0 + half, r.1 + 6.0, 1.0, r.3 - 12.0, fade(fg, 0.1));
        self.paint_spectrum(cv, (r.0 + half + 8.0, r.1 + 2.0, half - 16.0, r.3 - 4.0), mix(c, fg, 0.15));
    }

    /// A line to pull; a way that goes both ways starts from its middle.
    pub fn paint_slide(&self, cv: &mut Canvas, r: R, p: P, up: bool, hover: f32) {
        let th = theme::current();
        let fg = th.color("palette.text");
        let s = self.spec(p);
        let part = |v: f64| ((v - s.min) / (s.max - s.min).max(1e-9)).clamp(0.0, 1.0) as f32;
        let (v, zero) = (part(self.playing_value(p).unwrap_or_else(|| self.value(p))), if s.min < 0.0 { part(0.0) } else { 0.0 });
        let c = self.knob_color(p).map_or(th.color("palette.accent"), dot_color);
        let t = slide_track(r, up);
        fill_rrect(cv, t.0, t.1, t.2, t.3, 2.0, fade(fg, 0.12));
        let (a, b) = (v.min(zero), v.max(zero));
        let (x, y) = if up {
            fill_rrect(cv, t.0, t.1 + t.3 * (1.0 - b), t.2, t.3 * (b - a), 2.0, c);
            (r.0 + r.2 / 2.0, t.1 + t.3 * (1.0 - v))
        } else {
            fill_rrect(cv, t.0 + t.2 * a, t.1, t.2 * (b - a), t.3, 2.0, c);
            (t.0 + t.2 * v, r.1 + r.3 / 2.0)
        };
        fill_circle(cv, x, y, 6.5 + hover, th.color("palette.panel"));
        fill_circle(cv, x, y, 5.0 + hover, mix(c, fg, 0.25));
    }
}

/// The line of a slider.
pub fn slide_track(r: R, up: bool) -> R {
    if up { (r.0 + r.2 / 2.0 - 2.0, r.1 + 8.0, 4.0, r.3 - 16.0) } else { (r.0 + 8.0, r.1 + r.3 / 2.0 - 2.0, r.2 - 16.0, 4.0) }
}

/// The value of a slider at a place.
pub fn slide_at(r: R, up: bool, x: f32, y: f32, min: f64, max: f64) -> f64 {
    let t = slide_track(r, up);
    let f = if up { 1.0 - (y - t.1) / t.3 } else { (x - t.0) / t.2 }.clamp(0.0, 1.0) as f64;
    let v = min + f * (max - min);
    // The middle holds, where the ways part.
    if min < 0.0 && v.abs() < (max - min) * 0.03 { 0.0 } else { (v * 100.0).round() / 100.0 }
}

/// Fills between a line and a height.
fn under(cv: &mut Canvas, pts: &[(f32, f32)], base: f32, c: Color) {
    use lite_ui::tiny_skia::{FillRule, PathBuilder, Transform};
    let (Some(first), Some(last)) = (pts.first(), pts.last()) else { return };
    let mut pb = PathBuilder::new();
    pb.move_to(first.0, base);
    pts.iter().for_each(|p| pb.line_to(p.0, p.1));
    pb.line_to(last.0, base);
    pb.close();
    if let Some(p) = pb.finish() {
        cv.fill_path(&p, &lite_ui::canvas::paint(c), FillRule::Winding, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_studio_core::dsp::filter::Filter;

    #[test]
    fn times_come_back_from_their_place() {
        for s in [0.001, 0.02, 0.35, 1.2, 5.0] {
            assert!((seconds(share(s)) - s).abs() <= s * 0.05 + 0.001, "{s}: {}", seconds(share(s)));
        }
    }

    /// The curves are those of the filter that plays.
    #[test]
    fn a_filter_is_drawn_as_it_sounds() {
        let sr = 48_000.0;
        for (k, poles) in [(0, 1), (0, 2), (1, 1), (2, 2), (3, 1), (4, 1), (5, 1)] {
            for q in [0.7, 4.0] {
                for ratio in [0.25, 1.0, 3.0] {
                    let kind = FilterKind::from_index(k as f64);
                    let mut f = Filter::new(kind, 1000.0, q);
                    f.set_sample_rate(sr);
                    f.set_poles(poles);
                    let step = std::f64::consts::TAU * 1000.0 * ratio / sr;
                    // Quiet, for the ladder clips; the last tenth, when it has settled.
                    let y: Vec<f64> = (0..48_000).map(|i| f.tick((i as f64 * step).sin() as f32 * 0.001) as f64 * 1000.0).collect();
                    let top = y[43_200..].iter().fold(0.0f64, |m, x| m.max(x.abs()));
                    let (heard, drawn) = (20.0 * top.max(1e-6).log10() as f32, filter_db(kind, ratio, q, poles as f64));
                    assert!((heard - drawn).abs() < 1.0 || heard < -40.0 && drawn < -40.0, "{kind:?} {poles} q{q} x{ratio}: {heard} {drawn}");
                }
            }
        }
    }

    #[test]
    fn sliders_go_both_ways() {
        let r = (0.0, 0.0, 116.0, 24.0);
        assert_eq!([slide_at(r, false, 8.0, 0.0, -1.0, 1.0), slide_at(r, false, 59.0, 0.0, -1.0, 1.0), slide_at(r, false, 200.0, 0.0, -1.0, 1.0)], [-1.0, 0.0, 1.0]);
        assert_eq!(slide_at((0.0, 0.0, 26.0, 116.0), true, 0.0, 8.0, 0.0, 1.5), 1.5);
    }
}
