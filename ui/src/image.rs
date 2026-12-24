//! Icons from files: SVG through resvg, PNG scaled with bicubic filtering; pictures
//! (a cover) cut to a size.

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

/// The picture in `path` (JPEG, PNG, GIF or WebP), cut and scaled to cover `w`x`h`
/// pixels, cut in height at `at` (0 the top, 1 the bottom). It reads and decodes the
/// file: call it on a thread.
pub fn cover_file(path: &Path, w: u32, h: u32, at: f32) -> Option<Pixmap> {
    let data = std::sync::Arc::new(std::fs::read(path).ok()?);
    let kind = match &data[..] {
        [0xff, 0xd8, 0xff, ..] => usvg::ImageKind::JPEG(data),
        [0x89, b'P', b'N', b'G', ..] => usvg::ImageKind::PNG(data),
        [b'G', b'I', b'F', b'8', ..] => usvg::ImageKind::GIF(data),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => usvg::ImageKind::WEBP(data),
        _ => return None,
    };
    // A square a few times larger, made small with every pixel counted after.
    let side = (w.max(h) * 3).clamp(64, 1600);
    // Nothing is read but the file above, whatever is in it.
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver { resolve_data: Box::new(|_, _, _| None), resolve_string: Box::new(move |_, _| Some(kind.clone())) },
        ..usvg::Options::default()
    };
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{side}" height="{side}"><image width="{side}" height="{side}" preserveAspectRatio="xMidYMid slice" href="cover"/></svg>"#);
    let tree = usvg::Tree::from_str(&svg, &options).ok()?;
    let mut pm = Pixmap::new(side, side)?;
    resvg::render(&tree, Transform::identity(), &mut pm.as_mut());
    // A file that is no picture draws nothing.
    if pm.pixels().iter().all(|p| p.alpha() == 0) {
        return None;
    }
    let side = w.max(h) as f32;
    crate::backdrop::cover_at(&halved(pm, (side, side)), w, h, at)
}

/// `pm` made half as large, each pixel the mean of four, until another half would be
/// smaller than `to`: what is left to do keeps every pixel of the picture in it.
pub fn halved(mut pm: Pixmap, to: (f32, f32)) -> Pixmap {
    while pm.width() as f32 >= 2.0 * to.0.max(1.0) && pm.height() as f32 >= 2.0 * to.1.max(1.0) {
        let Some(mut half) = Pixmap::new(pm.width() / 2, pm.height() / 2) else { break };
        let (row, line) = (pm.width() as usize * 4, half.width() as usize * 4);
        for (y, out) in half.data_mut().chunks_exact_mut(line).enumerate() {
            let two = &pm.data()[2 * y * row..][..2 * row];
            for (x, p) in out.chunks_exact_mut(4).enumerate() {
                for (c, v) in p.iter_mut().enumerate() {
                    let i = x * 8 + c;
                    *v = ((two[i] as u16 + two[i + 4] as u16 + two[row + i] as u16 + two[row + i + 4] as u16 + 2) / 4) as u8;
                }
            }
        }
        pm = half;
    }
    pm
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_keep_the_mean() {
        let mut pm = Pixmap::new(9, 8).unwrap();
        for (i, p) in pm.data_mut().chunks_exact_mut(4).enumerate() {
            p.fill(if i % 9 % 2 == 0 { 200 } else { 100 });
        }
        let half = halved(pm.clone(), (2.0, 2.0));
        assert_eq!((half.width(), half.height()), (2, 2));
        assert!(half.data().iter().all(|v| *v == 150));
        assert_eq!(halved(pm, (5.0, 5.0)).width(), 9);
    }

    #[test]
    fn a_picture_covers_its_place() {
        let dir = std::env::temp_dir().join(format!("lite-cover-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // The upper half red, the lower half blue; no name says what it is.
        let mut pm = Pixmap::new(40, 40).unwrap();
        for (i, p) in pm.data_mut().chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(if i < 800 { &[255, 0, 0, 255] } else { &[0, 0, 255, 255] });
        }
        let file = dir.join("cover");
        std::fs::write(&file, pm.encode_png().unwrap()).unwrap();
        let top = cover_file(&file, 40, 10, 0.0).unwrap();
        assert_eq!((top.width(), top.height()), (40, 10));
        assert_eq!(top.pixel(20, 5).unwrap().red(), 255);
        assert_eq!(cover_file(&file, 40, 10, 1.0).unwrap().pixel(20, 5).unwrap().blue(), 255);
        std::fs::write(&file, b"not a picture").unwrap();
        assert!(cover_file(&file, 40, 10, 0.5).is_none());
        assert!(cover_file(&dir.join("none"), 40, 10, 0.5).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
