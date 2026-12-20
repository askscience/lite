//! Drawing helpers on top of tiny-skia: rounded rectangles, circles, colors, and the
//! copy into a Wayland shm buffer (tiny-skia is RGBA premultiplied, wl_shm ARGB8888
//! is BGRA in memory on little-endian machines).

use resvg::tiny_skia::{
    Color, FillRule, Paint, PathBuilder, Pixmap, Rect, Shader, Transform,
};

pub fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color::from_rgba8(r, g, b, (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}

pub fn paint(color: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.shader = Shader::SolidColor(color);
    p.anti_alias = true;
    p
}

pub fn fill_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, color: Color) {
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        pm.fill_rect(r, &paint(color), Transform::identity(), None);
    }
}

pub fn fill_rrect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: Color) {
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    if let Some(path) = pb.finish() {
        pm.fill_path(&path, &paint(color), FillRule::Winding, Transform::identity(), None);
    }
}

pub fn fill_circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, color: Color) {
    if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
        pm.fill_path(&path, &paint(color), FillRule::Winding, Transform::identity(), None);
    }
}

/// Copies a premultiplied RGBA pixmap into a premultiplied BGRA (wl_shm ARGB8888) buffer.
pub fn copy_to_shm(pm: &Pixmap, dst: &mut [u8]) {
    let src = pm.data();
    let n = src.len().min(dst.len());
    for (d, s) in dst[..n].chunks_exact_mut(4).zip(src[..n].chunks_exact(4)) {
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
        d[3] = s[3];
    }
}
