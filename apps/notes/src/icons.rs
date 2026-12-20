//! The icons Notes needs beyond lite-ui's: drawn with paths like `lite_ui::icons`,
//! each in a square of side `s` centered on (cx, cy).

use lite_ui::canvas::{fill_circle, paint, Canvas};
use lite_ui::tiny_skia::{Color, LineCap, LineJoin, PathBuilder, Stroke, Transform};

fn stroke(cv: &mut Canvas, pb: PathBuilder, width: f32, color: Color) {
    if let Some(path) = pb.finish() {
        let st = Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
        cv.stroke_path(&path, &paint(color), &st, Transform::identity(), None);
    }
}

fn rect_path(pb: &mut PathBuilder, x: f32, y: f32, w: f32, h: f32) {
    pb.move_to(x, y);
    pb.line_to(x + w, y);
    pb.line_to(x + w, y + h);
    pb.line_to(x, y + h);
    pb.close();
}

/// A push pin, leaning right.
pub fn pin(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let u = s / 24.0;
    let p = |x: f32, y: f32| (cx + (x - 12.0) * u, cy + (y - 12.0) * u);
    let mut pb = PathBuilder::new();
    let pts = [(15.0, 3.5), (20.5, 9.0), (17.5, 10.5), (14.0, 14.0), (14.0, 18.0), (6.0, 10.0), (10.0, 10.0), (13.5, 6.5)];
    let (x, y) = p(pts[0].0, pts[0].1);
    pb.move_to(x, y);
    for &(a, b) in &pts[1..] {
        let (x, y) = p(a, b);
        pb.line_to(x, y);
    }
    pb.close();
    let (x0, y0) = p(10.0, 14.0);
    let (x1, y1) = p(4.5, 19.5);
    pb.move_to(x0, y0);
    pb.line_to(x1, y1);
    stroke(cv, pb, (s * 0.08).max(1.3), color);
}

/// A box with a lid and a slot (archive).
pub fn archive(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let w = s * 0.7;
    let (x, y) = (cx - w / 2.0, cy - s * 0.3);
    let mut pb = PathBuilder::new();
    rect_path(&mut pb, x, y, w, s * 0.17);
    pb.move_to(x + s * 0.05, y + s * 0.17);
    pb.line_to(x + s * 0.05, cy + s * 0.32);
    pb.line_to(x + w - s * 0.05, cy + s * 0.32);
    pb.line_to(x + w - s * 0.05, y + s * 0.17);
    pb.move_to(cx - s * 0.1, cy + s * 0.03);
    pb.line_to(cx + s * 0.1, cy + s * 0.03);
    stroke(cv, pb, (s * 0.08).max(1.3), color);
}

/// A bin with a lid.
pub fn trash(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - s * 0.33, cy - s * 0.2);
    pb.line_to(cx + s * 0.33, cy - s * 0.2);
    pb.move_to(cx - s * 0.1, cy - s * 0.2);
    pb.line_to(cx - s * 0.1, cy - s * 0.32);
    pb.line_to(cx + s * 0.1, cy - s * 0.32);
    pb.line_to(cx + s * 0.1, cy - s * 0.2);
    pb.move_to(cx - s * 0.25, cy - s * 0.2);
    pb.line_to(cx - s * 0.2, cy + s * 0.33);
    pb.line_to(cx + s * 0.2, cy + s * 0.33);
    pb.line_to(cx + s * 0.25, cy - s * 0.2);
    pb.move_to(cx - s * 0.07, cy - s * 0.06);
    pb.line_to(cx - s * 0.07, cy + s * 0.19);
    pb.move_to(cx + s * 0.07, cy - s * 0.06);
    pb.line_to(cx + s * 0.07, cy + s * 0.19);
    stroke(cv, pb, (s * 0.075).max(1.3), color);
}

/// An arrow down onto a tray (download, export).
pub fn download(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy - s * 0.32);
    pb.line_to(cx, cy + s * 0.1);
    pb.move_to(cx - s * 0.17, cy - s * 0.07);
    pb.line_to(cx, cy + s * 0.1);
    pb.line_to(cx + s * 0.17, cy - s * 0.07);
    pb.move_to(cx - s * 0.32, cy + s * 0.12);
    pb.line_to(cx - s * 0.32, cy + s * 0.3);
    pb.line_to(cx + s * 0.32, cy + s * 0.3);
    pb.line_to(cx + s * 0.32, cy + s * 0.12);
    stroke(cv, pb, (s * 0.08).max(1.3), color);
}

/// A curved arrow back (undo, restore).
pub fn undo(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - s * 0.2, cy - s * 0.3);
    pb.line_to(cx - s * 0.34, cy - s * 0.12);
    pb.line_to(cx - s * 0.16, cy + s * 0.02);
    pb.move_to(cx - s * 0.32, cy - s * 0.12);
    pb.line_to(cx + s * 0.06, cy - s * 0.12);
    pb.cubic_to(cx + s * 0.42, cy - s * 0.12, cx + s * 0.42, cy + s * 0.32, cx + s * 0.06, cy + s * 0.32);
    pb.line_to(cx - s * 0.12, cy + s * 0.32);
    stroke(cv, pb, (s * 0.08).max(1.3), color);
}

/// A magnifying glass.
pub fn search(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let r = s * 0.22;
    let (ox, oy) = (cx - s * 0.06, cy - s * 0.06);
    let mut pb = PathBuilder::new();
    pb.push_circle(ox, oy, r);
    pb.move_to(ox + r * 0.72, oy + r * 0.72);
    pb.line_to(cx + s * 0.3, cy + s * 0.3);
    stroke(cv, pb, (s * 0.09).max(1.3), color);
}

/// A page with lines (the notes view).
pub fn doc(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let (w, h) = (s * 0.56, s * 0.7);
    let (x, y) = (cx - w / 2.0, cy - h / 2.0);
    let mut pb = PathBuilder::new();
    rect_path(&mut pb, x, y, w, h);
    for k in 0..3 {
        let ly = y + h * (0.3 + 0.2 * k as f32);
        pb.move_to(x + w * 0.22, ly);
        pb.line_to(x + w * if k == 2 { 0.55 } else { 0.78 }, ly);
    }
    stroke(cv, pb, (s * 0.075).max(1.2), color);
}

/// A ticked box (checklist).
pub fn checklist(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let w = s * 0.56;
    let mut pb = PathBuilder::new();
    rect_path(&mut pb, cx - w / 2.0, cy - w / 2.0, w, w);
    pb.move_to(cx - w * 0.25, cy);
    pb.line_to(cx - w * 0.05, cy + w * 0.2);
    pb.line_to(cx + w * 0.28, cy - w * 0.2);
    stroke(cv, pb, (s * 0.075).max(1.2), color);
}

/// Dots and lines (bulleted list).
pub fn bullets(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let mut pb = PathBuilder::new();
    for k in -1..=1 {
        let y = cy + k as f32 * s * 0.22;
        fill_circle(cv, cx - s * 0.28, y, s * 0.05, color);
        pb.move_to(cx - s * 0.12, y);
        pb.line_to(cx + s * 0.32, y);
    }
    stroke(cv, pb, (s * 0.075).max(1.2), color);
}

/// A quote bar beside lines.
pub fn quote(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - s * 0.3, cy - s * 0.28);
    pb.line_to(cx - s * 0.3, cy + s * 0.28);
    for k in -1..=1 {
        let y = cy + k as f32 * s * 0.2;
        pb.move_to(cx - s * 0.12, y);
        pb.line_to(cx + s * if k == 1 { 0.14 } else { 0.32 }, y);
    }
    stroke(cv, pb, (s * 0.075).max(1.2), color);
}

/// Two chain links.
pub fn link(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let lw = (s * 0.08).max(1.3);
    let st = Stroke { width: lw, line_cap: LineCap::Round, ..Stroke::default() };
    let t = Transform::from_rotate_at(-45.0, cx, cy);
    for dx in [-0.17f32, 0.17] {
        let (w, h) = (s * 0.42, s * 0.22);
        let x = cx + dx * s - w / 2.0;
        if let Some(path) = lite_ui::canvas::rrect_path(x, cy - h / 2.0, w, h, h / 2.0) {
            cv.stroke_path(&path, &paint(color), &st, t, None);
        }
    }
}

/// Three lines (the sidebar).
pub fn menu(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let mut pb = PathBuilder::new();
    for k in -1..=1 {
        let y = cy + k as f32 * s * 0.22;
        pb.move_to(cx - s * 0.3, y);
        pb.line_to(cx + s * 0.3, y);
    }
    stroke(cv, pb, (s * 0.08).max(1.3), color);
}

/// A pencil (write).
pub fn pencil(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - s * 0.3, cy + s * 0.3);
    pb.line_to(cx - s * 0.26, cy + s * 0.12);
    pb.line_to(cx + s * 0.16, cy - s * 0.3);
    pb.line_to(cx + s * 0.3, cy - s * 0.16);
    pb.line_to(cx - s * 0.12, cy + s * 0.26);
    pb.close();
    stroke(cv, pb, (s * 0.075).max(1.2), color);
}

/// An eye (read).
pub fn eye(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - s * 0.36, cy);
    pb.quad_to(cx, cy - s * 0.4, cx + s * 0.36, cy);
    pb.quad_to(cx, cy + s * 0.4, cx - s * 0.36, cy);
    pb.close();
    pb.push_circle(cx, cy, s * 0.1);
    stroke(cv, pb, (s * 0.075).max(1.2), color);
}

/// Two corners pointing out (open in the full app).
pub fn expand(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let (a, b) = (s * 0.3, s * 0.12);
    let mut pb = PathBuilder::new();
    pb.move_to(cx + b, cy - a);
    pb.line_to(cx + a, cy - a);
    pb.line_to(cx + a, cy - b);
    pb.move_to(cx + a, cy - a);
    pb.line_to(cx + s * 0.06, cy - s * 0.06);
    pb.move_to(cx - b, cy + a);
    pb.line_to(cx - a, cy + a);
    pb.line_to(cx - a, cy + b);
    pb.move_to(cx - a, cy + a);
    pb.line_to(cx - s * 0.06, cy + s * 0.06);
    stroke(cv, pb, (s * 0.08).max(1.3), color);
}
