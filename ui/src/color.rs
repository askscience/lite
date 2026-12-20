//! Colors and the shared palette.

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

/// The Aura palette: dark panels, light text, a blue accent.
pub struct Theme;

impl Theme {
    pub fn fg() -> Color {
        rgba(232, 235, 242, 1.0)
    }
    pub fn dim() -> Color {
        rgba(160, 167, 182, 1.0)
    }
    pub fn faint() -> Color {
        rgba(150, 157, 172, 1.0)
    }
    pub fn accent() -> Color {
        rgba(111, 168, 255, 1.0)
    }
    pub fn danger() -> Color {
        rgba(240, 96, 96, 1.0)
    }
    /// Opaque panel body.
    pub fn panel() -> Color {
        rgba(26, 29, 39, 1.0)
    }
    /// Window and side-panel background.
    pub fn surface() -> Color {
        rgba(20, 23, 32, 1.0)
    }
    /// Light layer for hover and selection, at `a` opacity.
    pub fn veil(a: f32) -> Color {
        rgba(255, 255, 255, a)
    }
}
