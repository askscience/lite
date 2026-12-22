//! The map in the corner (LiteAura's `minimap.js`): the lots round the
//! character in their colors, turned so that ahead is always up, the way a tap
//! set, what goes on in town, the character's own places, and where to go; a
//! place to go that is off the map is a pointer on the rim.

use lite_ui::canvas::{fill_circle, paint, round_corners};
use lite_ui::tiny_skia::{Color, FillRule, LineCap, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke, StrokeDash, Transform};
use lite_ui::{rgba, Canvas, Text, Weight};
use serde::Deserialize;

#[derive(Deserialize, Default, Clone)]
pub struct Map {
    pub x: f32,
    pub z: f32,
    pub facing: f32,
    chunk: [i32; 2],
    reach: i32,
    pitch: f32,
    paved: f32,
    lots: String,
    targets: Vec<Target>,
    route: Vec<[f32; 2]>,
    events: Vec<Spot>,
    pub inside: bool,
}

#[derive(Deserialize, Clone)]
struct Target {
    kind: String,
    x: f32,
    z: f32,
    label: String,
    goal: bool,
}

#[derive(Deserialize, Clone)]
struct Spot {
    kind: String,
    x: f32,
    z: f32,
}

/// Half a pond's water, in metres (`gen::POND_HALF`).
const POND: (f32, f32) = (4.8, 2.8);

fn hex(v: u32) -> Color {
    Color::from_rgba8((v >> 16) as u8, (v >> 8) as u8, v as u8, 255)
}

fn lot(kind: u8) -> Color {
    hex(match kind {
        b'S' => 0xf7cdb8,
        b'P' | b'W' => 0xb9e0a0,
        b'Q' => 0xebe6dd,
        b'V' => 0xd3ebc0,
        b'K' => 0xc9ccd8,
        _ => 0xf2dfc8,
    })
}

fn path(points: &[(f32, f32)], close: bool) -> Option<Path> {
    let mut pb = PathBuilder::new();
    for (i, (x, y)) in points.iter().enumerate() {
        if i == 0 {
            pb.move_to(*x, *y);
        } else {
            pb.line_to(*x, *y);
        }
    }
    if close {
        pb.close();
    }
    pb.finish()
}

fn fill(cv: &mut Canvas, points: &[(f32, f32)], color: Color) {
    if let Some(p) = path(points, true) {
        cv.fill_path(&p, &paint(color), FillRule::Winding, Transform::identity(), None);
    }
}

fn line(cv: &mut Canvas, points: &[(f32, f32)], close: bool, width: f32, color: Color, dash: Option<[f32; 2]>) {
    if let Some(p) = path(points, close) {
        let stroke = Stroke { width, line_cap: LineCap::Butt, dash: dash.and_then(|d| StrokeDash::new(d.to_vec(), 0.0)), ..Stroke::default() };
        cv.stroke_path(&p, &paint(color), &stroke, Transform::identity(), None);
    }
}

/// A place of the character's own, as a small picture on a white disc.
fn picture(cv: &mut Canvas, kind: &str, x: f32, y: f32) {
    fill_circle(cv, x, y, 8.0, rgba(255, 255, 255, 1.0));
    let ink = hex(match kind {
        "home" => 0x3a9d63,
        "office" => 0x4c7bd9,
        _ => 0xd0503c,
    });
    let rect = |cv: &mut Canvas, dx: f32, dy: f32, w: f32, h: f32| {
        fill(cv, &[(x + dx, y + dy), (x + dx + w, y + dy), (x + dx + w, y + dy + h), (x + dx, y + dy + h)], ink);
    };
    match kind {
        "home" => fill(cv, &[(x, y - 5.0), (x + 4.5, y - 0.5), (x + 3.0, y - 0.5), (x + 3.0, y + 4.0), (x - 3.0, y + 4.0), (x - 3.0, y - 0.5), (x - 4.5, y - 0.5)], ink),
        "office" => {
            rect(cv, -4.5, -2.0, 9.0, 6.0);
            line(cv, &[(x - 1.8, y - 2.0), (x - 1.8, y - 4.0), (x + 1.8, y - 4.0), (x + 1.8, y - 2.0)], false, 1.3, ink, None);
        }
        "bike" => {
            for dx in [-2.8, 2.8] {
                fill_circle(cv, x + dx, y + 1.5, 2.7, ink);
                fill_circle(cv, x + dx, y + 1.5, 1.5, rgba(255, 255, 255, 1.0));
            }
            line(cv, &[(x - 2.8, y + 1.5), (x - 0.5, y - 2.5), (x + 2.8, y + 1.5)], false, 1.3, ink, None);
        }
        _ => {
            rect(cv, -4.8, -1.0, 9.6, 3.6);
            rect(cv, -2.6, -3.6, 5.2, 2.8);
            for dx in [-2.6, 2.6] {
                fill_circle(cv, x + dx, y + 2.8, 1.4, hex(0x33384d));
            }
        }
    }
}

/// What goes on in town: a dot in its color with a sign on it.
fn event(cv: &mut Canvas, text: &mut Text, kind: &str, x: f32, y: f32) {
    let (sign, color) = match kind {
        "concert" => ("\u{266a}", 0xa24ad6),
        "busker" => ("\u{266a}", 0xc46fd0),
        "cinema" => ("\u{25b6}", 0x3a8fd0),
        "market" => ("\u{25cf}", 0xe07a2e),
        "march" => ("\u{2691}", 0xd64a7a),
        _ => return,
    };
    fill_circle(cv, x, y, 7.0, rgba(255, 255, 255, 1.0));
    text.draw_center(cv, sign, x, y + 4.0, 11.0, Weight::Medium, hex(color));
}

impl Map {
    /// Paints the round map `size` px wide at (`left`, `top`), `metres` from
    /// its middle to the rim; `names` shows the suspects' names.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, left: f32, top: f32, size: f32, metres: f32, names: bool) {
        let scale = cv.scale();
        let side = (size * scale).round() as u32;
        let Some(mut pm) = Pixmap::new(side, side) else { return };
        {
            let mut c = Canvas::scaled(pm.as_mut(), 0, 0, size.ceil() as u32, size.ceil() as u32, scale);
            self.draw(&mut c, text, size, metres, names);
        }
        round_corners(&mut pm, side as f32 / 2.0);
        cv.draw_device_pixmap(left, top, pm.as_ref(), &PixmapPaint::default());
        // The rim.
        let mut pb = PathBuilder::new();
        pb.push_circle(left + size / 2.0, top + size / 2.0, size / 2.0 - 1.0);
        if let Some(p) = pb.finish() {
            cv.stroke_path(&p, &paint(rgba(255, 255, 255, 0.85)), &Stroke { width: 2.0, ..Stroke::default() }, Transform::identity(), None);
        }
    }

    fn draw(&self, cv: &mut Canvas, text: &mut Text, size: f32, metres: f32, names: bool) {
        cv.fill(hex(0x9aa3b8));
        let half = size / 2.0;
        let s = half / metres;
        let (sin, cos) = self.facing.sin_cos();
        // Metres to the map, turned with the character.
        let at = |x: f32, z: f32| {
            let (dx, dz) = ((x - self.x) * s, (z - self.z) * s);
            (half + dx * cos - dz * sin, half + dx * sin + dz * cos)
        };
        let turn = Transform::from_row(cos * s, sin * s, -sin * s, cos * s, half - (self.x * cos - self.z * sin) * s, half - (self.x * sin + self.z * cos) * s);
        let block = |cv: &mut Canvas, x: f32, z: f32, hx: f32, hz: f32, p: &Paint| {
            if let Some(r) = Rect::from_xywh(x - hx, z - hz, 2.0 * hx, 2.0 * hz) {
                cv.fill_rect(r, p, turn, None);
            }
        };
        let across = self.reach * 2 + 1;
        let far = metres + self.pitch;
        let lots = self.lots.as_bytes();
        let lot_at = |row: i32, col: i32| {
            let kind = *lots.get((row * across + col) as usize)?;
            let x = (self.chunk[0] - self.reach + col) as f32 * self.pitch;
            let z = (self.chunk[1] - self.reach + row) as f32 * self.pitch;
            ((x - self.x).hypot(z - self.z) < far).then_some((kind, x, z))
        };
        for (kind, x, z) in (0..across).flat_map(|r| (0..across).filter_map(move |c| lot_at(r, c))) {
            block(cv, x, z, self.paved / 2.0, self.paved / 2.0, &paint(lot(kind)));
            if kind == b'W' {
                block(cv, x, z, POND.0, POND.1, &paint(hex(0x8cc4ee)));
            }
        }
        if !self.route.is_empty() {
            let way: Vec<(f32, f32)> = std::iter::once((half, half)).chain(self.route.iter().map(|p| at(p[0], p[1]))).collect();
            line(cv, &way, false, 2.4, rgba(255, 255, 255, 1.0), Some([4.0, 3.0]));
        }
        let rim = half - 9.0;
        let on = |p: (f32, f32)| (p.0 - half).hypot(p.1 - half) <= rim;
        for (kind, x, z) in (0..across).flat_map(|r| (0..across).filter_map(move |c| lot_at(r, c))) {
            let p = at(x, z);
            if kind == b'K' && on(p) {
                text.draw_center(cv, "P", p.0, p.1 + 4.0, 11.0, Weight::Medium, hex(0x4c6fc4));
            }
        }
        for t in self.targets.iter().filter(|t| !t.goal) {
            let p = at(t.x, t.z);
            if on(p) {
                picture(cv, &t.kind, p.0, p.1);
            }
        }
        for e in &self.events {
            let p = at(e.x, e.z);
            if on(p) {
                event(cv, text, &e.kind, p.0, p.1);
            }
        }
        let white = rgba(255, 255, 255, 1.0);
        for t in self.targets.iter().filter(|t| t.goal) {
            let ink = hex(match t.kind.as_str() {
                "scene" => 0xe0485e,
                "suspect" => 0xf09a32,
                _ => 0x4c7bd9,
            });
            let p = at(t.x, t.z);
            if on(p) {
                fill_circle(cv, p.0, p.1, 6.5, white);
                fill_circle(cv, p.0, p.1, 4.5, ink);
                if names && !t.label.is_empty() {
                    text.draw_center(cv, &t.label, p.0, p.1 - 10.0, 11.0, Weight::Medium, hex(0x33384d));
                }
                continue;
            }
            // A pointer on the rim, towards it.
            let (dx, dy) = (p.0 - half, p.1 - half);
            let far = dx.hypot(dy);
            let (ux, uy) = (dx / far, dy / far);
            let (cx, cy) = (half + ux * rim, half + uy * rim);
            let turned = |x: f32, y: f32| (cx + x * ux - y * uy, cy + x * uy + y * ux);
            let arrow = [turned(7.0, 0.0), turned(-4.0, -5.5), turned(-4.0, 5.5)];
            line(cv, &arrow, true, 2.0, white, None);
            fill(cv, &arrow, ink);
        }
        // North, on the rim.
        let north = (half + sin * rim, half - cos * rim);
        text.draw_center(cv, "N", north.0, north.1 + 3.6, 10.0, Weight::Medium, rgba(255, 255, 255, 0.9));
        // The character, in the middle, looking up.
        let me = [(half, half - 8.0), (half + 6.0, half + 6.0), (half, half + 3.0), (half - 6.0, half + 6.0)];
        fill(cv, &me, white);
        line(cv, &me, true, 1.5, hex(0x33384d), None);
    }
}
