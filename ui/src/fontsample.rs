//! A font file shown by itself: its names, how many characters it has, and
//! lines of text drawn with it. The app's own text always uses the interface's
//! faces ([`crate::text`]); this draws with a file that is not installed.
//!
//! ```ignore
//! let f = FontFile::read(std::fs::read(&path)?, 0).ok_or("not a font")?;
//! let line = f.line("The quick brown fox", 32.0, 600.0, theme.color("palette.text"));
//! ```

use ab_glyph::{point, Font as _, FontVec, PxScale, ScaleFont as _};

use crate::tiny_skia::{Color, Pixmap};

pub struct FontFile {
    font: FontVec,
    /// The family and the style, as the file names them ("Roboto", "Medium Italic").
    pub family: String,
    pub style: String,
    /// Characters it draws.
    pub glyphs: usize,
}

impl FontFile {
    /// Face `index` of a TrueType or OpenType file or collection.
    pub fn read(bytes: Vec<u8>, index: u32) -> Option<FontFile> {
        let (family, style, glyphs) = {
            let face = rustybuzz::ttf_parser::Face::parse(&bytes, index).ok()?;
            let name = |want: &[u16]| want.iter().find_map(|id| face.names().into_iter().filter(|n| n.name_id == *id).find_map(|n| n.to_string())).unwrap_or_default();
            (name(&[16, 1]), name(&[17, 2]), face.number_of_glyphs() as usize)
        };
        Some(FontFile { font: FontVec::try_from_vec_and_index(bytes, index).ok()?, family, style, glyphs })
    }

    /// Whether it draws every character of `s` but the spaces.
    pub fn has(&self, s: &str) -> bool {
        s.chars().filter(|c| !c.is_whitespace()).all(|c| self.font.glyph_id(c).0 != 0)
    }

    /// Its first `n` characters: a sample of a font without Latin letters.
    pub fn some(&self, n: usize) -> String {
        let mut v: Vec<char> = self.font.codepoint_ids().map(|(_, c)| c).filter(|c| c.is_alphanumeric() || !c.is_ascii()).filter(|c| !c.is_whitespace() && !c.is_control()).collect();
        v.sort_unstable();
        v.dedup();
        v.truncate(n);
        v.into_iter().collect()
    }

    /// `s` on one line, `px` pixels to the em and at most `max_w` wide, in
    /// device pixels. `None` when nothing of it can be drawn.
    pub fn line(&self, s: &str, px: f32, max_w: f32, color: Color) -> Option<Pixmap> {
        let units = self.font.units_per_em().unwrap_or(1000.0);
        let f = self.font.as_scaled(PxScale::from(px * self.font.height_unscaled() / units));
        let (up, h) = (f.ascent().ceil(), (f.ascent() - f.descent()).ceil());
        if !(1.0..4000.0).contains(&h) {
            return None;
        }
        let (mut x, mut last) = (1.0f32, None);
        let mut glyphs = Vec::new();
        for c in s.chars() {
            let id = f.glyph_id(c);
            if let Some(l) = last {
                x += f.kern(l, id);
            }
            let adv = f.h_advance(id);
            if x + adv > max_w {
                break;
            }
            glyphs.push(id.with_scale_and_position(f.scale(), point(x, up)));
            x += adv;
            last = Some(id);
        }
        let mut pm = Pixmap::new((x + 4.0).ceil().max(1.0) as u32, h as u32 + 2)?;
        let (w, ph) = (pm.width() as i32, pm.height() as i32);
        let c = color.to_color_u8();
        let data = pm.data_mut();
        let mut any = false;
        for g in glyphs {
            let Some(o) = self.font.outline_glyph(g) else { continue };
            let b = o.px_bounds();
            // A broken font: its signs would ask for all the memory.
            if !(b.width() <= 8000.0 && b.height() <= 8000.0) {
                continue;
            }
            let (bx, by) = (b.min.x as i32, b.min.y as i32);
            o.draw(|gx, gy, a| {
                let (px, py) = (bx + gx as i32, by + gy as i32);
                if a <= 0.0 || px < 0 || py < 0 || px >= w || py >= ph {
                    return;
                }
                any = true;
                let i = ((py * w + px) * 4) as usize;
                let a = (a.min(1.0) * c.alpha() as f32).round() as u32;
                // Over what a neighbour drew there.
                let inv = 255 - a;
                for (k, v) in [c.red(), c.green(), c.blue(), 255].into_iter().enumerate() {
                    data[i + k] = ((v as u32 * a + data[i + k] as u32 * inv) / 255) as u8;
                }
            });
        }
        any.then_some(pm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_font_of_the_system_draws_a_line() {
        assert!(FontFile::read(b"not a font".to_vec(), 0).is_none());
        let Some(bytes) = crate::fonts::files().iter().filter(|p| p.extension().is_some_and(|e| e == "ttf")).find_map(|p| std::fs::read(p).ok().filter(|b| FontFile::read(b.clone(), 0).is_some_and(|f| f.has("Ag")))) else { return };
        let f = FontFile::read(bytes, 0).unwrap();
        assert!(!f.family.is_empty() && f.glyphs > 10);
        let pm = f.line("Aggregate", 32.0, 400.0, Color::BLACK).unwrap();
        assert!(pm.width() > 40 && pm.width() <= 400 && pm.height() >= 32);
        // Cut to the room.
        assert!(f.line(&"wide ".repeat(100), 32.0, 200.0, Color::BLACK).unwrap().width() <= 204);
        assert!(!f.some(10).is_empty());
    }
}
