//! The Clock's own icons, drawn with paths like `lite_ui::icons`: each fits a
//! square of side `s` centered on (cx, cy). The ones lite-ui already has (plus,
//! close, back, check, stop, restart, sun, chevrons) are used from there.

use std::f32::consts::PI;

use lite_ui::canvas::paint;
use lite_ui::tiny_skia::{Color, FillRule, LineCap, LineJoin, PathBuilder, Stroke, Transform};
use lite_ui::Canvas;

fn stroke(cv: &mut Canvas, pb: PathBuilder, width: f32, color: Color) {
    if let Some(path) = pb.finish() {
        let st = Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
        cv.stroke_path(&path, &paint(color), &st, Transform::identity(), None);
    }
}

fn fill(cv: &mut Canvas, pb: PathBuilder, color: Color) {
    if let Some(path) = pb.finish() {
        cv.fill_path(&path, &paint(color), FillRule::Winding, Transform::identity(), None);
    }
}

fn circle(pb: &mut PathBuilder, cx: f32, cy: f32, r: f32) {
    if let Some(rect) = lite_ui::tiny_skia::Rect::from_xywh(cx - r, cy - r, 2.0 * r, 2.0 * r) {
        pb.push_oval(rect);
    }
}

fn lw(s: f32) -> f32 {
    (s * 0.09).max(1.5)
}

/// An alarm clock: a face with two bells and hands.
pub fn alarm(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let r = s * 0.3;
    let (fx, fy) = (cx, cy + s * 0.04);
    let mut pb = PathBuilder::new();
    circle(&mut pb, fx, fy, r);
    pb.move_to(fx, fy - r * 0.55);
    pb.line_to(fx, fy);
    pb.line_to(fx + r * 0.45, fy + r * 0.25);
    // The bells.
    pb.move_to(cx - s * 0.4, cy - s * 0.2);
    pb.line_to(cx - s * 0.24, cy - s * 0.36);
    pb.move_to(cx + s * 0.4, cy - s * 0.2);
    pb.line_to(cx + s * 0.24, cy - s * 0.36);
    stroke(cv, pb, lw(s), color);
}

/// An hourglass (timers).
pub fn timer(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let (w, h) = (s * 0.26, s * 0.36);
    let mut pb = PathBuilder::new();
    pb.move_to(cx - w - s * 0.04, cy - h);
    pb.line_to(cx + w + s * 0.04, cy - h);
    pb.move_to(cx - w - s * 0.04, cy + h);
    pb.line_to(cx + w + s * 0.04, cy + h);
    pb.move_to(cx - w, cy - h);
    pb.line_to(cx + w, cy - h);
    pb.line_to(cx, cy);
    pb.line_to(cx + w, cy + h);
    pb.line_to(cx - w, cy + h);
    pb.line_to(cx, cy);
    pb.close();
    stroke(cv, pb, lw(s), color);
    let mut sand = PathBuilder::new();
    sand.move_to(cx - w * 0.5, cy + h);
    sand.line_to(cx, cy + h * 0.5);
    sand.line_to(cx + w * 0.5, cy + h);
    sand.close();
    fill(cv, sand, color);
}

/// A stopwatch: a face with a crown and a hand.
pub fn stopwatch(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let r = s * 0.32;
    let (fx, fy) = (cx, cy + s * 0.07);
    let mut pb = PathBuilder::new();
    circle(&mut pb, fx, fy, r);
    pb.move_to(fx, fy);
    pb.line_to(fx + r * 0.4, fy - r * 0.5);
    pb.move_to(cx - s * 0.1, cy - s * 0.42);
    pb.line_to(cx + s * 0.1, cy - s * 0.42);
    pb.move_to(cx, cy - s * 0.42);
    pb.line_to(cx, fy - r);
    pb.move_to(fx + r * 0.78, fy - r * 0.78);
    pb.line_to(fx + r * 0.95, fy - r * 0.95);
    stroke(cv, pb, lw(s), color);
}

/// A globe: a circle with a meridian and two parallels (world clock).
pub fn globe(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let r = s * 0.38;
    let mut pb = PathBuilder::new();
    circle(&mut pb, cx, cy, r);
    if let Some(rect) = lite_ui::tiny_skia::Rect::from_xywh(cx - r * 0.45, cy - r, r * 0.9, 2.0 * r) {
        pb.push_oval(rect);
    }
    pb.move_to(cx - r, cy);
    pb.line_to(cx + r, cy);
    stroke(cv, pb, lw(s) * 0.85, color);
}

/// A pencil (edit).
pub fn pencil(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let d = s * 0.3;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - d, cy + d);
    pb.line_to(cx - d * 0.85, cy + d * 0.45);
    pb.line_to(cx + d * 0.6, cy - d * 1.0);
    pb.line_to(cx + d * 1.0, cy - d * 0.6);
    pb.line_to(cx - d * 0.45, cy + d * 0.85);
    pb.close();
    stroke(cv, pb, lw(s), color);
}

/// A bin (delete).
pub fn trash(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let (w, top, bottom) = (s * 0.24, cy - s * 0.22, cy + s * 0.36);
    let mut pb = PathBuilder::new();
    pb.move_to(cx - s * 0.34, top);
    pb.line_to(cx + s * 0.34, top);
    pb.move_to(cx - s * 0.1, top);
    pb.line_to(cx - s * 0.08, cy - s * 0.36);
    pb.line_to(cx + s * 0.08, cy - s * 0.36);
    pb.line_to(cx + s * 0.1, top);
    pb.move_to(cx - w, top);
    pb.line_to(cx - w * 0.85, bottom);
    pb.line_to(cx + w * 0.85, bottom);
    pb.line_to(cx + w, top);
    pb.move_to(cx - w * 0.3, cy - s * 0.08);
    pb.line_to(cx - w * 0.3, cy + s * 0.22);
    pb.move_to(cx + w * 0.3, cy - s * 0.08);
    pb.line_to(cx + w * 0.3, cy + s * 0.22);
    stroke(cv, pb, lw(s), color);
}

/// A filled triangle pointing right (start, resume, play a sound).
pub fn play(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let d = s * 0.3;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - d * 0.75, cy - d);
    pb.line_to(cx + d, cy);
    pb.line_to(cx - d * 0.75, cy + d);
    pb.close();
    fill(cv, pb, color);
}

/// Two bars (pause).
pub fn pause(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let (w, h) = (s * 0.12, s * 0.56);
    lite_ui::canvas::fill_rrect(cv, cx - s * 0.2, cy - h / 2.0, w, h, w * 0.3, color);
    lite_ui::canvas::fill_rrect(cv, cx + s * 0.2 - w, cy - h / 2.0, w, h, w * 0.3, color);
}

/// A five-pointed star outline (saved presets).
pub fn star(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let (ro, ri) = (s * 0.38, s * 0.16);
    let mut pb = PathBuilder::new();
    for i in 0..10 {
        let a = -PI / 2.0 + i as f32 * PI / 5.0;
        let r = if i % 2 == 0 { ro } else { ri };
        let (x, y) = (cx + r * a.cos(), cy + s * 0.03 + r * a.sin());
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.close();
    stroke(cv, pb, lw(s) * 0.85, color);
}

/// A flag (a stopwatch lap).
pub fn flag(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let (x, top) = (cx - s * 0.26, cy - s * 0.36);
    let mut pb = PathBuilder::new();
    pb.move_to(x, cy + s * 0.38);
    pb.line_to(x, top);
    pb.line_to(cx + s * 0.3, top + s * 0.1);
    pb.line_to(x, top + s * 0.4);
    stroke(cv, pb, lw(s), color);
}

/// A crescent moon drawn as an outline, so it needs no background color (night,
/// snooze): the outer circle's long arc between the two points where a second,
/// offset circle cuts it, then that circle's arc back inside.
pub fn moon(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let r = s * 0.36;
    let (dx, dy, ri) = (r * 0.5, -r * 0.42, r * 0.82);
    let d = (dx * dx + dy * dy).sqrt();
    let a = (r * r - ri * ri + d * d) / (2.0 * d);
    let phi = (a / r).clamp(-1.0, 1.0).acos();
    let tc = dy.atan2(dx);
    let steps = 18;
    let mut pb = PathBuilder::new();
    // Outer: from tc + phi the long way round to tc - phi + 2 pi.
    let (o0, o1) = (tc + phi, tc - phi + 2.0 * PI);
    for i in 0..=steps {
        let t = o0 + (o1 - o0) * i as f32 / steps as f32;
        let (x, y) = (cx + r * t.cos(), cy + r * t.sin());
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    // Inner: from the second point back to the first, on the side inside the disc.
    let (p2x, p2y) = (r * o1.cos() - dx, r * o1.sin() - dy);
    let (p1x, p1y) = (r * o0.cos() - dx, r * o0.sin() - dy);
    let q0 = p2y.atan2(p2x);
    let mut q1 = p1y.atan2(p1x);
    while q1 < q0 {
        q1 += 2.0 * PI;
    }
    let mid = (q0 + q1) / 2.0;
    let (mx, my) = (dx + ri * mid.cos(), dy + ri * mid.sin());
    if mx * mx + my * my > r * r {
        q1 -= 2.0 * PI;
    }
    for i in 1..=steps {
        let t = q0 + (q1 - q0) * i as f32 / steps as f32;
        pb.line_to(cx + dx + ri * t.cos(), cy + dy + ri * t.sin());
    }
    pb.close();
    stroke(cv, pb, lw(s) * 0.9, color);
}
