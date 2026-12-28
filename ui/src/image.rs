//! Icons from files: SVG through resvg, PNG scaled with bicubic filtering; pictures
//! (a cover) cut to a size. Drawings in SVG at the size they are shown ([`svg`]).

use std::path::Path;
use std::sync::{Arc, OnceLock};

use resvg::tiny_skia::{FilterQuality, Pixmap, PixmapPaint, PixmapRef, Transform};
use resvg::usvg;

use crate::canvas::Canvas;
use crate::geom::R;

/// Options for a drawing that may come from anyone: the pictures inside it are read,
/// the files it names are not (`/dev/zero` would fill the memory).
pub(crate) fn only_itself() -> usvg::Options<'static> {
    let mut o = usvg::Options::default();
    o.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let inside = usvg::ImageHrefResolver::default_data_resolver();
    o.image_href_resolver.resolve_data = Box::new(move |mime, data, o| if reasonable(&data) { inside(mime, data, o) } else { None });
    o
}

/// False for what would fill the memory: a picture that says it is huge, a drawing
/// that is compressed (nothing tells how large it gets).
pub(crate) fn reasonable(data: &[u8]) -> bool {
    !data.starts_with(&[0x1f, 0x8b]) && crate::thumbs::header_size(data).is_none_or(|(w, h)| w as u64 * h as u64 <= crate::thumbs::MAX_PIXELS)
}

/// A drawing from anywhere.
fn tree(data: &[u8], o: &usvg::Options) -> Option<usvg::Tree> {
    if !reasonable(data) {
        return None;
    }
    usvg::Tree::from_data(data, o).ok()
}

/// The bytes of a picture file, unless it is no plain file or a huge one.
fn picture_file(path: &Path) -> Option<Vec<u8>> {
    let m = std::fs::metadata(path).ok()?;
    if !m.is_file() || m.len() > 64 << 20 {
        return None;
    }
    std::fs::read(path).ok().filter(|d| reasonable(d))
}

/// Loads an icon at `size`×`size` pixels, centered; None when it shows nothing.
pub fn load_icon(path: &Path, size: u32) -> Option<Pixmap> {
    let data = picture_file(path)?;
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
        let tree = tree(data, &only_itself())?;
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
    let data = std::sync::Arc::new(picture_file(path)?);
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

/// Lays `pm` stretched over `r` (logical px, anywhere between two pixels) at an opacity:
/// for a small picture that grows or moves smoothly, an icon under the pointer. About ten
/// times faster than a transformed `draw_pixmap`. It mixes four pixels, so give it a
/// picture that is not much larger than `r`.
pub fn blend_scaled(cv: &mut Canvas, pm: PixmapRef, r: R, opacity: f32) {
    let (s, (ox, oy)) = (cv.scale(), cv.origin());
    let (left, top, w, h) = (r.0 * s - ox as f32, r.1 * s - oy as f32, r.2 * s, r.3 * s);
    let k = (opacity.clamp(0.0, 1.0) * 256.0) as u32;
    if w <= 0.0 || h <= 0.0 || k == 0 {
        return;
    }
    let (pw, ph) = (pm.width() as i32, pm.height() as i32);
    let (fx, fy) = (pw as f32 / w, ph as f32 / h);
    let (x0, x1) = ((left.floor() as i32).max(0), ((left + w).ceil() as i32).min(cv.raw_width() as i32));
    let (y0, y1) = ((top.floor() as i32).max(0), ((top + h).ceil() as i32).min(cv.raw_height() as i32));
    if x0 >= x1 {
        return;
    }
    // The pixel before a place, and the weight of the one after it (0 to 256).
    let at = |v: f32| {
        let v = v + 0.5;
        if v <= 0.0 { (-1, 0) } else { (v as i32 - 1, ((v - v as i32 as f32) * 256.0) as u32) }
    };
    let stride = cv.raw_width() as usize * 4;
    let src = pm.data();
    let data = cv.data_mut();
    // Nothing is around the picture: its edges stay smooth.
    let row = |j: i32| if j < 0 || j >= ph { &[][..] } else { &src[(j * pw * 4) as usize..][..pw as usize * 4] };
    for y in y0..y1 {
        let (j, wy) = at((y as f32 + 0.5 - top) * fy);
        let (up, down) = (row(j), row(j + 1));
        let line = &mut data[y as usize * stride + x0 as usize * 4..][..(x1 - x0) as usize * 4];
        let mut u = (x0 as f32 + 0.5 - left) * fx;
        for d in line.as_chunks_mut::<4>().0 {
            let (i, wx) = at(u);
            u += fx;
            let (a, b, c, e) = (texel(up, i), texel(up, i + 1), texel(down, i), texel(down, i + 1));
            if a | b | c | e == 0 {
                continue;
            }
            let low = mix_pair(mix_pair(a & PAIR, b & PAIR, wx), mix_pair(c & PAIR, e & PAIR, wx), wy);
            let high = mix_pair(mix_pair((a >> 8) & PAIR, (b >> 8) & PAIR, wx), mix_pair((c >> 8) & PAIR, (e >> 8) & PAIR, wx), wy);
            lay(d, low, high, k);
        }
    }
}

/// Lays `pm`, made at the device size, on whole pixels at an opacity: its corner goes to the
/// pixel nearest to logical (`x`, `y`). For what comes and goes as one picture.
pub fn blend_faded(cv: &mut Canvas, pm: PixmapRef, x: f32, y: f32, opacity: f32) {
    let k = (opacity.clamp(0.0, 1.0) * 256.0) as u32;
    let (ox, oy) = cv.origin();
    let (x, y) = (cv.dev(x) - ox, cv.dev(y) - oy);
    let (pw, ph) = (pm.width() as i32, pm.height() as i32);
    let (w, h) = (cv.raw_width() as i32, cv.raw_height() as i32);
    let (x0, x1) = (x.max(0), (x + pw).min(w));
    if x0 >= x1 || k == 0 {
        return;
    }
    let n = (x1 - x0) as usize * 4;
    let (src, data) = (pm.data(), cv.data_mut());
    for to in y.max(0)..(y + ph).min(h) {
        let from = (((to - y) * pw + x0 - x) * 4) as usize;
        let at = ((to * w + x0) * 4) as usize;
        for (d, s) in data[at..at + n].as_chunks_mut::<4>().0.iter_mut().zip(src[from..from + n].as_chunks::<4>().0) {
            let s = u32::from_le_bytes(*s);
            if s != 0 {
                lay(d, s & PAIR, (s >> 8) & PAIR, k);
            }
        }
    }
}

/// The pixel `i` of a row; nothing is outside of it.
#[inline(always)]
fn texel(row: &[u8], i: i32) -> u32 {
    let row = row.as_chunks::<4>().0;
    if (i as u32 as usize) < row.len() { u32::from_le_bytes(row[i as u32 as usize]) } else { 0 }
}

/// Lays one pixel, red with blue and green with alpha, at `k` of 256 over `d`.
#[inline(always)]
fn lay(d: &mut [u8; 4], mut low: u32, mut high: u32, k: u32) {
    if k < 256 {
        low = ((low * k) >> 8) & PAIR;
        high = ((high * k) >> 8) & PAIR;
    }
    // 256 for a clear pixel, 0 for a whole one: a whole ground stays whole.
    let keep = 256 - (high >> 16) - (high >> 23);
    let under = u32::from_le_bytes(*d);
    low += (((under & PAIR) * keep + HALF) >> 8) & PAIR;
    high += ((((under >> 8) & PAIR) * keep + HALF) >> 8) & PAIR;
    *d = (low | (high << 8)).to_le_bytes();
}

/// Two bytes of a pixel in one word, with room for a product beside each.
const PAIR: u32 = 0x00ff_00ff;

/// A half in both.
const HALF: u32 = 0x0080_0080;

/// From `a` to `b` by `w` of 256, both bytes of the pair with one product: what the words
/// lose on the way they have again in the sum.
#[inline(always)]
fn mix_pair(a: u32, b: u32, w: u32) -> u32 {
    ((a << 8).wrapping_add(b.wrapping_sub(a).wrapping_mul(w)) >> 8) & PAIR
}

/// Reads a drawing; the fonts of the system are looked up only for one with text.
fn drawing(data: &[u8]) -> Option<usvg::Tree> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    let mut o = only_itself();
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
    tree(data, &o)
}

/// The size of a drawing in SVG, in its own units (96 to an inch).
pub fn svg_size(data: &[u8]) -> Option<(f32, f32)> {
    let s = tree(data, &only_itself())?.size();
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
    fn a_small_picture_grows_between_the_pixels() {
        let mut icon = Pixmap::new(10, 10).unwrap();
        icon.data_mut().fill(255);
        let lay = |r: R, k: f32, scale: f32| {
            let mut pm = Pixmap::new(40, 40).unwrap();
            blend_scaled(&mut Canvas::scaled(pm.as_mut(), 0, 0, 40, 40, scale), icon.as_ref(), r, k);
            pm
        };
        let a = |pm: &Pixmap, x: usize, y: usize| pm.data()[(y * 40 + x) * 4 + 3];
        // At its size on whole pixels it is copied.
        let pm = lay((5.0, 5.0, 10.0, 10.0), 1.0, 1.0);
        assert_eq!((a(&pm, 4, 8), a(&pm, 5, 5), a(&pm, 14, 14), a(&pm, 15, 8)), (0, 255, 255, 0));
        // Half a pixel further its edges are half there.
        let pm = lay((5.5, 5.0, 10.0, 10.0), 1.0, 1.0);
        assert!((120..136).contains(&a(&pm, 5, 8)) && (120..136).contains(&a(&pm, 15, 8)), "{}", a(&pm, 5, 8));
        // Larger, half clear, on a screen of twice the pixels.
        let pm = lay((5.0, 5.0, 12.0, 12.0), 0.5, 2.0);
        assert_eq!((a(&pm, 9, 20), a(&pm, 34, 20)), (0, 0));
        assert!((125..130).contains(&a(&pm, 20, 20)), "{}", a(&pm, 20, 20));
        // On a whole ground every pixel stays whole, whatever the picture lets through.
        let mut pm = Pixmap::new(40, 40).unwrap();
        pm.data_mut().fill(255);
        let mut soft = Pixmap::new(16, 16).unwrap();
        for (i, p) in soft.data_mut().chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(&[i as u8 / 2, 0, i as u8, i as u8]);
        }
        blend_scaled(&mut Canvas::new(pm.as_mut(), 0, 0, 40, 40), soft.as_ref(), (3.3, 4.6, 17.0, 17.0), 0.78);
        assert!(pm.data().chunks_exact(4).all(|p| p[3] == 255 && p[2] == 255));
        // The same as one picture on whole pixels: here a quarter is left of the ground.
        let mut pm = Pixmap::new(40, 40).unwrap();
        pm.data_mut().fill(100);
        blend_faded(&mut Canvas::new(pm.as_mut(), 0, 0, 40, 40), icon.as_ref(), 34.6, -3.0, 0.75);
        assert_eq!((a(&pm, 34, 3), a(&pm, 35, 7)), (100, 100));
        assert!((214..218).contains(&a(&pm, 35, 3)) && (214..218).contains(&a(&pm, 39, 6)), "{}", a(&pm, 35, 3));
        // Partly outside is no error.
        lay((-5.0, 35.0, 12.0, 12.0), 1.0, 1.0);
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

    #[test]
    fn a_hostile_picture_shows_nothing() {
        let d = std::env::temp_dir().join(format!("lite-img-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        // A drawing that names a file: it is not read.
        let red = d.join("red.svg");
        std::fs::write(&red, r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>"#).unwrap();
        for href in ["/dev/zero", red.to_str().unwrap()] {
            let f = d.join("a.svg");
            std::fs::write(&f, format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><image href="{href}" width="8" height="8"/></svg>"#)).unwrap();
            assert!(load_icon(&f, 16).is_none(), "{href}");
        }
        assert!(load_icon(&red, 16).is_some());
        // A few bytes that say 60000 by 60000.
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(60_000u32.to_be_bytes().repeat(2));
        png.extend([8, 6, 0, 0, 0]);
        let f = d.join("huge.png");
        std::fs::write(&f, &png).unwrap();
        assert!(load_icon(&f, 16).is_none() && cover_file(&f, 16, 16, 0.5).is_none());
        assert!(!reasonable(&png) && !reasonable(&[0x1f, 0x8b, 8]));
        // No plain file.
        assert!(load_icon(Path::new("/dev/zero"), 16).is_none() && cover_file(Path::new("/dev/zero"), 16, 16, 0.5).is_none());
        let _ = std::fs::remove_dir_all(d);
    }
}
