//! What is drawn in a cell besides its text and look: the bars and small pictures of
//! conditional formats, and sparklines.

use lite_calc_core::extras::sparks::{Kind, Spark};
use lite_calc_core::rules::Bar;
use lite_ui::canvas::{fill_circle, fill_rect, paint, Canvas};
use lite_ui::color::fade;
use lite_ui::tiny_skia::{Color, FillRule, LineCap, LineJoin, Path, PathBuilder, Stroke, Transform};
use lite_ui::R;

const RED: (u8, u8, u8) = (0xe5, 0x4b, 0x4b);
const AMBER: (u8, u8, u8) = (0xf0, 0xb4, 0x29);
const GREEN: (u8, u8, u8) = (0x3f, 0xae, 0x5a);
const GRAY: (u8, u8, u8) = (0x8a, 0x90, 0x99);
const BLACK: (u8, u8, u8) = (0x33, 0x37, 0x3d);

fn ink(c: (u8, u8, u8)) -> Color {
    Color::from_rgba8(c.0, c.1, c.2, 255)
}

fn hex(c: &str) -> Option<Color> {
    let n = u32::from_str_radix(c.trim_start_matches('#'), 16).ok()?;
    Some(Color::from_rgba8((n >> 16) as u8, (n >> 8) as u8, n as u8, 255))
}

/// A bar over the ground of a cell.
pub fn bar(cv: &mut Canvas, q: R, b: &Bar, z: f32) {
    let pad = 2.0 * z;
    let (x, w, h) = (q.0 + pad, (q.2 - 2.0 * pad - 1.0).max(1.0), (q.3 - 2.0 * pad - 1.0).max(1.0));
    let Some(c) = hex(&b.color) else { return };
    let (from, to) = (x + w * b.from, x + w * b.to);
    if b.gradient {
        // It fades away from where it starts.
        let back = b.axis.as_ref().is_some_and(|a| b.to <= a.0 + 1e-3);
        const STEPS: usize = 12;
        for n in 0..STEPS {
            let (a, e) = (from + (to - from) * n as f32 / STEPS as f32, from + (to - from) * (n + 1) as f32 / STEPS as f32);
            let part = n as f32 / (STEPS - 1) as f32;
            fill_rect(cv, a.round(), q.1 + pad, (e.round() - a.round()).max(0.0), h, fade(c, 1.0 - 0.7 * if back { 1.0 - part } else { part }));
        }
    } else {
        fill_rect(cv, from.round(), q.1 + pad, (to.round() - from.round()).max(0.0), h, c);
    }
    if let Some((at, color)) = &b.axis {
        fill_rect(cv, (x + w * at).round(), q.1, z.max(1.0).round(), q.3 - 1.0, hex(color).map_or(ink(GRAY), |c| fade(c, 0.6)));
    }
}

/// A small chart in a cell; `seen`: a color as it reads on the ground.
pub fn spark(cv: &mut Canvas, q: R, s: &Spark, z: f32, seen: &dyn Fn(Color) -> Color) {
    let pad = 3.0 * z;
    let (x, y, w, h) = (q.0 + pad, q.1 + pad, q.2 - 2.0 * pad - 1.0, q.3 - 2.0 * pad - 1.0);
    if w < 2.0 || h < 2.0 || s.points.is_empty() || !cv.visible(q.0, q.1, q.2, q.3) {
        return;
    }
    let ink_of = |c: &str| seen(hex(c).unwrap_or(ink(GRAY)));
    let own = ink_of(&s.color);
    let n = s.points.len() as f32;
    let level = |f: f32| y + h * (1.0 - f);
    if s.kind == Kind::Line {
        // The first and the last at the edges.
        let wide = (s.weight * z * 96.0 / 72.0).max(0.8);
        let dot = (wide * 1.1).max(1.6 * z).min(h / 3.0);
        let (x, w) = (x + dot, w - 2.0 * dot);
        let at = |i: usize, f: f32| (if n > 1.0 { x + w * i as f32 / (n - 1.0) } else { x + w / 2.0 }, y + dot + (h - 2.0 * dot) * (1.0 - f));
        let mut run: Vec<(f32, f32)> = Vec::new();
        for i in 0..=s.points.len() {
            match s.points.get(i) {
                Some(Some(p)) => run.push(at(i, p.0)),
                Some(None) if s.over => {}
                _ => {
                    if run.len() > 1 {
                        line(cv, &run, wide, own);
                    } else if let Some(p) = run.first() {
                        fill_circle(cv, p.0, p.1, wide, own);
                    }
                    run.clear();
                }
            }
        }
        for (i, p) in s.points.iter().enumerate() {
            if let Some((f, Some(c))) = p {
                let p = at(i, *f);
                fill_circle(cv, p.0, p.1, dot, ink_of(c));
            }
        }
    } else {
        let step = w / n;
        let gap = if step > 3.0 { (step * 0.2).max(1.0) } else { 0.0 };
        for (i, p) in s.points.iter().enumerate() {
            let Some((f, c)) = p else { continue };
            let (a, b) = (level(f.max(s.zero)), level(f.min(s.zero)));
            // The least of them shows too.
            let (a, b) = if b - a < 1.0 { if *f < s.zero { (a, a + 1.0) } else { (b - 1.0, b) } } else { (a, b) };
            fill_rect(cv, x + step * i as f32 + gap / 2.0, a, (step - gap).max(0.5), b - a, c.as_deref().map_or(own, &ink_of));
        }
    }
    if let Some(c) = &s.axis {
        fill_rect(cv, x, level(s.zero).round(), w, z.max(1.0).round(), ink_of(c));
    }
}

fn shape(cv: &mut Canvas, points: &[(f32, f32)], c: Color) {
    let mut b = PathBuilder::new();
    for (i, p) in points.iter().enumerate() {
        if i == 0 { b.move_to(p.0, p.1) } else { b.line_to(p.0, p.1) }
    }
    b.close();
    fill(cv, b.finish(), c);
}

fn fill(cv: &mut Canvas, p: Option<Path>, c: Color) {
    if let Some(p) = p {
        cv.fill_path(&p, &paint(c), FillRule::Winding, Transform::identity(), None);
    }
}

fn line(cv: &mut Canvas, points: &[(f32, f32)], wide: f32, c: Color) {
    let mut b = PathBuilder::new();
    for (i, p) in points.iter().enumerate() {
        if i == 0 { b.move_to(p.0, p.1) } else { b.line_to(p.0, p.1) }
    }
    if let Some(p) = b.finish() {
        cv.stroke_path(&p, &paint(c), &Stroke { width: wide, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() }, Transform::identity(), None);
    }
}

/// An arrow, turned by `degrees` to the left from one to the right.
fn arrow(cv: &mut Canvas, (cx, cy): (f32, f32), r: f32, degrees: f32, c: Color) {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let at = |x: f32, y: f32| (cx + (x * cos + y * sin) * r, cy + (y * cos - x * sin) * r);
    shape(cv, &[at(-0.95, -0.32), at(0.05, -0.32), at(0.05, -0.85), at(1.0, 0.0), at(0.05, 0.85), at(0.05, 0.32), at(-0.95, 0.32)], c);
}

fn star(b: &mut PathBuilder, (cx, cy): (f32, f32), r: f32) {
    for n in 0..10 {
        let (a, r) = (std::f32::consts::PI * (n as f32 / 5.0 - 0.5), if n % 2 == 0 { r } else { r * 0.45 });
        let p = (cx + a.cos() * r, cy + a.sin() * r);
        if n == 0 { b.move_to(p.0, p.1) } else { b.line_to(p.0, p.1) }
    }
    b.close();
}

/// Picture `i` of a set, as `.xlsx` files name it, in a square of `s` around a point.
pub fn picture(cv: &mut Canvas, set: &str, i: u8, (cx, cy): (f32, f32), s: f32) {
    let r = s / 2.0;
    let count = set.bytes().next().map_or(3, |b| b.saturating_sub(b'0')).max(1);
    // From the worst to the best.
    let of = |list: &[(u8, u8, u8)]| ink(list[usize::from(i).min(list.len() - 1)]);
    let three = [RED, AMBER, GREEN];
    let four = [RED, AMBER, AMBER, GREEN];
    let five = [RED, AMBER, AMBER, AMBER, GREEN];
    let ladder = if count == 3 { of(&three) } else if count == 4 { of(&four) } else { of(&five) };
    let name = set.get(1..).unwrap_or("");
    match name {
        "Arrows" | "ArrowsGray" => {
            let turn = match (count, i) {
                (_, 0) => -90.0,
                (3, 1) | (5, 2) => 0.0,
                (4 | 5, 1) => -45.0,
                (4, 2) | (5, 3) => 45.0,
                _ => 90.0,
            };
            arrow(cv, (cx, cy), r, turn, if name == "Arrows" { ladder } else { ink(GRAY) });
        }
        "Flags" => {
            let c = of(&three);
            line(cv, &[(cx - r * 0.65, cy - r * 0.85), (cx - r * 0.65, cy + r * 0.9)], (r * 0.2).max(1.0), ink(GRAY));
            shape(cv, &[(cx - r * 0.5, cy - r * 0.85), (cx + r * 0.85, cy - r * 0.3), (cx - r * 0.5, cy + r * 0.25)], c);
        }
        "Signs" => match i {
            0 => shape(cv, &[(cx, cy - r), (cx + r, cy), (cx, cy + r), (cx - r, cy)], ink(RED)),
            1 => shape(cv, &[(cx, cy - r * 0.9), (cx + r, cy + r * 0.85), (cx - r, cy + r * 0.85)], ink(AMBER)),
            _ => fill_circle(cv, cx, cy, r * 0.9, ink(GREEN)),
        },
        "Symbols" | "Symbols2" => {
            let round = name == "Symbols";
            let c = of(&three);
            if round {
                fill_circle(cv, cx, cy, r, c);
            }
            let (c, k, w) = if round { (Color::WHITE, 0.45, (r * 0.24).max(1.0)) } else { (c, 0.75, (r * 0.34).max(1.0)) };
            let at = |x: f32, y: f32| (cx + x * r * k, cy + y * r * k);
            match i {
                0 => {
                    line(cv, &[at(-0.9, -0.9), at(0.9, 0.9)], w, c);
                    line(cv, &[at(0.9, -0.9), at(-0.9, 0.9)], w, c);
                }
                1 => {
                    line(cv, &[at(0.0, -1.1), at(0.0, 0.3)], w, c);
                    fill_circle(cv, cx, cy + r * k * 1.1, w * 0.6, c);
                }
                _ => line(cv, &[at(-1.0, 0.1), at(-0.3, 0.8), at(1.0, -0.8)], w, c),
            }
        }
        "Rating" => {
            for n in 0..4u8 {
                let h = 2.0 * r * (0.25 + 0.25 * f32::from(n));
                let on = i + u8::from(count == 4) > n;
                fill_rect(cv, cx - r + r * 0.5 * f32::from(n), cy + r - h, (r * 0.38).max(1.0), h, if on { ink((0x3d, 0x7c, 0xc9)) } else { fade(ink(GRAY), 0.35) });
            }
        }
        "Quarters" => {
            fill_circle(cv, cx, cy, r, ink(BLACK));
            // The rest of it is still white, the last quarter first.
            if i < 4 {
                let (a, r) = (0.5 * std::f32::consts::PI * f32::from(i) - 0.5 * std::f32::consts::PI, r * 0.84);
                let full = 1.5 * std::f32::consts::PI;
                let mut b = PathBuilder::new();
                b.move_to(cx, cy);
                for n in 0..=24 {
                    let t = a + (full - a) * n as f32 / 24.0;
                    b.line_to(cx + t.cos() * r, cy + t.sin() * r);
                }
                b.close();
                fill(cv, b.finish(), Color::WHITE);
            }
        }
        "Stars" => {
            let mut b = PathBuilder::new();
            star(&mut b, (cx, cy), r);
            let p = b.finish();
            fill(cv, p.clone(), if i == 2 { ink(AMBER) } else { fade(ink(GRAY), 0.35) });
            if i == 1 {
                lite_ui::canvas::clipped(cv, (cx - r, cy - r, r, 2.0 * r), |cv| fill(cv, p, ink(AMBER)));
            }
        }
        "Triangles" => match i {
            0 => shape(cv, &[(cx - r * 0.9, cy - r * 0.55), (cx + r * 0.9, cy - r * 0.55), (cx, cy + r * 0.7)], ink(RED)),
            1 => fill_rect(cv, cx - r * 0.9, cy - r * 0.2, r * 1.8, r * 0.4, ink(AMBER)),
            _ => shape(cv, &[(cx - r * 0.9, cy + r * 0.55), (cx + r * 0.9, cy + r * 0.55), (cx, cy - r * 0.7)], ink(GREEN)),
        },
        "Boxes" => {
            for n in 0..4u8 {
                let (x, y) = (cx + if n % 2 == 0 { -r } else { r * 0.08 }, cy + if n < 2 { r * 0.08 } else { -r });
                fill_rect(cv, x, y, r * 0.92, r * 0.92, if i > n { ink((0x3d, 0x7c, 0xc9)) } else { fade(ink(GRAY), 0.35) });
            }
        }
        // Lights, and black to red.
        _ => {
            let c = match name {
                "RedToBlack" => of(&[BLACK, GRAY, (0xf0, 0xa3, 0x9b), RED]),
                "TrafficLights" => of(&[BLACK, RED, AMBER, GREEN]),
                _ => of(&three),
            };
            if name == "TrafficLights2" {
                fill_rect(cv, cx - r, cy - r, 2.0 * r, 2.0 * r, ink(BLACK));
                fill_circle(cv, cx, cy, r * 0.75, c);
            } else {
                fill_circle(cv, cx, cy, r * 0.92, c);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_ui::tiny_skia::Pixmap;

    #[test]
    fn every_picture_of_every_set_draws_another_one() {
        for (set, n) in [("3Arrows", 3), ("3ArrowsGray", 3), ("3Flags", 3), ("3TrafficLights1", 3), ("3TrafficLights2", 3), ("3Signs", 3), ("3Symbols", 3), ("3Symbols2", 3), ("3Stars", 3), ("3Triangles", 3), ("4Arrows", 4), ("4ArrowsGray", 4), ("4RedToBlack", 4), ("4Rating", 4), ("4TrafficLights", 4), ("5Arrows", 5), ("5ArrowsGray", 5), ("5Rating", 5), ("5Quarters", 5), ("5Boxes", 5)] {
            let mut seen: Vec<Vec<u8>> = Vec::new();
            for i in 0..n {
                let mut p = Pixmap::new(20, 20).unwrap();
                picture(&mut Canvas::new(p.as_mut(), 0, 0, 20, 20), set, i, (10.0, 10.0), 14.0);
                assert!(p.data().iter().any(|b| *b > 0) && !seen.iter().any(|s| s == p.data()), "{set} {i}");
                seen.push(p.data().to_vec());
            }
        }
    }
}
