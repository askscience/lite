//! Icons from files: SVG through resvg, PNG scaled with bicubic filtering. Drawings in
//! SVG at the size they are shown ([`svg`]).

use std::path::Path;
use std::sync::{Arc, OnceLock};

use resvg::tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};
use resvg::usvg;

/// Loads an icon at `size`×`size` pixels, centered; None when it shows nothing.
pub fn load_icon(path: &Path, size: u32) -> Option<Pixmap> {
    let data = std::fs::read(path).ok()?;
    let mut pm = Pixmap::new(size, size)?;
    if path.extension().is_some_and(|e| e == "svg") {
        // Line icons drawn with `currentColor` (like LiteAura's plugin icons) take the
        // theme's text color; without it resvg paints them black, unreadable on dark panels.
        let tinted;
        let data = if data.windows(12).any(|w| w == b"currentColor") {
            let ink = crate::theme::to_hex(crate::theme::current().color("palette.text"));
            tinted = String::from_utf8_lossy(&data).replace("currentColor", &ink);
            tinted.as_bytes()
        } else {
            &data[..]
        };
        let tree = usvg::Tree::from_data(data, &usvg::Options::default()).ok()?;
        let s = tree.size();
        let k = size as f32 / s.width().max(s.height());
        let dx = (size as f32 - s.width() * k) / 2.0;
        let dy = (size as f32 - s.height() * k) / 2.0;
        resvg::render(&tree, Transform::from_row(k, 0.0, 0.0, k, dx, dy), &mut pm.as_mut());
    } else {
        let src = Pixmap::decode_png(&data).ok()?;
        let k = size as f32 / src.width().max(src.height()) as f32;
        let paint = PixmapPaint { quality: FilterQuality::Bicubic, ..PixmapPaint::default() };
        pm.draw_pixmap(0, 0, src.as_ref(), &paint, Transform::from_scale(k, k), None);
    }
    // An icon that renders to nothing (features resvg skips) is no icon: the caller
    // draws its fallback instead of an empty square.
    pm.pixels().iter().any(|p| p.alpha() != 0).then_some(pm)
}

/// Reads a drawing; the fonts of the system are looked up only for one with text.
fn drawing(data: &[u8]) -> Option<usvg::Tree> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    let mut o = usvg::Options::default();
    if data.windows(5).any(|w| w == b"<text") {
        o.fontdb = FONTS
            .get_or_init(|| {
                let mut db = usvg::fontdb::Database::new();
                db.load_system_fonts();
                // What stands in for a font that is not here.
                let have = |names: &[&str]| names.iter().find(|n| db.faces().any(|f| f.families.iter().any(|x| x.0 == **n))).map(|n| n.to_string());
                let any = db.faces().next().and_then(|f| f.families.first()).map(|f| f.0.clone()).unwrap_or_default();
                let sans = have(&["Liberation Sans", "Arial", "Inter", "Roboto", "Noto Sans", "DejaVu Sans"]).unwrap_or(any);
                let serif = have(&["Liberation Serif", "Times New Roman", "Noto Serif", "DejaVu Serif"]).unwrap_or_else(|| sans.clone());
                let mono = have(&["Liberation Mono", "Noto Sans Mono", "DejaVu Sans Mono"]).unwrap_or_else(|| sans.clone());
                db.set_sans_serif_family(sans);
                db.set_serif_family(serif);
                db.set_monospace_family(mono);
                Arc::new(db)
            })
            .clone();
    }
    usvg::Tree::from_data(data, &o).ok()
}

/// The size of a drawing in SVG, in its own units (96 to an inch).
pub fn svg_size(data: &[u8]) -> Option<(f32, f32)> {
    let s = usvg::Tree::from_data(data, &usvg::Options::default()).ok()?.size();
    Some((s.width(), s.height()))
}

/// A drawing in SVG over `w` by `h` pixels.
pub fn svg(data: &[u8], w: u32, h: u32) -> Option<Pixmap> {
    let tree = drawing(data)?;
    let mut pm = Pixmap::new(w, h)?;
    let s = tree.size();
    resvg::render(&tree, Transform::from_scale(w as f32 / s.width(), h as f32 / s.height()), &mut pm.as_mut());
    Some(pm)
}
