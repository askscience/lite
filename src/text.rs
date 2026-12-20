//! Text with fontdue: glyphs are rasterized once per (font, char, size) and blended
//! straight into the pixmap.

use std::collections::HashMap;

use fontdue::{Font, FontSettings, Metrics};
use resvg::tiny_skia::{Color, Pixmap};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Weight {
    Regular,
    Medium,
    // Only with Text::rich(); otherwise they draw as Regular or Medium.
    Italic,
    MediumItalic,
    Mono,
    MonoBold,
}

pub struct Text {
    regular: Font,
    medium: Font,
    italic: Option<Font>,
    medium_italic: Option<Font>,
    mono: Option<Font>,
    mono_bold: Option<Font>,
    /// Used for characters the chosen font lacks (arrows, boxes, math signs).
    fallback: Option<Font>,
    cache: HashMap<(Weight, char, u32), (Metrics, Vec<u8>)>,
}

fn load_path(path: &str) -> Option<Font> {
    let data = std::fs::read(path).ok()?;
    Font::from_bytes(data, FontSettings::default()).ok()
}

fn load_any(paths: &[&str]) -> Option<Font> {
    paths.iter().find_map(|p| load_path(p))
}

const FONT_DIRS: &[&str] = &["/usr/share/fonts/roboto", "/usr/share/fonts/truetype/roboto/unhinted", "/usr/share/fonts/TTF"];

fn load(names: &[&str]) -> Option<Font> {
    for dir in FONT_DIRS {
        for name in names {
            if let Ok(data) = std::fs::read(format!("{dir}/{name}")) {
                if let Ok(f) = Font::from_bytes(data, FontSettings::default()) {
                    return Some(f);
                }
            }
        }
    }
    for path in ["/usr/share/fonts/dejavu/DejaVuSans.ttf", "/usr/share/fonts/TTF/DejaVuSans.ttf"] {
        if let Ok(data) = std::fs::read(path) {
            if let Ok(f) = Font::from_bytes(data, FontSettings::default()) {
                return Some(f);
            }
        }
    }
    None
}

impl Text {
    pub fn new() -> Text {
        let regular = load(&["Roboto-Regular.ttf"]).expect("no usable font (install font-roboto or font-dejavu)");
        let medium = load(&["Roboto-Medium.ttf"]).unwrap_or_else(|| load(&["Roboto-Regular.ttf"]).unwrap());
        Text { regular, medium, italic: None, medium_italic: None, mono: None, mono_bold: None, fallback: None, cache: HashMap::new() }
    }

    /// Text with italic, monospace and a fallback font, for rich text (Markdown).
    pub fn rich() -> Text {
        let mut t = Text::new();
        t.italic = load(&["Roboto-Italic.ttf"]);
        t.medium_italic = load(&["Roboto-MediumItalic.ttf", "Roboto-BoldItalic.ttf"]);
        t.mono = load_any(&["/usr/share/fonts/dejavu/DejaVuSansMono.ttf", "/usr/share/fonts/TTF/DejaVuSansMono.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"]);
        t.mono_bold = load_any(&["/usr/share/fonts/dejavu/DejaVuSansMono-Bold.ttf", "/usr/share/fonts/TTF/DejaVuSansMono-Bold.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf"]);
        t.fallback = load_any(&["/usr/share/fonts/dejavu/DejaVuSans.ttf", "/usr/share/fonts/TTF/DejaVuSans.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"]);
        t
    }

    fn primary(&self, w: Weight) -> &Font {
        match w {
            Weight::Regular => &self.regular,
            Weight::Medium => &self.medium,
            Weight::Italic => self.italic.as_ref().unwrap_or(&self.regular),
            Weight::MediumItalic => self.medium_italic.as_ref().unwrap_or(&self.medium),
            Weight::Mono => self.mono.as_ref().unwrap_or(&self.regular),
            Weight::MonoBold => self.mono_bold.as_ref().or(self.mono.as_ref()).unwrap_or(&self.medium),
        }
    }

    /// The font that draws `c` in weight `w`: the weight's own, or the fallback.
    fn font_for(&self, w: Weight, c: char) -> &Font {
        let f = self.primary(w);
        if f.lookup_glyph_index(c) == 0 && !c.is_whitespace() {
            if let Some(fb) = self.fallback.as_ref().filter(|fb| fb.lookup_glyph_index(c) != 0) {
                return fb;
            }
        }
        f
    }

    pub fn width(&self, s: &str, size: f32, w: Weight) -> f32 {
        s.chars().map(|c| self.font_for(w, c).metrics(c, size).advance_width).sum()
    }

    /// Cuts `s` with an ellipsis so that it fits in `max` pixels.
    pub fn fit(&self, s: &str, size: f32, w: Weight, max: f32) -> String {
        if self.width(s, size, w) <= max {
            return s.to_string();
        }
        let ell = self.width("…", size, w);
        let mut out = String::new();
        let mut acc = 0.0;
        for c in s.chars() {
            let a = self.font_for(w, c).metrics(c, size).advance_width;
            if acc + a + ell > max {
                break;
            }
            acc += a;
            out.push(c);
        }
        out.push('…');
        out
    }

    /// Draws `s` with its baseline at `y`, starting at `x`. Returns the end x.
    pub fn draw(&mut self, pm: &mut Pixmap, s: &str, x: f32, y: f32, size: f32, w: Weight, color: Color) -> f32 {
        let key_size = (size * 4.0).round() as u32;
        let mut pen = x;
        let (pw, ph) = (pm.width() as i32, pm.height() as i32);
        let (cr, cg, cb, ca) = (color.red(), color.green(), color.blue(), color.alpha());
        for ch in s.chars() {
            if !self.cache.contains_key(&(w, ch, key_size)) {
                let g = self.font_for(w, ch).rasterize(ch, size);
                self.cache.insert((w, ch, key_size), g);
            }
            let (m, bmp) = &self.cache[&(w, ch, key_size)];
            let gx = (pen + m.xmin as f32).round() as i32;
            let gy = (y - m.height as f32 - m.ymin as f32).round() as i32;
            let data = pm.data_mut();
            for row in 0..m.height as i32 {
                let py = gy + row;
                if py < 0 || py >= ph {
                    continue;
                }
                for col in 0..m.width as i32 {
                    let px = gx + col;
                    if px < 0 || px >= pw {
                        continue;
                    }
                    let cov = bmp[(row * m.width as i32 + col) as usize] as f32 / 255.0;
                    if cov <= 0.0 {
                        continue;
                    }
                    let sa = ca * cov;
                    let i = ((py * pw + px) * 4) as usize;
                    let inv = 1.0 - sa;
                    data[i] = (cr * sa * 255.0 + data[i] as f32 * inv).round().min(255.0) as u8;
                    data[i + 1] = (cg * sa * 255.0 + data[i + 1] as f32 * inv).round().min(255.0) as u8;
                    data[i + 2] = (cb * sa * 255.0 + data[i + 2] as f32 * inv).round().min(255.0) as u8;
                    data[i + 3] = (sa * 255.0 + data[i + 3] as f32 * inv).round().min(255.0) as u8;
                }
            }
            pen += m.advance_width;
        }
        pen
    }
}
