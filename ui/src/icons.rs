//! Small vector icons drawn with paths, so they stay sharp at any size and cost no files.
//! Every icon fits a square of side `s` centered on (cx, cy).

use std::f32::consts::PI;

use resvg::tiny_skia::{Color, FillRule, LineCap, LineJoin, PathBuilder, Stroke, Transform};

use crate::canvas::{fill_circle, fill_rrect, paint, Canvas};

/// An icon drawer: (canvas, center x, center y, side, color). Most icons here have
/// this shape, and controls that show an icon (buttons, chips, tabs) take one, so
/// an app passes its own icons the same way.
pub type IconFn = fn(&mut Canvas, f32, f32, f32, Color);

/// Appends an arc (angles in radians, y down) made of cubic segments of at most 90°.
fn arc(pb: &mut PathBuilder, cx: f32, cy: f32, r: f32, a0: f32, a1: f32, start: bool) {
    let n = ((a1 - a0).abs() / (PI / 2.0)).ceil().max(1.0) as usize;
    let step = (a1 - a0) / n as f32;
    let (x0, y0) = (cx + r * a0.cos(), cy + r * a0.sin());
    if start {
        pb.move_to(x0, y0);
    } else {
        pb.line_to(x0, y0);
    }
    for i in 0..n {
        let a = a0 + step * i as f32;
        let b = a + step;
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        let (p0x, p0y) = (cx + r * a.cos(), cy + r * a.sin());
        let (p3x, p3y) = (cx + r * b.cos(), cy + r * b.sin());
        pb.cubic_to(
            p0x - k * r * a.sin(),
            p0y + k * r * a.cos(),
            p3x + k * r * b.sin(),
            p3y - k * r * b.cos(),
            p3x,
            p3y,
        );
    }
}

fn stroke(pm: &mut Canvas, pb: PathBuilder, width: f32, color: Color) {
    if let Some(path) = pb.finish() {
        let st = Stroke { width, line_cap: LineCap::Round, ..Stroke::default() };
        pm.stroke_path(&path, &paint(color), &st, Transform::identity(), None);
    }
}

fn fill(pm: &mut Canvas, pb: PathBuilder, color: Color) {
    if let Some(path) = pb.finish() {
        pm.fill_path(&path, &paint(color), FillRule::Winding, Transform::identity(), None);
    }
}

/// Wi-Fi fan: `level` arcs out of three are lit, the rest drawn in `dim`.
pub fn wifi(pm: &mut Canvas, cx: f32, cy: f32, s: f32, level: u32, on: Color, dim: Color) {
    let (ox, oy) = (cx, cy + s * 0.36);
    let w = (s * 0.11).max(1.6);
    for i in 1..=3u32 {
        let r = s * 0.24 * i as f32;
        let mut pb = PathBuilder::new();
        arc(&mut pb, ox, oy, r, -PI * 0.75, -PI * 0.25, true);
        stroke(pm, pb, w, if i <= level { on } else { dim });
    }
    fill_circle(pm, ox, oy - w * 0.2, w * 0.85, if level > 0 { on } else { dim });
}

pub fn speaker(pm: &mut Canvas, cx: f32, cy: f32, s: f32, muted: bool, level: f32, color: Color) {
    let x = cx - s * 0.38;
    let mut pb = PathBuilder::new();
    pb.move_to(x, cy - s * 0.13);
    pb.line_to(x + s * 0.17, cy - s * 0.13);
    pb.line_to(x + s * 0.4, cy - s * 0.36);
    pb.line_to(x + s * 0.4, cy + s * 0.36);
    pb.line_to(x + s * 0.17, cy + s * 0.13);
    pb.line_to(x, cy + s * 0.13);
    pb.close();
    fill(pm, pb, color);
    let w = (s * 0.09).max(1.5);
    if muted {
        let (mx, d) = (cx + s * 0.26, s * 0.13);
        let mut pb = PathBuilder::new();
        pb.move_to(mx - d, cy - d);
        pb.line_to(mx + d, cy + d);
        pb.move_to(mx + d, cy - d);
        pb.line_to(mx - d, cy + d);
        stroke(pm, pb, w, color);
        return;
    }
    let waves = if level <= 0.01 { 0 } else if level < 0.5 { 1 } else { 2 };
    for i in 0..waves {
        let r = s * (0.16 + 0.16 * i as f32);
        let mut pb = PathBuilder::new();
        arc(&mut pb, cx + s * 0.06, cy, r, -PI * 0.3, PI * 0.3, true);
        stroke(pm, pb, w, color);
    }
}

pub fn sun(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    fill_circle(pm, cx, cy, s * 0.2, color);
    let mut pb = PathBuilder::new();
    for i in 0..8 {
        let a = i as f32 * PI / 4.0;
        pb.move_to(cx + s * 0.32 * a.cos(), cy + s * 0.32 * a.sin());
        pb.line_to(cx + s * 0.44 * a.cos(), cy + s * 0.44 * a.sin());
    }
    stroke(pm, pb, (s * 0.08).max(1.4), color);
}

pub fn power(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let w = (s * 0.1).max(1.6);
    let mut pb = PathBuilder::new();
    arc(&mut pb, cx, cy + s * 0.04, s * 0.34, -PI * 0.5 + 0.75, PI * 1.5 - 0.75, true);
    pb.move_to(cx, cy - s * 0.42);
    pb.line_to(cx, cy - s * 0.04);
    stroke(pm, pb, w, color);
}

pub fn restart(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let w = (s * 0.1).max(1.6);
    let r = s * 0.34;
    let mut pb = PathBuilder::new();
    arc(&mut pb, cx, cy, r, -PI * 0.35, PI * 1.45, true);
    stroke(pm, pb, w, color);
    // Arrow head at the start of the arc.
    let a = -PI * 0.35;
    let (hx, hy) = (cx + r * a.cos(), cy + r * a.sin());
    let mut pb = PathBuilder::new();
    pb.move_to(hx + s * 0.02, hy - s * 0.2);
    pb.line_to(hx + s * 0.14, hy + s * 0.08);
    pb.line_to(hx - s * 0.16, hy + s * 0.04);
    pb.close();
    fill(pm, pb, color);
}

/// A crescent: a disc with a second disc in the background color cut out of it.
pub fn moon(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color, bg: Color) {
    let r = s * 0.36;
    fill_circle(pm, cx, cy, r, color);
    fill_circle(pm, cx + r * 0.55, cy - r * 0.45, r * 0.82, bg);
}

pub fn lock(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let w = (s * 0.1).max(1.6);
    let mut pb = PathBuilder::new();
    arc(&mut pb, cx, cy - s * 0.1, s * 0.18, PI, PI * 2.0, true);
    pb.line_to(cx + s * 0.18, cy);
    pb.move_to(cx - s * 0.18, cy - s * 0.1);
    pb.line_to(cx - s * 0.18, cy);
    stroke(pm, pb, w, color);
    fill_rrect(pm, cx - s * 0.3, cy - s * 0.02, s * 0.6, s * 0.44, s * 0.08, color);
}

pub fn logout(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let w = (s * 0.1).max(1.6);
    let mut pb = PathBuilder::new();
    pb.move_to(cx + s * 0.02, cy - s * 0.38);
    pb.line_to(cx - s * 0.36, cy - s * 0.38);
    pb.line_to(cx - s * 0.36, cy + s * 0.38);
    pb.line_to(cx + s * 0.02, cy + s * 0.38);
    pb.move_to(cx - s * 0.1, cy);
    pb.line_to(cx + s * 0.4, cy);
    pb.move_to(cx + s * 0.24, cy - s * 0.16);
    pb.line_to(cx + s * 0.4, cy);
    pb.line_to(cx + s * 0.24, cy + s * 0.16);
    stroke(pm, pb, w, color);
}

/// A gear: eight teeth around a disc, with a hole in the background color.
pub fn gear(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color, bg: Color) {
    let (ro, ri) = (s * 0.46, s * 0.34);
    let teeth = 8;
    let mut pb = PathBuilder::new();
    for i in 0..teeth * 4 {
        // Each tooth: two points on the outer radius, two on the inner one.
        let a = (i as f32 + 0.5) * PI * 2.0 / (teeth * 4) as f32;
        let r = if (i / 2) % 2 == 0 { ro } else { ri };
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.close();
    fill(pm, pb, color);
    fill_circle(pm, cx, cy, s * 0.15, bg);
}

/// Speech bubble: a rounded box with a small tail at the bottom left.
pub fn chat(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let (w, h) = (s * 0.9, s * 0.66);
    let (x, y) = (cx - w / 2.0, cy - s * 0.42);
    let mut pb = PathBuilder::new();
    let r = s * 0.16;
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + w * 0.42, y + h);
    pb.line_to(x + w * 0.2, y + h + s * 0.2);
    pb.line_to(x + w * 0.24, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    stroke(pm, pb, s * 0.09, color);
}

/// Plus sign.
pub fn plus(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let d = s * 0.36;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - d, cy);
    pb.line_to(cx + d, cy);
    pb.move_to(cx, cy - d);
    pb.line_to(cx, cy + d);
    stroke(pm, pb, s * 0.1, color);
}

/// Diagonal cross.
pub fn close(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let d = s * 0.28;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - d, cy - d);
    pb.line_to(cx + d, cy + d);
    pb.move_to(cx + d, cy - d);
    pb.line_to(cx - d, cy + d);
    stroke(pm, pb, s * 0.1, color);
}

/// Strokes with round caps and round joins.
fn stroke_round(pm: &mut Canvas, pb: PathBuilder, width: f32, color: Color) {
    if let Some(path) = pb.finish() {
        let st = Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
        pm.stroke_path(&path, &paint(color), &st, Transform::identity(), None);
    }
}

/// Chevron pointing up.
pub fn chevron_up(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let d = s * 0.24;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - d * 1.3, cy + d * 0.6);
    pb.line_to(cx, cy - d * 0.7);
    pb.line_to(cx + d * 1.3, cy + d * 0.6);
    stroke_round(pm, pb, (s * 0.09).max(1.5), color);
}

/// Chevron pointing down.
pub fn chevron_down(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let d = s * 0.24;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - d * 1.3, cy - d * 0.6);
    pb.line_to(cx, cy + d * 0.7);
    pb.line_to(cx + d * 1.3, cy - d * 0.6);
    stroke_round(pm, pb, (s * 0.09).max(1.5), color);
}

/// Chevron pointing left.
pub fn back(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let d = s * 0.22;
    let mut pb = PathBuilder::new();
    pb.move_to(cx + d * 0.6, cy - d * 1.4);
    pb.line_to(cx - d * 0.8, cy);
    pb.line_to(cx + d * 0.6, cy + d * 1.4);
    stroke(pm, pb, s * 0.1, color);
}

/// Three dots in a row (⋯): a "More" menu.
pub fn more(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let (d, r) = (s * 0.3, (s * 0.085).max(1.2));
    for x in [cx - d, cx, cx + d] {
        fill_circle(pm, x, cy, r, color);
    }
}

/// Window with an arrow leaving it (detach), or a panel docked left (attach).
pub fn detach(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color, docked: bool) {
    let w = s * 0.72;
    let (x, y) = (cx - w / 2.0, cy - w / 2.0);
    let lw = s * 0.08;
    let mut pb = PathBuilder::new();
    if docked {
        // Box open at the top right, with an arrow out of that corner.
        pb.move_to(x + w * 0.45, y);
        pb.line_to(x, y);
        pb.line_to(x, y + w);
        pb.line_to(x + w, y + w);
        pb.line_to(x + w, y + w * 0.55);
        pb.move_to(x + w * 0.4, y + w * 0.6);
        pb.line_to(x + w + s * 0.06, y - s * 0.06);
        pb.move_to(x + w * 0.62, y - s * 0.06);
        pb.line_to(x + w + s * 0.06, y - s * 0.06);
        pb.line_to(x + w + s * 0.06, y + w * 0.32);
        stroke(pm, pb, lw, color);
    } else {
        pb.move_to(x, y);
        pb.line_to(x + w, y);
        pb.line_to(x + w, y + w);
        pb.line_to(x, y + w);
        pb.close();
        stroke(pm, pb, lw, color);
        fill_rrect(pm, x + lw, y + lw, w * 0.34, w - 2.0 * lw, 1.0, color);
    }
}

/// Arrow pointing up (send).
pub fn send(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let d = s * 0.3;
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy + d);
    pb.line_to(cx, cy - d);
    pb.move_to(cx - d * 0.85, cy - d * 0.15);
    pb.line_to(cx, cy - d);
    pb.line_to(cx + d * 0.85, cy - d * 0.15);
    stroke(pm, pb, s * 0.11, color);
}

/// Filled rounded square (stop).
pub fn stop(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let d = s * 0.4;
    fill_rrect(pm, cx - d / 2.0, cy - d / 2.0, d, d, s * 0.06, color);
}

/// Two overlapping sheets (copy).
pub fn copy(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let w = s * 0.48;
    let lw = s * 0.08;
    let mut pb = PathBuilder::new();
    let (x, y) = (cx - w / 2.0 + s * 0.1, cy - w / 2.0 + s * 0.1);
    pb.move_to(x, y);
    pb.line_to(x + w, y);
    pb.line_to(x + w, y + w);
    pb.line_to(x, y + w);
    pb.close();
    let (x2, y2) = (x - s * 0.2, y - s * 0.2);
    pb.move_to(x2 + w * 0.2, y2 + w);
    pb.line_to(x2, y2 + w);
    pb.line_to(x2, y2);
    pb.line_to(x2 + w, y2);
    pb.line_to(x2 + w, y2 + w * 0.2);
    stroke(pm, pb, lw, color);
}

/// Circular arrow (reload).
pub fn reload(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let r = s * 0.3;
    let mut pb = PathBuilder::new();
    arc(&mut pb, cx, cy, r, -PI * 0.35, PI * 1.45, true);
    stroke(pm, pb, s * 0.09, color);
    let (ax, ay) = (cx + r * (-PI * 0.35).cos(), cy + r * (-PI * 0.35).sin());
    let mut pb = PathBuilder::new();
    pb.move_to(ax - s * 0.16, ay - s * 0.05);
    pb.line_to(ax + s * 0.02, ay + s * 0.02);
    pb.line_to(ax - s * 0.02, ay - s * 0.18);
    stroke(pm, pb, s * 0.09, color);
}

/// Check mark.
pub fn check(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - s * 0.30, cy + s * 0.02);
    pb.line_to(cx - s * 0.08, cy + s * 0.24);
    pb.line_to(cx + s * 0.32, cy - s * 0.22);
    stroke(pm, pb, s * 0.1, color);
}

/// Painter's palette: a round board with a thumb hole and three paint dots.
/// `bg` is the color under it, used for the hole.
pub fn palette(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color, bg: Color) {
    let r = s * 0.42;
    let mut pb = PathBuilder::new();
    arc(&mut pb, cx, cy, r, PI * 0.30, PI * 2.0, true);
    // The notch at the lower right, where the thumb goes.
    pb.quad_to(cx + r * 0.55, cy + r * 0.05, cx + r * 0.62, cy + r * 0.38);
    pb.quad_to(cx + r * 0.70, cy + r * 0.80, cx + r * 0.33, cy + r * 0.92);
    pb.close();
    fill(pm, pb, color);
    let d = s * 0.075;
    for (dx, dy) in [(-0.45, -0.25), (-0.05, -0.55), (0.40, -0.35), (-0.50, 0.25)] {
        fill_circle(pm, cx + dx * r, cy + dy * r, d, bg);
    }
}

/// Backspace: a key cap pointing left with a cross inside.
pub fn backspace(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let (w, h) = (s * 0.72, s * 0.5);
    let (l, r, t, b) = (cx - w / 2.0, cx + w / 2.0, cy - h / 2.0, cy + h / 2.0);
    let tip = h * 0.5;
    let mut pb = PathBuilder::new();
    pb.move_to(l, cy);
    pb.line_to(l + tip, t);
    pb.line_to(r, t);
    pb.line_to(r, b);
    pb.line_to(l + tip, b);
    pb.close();
    let lw = s * 0.08;
    stroke(pm, pb, lw, color);
    let (xc, d) = (cx + tip * 0.35, h * 0.2);
    let mut pb = PathBuilder::new();
    pb.move_to(xc - d, cy - d);
    pb.line_to(xc + d, cy + d);
    pb.move_to(xc + d, cy - d);
    pb.line_to(xc - d, cy + d);
    stroke(pm, pb, lw, color);
}

/// History: a clock face with an arrow turning back around it.
pub fn history(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let r = s * 0.32;
    let lw = s * 0.08;
    let mut pb = PathBuilder::new();
    arc(&mut pb, cx, cy, r, -PI * 0.95, PI * 0.95, true);
    stroke(pm, pb, lw, color);
    // The arrow head at the arc's start, pointing back.
    let (ax, ay) = (cx + r * (-PI * 0.95).cos(), cy + r * (-PI * 0.95).sin());
    let mut pb = PathBuilder::new();
    pb.move_to(ax - s * 0.1, ay - s * 0.12);
    pb.line_to(ax, ay);
    pb.line_to(ax + s * 0.13, ay - s * 0.06);
    stroke(pm, pb, lw, color);
    // The hands.
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy - r * 0.55);
    pb.line_to(cx, cy);
    pb.line_to(cx + r * 0.45, cy + r * 0.3);
    stroke(pm, pb, lw, color);
}
