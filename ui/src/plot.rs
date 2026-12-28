//! Charts of a table's numbers (LiteAura's Calc `chart.js`): columns, bars, lines,
//! areas and a pie, with a title, a tidy axis, categories and a legend. For live
//! histories see [`crate::chart`].

use resvg::tiny_skia::{Color, FillRule, LineCap, LineJoin, PathBuilder, Stroke, Transform};

use crate::canvas::{self, fill_circle, fill_rect, fill_rrect, Canvas};
use crate::color::fade;
use crate::text::{Text, Weight};
use crate::R;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Kind {
    #[default]
    Column,
    Bar,
    Line,
    Area,
    Pie,
    /// A pie with a hole.
    Ring,
    /// Points by two numbers each: [`Plot::xs`] and the series' values.
    Scatter,
    /// The categories around a middle, a line for each series.
    Radar,
}

/// What stands by the bars, points and slices.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Says {
    #[default]
    Nothing,
    Value,
    /// The part of the whole, of a pie's slices.
    Percent,
}

/// An axis of numbers.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Axis {
    pub title: String,
    /// Where it begins and ends, over what fits the numbers.
    pub ends: (Option<f64>, Option<f64>),
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Series {
    pub name: String,
    pub values: Vec<Option<f64>>,
}

pub struct Plot<'a> {
    pub kind: Kind,
    pub title: &'a str,
    pub categories: &'a [String],
    pub series: &'a [Series],
    /// Colors of the series (a pie's slices), over the usual ones.
    pub colors: &'a [Option<Color>],
    /// The numbers of a category on top of each other.
    pub stacked: bool,
    pub legend: bool,
    pub xs: &'a [Vec<f64>],
    /// What each series is where a chart mixes them: lines over columns.
    pub kinds: &'a [Kind],
    /// The title of the axis of the categories.
    pub across: &'a str,
    /// The axis of the numbers, and the second one at the other side.
    pub up: &'a [Axis],
    /// The series that go by the second axis.
    pub second: &'a [bool],
    pub says: Says,
    /// The series without numbers by them, where the others have some.
    pub mute: &'a [bool],
    /// The series of a scatter chart with a line through their points.
    pub joined: &'a [bool],
    /// Where the axis along a scatter chart begins and ends, when that is set.
    pub along: (Option<f64>, Option<f64>),
    /// The categories run from the far end: from the bottom up, or from the right.
    pub flip: bool,
}

impl Default for Plot<'_> {
    fn default() -> Self {
        Plot { kind: Kind::Column, title: "", categories: &[], series: &[], colors: &[], stacked: false, legend: true, xs: &[], kinds: &[], across: "", up: &[], second: &[], says: Says::Nothing, mute: &[], joined: &[], along: (None, None), flip: false }
    }
}

impl Plot<'_> {
    fn color(&self, i: usize, ground: Color) -> Color {
        self.colors.get(i).copied().flatten().unwrap_or_else(|| color(i, ground))
    }

    /// How series `i` is drawn.
    fn kind(&self, i: usize) -> Kind {
        match (self.kind, self.kinds.get(i)) {
            (Kind::Column | Kind::Line | Kind::Area, Some(k @ (Kind::Column | Kind::Line | Kind::Area))) => *k,
            // Points among columns are a line there.
            (Kind::Column | Kind::Line | Kind::Area, Some(Kind::Scatter | Kind::Radar)) => Kind::Line,
            (k, _) => k,
        }
    }

    /// Which axis series `i` goes by. A chart on its side or around has one.
    fn side(&self, i: usize) -> usize {
        usize::from(matches!(self.kind, Kind::Column | Kind::Line | Kind::Area) && self.second.get(i).copied().unwrap_or(false))
    }

    /// Whether numbers stand by series `i`.
    fn speaks(&self, i: usize) -> bool {
        self.says == Says::Value && !self.mute.get(i).copied().unwrap_or(false)
    }

    /// Where along an axis of `all` something `w` wide at `at` stands.
    fn turn(&self, at: f32, w: f32, all: f32) -> f32 {
        if self.flip { all - at - w } else { at }
    }

    /// The scale of an axis: its ends and step.
    fn scale(&self, side: usize, ticks: usize) -> (f64, f64, f64) {
        let mine = || (0..self.series.len()).filter(|s| self.side(*s) == side);
        let ends = || mine().flat_map(|s| (0..self.series[s].values.len()).filter_map(move |i| self.span(s, i))).map(|e| e.1);
        let (lo, hi) = (ends().fold(f64::INFINITY, f64::min), ends().fold(f64::NEG_INFINITY, f64::max));
        // Bars and areas stand on zero.
        let flat = mine().all(|s| matches!(self.kind(s), Kind::Line | Kind::Scatter));
        let (lo, hi) = if flat { (lo, hi) } else { (lo.min(0.0), hi.max(0.0)) };
        ended(lo, hi, self.up.get(side).map_or((None, None), |a| a.ends), ticks)
    }

    /// Where the bar or point of series `s` at `i` starts and ends.
    fn span(&self, s: usize, i: usize) -> Option<(f64, f64)> {
        let v = self.series.get(s)?.values.get(i).copied().flatten()?;
        let like = |n: usize| self.kind(n) == self.kind && self.side(n) == self.side(s);
        if !self.stacked || !like(s) {
            return Some((0.0, v));
        }
        let under: f64 = self.series[..s].iter().enumerate().filter(|(n, _)| like(*n)).filter_map(|(_, r)| r.values.get(i).copied().flatten()).filter(|u| (*u < 0.0) == (v < 0.0)).sum();
        Some((under, under + v))
    }
}

/// Colors in a fixed order, for a light ground and a dark one.
const LIGHT: [[u8; 3]; 8] = [[37, 125, 224], [244, 114, 48], [0, 184, 148], [242, 166, 0], [238, 127, 172], [0, 138, 23], [106, 76, 226], [236, 70, 71]];
const DARK: [[u8; 3]; 8] = [[51, 140, 237], [231, 102, 36], [0, 168, 136], [210, 142, 5], [226, 77, 139], [10, 172, 35], [152, 135, 239], [235, 98, 99]];

/// Series `i`'s color on `ground`; past the eighth all share a grey.
pub fn color(i: usize, ground: Color) -> Color {
    let dark = ground.red() * 0.3 + ground.green() * 0.59 + ground.blue() * 0.11 < 0.5;
    let c = (if dark { DARK } else { LIGHT }).get(i).copied().unwrap_or([138, 138, 138]);
    Color::from_rgba8(c[0], c[1], c[2], 255)
}

/// A tidy axis of about `ticks` round steps over [`min`, `max`]: its ends and step.
pub fn nice(min: f64, max: f64, ticks: usize) -> (f64, f64, f64) {
    if !min.is_finite() || !max.is_finite() {
        return (0.0, 1.0, 0.2);
    }
    let (min, max) = if min == max {
        if min == 0.0 {
            (0.0, 1.0)
        } else {
            (min.min(0.0), max.max(0.0))
        }
    } else {
        (min, max)
    };
    let raw = (max - min) / ticks.max(1) as f64;
    let mag = 10f64.powf(raw.log10().floor());
    let n = raw / mag;
    let step = mag * if n <= 1.0 { 1.0 } else if n <= 2.0 { 2.0 } else if n <= 2.5 { 2.5 } else if n <= 5.0 { 5.0 } else { 10.0 };
    let (a, b) = ((min / step).floor() * step, (max / step).ceil() * step);
    // Numbers too large or too close to one another for an axis.
    if !(a < b && (b - a).is_finite() && step > 0.0) {
        return (0.0, 1.0, 0.2);
    }
    (a, b, step)
}

/// The same with the ends that are set.
fn ended(lo: f64, hi: f64, (from, to): (Option<f64>, Option<f64>), ticks: usize) -> (f64, f64, f64) {
    let (a, b) = (from.unwrap_or(lo), to.unwrap_or(hi));
    if (from.is_none() && to.is_none()) || !(a < b) {
        return nice(lo, hi, ticks);
    }
    let (min, max, step) = nice(a, b, ticks);
    let (a, b) = (from.unwrap_or(min), to.unwrap_or(max));
    if a < b {
        (a, b, step)
    } else {
        (min, max, step)
    }
}

/// Every number as its part, in hundredths, of all at its place.
pub fn shares(series: &mut [Series]) {
    for i in 0..series.iter().map(|s| s.values.len()).max().unwrap_or(0) {
        let all: f64 = series.iter().filter_map(|s| s.values.get(i).copied().flatten()).map(f64::abs).sum();
        for v in series.iter_mut().filter_map(|s| s.values.get_mut(i)?.as_mut()) {
            *v = if all > 0.0 { *v / all * 100.0 } else { 0.0 };
        }
    }
}

/// Numbers by what they tell, as many as do not run into one another.
fn tell(cv: &mut Canvas, text: &mut Text, said: Vec<(String, f32, f32)>, fs: f32, ink: Color) {
    let mut there: Vec<(f32, f32, f32)> = Vec::new();
    for (t, x, y) in said {
        let half = text.width(&t, fs, Weight::Regular) / 2.0;
        if there.len() > 400 || there.iter().any(|l| (l.1 - y).abs() < fs && x - half < l.2 && x + half > l.0) {
            continue;
        }
        there.push((x - half, y, x + half));
        text.draw_center(cv, &t, x, y.round(), fs, Weight::Regular, ink);
    }
}

fn short(n: f64, number: &dyn Fn(f64) -> String) -> String {
    let a = n.abs();
    let one = |v: f64| number((v * 10.0).round() / 10.0);
    if a >= 1e9 {
        format!("{}G", one(n / 1e9))
    } else if a >= 1e6 {
        format!("{}M", one(n / 1e6))
    } else if a >= 1e4 {
        format!("{}k", one(n / 1e3))
    } else {
        number((n * 1e4).round() / 1e4)
    }
}

/// Paints the chart in `r` (its ground is the caller's). `number` writes a number in
/// the user's language; `empty` shows when there is nothing to draw.
#[allow(clippy::too_many_arguments)]
pub fn paint(cv: &mut Canvas, text: &mut Text, r: R, p: &Plot, ground: Color, ink: Color, scale: f32, number: &dyn Fn(f64) -> String, empty: &str) {
    if !cv.visible(r.0, r.1, r.2, r.3) || r.2 < 40.0 || r.3 < 40.0 {
        return;
    }
    let (fs, pad) = (11.0 * scale, 10.0 * scale);
    let muted = fade(ink, 0.65);
    let mut top = r.1 + pad;
    if !p.title.is_empty() {
        text.draw_fit(cv, p.title, r.0 + pad, (top + 12.0 * scale).round(), 13.5 * scale, Weight::Medium, ink, r.2 - 2.0 * pad);
        top += 22.0 * scale;
    }
    let mut bottom = r.1 + r.3 - pad;
    let numbers = || p.series.iter().flat_map(|s| s.values.iter().flatten().copied());
    if numbers().next().is_none() {
        text.draw_center(cv, empty, r.0 + r.2 / 2.0, (top + bottom) / 2.0, fs + 1.0, Weight::Regular, muted);
        return;
    }
    // The legend: the series, or a pie's slices.
    let round = matches!(p.kind, Kind::Pie | Kind::Ring);
    let names: Vec<&str> = if round { p.categories.iter().map(String::as_str).collect() } else { p.series.iter().map(|s| s.name.as_str()).collect() };
    if names.len() > 1 && p.legend {
        let mut x = r.0 + pad;
        let y = bottom - 4.0 * scale;
        for (i, n) in names.iter().enumerate() {
            let w = text.width(n, fs, Weight::Regular).min(110.0 * scale) + 22.0 * scale;
            if x + w > r.0 + r.2 - pad {
                text.draw(cv, "…", x, y.round(), fs, Weight::Regular, muted);
                break;
            }
            fill_rrect(cv, x, y - 8.0 * scale, 8.0 * scale, 8.0 * scale, 2.0, p.color(i, ground));
            text.draw_fit(cv, n, x + 12.0 * scale, y.round(), fs, Weight::Regular, muted, 110.0 * scale);
            x += w;
        }
        bottom -= 20.0 * scale;
    }
    if round {
        return pie(cv, text, (r.0 + pad, top, r.2 - 2.0 * pad, bottom - top), p, ground, fs, number);
    }
    let around = p.kind == Kind::Radar;
    let side = p.kind == Kind::Bar;
    // The titles of the axes, those at the sides turned.
    let up = |i: usize| p.up.get(i).map_or("", |a| a.title.as_str());
    let (below, left_t, right_t) = match side {
        _ if around => ("", "", ""),
        true => (up(0), p.across, ""),
        false => (p.across, up(0), up(1)),
    };
    let band = 16.0 * scale;
    let mut x0 = r.0 + pad;
    let mut x1 = r.0 + r.2 - pad;
    if !below.is_empty() {
        text.draw_center(cv, below, (x0 + x1) / 2.0, (bottom - 3.0 * scale).round(), fs, Weight::Regular, muted);
        bottom -= band;
    }
    let mid = (top + bottom) / 2.0;
    let mut upright = |cv: &mut Canvas, t: &str, x: f32| {
        let w = (text.width(t, fs, Weight::Regular) + 2.0).min((bottom - top).max(8.0));
        canvas::turned(cv, (w, band), (x, mid), 90.0, |cv| {
            text.draw_fit(cv, t, 1.0, (12.0 * scale).round(), fs, Weight::Regular, muted, w);
        });
    };
    if !left_t.is_empty() {
        upright(cv, left_t, x0 + band / 2.0);
        x0 += band;
    }
    if !right_t.is_empty() {
        upright(cv, right_t, x1 - band / 2.0);
        x1 -= band;
    }
    let ticks = ((bottom - top) / (34.0 * scale)).clamp(2.0, 6.0) as usize;
    let two = (0..p.series.len()).any(|s| p.side(s) == 1);
    let axes: Vec<(f64, f64, f64)> = (0..=usize::from(two)).map(|i| p.scale(i, ticks)).collect();
    let steps = |(min, max, step): (f64, f64, f64)| (0..=(((max - min) / step * (1.0 + 1e-9)).floor().max(0.0) as usize).min(20)).map(move |i| min + step * i as f64);
    let (min, max, _) = axes[0];
    let marks: Vec<(f64, String)> = steps(axes[0]).map(|v| (v, short(v, number))).collect();
    let right: Vec<(f64, String)> = axes.get(1).into_iter().flat_map(|a| steps(*a)).map(|v| (v, short(v, number))).collect();
    let n = p.categories.len().max(1);
    let line = fade(ink, 0.12);
    let widest = |text: &Text, v: &mut dyn Iterator<Item = &str>, cap: f32| v.map(|s| text.width(s, fs, Weight::Regular)).fold(0.0, f32::max).min(cap);
    let left = if side { widest(text, &mut p.categories.iter().map(String::as_str), r.2 * 0.3) } else { widest(text, &mut marks.iter().map(|m| m.1.as_str()), r.2 * 0.3) } + pad;
    let after = if two { widest(text, &mut right.iter().map(|m| m.1.as_str()), r.2 * 0.3) + pad } else { 0.0 };
    let a = (x0 + left, top + 4.0 * scale, x1 - x0 - left - after, bottom - top - 22.0 * scale);
    if a.2 < 10.0 || a.3 < 10.0 {
        return;
    }
    let on = |(min, max, _): (f64, f64, f64), v: f64| ((v - min) / (max - min).max(1e-300)) as f32;
    let frac = |v: f64| on(axes[0], v);
    if around {
        return radar(cv, text, (x0, top, x1 - x0, bottom - top), p, ground, ink, scale, &marks, &frac, number);
    }
    for (v, l) in &marks {
        let f = frac(*v);
        if side {
            let x = (a.0 + a.2 * f).round();
            fill_rect(cv, x, a.1, 1.0, a.3, line);
            text.draw_center(cv, l, x, (a.1 + a.3 + 14.0 * scale).round(), fs, Weight::Regular, muted);
        } else {
            let y = (a.1 + a.3 * (1.0 - f)).round();
            fill_rect(cv, a.0, y, a.2, 1.0, line);
            text.draw_right(cv, l, a.0 - 6.0 * scale, y + 4.0, fs, Weight::Regular, muted);
        }
    }
    for (v, l) in &right {
        let y = (a.1 + a.3 * (1.0 - on(axes[1], *v))).round();
        text.draw(cv, l, a.0 + a.2 + 6.0 * scale, y + 4.0, fs, Weight::Regular, muted);
    }
    if p.kind == Kind::Scatter {
        return scatter(cv, text, a, p, ground, ink, scale, number, &frac);
    }
    let slot = if side { a.3 } else { a.2 } / n as f32;
    // As many category names as have room.
    let every = if side { (15.0 * scale / slot).ceil().max(1.0) } else { ((widest(text, &mut p.categories.iter().map(String::as_str), 80.0 * scale) + 8.0) / slot).ceil().max(1.0) } as usize;
    for (i, c) in p.categories.iter().enumerate().step_by(every) {
        let at = p.turn(slot * (i as f32 + 0.5), 0.0, slot * n as f32);
        if side {
            let y = (a.1 + at + 4.0).round();
            let w = text.width(c, fs, Weight::Regular).min(left - 6.0 * scale);
            text.draw_fit(cv, c, a.0 - 6.0 * scale - w, y, fs, Weight::Regular, muted, left - 6.0 * scale);
        } else {
            let room = (slot * every as f32 - 4.0).max(20.0);
            let w = text.width(c, fs, Weight::Regular).min(room);
            text.draw_fit(cv, c, a.0 + at - w / 2.0, (a.1 + a.3 + 14.0 * scale).round(), fs, Weight::Regular, muted, room);
        }
    }
    let zero = frac(0.0f64.clamp(min, max));
    // The numbers by the bars and points, over all of them.
    let mut said: Vec<(String, f32, f32)> = Vec::new();
    let says = |s: usize, v: f64| if p.speaks(s) { short(v, number) } else { String::new() };
    let of = |wanted: &'static [Kind]| p.series.iter().enumerate().filter(move |(s, _)| wanted.contains(&p.kind(*s)));
    // Areas at the back, lines in front.
    const ORDER: [&[Kind]; 3] = [&[Kind::Area], &[Kind::Column, Kind::Bar], &[Kind::Line]];
    for wanted in ORDER {
        if wanted.contains(&Kind::Column) {
            let group = slot * 0.72;
            let w = group / if p.stacked { 1 } else { of(wanted).count().max(1) } as f32;
            for (k, (s, se)) in of(wanted).enumerate() {
                let c = p.color(s, ground);
                let axis = axes[p.side(s)];
                let (min, max) = (axis.0, axis.1);
                let frac = |v: f64| on(axis, v);
                for i in 0..se.values.len() {
                    let Some((from, to)) = p.span(s, i) else { continue };
                    let (f0, f1) = (frac(from.min(to).clamp(min, max)), frac(from.max(to).clamp(min, max)));
                    let at = p.turn(slot * i as f32 + (slot - group) / 2.0 + if p.stacked { 0.0 } else { w * k as f32 }, w, slot * n as f32);
                    let q = if side { (a.0 + a.2 * f0, a.1 + at, a.2 * (f1 - f0), w - 1.0) } else { (a.0 + at, a.1 + a.3 * (1.0 - f1), w - 1.0, a.3 * (f1 - f0)) };
                    fill_rrect(cv, q.0, q.1, q.2.max(1.0), q.3.max(1.0), (2.0 * scale).min(w / 3.0), c);
                    let t = says(s, to - from);
                    if !t.is_empty() && p.stacked {
                        said.push((t, q.0 + q.2 / 2.0, q.1 + q.3 / 2.0 + 4.0 * scale));
                    } else if !t.is_empty() {
                        let half = text.width(&t, fs, Weight::Regular) / 2.0 + 4.0 * scale;
                        let low = to < from;
                        said.push(if side { (t, if low { q.0 - half } else { q.0 + q.2 + half }, q.1 + q.3 / 2.0 + 4.0 * scale) } else { (t, q.0 + q.2 / 2.0, if low { q.1 + q.3 + 12.0 * scale } else { q.1 - 4.0 * scale }) });
                    }
                }
            }
        } else {
            for (s, se) in of(wanted) {
                let c = p.color(s, ground);
                let axis = axes[p.side(s)];
                let pt = |i: usize, v: f64| (a.0 + p.turn(slot * (i as f32 + 0.5), 0.0, slot * n as f32), a.1 + a.3 * (1.0 - on(axis, v.clamp(axis.0, axis.1))));
                // A gap where a number is missing.
                let mut run: Vec<(f32, f32)> = Vec::new();
                for i in 0..=se.values.len() {
                    if let Some((from, v)) = p.span(s, i) {
                        let q = pt(i, v);
                        let t = says(s, v - from);
                        if !t.is_empty() {
                            said.push((t, q.0, q.1 - 6.0 * scale));
                        }
                        run.push(q);
                        continue;
                    }
                    if run.is_empty() {
                        continue;
                    }
                    let mut b = PathBuilder::new();
                    b.move_to(run[0].0, run[0].1);
                    run[1..].iter().for_each(|q| b.line_to(q.0, q.1));
                    if p.kind(s) == Kind::Area {
                        let mut f = b.clone();
                        let y0 = a.1 + a.3 * (1.0 - zero);
                        f.line_to(run[run.len() - 1].0, y0);
                        f.line_to(run[0].0, y0);
                        f.close();
                        if let Some(path) = f.finish() {
                            cv.fill_path(&path, &canvas::paint(fade(c, 0.3)), FillRule::Winding, Transform::identity(), None);
                        }
                    }
                    if let Some(path) = b.finish() {
                        let st = Stroke { width: 2.0 * scale, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
                        cv.stroke_path(&path, &canvas::paint(c), &st, Transform::identity(), None);
                    }
                    if p.kind(s) == Kind::Line && slot > 9.0 {
                        run.iter().for_each(|q| fill_circle(cv, q.0, q.1, 3.0 * scale, c));
                    }
                    run.clear();
                }
            }
        }
    }
    tell(cv, text, said, fs, ink);
    if zero > 0.0 && zero < 1.0 {
        if side {
            fill_rect(cv, (a.0 + a.2 * zero).round(), a.1, 1.0, a.3, fade(ink, 0.4));
        } else {
            fill_rect(cv, a.0, (a.1 + a.3 * (1.0 - zero)).round(), a.2, 1.0, fade(ink, 0.4));
        }
    }
}

/// The points of a scatter chart, with an axis of numbers along.
#[allow(clippy::too_many_arguments)]
fn scatter(cv: &mut Canvas, text: &mut Text, a: R, p: &Plot, ground: Color, ink: Color, scale: f32, number: &dyn Fn(f64) -> String, frac: &dyn Fn(f64) -> f32) {
    let x = |s: usize, i: usize| p.xs.get(s).and_then(|v| v.get(i)).copied().unwrap_or(i as f64 + 1.0);
    let all = || p.series.iter().enumerate().flat_map(|(s, r)| (0..r.values.len()).map(move |i| (s, i))).map(|(s, i)| x(s, i));
    let (min, max, step) = ended(all().fold(f64::INFINITY, f64::min), all().fold(f64::NEG_INFINITY, f64::max), p.along, (a.2 / (60.0 * scale)).clamp(2.0, 8.0) as usize);
    let along = |v: f64| a.0 + a.2 * ((v - min) / (max - min).max(1e-300)) as f32;
    let count = (((max - min) / step * (1.0 + 1e-9)).floor().max(0.0) as usize).min(20);
    for i in 0..=count {
        let v = min + step * i as f64;
        text.draw_center(cv, &short(v, number), along(v).round(), (a.1 + a.3 + 14.0 * scale).round(), 11.0 * scale, Weight::Regular, fade(ink, 0.65));
    }
    let mut said = Vec::new();
    for (s, r) in p.series.iter().enumerate() {
        let c = p.color(s, ground);
        let place = |i: usize| Some((along(x(s, i)), a.1 + a.3 * (1.0 - frac((*r.values.get(i)?)?))));
        let joined = p.joined.get(s).copied().unwrap_or(false);
        if joined {
            let (mut b, mut on) = (PathBuilder::new(), false);
            for i in 0..r.values.len() {
                match place(i) {
                    Some(q) if on => b.line_to(q.0, q.1),
                    Some(q) => b.move_to(q.0, q.1),
                    None => {}
                }
                on = place(i).is_some();
            }
            // Ends that are set cut it.
            if let Some(path) = b.finish() {
                let cut = path.bounds();
                let whole = cut.left() >= a.0 - 1.0 && cut.right() <= a.0 + a.2 + 1.0 && cut.top() >= a.1 - 1.0 && cut.bottom() <= a.1 + a.3 + 1.0;
                let st = Stroke { width: 2.0 * scale, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
                let draw = |cv: &mut Canvas| cv.stroke_path(&path, &canvas::paint(c), &st, Transform::identity(), None);
                if whole { draw(cv) } else { canvas::clipped(cv, a, draw) }
            }
        }
        // Points close together on a line are the line.
        let dots = !joined || r.values.len() as f32 * 9.0 * scale < a.2;
        for (i, v) in r.values.iter().enumerate() {
            let Some(q) = place(i).filter(|q| q.0 >= a.0 - 1.0 && q.0 <= a.0 + a.2 + 1.0 && q.1 >= a.1 - 1.0 && q.1 <= a.1 + a.3 + 1.0) else { continue };
            if dots {
                fill_circle(cv, q.0, q.1, if joined { 3.0 } else { 3.5 } * scale, c);
            }
            if let (true, Some(v)) = (p.speaks(s), v) {
                said.push((short(*v, number), q.0, q.1 - 6.0 * scale));
            }
        }
    }
    tell(cv, text, said, 11.0 * scale, ink);
}

/// Where value `f` (0 in the middle, 1 at the edge) of category `i` of `n` is.
fn around(mid: (f32, f32), rad: f32, i: usize, n: usize, f: f32) -> (f32, f32) {
    let a = i as f32 / n as f32 * std::f32::consts::TAU;
    (mid.0 + rad * f * a.sin(), mid.1 - rad * f * a.cos())
}

/// A web with a line around for each step of the axis and one for each series.
#[allow(clippy::too_many_arguments)]
fn radar(cv: &mut Canvas, text: &mut Text, r: R, p: &Plot, ground: Color, ink: Color, scale: f32, marks: &[(f64, String)], frac: &dyn Fn(f64) -> f32, number: &dyn Fn(f64) -> String) {
    let n = p.categories.len().max(p.series.iter().map(|s| s.values.len()).max().unwrap_or(0));
    let (fs, muted) = (11.0 * scale, fade(ink, 0.65));
    let mid = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
    let rad = (r.2.min(r.3) / 2.0 - 21.0 * scale).max(8.0);
    if n < 3 {
        return;
    }
    let mut web = |points: &mut dyn Iterator<Item = Option<(f32, f32)>>, color: Color, width: f32| {
        // Around once more to the first, with a gap where a number is missing.
        let v: Vec<Option<(f32, f32)>> = points.collect();
        let (mut b, mut on) = (PathBuilder::new(), false);
        for q in v.iter().chain(v.first()) {
            match q {
                Some(q) if on => b.line_to(q.0, q.1),
                Some(q) => b.move_to(q.0, q.1),
                None => {}
            }
            on = q.is_some();
        }
        if let Some(path) = b.finish() {
            cv.stroke_path(&path, &canvas::paint(color), &Stroke { width, line_join: LineJoin::Round, ..Stroke::default() }, Transform::identity(), None);
        }
    };
    for (v, _) in marks.iter().skip(1) {
        web(&mut (0..n).map(|i| Some(around(mid, rad, i, n, frac(*v)))), fade(ink, 0.12), scale.max(1.0));
    }
    for i in 0..n {
        web(&mut [Some(mid), Some(around(mid, rad, i, n, 1.0))].into_iter(), fade(ink, 0.12), scale.max(1.0));
    }
    for (s, r) in p.series.iter().enumerate() {
        web(&mut (0..n).map(|i| Some(around(mid, rad, i, n, frac((*r.values.get(i)?)?).clamp(0.0, 1.0)))), p.color(s, ground), 2.0 * scale);
    }
    let mut said = Vec::new();
    for (_, r) in p.series.iter().enumerate().filter(|s| p.speaks(s.0)) {
        for (i, v) in r.values.iter().enumerate().filter_map(|(i, v)| Some((i, (*v)?))) {
            let q = around(mid, rad, i, n, frac(v).clamp(0.0, 1.0));
            said.push((short(v, number), q.0, q.1 - 5.0 * scale));
        }
    }
    tell(cv, text, said, fs, ink);
    for (v, l) in marks {
        text.draw_right(cv, l, mid.0 - 4.0 * scale, (mid.1 - rad * frac(*v) + 4.0 * scale).round(), fs, Weight::Regular, muted);
    }
    for (i, c) in p.categories.iter().enumerate() {
        let (x, y) = around(mid, rad + 11.0 * scale, i, n, 1.0);
        // Beside the web they begin or end at it.
        let room = (if x < mid.0 - 1.0 { x - r.0 } else if x > mid.0 + 1.0 { r.0 + r.2 - x } else { r.2 }).max(1.0);
        let w = text.width(c, fs, Weight::Regular).min(room);
        let at = if x < mid.0 - 1.0 { x - w } else if x > mid.0 + 1.0 { x } else { x - w / 2.0 };
        text.draw_fit(cv, c, at, (y + 4.0 * scale).round(), fs, Weight::Regular, muted, room);
    }
}

fn pie(cv: &mut Canvas, text: &mut Text, r: R, p: &Plot, ground: Color, fs: f32, number: &dyn Fn(f64) -> String) {
    let v: Vec<f64> = p.series.first().map(|s| s.values.iter().map(|v| v.unwrap_or(0.0).max(0.0)).collect()).unwrap_or_default();
    let sum: f64 = v.iter().sum();
    if sum <= 0.0 {
        return;
    }
    let (cx, cy, rad) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, r.2.min(r.3) / 2.0 - 4.0);
    let mut at = -std::f64::consts::FRAC_PI_2;
    for (i, x) in v.iter().enumerate() {
        let to = at + x / sum * std::f64::consts::TAU;
        let steps = ((to - at) * f64::from(rad) / 3.0).ceil().clamp(1.0, 400.0) as usize;
        let mut b = PathBuilder::new();
        b.move_to(cx, cy);
        for k in 0..=steps {
            let t = at + (to - at) * k as f64 / steps as f64;
            b.line_to(cx + rad * t.cos() as f32, cy + rad * t.sin() as f32);
        }
        b.close();
        if let Some(path) = b.finish() {
            cv.fill_path(&path, &canvas::paint(p.color(i, ground)), FillRule::Winding, Transform::identity(), None);
            if v.len() > 1 {
                cv.stroke_path(&path, &canvas::paint(ground), &Stroke { width: 1.5, ..Stroke::default() }, Transform::identity(), None);
            }
        }
        at = to;
    }
    if p.kind == Kind::Ring {
        fill_circle(cv, cx, cy, rad * 0.5, ground);
    }
    if p.says == Says::Nothing {
        return;
    }
    let mut at = -std::f64::consts::FRAC_PI_2;
    for (i, x) in v.iter().enumerate() {
        let part = x / sum;
        let half = at + part * std::f64::consts::PI;
        at += part * std::f64::consts::TAU;
        // Slices too thin for it say nothing.
        if part * std::f64::consts::TAU * f64::from(rad) * 0.7 < f64::from(fs) {
            continue;
        }
        let c = p.color(i, ground);
        let ink = if c.red() * 0.3 + c.green() * 0.59 + c.blue() * 0.11 < 0.6 { Color::WHITE } else { Color::BLACK };
        let t = if p.says == Says::Percent { format!("{}%", number((part * 100.0).round())) } else { short(*x, number) };
        text.draw_center(cv, &t, cx + rad * 0.72 * half.cos() as f32, (cy + rad * 0.72 * half.sin() as f32 + fs * 0.36).round(), fs, Weight::Medium, ink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_stand_on_each_other() {
        let s = |v: &[f64]| Series { name: String::new(), values: v.iter().map(|v| Some(*v)).collect() };
        let series = [s(&[1.0, 2.0]), s(&[3.0, -1.0]), s(&[2.0, 4.0])];
        let p = Plot { series: &series, stacked: true, ..Plot::default() };
        assert_eq!((p.span(2, 0), p.span(1, 1), p.span(2, 1), p.span(2, 7)), (Some((4.0, 6.0)), Some((0.0, -1.0)), Some((2.0, 6.0)), None));
        assert_eq!(Plot { series: &series, ..Plot::default() }.span(2, 0), Some((0.0, 2.0)));
        // A line over columns starts from nothing, and is not under them.
        let p = Plot { series: &series, stacked: true, kinds: &[Kind::Column, Kind::Line, Kind::Column], ..Plot::default() };
        assert_eq!((p.span(1, 0), p.span(2, 0)), (Some((0.0, 3.0)), Some((1.0, 3.0))));
    }

    #[test]
    fn two_axes_have_each_their_scale() {
        let s = |v: &[f64]| Series { name: String::new(), values: v.iter().map(|v| Some(*v)).collect() };
        let series = [s(&[10.0, 40.0]), s(&[1000.0, 5000.0])];
        let up = [Axis { ends: (Some(5.0), None), ..Axis::default() }];
        let p = Plot { series: &series, kinds: &[Kind::Column, Kind::Line], second: &[false, true], up: &up, stacked: true, ..Plot::default() };
        assert_eq!((p.span(1, 0), p.scale(0, 5).0, p.scale(0, 5).1), (Some((0.0, 1000.0)), 5.0, 40.0));
        assert_eq!((p.scale(1, 5).0, p.scale(1, 5).1), (1000.0, 5000.0));
        let mut v = series.clone();
        shares(&mut v);
        assert!((v[0].values[0].unwrap() - 100.0 / 101.0).abs() < 1e-9);
    }

    #[test]
    fn ends_and_turns() {
        assert_eq!(ended(2.0, 9.0, (Some(-1.0), None), 5).0, -1.0);
        assert_eq!(ended(2.0, 9.0, (Some(9.0), Some(1.0)), 5), nice(2.0, 9.0, 5));
        let p = Plot { flip: true, mute: &[false, true], says: Says::Value, ..Plot::default() };
        assert_eq!((p.turn(10.0, 5.0, 100.0), Plot::default().turn(10.0, 5.0, 100.0)), (85.0, 10.0));
        assert_eq!((p.speaks(0), p.speaks(1), p.speaks(2)), (true, false, true));
    }

    #[test]
    fn a_web_begins_at_the_top() {
        let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01;
        assert!(near(around((10.0, 10.0), 8.0, 0, 4, 1.0), (10.0, 2.0)));
        assert!(near(around((10.0, 10.0), 8.0, 1, 4, 0.5), (14.0, 10.0)));
        assert!(near(around((10.0, 10.0), 8.0, 2, 4, 1.0), (10.0, 18.0)));
    }

    #[test]
    fn tidy_axes() {
        assert_eq!(nice(0.0, 97.0, 5), (0.0, 100.0, 20.0));
        assert_eq!(nice(-3.0, 12.0, 5), (-5.0, 15.0, 5.0));
        assert_eq!(nice(5.0, 5.0, 5).0, 0.0);
        assert_eq!(nice(f64::NAN, 1.0, 5), (0.0, 1.0, 0.2));
        let n = |v: f64| format!("{v}");
        assert_eq!((short(12_500.0, &n), short(3e6, &n), short(0.25, &n)), ("12.5k".into(), "3M".into(), "0.25".into()));
    }

    #[test]
    fn numbers_no_axis_can_hold() {
        for (a, b) in [(1e308, -1e308), (-1e308, 1e308), (0.0, 1e-323), (1e300, 1e300 * (1.0 + 1e-15)), (f64::MAX, f64::MAX), (5.0, 5.0), (0.0, 0.0)] {
            let (x, y, step) = nice(a.min(b), a.max(b), 5);
            assert!(x < y && step > 0.0 && (y - x).is_finite(), "{a} {b}: {x} {y} {step}");
            for ends in [(Some(5.0), None), (None, Some(-5.0)), (Some(1.0), Some(2.0))] {
                let (x, y, _) = ended(a.min(b), a.max(b), ends, 5);
                assert!(x < y, "{a} {b} {ends:?}: {x} {y}");
            }
        }
    }
}
