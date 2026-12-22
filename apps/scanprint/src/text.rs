//! Text files on paper: laid out with lite-ui's fonts (every script the
//! desktop shows) and drawn as pages, so no printer font is involved.

use lite_scanprint_core::doc;
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::{Canvas, Text, Weight};

/// 1 cm margins, 10 point monospace.
const MARGIN: f32 = 34.0;
const SIZE: f32 = 9.5;
const LINE: f32 = 12.5;
/// Points to pixels: 200 dpi, sharp enough for text and light on a netbook.
const SCALE: f32 = 200.0 / 72.0;
/// Pages at most (a log of a million lines is not for paper).
const MAX_PAGES: usize = 200;

/// The lines a text takes at `width` points: tabs opened, long ones broken.
pub fn lines(text: &str, columns: usize) -> Vec<String> {
    let mut out = Vec::new();
    for l in text.replace("\r\n", "\n").replace('\u{c}', "\n").split('\n') {
        let mut cur = String::new();
        let mut n = 0;
        for c in l.chars().filter(|c| *c == '\t' || !c.is_control()) {
            let w = if c == '\t' { 4 - n % 4 } else { 1 };
            if n + w > columns {
                // Broken after the last space of the line's second half.
                let cut = cur.rfind(' ').filter(|i| *i > cur.len() / 2);
                let rest = cut.map(|i| cur.split_off(i + 1)).unwrap_or_default();
                out.push(std::mem::replace(&mut cur, rest));
                n = cur.chars().count();
            }
            if c == '\t' {
                (0..w).for_each(|_| cur.push(' '));
            } else {
                cur.push(c);
            }
            n += w;
        }
        out.push(cur);
    }
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    out
}

/// The text as a PDF on paper of `size` points.
pub fn pdf(text: &str, size: (f32, f32)) -> Vec<u8> {
    let mut t = Text::new();
    // The theme's text size is for the screen.
    let k = lite_ui::theme::current().num("style.text_scale").max(0.1);
    let pt = SIZE / k;
    let columns = ((size.0 - 2.0 * MARGIN) / t.width("0", pt, Weight::Mono)).floor().max(20.0) as usize;
    let rows = ((size.1 - 2.0 * MARGIN) / LINE).floor().max(5.0) as usize;
    let all = lines(text, columns);
    let mut pages = Vec::new();
    let empty = [String::new()];
    let chunks: Vec<&[String]> = if all.is_empty() { vec![&empty] } else { all.chunks(rows).take(MAX_PAGES).collect() };
    let (w, h) = ((size.0 * SCALE).round() as u32, (size.1 * SCALE).round() as u32);
    let Some(mut pm) = Pixmap::new(w, h) else { return Vec::new() };
    for chunk in chunks {
        pm.fill(Color::WHITE);
        {
            let mut cv = Canvas::scaled(pm.as_mut(), 0, 0, size.0.ceil() as u32, size.1.ceil() as u32, SCALE);
            for (i, l) in chunk.iter().enumerate() {
                t.draw(&mut cv, l, MARGIN, MARGIN + (i as f32 + 0.8) * LINE, pt, Weight::Mono, Color::BLACK);
            }
        }
        // Grey, packed: a page of text is some 50 KB.
        let grey: Vec<u8> = pm.data().chunks_exact(4).map(|p| p[1]).collect();
        pages.push((w, h, doc::deflate(&grey), "/ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode"));
    }
    doc::images_pdf(&pages, size, 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lines_break_at_a_space() {
        assert_eq!(lines("uno due tre", 8), ["uno due ", "tre"]);
        assert_eq!(lines("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(lines("a\tb\r\n\r\nc\n\n", 20), ["a   b", "", "c"]);
        assert!(lines("", 20).is_empty());
    }

    #[test]
    fn a_text_becomes_pages() {
        let long: String = (0..200).map(|i| format!("riga {i} \u{43f}\u{440}\u{438}\u{432}\u{435}\u{442}\n")).collect();
        let pdf = std::sync::Arc::new(pdf(&long, doc::A4));
        assert_eq!(doc::page_count(&pdf), 4);
    }
}
