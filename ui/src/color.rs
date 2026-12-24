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

/// A color from its OKLCH lightness (0 to 1), chroma and hue (degrees), as CSS
/// `oklch()` gives it: what the screen cannot show is cut channel by channel.
pub fn oklch(l: f32, c: f32, h: f32) -> Color {
    let (sin, cos) = h.to_radians().sin_cos();
    from_oklab([l, c * cos, c * sin], 1.0)
}

/// A color that goes with `name` (a site, a person) and with the ones beside it, at
/// lightness `l`.
pub fn of_name(name: &str, l: f32) -> Color {
    let h = name.to_lowercase().bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    oklch(l, 0.12, (h >> 8) as f32 % 360.0)
}

/// The OKLCH lightness, chroma and hue (0 to 360) of `c`.
pub fn to_oklch(c: Color) -> (f32, f32, f32) {
    let [l, a, b] = to_oklab(c);
    (l, (a * a + b * b).sqrt(), b.atan2(a).to_degrees().rem_euclid(360.0))
}

/// OKLab of a color, its opacity left out.
pub fn to_oklab(c: Color) -> [f32; 3] {
    let f = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let (r, g, b) = (f(c.red()), f(c.green()), f(c.blue()));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s, 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s, 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s]
}

/// The color of an OKLab value.
pub fn from_oklab([l, a, b]: [f32; 3], alpha: f32) -> Color {
    let cube = |v: f32| v * v * v;
    let x = cube(l + 0.396_337_78 * a + 0.215_803_76 * b);
    let y = cube(l - 0.105_561_346 * a - 0.063_854_17 * b);
    let z = cube(l - 0.089_484_18 * a - 1.291_485_5 * b);
    let f = |v: f32| (if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }).clamp(0.0, 1.0);
    let (r, g, b) = (4.076_741_7 * x - 3.307_711_6 * y + 0.230_969_93 * z, -1.268_438 * x + 2.609_757_4 * y - 0.341_319_4 * z, -0.004_196_086 * x - 0.703_418_6 * y + 1.707_614_7 * z);
    Color::from_rgba(f(r), f(g), f(b), alpha.clamp(0.0, 1.0)).unwrap_or(Color::BLACK)
}

/// [`mix`] in OKLab, as CSS mixes the tones of a page: no grey or dark band in between.
pub fn mix_ok(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let (x, y) = (to_oklab(a), to_oklab(b));
    let l = |i: usize| x[i] + (y[i] - x[i]) * t;
    from_oklab([l(0), l(1), l(2)], a.alpha() + (b.alpha() - a.alpha()) * t)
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
    fn oklch_as_a_browser_shows_it() {
        let near = |c: Color, r: i32, g: i32, b: i32| {
            let c = c.to_color_u8();
            assert!((c.red() as i32 - r).abs() <= 1 && (c.green() as i32 - g).abs() <= 1 && (c.blue() as i32 - b).abs() <= 1, "{c:?}");
        };
        near(oklch(0.215, 0.04575, 25.0), 0x2b, 0x10, 0x0e);
        near(oklch(0.82, 0.11375, 285.0), 0xbc, 0xba, 0xff);
        near(oklch(0.77, 0.0162, 250.0), 0xad, 0xb5, 0xbe);
        let (l, ch, h) = to_oklch(oklch(0.6, 0.1, 200.0));
        assert!((l - 0.6).abs() < 0.01 && (ch - 0.1).abs() < 0.01 && (h - 200.0).abs() < 2.0, "{l} {ch} {h}");
        near(mix_ok(Color::BLACK, Color::WHITE, 1.0), 255, 255, 255);
    }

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
