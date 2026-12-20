//! Background presets: three gradient stops and two soft lights each.
//!
//! lite-background paints them full screen, lite-settings as thumbnails, and the
//! login screen uses a PNG export (`lite-background png`).

use lite_ui::canvas::paint as solid;
use lite_ui::rgba;
use lite_ui::tiny_skia::{Color, GradientStop, LinearGradient, Pixmap, Point, RadialGradient, Rect, SpreadMode, Transform};

type Rgb = (u8, u8, u8);

/// Gradient stops, then two lights (color, alpha).
pub const PRESETS: [([Rgb; 3], (Rgb, f32), (Rgb, f32)); 3] = [
    ([(15, 26, 42), (24, 33, 62), (44, 28, 64)], ((56, 170, 190), 0.22), ((150, 90, 220), 0.18)),
    ([(40, 22, 46), (110, 48, 70), (206, 112, 84)], ((255, 190, 120), 0.22), ((110, 60, 160), 0.20)),
    ([(10, 30, 28), (18, 50, 46), (38, 70, 56)], ((120, 200, 150), 0.20), ((30, 120, 140), 0.18)),
];

/// The translation keys of the preset names, in [`PRESETS`] order.
pub const NAMES: [&str; 3] = ["wp0", "wp1", "wp2"];

/// Breaks the gradient's 8-bit bands with a fixed ±1 ordered noise.
pub fn dither(pm: &mut Pixmap) {
    const BAYER: [[i16; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let w = pm.width() as usize;
    for (i, px) in pm.data_mut().chunks_exact_mut(4).enumerate() {
        let (x, y) = (i % w, i / w);
        let d = BAYER[y & 3][x & 3] / 8 - 1;
        for c in &mut px[..3] {
            *c = (*c as i16 + d).clamp(0, 255) as u8;
        }
    }
}

/// Paints preset `which` over all of `pm`; `dither` for full-size pictures.
pub fn paint(pm: &mut Pixmap, which: usize, dither_it: bool) {
    let (w, h) = (pm.width() as f32, pm.height() as f32);
    let full = Rect::from_xywh(0.0, 0.0, w, h).unwrap();
    let (stops, l1, l2) = PRESETS[which.min(PRESETS.len() - 1)];
    let c = |(r, g, b): Rgb, a: f32| rgba(r, g, b, a);
    let base = LinearGradient::new(
        Point::from_xy(0.0, 0.0),
        Point::from_xy(w, h),
        vec![
            GradientStop::new(0.0, c(stops[0], 1.0)),
            GradientStop::new(0.55, c(stops[1], 1.0)),
            GradientStop::new(1.0, c(stops[2], 1.0)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    );
    if let Some(shader) = base {
        let mut p = solid(Color::BLACK);
        p.shader = shader;
        pm.fill_rect(full, &p, Transform::identity(), None);
    }
    for (cx, cy, r, (col, a)) in [(w * 0.18, h * 0.12, w * 0.55, l1), (w * 0.85, h * 0.95, w * 0.5, l2)] {
        let g = RadialGradient::new(
            Point::from_xy(cx, cy),
            Point::from_xy(cx, cy),
            r,
            vec![GradientStop::new(0.0, c(col, a)), GradientStop::new(1.0, rgba(0, 0, 0, 0.0))],
            SpreadMode::Pad,
            Transform::identity(),
        );
        if let Some(shader) = g {
            let mut p = solid(Color::BLACK);
            p.shader = shader;
            pm.fill_rect(full, &p, Transform::identity(), None);
        }
    }
    if dither_it {
        dither(pm);
    }
}
