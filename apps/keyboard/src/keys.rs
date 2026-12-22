//! Where the keys are: LiteAura's rows (desktop controls, three rows of
//! letters or signs, the bottom row) and its sizes for a phone, a short screen
//! and a big one.

use lite_keyboard_core::layouts::{self, Layout, SYMBOL_ROWS};
use lite_ui::keypad::Rows;
use lite_ui::{inside, R};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    Fullscreen,
    PrevWorkspace,
    NextWorkspace,
    NewWorkspace,
    RemoveWorkspace,
    FocusNext,
    Settings,
    Hide,
}

const TOOLS: [(Tool, &str); 8] = [
    (Tool::Fullscreen, "ui/expand"),
    (Tool::PrevWorkspace, "ui/chevron-left"),
    (Tool::NextWorkspace, "ui/chevron-right"),
    (Tool::NewWorkspace, "ui/plus"),
    (Tool::RemoveWorkspace, "ui/minus"),
    (Tool::FocusNext, "ui/loop"),
    (Tool::Settings, "ui/settings"),
    (Tool::Hide, "ui/chevron-down"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum K {
    Char(&'static str),
    Shift,
    Backspace,
    Lang,
    Symbols,
    Space,
    Enter,
    Tool(Tool),
    /// A slot of the suggestion strip, from the left.
    Slot(usize),
}

pub struct KeyBox {
    pub r: R,
    pub k: K,
    /// What it shows: text, or an icon's name for an icon key.
    pub label: String,
}

impl KeyBox {
    pub fn is_icon(&self) -> bool {
        matches!(self.k, K::Shift | K::Backspace | K::Tool(_))
    }
}

/// Sizes for one screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sizes {
    pub w: f32,
    pub key: f32,
    pub tool: f32,
    pub text: f32,
    gap: f32,
    pad: (f32, f32),
    bottom: f32,
    /// From edge to edge: square corners.
    pub full: bool,
}

/// Height of the suggestion strip.
const STRIP: f32 = 32.0;

impl Sizes {
    /// For a screen `w` by `h` logical pixels.
    pub fn of(w: u32, h: u32) -> Sizes {
        let (w, h) = (w as f32, h as f32);
        let full = w <= 640.0;
        let mut s = if full {
            Sizes { w, key: 48.0, tool: 32.0, text: 17.0, gap: 6.0, pad: (8.0, 8.0), bottom: 8.0, full }
        } else {
            Sizes { w: (w - 40.0).min(720.0), key: 38.0, tool: 32.0, text: 15.0, gap: 6.0, pad: (12.0, 10.0), bottom: 12.0, full }
        };
        if h <= 500.0 {
            s = Sizes { key: 30.0, tool: 26.0, text: 14.0, gap: 3.0, pad: (s.pad.0, 4.0), bottom: 4.0, ..s };
        } else if h <= 640.0 && !full {
            // A netbook: LiteAura's look, a little lower.
            s = Sizes { key: 34.0, tool: 28.0, gap: 5.0, pad: (12.0, 8.0), bottom: 9.0, ..s };
        }
        s
    }

    pub fn height(&self, strip: bool) -> f32 {
        let strip = if strip { STRIP + self.gap - 2.0 } else { 0.0 };
        self.pad.1 + strip + self.tool + 4.0 * self.key + 4.0 * self.gap + self.bottom
    }
}

/// The keys of `layout` (or the symbols page), with a strip over them or not.
pub fn place(s: &Sizes, layout: &Layout, symbols: bool, shift: bool, strip: bool, out: &mut Vec<KeyBox>) {
    out.clear();
    let (x, w) = (s.pad.0, s.w - 2.0 * s.pad.0);
    let gap = if s.gap < 4.0 { s.gap } else { 5.0 };
    let mut y = s.pad.1;
    if strip {
        let mut row = Rows::new((x, y - 2.0, w, STRIP), 0.0, 3.0, 3);
        out.extend((0..3).map(|i| KeyBox { r: row.next(1.0), k: K::Slot(i), label: String::new() }));
        y += STRIP + s.gap - 2.0;
    }
    let mut row = Rows::new((x, y, w, s.tool), gap, TOOLS.len() as f32, TOOLS.len());
    out.extend(TOOLS.iter().map(|&(t, icon)| KeyBox { r: row.next(1.0), k: K::Tool(t), label: icon.into() }));
    y += s.tool + s.gap;

    let shift_key = !symbols && layout.shift;
    for (i, letters) in if symbols { SYMBOL_ROWS } else { layout.rows }.iter().enumerate() {
        // In the order the eye reads them: Shift leads the third row and
        // Backspace ends the first; a row of a right-to-left script runs back.
        let mut keys: Vec<(K, f32)> = Vec::with_capacity(13);
        if i == 2 && shift_key {
            keys.push((K::Shift, 1.5));
        }
        keys.extend(letters.split(' ').map(|c| (K::Char(c), 1.0)));
        if i == 0 {
            keys.push((K::Backspace, 1.5));
        }
        if layout.rtl && !symbols {
            keys.reverse();
        }
        let mut row = Rows::new((x, y, w, s.key), gap, keys.iter().map(|k| k.1).sum(), keys.len());
        for (k, weight) in keys {
            out.push(KeyBox { r: row.next(weight), k, label: face(k, shift && shift_key) });
        }
        y += s.key + s.gap;
    }
    let bottom = [(K::Lang, 1.5), (K::Symbols, 1.5), (K::Space, 5.0), (K::Enter, 1.5)];
    let mut row = Rows::new((x, y, w, s.key), gap, 9.5, bottom.len());
    for (k, weight) in bottom {
        let label = match k {
            K::Lang => layout.label,
            K::Symbols if symbols => "ABC",
            K::Symbols => "123",
            K::Enter => "\u{21b5}",
            _ => "",
        };
        out.push(KeyBox { r: row.next(weight), k, label: label.into() });
    }
}

fn face(k: K, shift: bool) -> String {
    match k {
        K::Shift => "ui/arrow-up".into(),
        K::Backspace => "ui/arrow-left".into(),
        // Two letters on one key: their joined form (text here is not shaped).
        K::Char("لا") => "\u{fefb}".into(),
        K::Char(c) if shift => c.to_uppercase(),
        K::Char(c) => c.into(),
        _ => String::new(),
    }
}

/// The key at (x, y). The gap around a key belongs to the nearest one, so a
/// finger between two keys still types.
pub fn at(keys: &[KeyBox], x: f32, y: f32) -> Option<usize> {
    keys.iter().position(|k| inside(k.r, x, y)).or_else(|| keys.iter().position(|k| inside(lite_ui::geom::inflate(k.r, 3.5), x, y)))
}

/// The accents behind a key, in the case being typed.
pub fn accents(layout: &Layout, k: K, symbols: bool, shift: bool) -> Vec<String> {
    let K::Char(c) = k else { return Vec::new() };
    let up = shift && !symbols;
    layouts::variants(layout, c, symbols).chars().map(|v| if up { v.to_uppercase().collect() } else { v.to_string() }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_layout_fits_every_screen() {
        let mut keys = Vec::new();
        for (w, h) in [(360, 740), (800, 480), (1024, 600), (1536, 960), (3840, 2160)] {
            let s = Sizes::of(w, h);
            for l in layouts::LAYOUTS {
                for (symbols, strip) in [(false, true), (true, false)] {
                    place(&s, l, symbols, false, strip, &mut keys);
                    let height = s.height(strip);
                    assert!(height < h as f32 * 0.62, "{w}x{h}: {height}");
                    for k in &keys {
                        assert!(k.r.0 >= 0.0 && k.r.0 + k.r.2 <= s.w && k.r.1 >= 0.0 && k.r.1 + k.r.3 <= height, "{:?} {:?}", k.k, k.r);
                        assert!(k.r.2 >= 20.0, "{w}: {:?} is {} px wide", k.k, k.r.2);
                    }
                    assert_eq!(keys.last().map(|k| k.k), Some(K::Enter));
                }
            }
        }
    }

    #[test]
    fn faces() {
        let mut keys = Vec::new();
        let s = Sizes::of(1024, 600);
        place(&s, layouts::find("it").unwrap(), false, true, false, &mut keys);
        assert!(keys.iter().any(|k| k.label == "È" && k.k == K::Char("è")));
        place(&s, layouts::find("ar").unwrap(), false, false, false, &mut keys);
        assert!(!keys.iter().any(|k| k.k == K::Shift));
        let of = |c: &str| keys.iter().find(|k| k.k == K::Char(match c { "a" => "ض", _ => "ص" })).unwrap().r.0;
        assert!(of("a") > of("b"), "right to left");
        assert_eq!(accents(layouts::find("it").unwrap(), K::Char("e"), false, true), ["È", "É"]);
    }

    #[test]
    fn between_two_keys_the_nearest_types() {
        let mut keys = Vec::new();
        place(&Sizes::of(1024, 600), layouts::find("en").unwrap(), false, false, false, &mut keys);
        let q = keys.iter().position(|k| k.k == K::Char("q")).unwrap();
        let r = keys[q].r;
        assert_eq!(at(&keys, r.0 + r.2 + 1.0, r.1 + 5.0), Some(q));
        assert_eq!(at(&keys, -20.0, -20.0), None);
    }
}
