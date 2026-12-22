//! A document made into something the printer takes.
//!
//! Everything becomes a PDF first (a picture on a page; the app lays text out
//! itself). A printer that reads PDF gets it as it is; for the others the
//! pages are drawn here (PdfCraft, as lite-pdf) and sent as raster. That is
//! what CUPS' filters do; here it is the same code everywhere.

use std::path::Path;
use std::sync::Arc;

use image::GenericImageView;
use pdfcraft_render::{PageRenderer, RenderConfig, RenderRequest};
use shiny_print::{Error, PrintOptions, Sides};

use crate::direct::Caps;
use crate::raster::{self, Page, Sheet};

pub const A4: (f32, f32) = (595.28, 841.89);
/// The largest file taken.
pub const MAX: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    Image,
    Text,
}

/// What a file is, by its first bytes and name; `None`: not printable here.
pub fn kind(path: &Path) -> Option<Kind> {
    use std::io::Read;
    let mut head = [0u8; 512];
    let n = std::fs::File::open(path).ok()?.read(&mut head).ok()?;
    let head = &head[..n];
    if head.windows(5).any(|w| w == b"%PDF-") {
        return Some(Kind::Pdf);
    }
    if head.starts_with(&[0xff, 0xd8, 0xff]) || head.starts_with(b"\x89PNG") {
        return Some(Kind::Image);
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let named = matches!(ext.as_str(), "txt" | "text" | "log" | "md" | "csv" | "json" | "toml" | "yaml" | "yml" | "ini" | "conf" | "rs" | "py" | "js" | "ts" | "c" | "h" | "cpp" | "sh" | "html" | "css" | "xml" | "srt");
    (!head.contains(&0) && (named || (ext.is_empty() && std::str::from_utf8(head).is_ok()))).then_some(Kind::Text)
}

/// Paper in points from its PWG name (`iso_a4_210x297mm`).
pub fn media_size(media: &str) -> Option<(f32, f32)> {
    let dims = media.rsplit('_').next()?;
    let (dims, k) = match (dims.strip_suffix("mm"), dims.strip_suffix("in")) {
        (Some(d), _) => (d, 72.0 / 25.4),
        (_, Some(d)) => (d, 72.0),
        _ => return None,
    };
    let (w, h) = dims.split_once('x')?;
    let (w, h) = (w.parse::<f32>().ok()? * k, h.parse::<f32>().ok()? * k);
    ((50.0..5000.0).contains(&w) && (50.0..15000.0).contains(&h)).then_some((w, h))
}

/// Pictures as a PDF, one to a page of `size` points, as large as fits inside
/// a margin of 1 cm; a wide one lies on a turned page.
pub fn images_pdf(list: &[(u32, u32, Vec<u8>, &str)], size: (f32, f32), margin: f32) -> Vec<u8> {
    let mut objects: Vec<Vec<u8>> = Vec::new();
    let kids: Vec<String> = (0..list.len()).map(|i| format!("{} 0 R", 3 + i * 3)).collect();
    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objects.push(format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), list.len()).into_bytes());
    for (i, (w, h, data, dict)) in list.iter().enumerate() {
        let (w, h) = (*w as f32, *h as f32);
        let (pw, ph) = if (w > h) == (size.0 > size.1) { size } else { (size.1, size.0) };
        let k = ((pw - 2.0 * margin) / w).min((ph - 2.0 * margin) / h);
        let (iw, ih) = (w * k, h * k);
        let me = 3 + i * 3;
        objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.2} {ph:.2}] /Contents {} 0 R /Resources << /XObject << /Im0 {} 0 R >> >> >>", me + 1, me + 2).into_bytes());
        let c = format!("q {iw:.3} 0 0 {ih:.3} {:.3} {:.3} cm /Im0 Do Q", (pw - iw) / 2.0, (ph - ih) / 2.0);
        objects.push(format!("<< /Length {} >>\nstream\n{c}\nendstream", c.len()).into_bytes());
        let mut o = format!("<< /Type /XObject /Subtype /Image /Width {w} /Height {h} {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        o.extend_from_slice(data);
        o.extend_from_slice(b"\nendstream");
        objects.push(o);
    }
    crate::pages::assemble(&objects)
}

/// A PNG or JPEG as a one-page PDF.
pub fn picture(path: &Path, size: (f32, f32)) -> Result<Vec<u8>, Error> {
    let bad = |e: String| Error::Invalid(format!("this picture cannot be read: {e}"));
    let bytes = std::fs::read(path).map_err(|e| bad(e.to_string()))?;
    let img = image::load_from_memory(&bytes).map_err(|e| bad(e.to_string()))?;
    let (w, h) = img.dimensions();
    // A JPEG goes in as it is, unless its colours are unusual (CMYK).
    let jpeg = bytes.starts_with(&[0xff, 0xd8]).then(|| crate::pages::jpeg_dict(&img)).flatten();
    let page = match jpeg {
        Some(dict) => images_pdf(&[(w, h, bytes, dict)], size, 28.35),
        None => {
            // Clear parts on white, as paper.
            let rgba = img.to_rgba8();
            let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
            for p in rgba.pixels() {
                let a = p.0[3] as u32;
                (0..3).for_each(|c| rgb.push(((p.0[c] as u32 * a + 255 * (255 - a) + 127) / 255) as u8));
            }
            images_pdf(&[(w, h, crate::pages::deflate(&rgb), "/ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode")], size, 28.35)
        }
    };
    Ok(page)
}

/// Bytes packed as a PDF's `FlateDecode`.
pub use crate::pages::deflate;

/// How many pages a PDF has.
pub fn page_count(pdf: &Arc<Vec<u8>>) -> usize {
    PageRenderer::new(pdf.clone(), RenderConfig::default()).page_count()
}

/// The pages (from 1) `ranges` picks out of `n`; none picks all.
pub fn chosen(ranges: &[(i32, i32)], n: usize) -> Vec<usize> {
    (1..=n).filter(|p| ranges.is_empty() || ranges.iter().any(|(a, b)| (*a..=*b).contains(&(*p as i32)))).collect()
}

/// Page `page` (from 0) of a PDF for the screen, `width` pixels wide:
/// premultiplied RGBA with its size.
pub fn picture_of(pdf: &Arc<Vec<u8>>, page: usize, width: f32) -> Option<(u32, u32, Vec<u8>)> {
    let mut r = PageRenderer::new(pdf.clone(), RenderConfig::default());
    let small = r.render(RenderRequest { page, scale: 0.1, preview: true, ..RenderRequest::default() });
    // Three times as fine, then averaged: a page is mostly small text.
    let scale = 3.0 * width / (small.width.max(1) as f32 * 10.0);
    let p = r.render(RenderRequest { page, scale, ..RenderRequest::default() });
    if p.error.is_some() || p.width < 3 || p.height < 3 {
        return None;
    }
    let (src, fw): (&[u8], usize) = (&p.rgba, p.width as usize);
    let (w, h) = (p.width / 3, p.height / 3);
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h as usize {
        for x in 0..w as usize {
            for c in 0..4 {
                let sum: u32 = (0..3).flat_map(|v| (0..3).map(move |u| ((y * 3 + v) * fw + x * 3 + u) * 4 + c)).map(|i| src[i] as u32).sum();
                out.push((sum / 9) as u8);
            }
        }
    }
    Some((w, h, out))
}

/// A document ready to send.
pub struct Ready {
    pub format: &'static str,
    pub data: Vec<u8>,
    /// The page ranges are still the printer's to pick.
    pub ranges: bool,
}

/// `pdf` in the best form the printer takes. `step` is told each page drawn
/// (done, of all) and stops the work by answering false.
pub fn prepare(pdf: Arc<Vec<u8>>, caps: &Caps, o: &PrintOptions, step: &mut dyn FnMut(usize, usize) -> bool) -> Result<Ready, Error> {
    let takes = |f: &str| caps.formats.iter().any(|x| x == f);
    if takes("application/pdf") && (o.pages.is_empty() || caps.page_ranges) {
        return Ok(Ready { format: "application/pdf", data: Arc::unwrap_or_clone(pdf), ranges: true });
    }
    let (pwg, urf) = (takes("image/pwg-raster"), takes("image/urf"));
    if !pwg && !urf && !takes("image/jpeg") {
        return Err(Error::Invalid("this printer takes no format that can be made here (PDF, PWG raster, Apple raster or JPEG)".into()));
    }
    let mut r = PageRenderer::new(pdf, RenderConfig::default());
    let list = chosen(&o.pages, r.page_count());
    if list.is_empty() {
        return Err(Error::Invalid("the document has no such pages".into()));
    }
    let names = if pwg { &caps.raster } else { &caps.urf };
    let can_color = !pwg && !urf || names.is_empty() || names.iter().any(|n| n.eq_ignore_ascii_case("srgb_8") || n.eq_ignore_ascii_case("SRGB24"));
    let can_grey = !pwg && !urf || names.iter().any(|n| n.eq_ignore_ascii_case("sgray_8") || n.eq_ignore_ascii_case("W8"));
    let color = can_color && (o.color != Some(false) || !can_grey);
    let sheet = Sheet {
        dpi: caps.dpi.clamp(100, 1200),
        size: o.media.as_deref().and_then(media_size).unwrap_or(A4),
        duplex: o.sides.is_some_and(|s| s != Sides::One),
        back: caps.sheet_back.clone(),
        media: o.media.clone().unwrap_or_default(),
        pages: list.len() as u32,
    };
    let mut out = if pwg { raster::pwg_start() } else { raster::urf_start(list.len() as u32) };
    for (i, p) in list.iter().enumerate() {
        if !step(i, list.len()) {
            return Err(Error::Failed("cancelled".into()));
        }
        let page = draw(&mut r, p - 1, &sheet, color, o.color == Some(false))?;
        if pwg {
            raster::pwg_page(&mut out, page, &sheet, i as u32);
        } else if urf {
            raster::urf_page(&mut out, page, &sheet, i as u32);
        } else {
            // One picture is one page: the only thing such a printer takes.
            if list.len() > 1 {
                return Err(Error::Invalid("this printer takes one page at a time: choose a page".into()));
            }
            return Ok(Ready { format: "image/jpeg", data: jpeg(&page)?, ranges: false });
        }
    }
    step(list.len(), list.len());
    Ok(Ready { format: if pwg { "image/pwg-raster" } else { "image/urf" }, data: out, ranges: false })
}

fn jpeg(p: &Page) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let c = if p.color { image::ColorType::Rgb8 } else { image::ColorType::L8 };
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92).encode(&p.data, p.width, p.height, c).map_err(|e| Error::Failed(e.to_string()))?;
    Ok(out)
}

/// One page drawn to fill the sheet: turned when it lies the other way, shrunk
/// or enlarged to fit, in the middle.
fn draw(r: &mut PageRenderer, page: usize, sheet: &Sheet, color: bool, grey: bool) -> Result<Page, Error> {
    let k = sheet.dpi as f32 / 72.0;
    let (sw, sh) = ((sheet.size.0 * k).round() as u32, (sheet.size.1 * k).round() as u32);
    // Its size, from a small drawing.
    let small = r.render(RenderRequest { page, scale: 0.25, preview: true, ..RenderRequest::default() });
    let failed = |e: Option<String>| Error::Failed(format!("page {} cannot be drawn: {}", page + 1, e.unwrap_or_default()));
    if small.error.is_some() || small.width == 0 {
        return Err(failed(small.error));
    }
    let (w, h) = (small.width as f32 * 4.0, small.height as f32 * 4.0);
    let turn = (w > h) != (sw > sh) && (w - h).abs() > 8.0;
    let (bw, bh) = if turn { (sh as f32, sw as f32) } else { (sw as f32, sh as f32) };
    let mut scale = (bw / w).min(bh / h);
    // The paper's own size, near enough: no scaling, so nothing softens.
    if (scale - k).abs() / k < 0.02 {
        scale = k;
    }
    let full = r.render(RenderRequest { page, scale, ..RenderRequest::default() });
    if full.error.is_some() || full.width == 0 {
        return Err(failed(full.error));
    }
    let (fw, fh) = (full.width as usize, full.height as usize);
    let px = if color { 3 } else { 1 };
    let mut data = vec![255u8; sw as usize * sh as usize * px];
    let (pw, ph) = if turn { (fh, fw) } else { (fw, fh) };
    let (ox, oy) = ((sw as i64 - pw as i64) / 2, (sh as i64 - ph as i64) / 2);
    let src: &[u8] = &full.rgba;
    for y in 0..sh as i64 {
        let v = y - oy;
        if v < 0 || v >= ph as i64 {
            continue;
        }
        for x in 0..sw as i64 {
            let u = x - ox;
            if u < 0 || u >= pw as i64 {
                continue;
            }
            // Turned a quarter to the right.
            let (sx, sy) = if turn { (v as usize, fh - 1 - u as usize) } else { (u as usize, v as usize) };
            let i = (sy * fw + sx) * 4;
            let p = [src[i], src[i + 1], src[i + 2]];
            let o = (y as usize * sw as usize + x as usize) * px;
            let luma = || ((p[0] as u32 * 77 + p[1] as u32 * 150 + p[2] as u32 * 29) >> 8) as u8;
            if px == 1 {
                data[o] = luma();
            } else if grey {
                data[o..o + 3].fill(luma());
            } else {
                data[o..o + 3].copy_from_slice(&p);
            }
        }
    }
    Ok(Page { width: sw, height: sh, color, data })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(formats: &[&str]) -> Caps {
        Caps { formats: formats.iter().map(|s| s.to_string()).collect(), raster: vec!["srgb_8".into(), "sgray_8".into()], dpi: 100, sheet_back: "normal".into(), ..Caps::default() }
    }

    fn test_pdf() -> Arc<Vec<u8>> {
        Arc::new(crate::testpage::pdf("Sim", "now"))
    }

    #[test]
    fn a_pdf_goes_as_it_is_when_it_can() {
        let o = PrintOptions::default();
        let r = prepare(test_pdf(), &caps(&["application/pdf", "image/pwg-raster"]), &o, &mut |_, _| true).unwrap();
        assert_eq!((r.format, r.data), ("application/pdf", test_pdf().to_vec()));
        // Some pages, and a printer that cannot pick them: drawn here.
        let o = PrintOptions { pages: vec![(1, 1)], ..o };
        let r = prepare(test_pdf(), &caps(&["application/pdf", "image/pwg-raster"]), &o, &mut |_, _| true).unwrap();
        assert_eq!(r.format, "image/pwg-raster");
        let o = PrintOptions { pages: vec![(4, 9)], ..o };
        assert!(prepare(test_pdf(), &caps(&["image/pwg-raster"]), &o, &mut |_, _| true).is_err());
    }

    #[test]
    fn a_page_is_drawn_for_a_raster_printer() {
        let o = PrintOptions { media: Some("iso_a4_210x297mm".into()), ..Default::default() };
        let r = prepare(test_pdf(), &caps(&["image/pwg-raster"]), &o, &mut |_, _| true).unwrap();
        let p = raster::pwg_read(&r.data).unwrap().remove(0);
        assert_eq!((p.width, p.height, p.color), (827, 1169, true));
        let ink = p.data.iter().filter(|v| **v < 128).count();
        assert!(ink > 20_000 && ink < p.data.len() / 3, "{ink}");
        // The magenta patch, where the test page has it.
        let (x, y) = ((160.0 / 72.0 * 100.0) as usize, ((842.0 - 575.0) / 72.0 * 100.0) as usize);
        let i = (y * 827 + x) * 3;
        assert!(p.data[i] > 200 && p.data[i + 1] < 60, "{:?}", &p.data[i..i + 3]);
        let g = PrintOptions { color: Some(false), ..o };
        let r = prepare(test_pdf(), &caps(&["image/pwg-raster"]), &g, &mut |_, _| true).unwrap();
        assert!(!raster::pwg_read(&r.data).unwrap()[0].color);
        assert!(prepare(test_pdf(), &caps(&["image/pwg-raster"]), &g, &mut |_, _| false).is_err(), "stopped");
        assert!(prepare(test_pdf(), &caps(&["application/vnd.hp-pcl"]), &g, &mut |_, _| true).is_err());
    }

    #[test]
    fn a_picture_fills_a_page_lying_its_way() {
        let dir = std::env::temp_dir().join(format!("lite-print-doc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for ext in ["png", "jpg"] {
            let path = dir.join(format!("a.{ext}"));
            image::RgbImage::from_pixel(80, 40, image::Rgb([200, 20, 20])).save(&path).unwrap();
            assert_eq!(kind(&path), Some(Kind::Image));
            let pdf = Arc::new(picture(&path, A4).unwrap());
            assert_eq!(page_count(&pdf), 1);
            // On an upright sheet it is turned: red across the middle, top to bottom.
            let r = prepare(pdf, &caps(&["image/pwg-raster"]), &PrintOptions::default(), &mut |_, _| true).unwrap();
            let p = raster::pwg_read(&r.data).unwrap().remove(0);
            let at = |x: usize, y: usize| p.data[(y * p.width as usize + x) * 3 + 1] < 90;
            assert!(at(413, 584) && at(413, 80) && !at(20, 584), "{ext}");
        }
        std::fs::write(dir.join("n.txt"), "ciao").unwrap();
        std::fs::write(dir.join("x.bin"), [0u8, 1, 2]).unwrap();
        assert_eq!(kind(&dir.join("n.txt")), Some(Kind::Text));
        assert_eq!(kind(&dir.join("x.bin")), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn paper_sizes_and_page_choices() {
        let (w, h) = media_size("iso_a4_210x297mm").unwrap();
        assert!((w - A4.0).abs() < 0.1 && (h - A4.1).abs() < 0.1);
        assert_eq!(media_size("na_letter_8.5x11in"), Some((612.0, 792.0)));
        assert_eq!(media_size("auto"), None);
        assert_eq!(chosen(&[(2, 3), (9, i32::MAX)], 10), [2, 3, 9, 10]);
        assert_eq!(chosen(&[], 2), [1, 2]);
    }
}
