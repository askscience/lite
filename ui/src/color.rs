//! Colors: building, mixing, fading. The palette lives in [`crate::theme`].

use resvg::tiny_skia::Color;

pub fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color::from_rgba8(r, g, b, (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// `c` with its alpha multiplied by `k`.
pub fn fade(c: Color, k: f32) -> Color {
    let mut c = c;
    c.apply_opacity(k.clamp(0.0, 1.0));
    c
}

/// Linear mix of two colors: `t` = 0 gives `a`, 1 gives `b`.
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let l = |x: f32, y: f32| x + (y - x) * t;
    Color::from_rgba(l(a.red(), b.red()), l(a.green(), b.green()), l(a.blue(), b.blue()), l(a.alpha(), b.alpha())).unwrap_or(b)
}

/// `top` laid over the opaque `base`: the color a translucent layer shows.
pub fn over(base: Color, top: Color) -> Color {
    let a = top.alpha();
    let l = |b: f32, t: f32| b + (t - b) * a;
    Color::from_rgba(l(base.red(), top.red()), l(base.green(), top.green()), l(base.blue(), top.blue()), 1.0).unwrap_or(base)
}

/// Relative luminance of `c` (0 black, 1 white), as WCAG defines it.
pub fn luminance(c: Color) -> f32 {
    let l = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * l(c.red()) + 0.7152 * l(c.green()) + 0.0722 * l(c.blue())
}

/// A document's color `c` on a dark ground of the theme, which it was not chosen for: as
/// much lighter as it takes to read it. On a light ground it stays as it is.
pub fn on_dark(c: Color, ground: Color) -> Color {
    if luminance(ground) > 0.18 || contrast(c, ground) >= 4.0 { c } else { readable(c, ground, 4.0) }
}

/// Contrast ratio of two opaque colors, 1 to 21 (WCAG): small text needs 4.5.
pub fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `c` moved towards white or black, as little as needed, until its contrast on the
/// opaque `ground` is at least `min`.
pub fn readable(c: Color, ground: Color, min: f32) -> Color {
    let far = if contrast(Color::WHITE, ground) >= contrast(Color::BLACK, ground) { Color::WHITE } else { Color::BLACK };
    let (c, far) = (over(ground, c), far);
    (0..=20).map(|i| mix(c, far, i as f32 / 20.0)).find(|m| contrast(*m, ground) >= min).unwrap_or(far)
}

/// Hue (0..360), saturation and value (0..=1) of `c`; alpha is left out.
pub fn to_hsv(c: Color) -> (f32, f32, f32) {
    let (r, g, b) = (c.red(), c.green(), c.blue());
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d <= f32::EPSILON {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if max <= f32::EPSILON { 0.0 } else { d / max };
    (h, s, max)
}

/// The color of hue `h` (degrees), saturation `s`, value `v` and alpha `a`.
pub fn from_hsv(h: f32, s: f32, v: f32, a: f32) -> Color {
    let (r, g, b) = hsv_rgb(h, s, v);
    Color::from_rgba(r, g, b, a.clamp(0.0, 1.0)).unwrap_or(Color::BLACK)
}

/// Red, green and blue (0..=1) of a hue, saturation and value.
pub fn hsv_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let (s, v) = (s.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    let h = h.rem_euclid(360.0) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    (r + m, g + m, b + m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_letters_read_on_a_dark_ground() {
        let (dark, blue) = (rgba(27, 28, 38, 1.0), rgba(0, 0, 255, 1.0));
        assert!(on_dark(blue, dark).red() > 0.2);
        assert_eq!(on_dark(blue, Color::WHITE), blue);
        let yellow = rgba(255, 230, 0, 1.0);
        assert_eq!((on_dark(yellow, dark), on_dark(yellow, Color::WHITE)), (yellow, yellow));
    }

    #[test]
    fn contrast_as_wcag() {
        assert!((contrast(Color::WHITE, Color::BLACK) - 21.0).abs() < 0.01);
        assert!((contrast(rgba(0x77, 0x77, 0x77, 1.0), Color::WHITE) - 4.48).abs() < 0.01);
    }

    #[test]
    fn readable_moves_only_as_much_as_needed() {
        let (white, black) = (Color::WHITE, Color::BLACK);
        assert_eq!(readable(white, black, 4.5), white);
        for h in (0..360).step_by(30) {
            let c = from_hsv(h as f32, 0.9, 0.5, 1.0);
            for ground in [black, white, rgba(20, 23, 32, 1.0), rgba(128, 128, 128, 1.0)] {
                assert!(contrast(readable(c, ground, 4.5), ground) >= 4.5, "{h}");
            }
        }
    }

    #[test]
    fn hsv_round_trip() {
        for (r, g, b) in [(255, 0, 0), (111, 168, 255), (20, 23, 32), (128, 128, 128), (240, 96, 96), (0, 255, 128)] {
            let c = rgba(r, g, b, 1.0);
            let (h, s, v) = to_hsv(c);
            let back = from_hsv(h, s, v, 1.0).to_color_u8();
            assert_eq!((back.red(), back.green(), back.blue()), (r, g, b));
        }
    }
}
