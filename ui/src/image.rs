//! Icons from files: SVG through resvg, PNG scaled with bicubic filtering.

use std::path::Path;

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
