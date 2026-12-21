//! Colours: LiteAura's fixed palettes (`web/panes.js`) and xterm's 256-colour
//! table. The `theme` palette is not here: the window reads it from the
//! theme's `terminal.*` keys.

pub type Rgb = (u8, u8, u8);

#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub background: Rgb,
    pub foreground: Rgb,
    pub cursor: Rgb,
    /// The selection, with its opacity (0 to 1).
    pub selection: (Rgb, f32),
    /// The 16 ANSI colours: black, red, green, yellow, blue, magenta, cyan,
    /// white, then their bright forms.
    pub ansi: [Rgb; 16],
}

const fn hex(v: u32) -> Rgb {
    ((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

const fn ansi(v: [u32; 16]) -> [Rgb; 16] {
    let mut out = [(0, 0, 0); 16];
    let mut i = 0;
    while i < 16 {
        out[i] = hex(v[i]);
        i += 1;
    }
    out
}

/// Classic dark's ANSI set: the default for a dark theme.
pub const DARK_ANSI: [Rgb; 16] =
    ansi([0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5, 0x666666, 0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xffffff]);
/// Classic light's ANSI set: the default for a light theme.
pub const LIGHT_ANSI: [Rgb; 16] =
    ansi([0x000000, 0xcd3131, 0x00a36b, 0x949800, 0x0451a5, 0xbc05bc, 0x0598bc, 0x555555, 0x666666, 0xcd3131, 0x14ce14, 0xb5ba00, 0x0451a5, 0xbc05bc, 0x0598bc, 0xa5a5a5]);
const SOLARIZED: [Rgb; 16] =
    ansi([0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5, 0x586e75, 0xcb4b16, 0x93a1a1, 0x839496, 0x657b83, 0x6c71c4, 0x93a1a1, 0xfdf6e3]);
const SOLARIZED_LIGHT: [Rgb; 16] =
    ansi([0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5, 0x586e75, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3]);

/// A fixed palette by name; `None` for `theme` and unknown names.
pub fn named(name: &str) -> Option<Palette> {
    let p = |bg, fg, cur, sel: u32, a: f32, ansi: [Rgb; 16]| Palette { background: hex(bg), foreground: hex(fg), cursor: hex(cur), selection: (hex(sel), a), ansi };
    Some(match name {
        "classic-dark" => p(0x0c0c0c, 0xd0d0d0, 0xd0d0d0, 0xffffff, 0.22, DARK_ANSI),
        "classic-light" => p(0xffffff, 0x1f1f1f, 0x1f1f1f, 0x000000, 0.16, LIGHT_ANSI),
        "solarized-dark" => p(0x002b36, 0x839496, 0x93a1a1, 0x93a1a1, 0.25, SOLARIZED),
        "solarized-light" => p(0xfdf6e3, 0x657b83, 0x586e75, 0x586e75, 0.18, SOLARIZED_LIGHT),
        "dracula" => p(
            0x282a36,
            0xf8f8f2,
            0xf8f8f2,
            0x44475a,
            0.85,
            ansi([0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2, 0x6272a4, 0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff]),
        ),
        "gruvbox" => p(
            0x282828,
            0xebdbb2,
            0xebdbb2,
            0xebdbb2,
            0.2,
            ansi([0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984, 0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2]),
        ),
        "nord" => p(
            0x2e3440,
            0xd8dee9,
            0xd8dee9,
            0x88c0d0,
            0.25,
            ansi([0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0, 0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4]),
        ),
        _ => return None,
    })
}

/// xterm's colours 16 to 255: a 6x6x6 cube, then 24 greys.
pub fn xterm(i: u8) -> Rgb {
    match i {
        16..=231 => {
            let i = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            (level(i / 36), level((i / 6) % 6), level(i % 6))
        }
        232..=255 => {
            let v = 8 + (i - 232) * 10;
            (v, v, v)
        }
        _ => DARK_ANSI[i as usize],
    }
}

/// Relative luminance (0 to 1), to tell a light background from a dark one.
pub fn luminance((r, g, b): Rgb) -> f32 {
    (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_named_palette_exists() {
        for name in crate::settings::PALETTES {
            assert_eq!(named(name).is_some(), name != "theme", "{name}");
        }
        assert_eq!(named("nord").unwrap().background, (0x2e, 0x34, 0x40));
    }

    #[test]
    fn xterm_table() {
        assert_eq!(xterm(16), (0, 0, 0));
        assert_eq!(xterm(196), (255, 0, 0));
        assert_eq!(xterm(231), (255, 255, 255));
        assert_eq!(xterm(232), (8, 8, 8));
        assert_eq!(xterm(255), (238, 238, 238));
    }

    #[test]
    fn tells_light_from_dark() {
        assert!(luminance((255, 255, 255)) > 0.5);
        assert!(luminance((20, 23, 32)) < 0.5);
    }
}
