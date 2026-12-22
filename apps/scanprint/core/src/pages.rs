//! The pages a user has scanned and not saved yet, and saving them.
//!
//! They live in `~/.cache/lite/scan/<user>/`: each page as the scanner made it
//! (JPEG from eSCL, PNG from SANE) plus a small JPEG thumbnail, the order in
//! `pages.json`, and the last preview. Kept on disk, a window opened again
//! finds them. A JPEG page goes into the PDF as it is: no quality is lost and
//! a slow machine has nothing to compress.
//!
//! Saving makes one PDF (JPEG pages; black-and-white pages stay sharp as
//! 1-bit images) or one JPEG or PNG per page in the user's Documents/Scans.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use image::{DynamicImage, GenericImageView};
use serde::{Deserialize, Serialize};

use crate::sane::ModeKind;

const THUMB_PX: u32 = 360;
const JPEG_QUALITY: u8 = 85;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Page {
    /// `p-<n>`; files are `<name>.<ext>` and `<name>-thumb.jpg`.
    pub name: String,
    /// `png` or `jpg`.
    pub ext: String,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub mode: ModeKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Preview {
    pub ext: String,
    pub width: u32,
    pub height: u32,
    /// Changes with every preview, so the window's image is never stale.
    pub stamp: u64,
    pub device: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Saved {
    pages: Vec<Page>,
    next: u32,
    preview: Option<Preview>,
}

/// One user's unsaved scan.
pub struct Pages {
    dir: PathBuf,
    saved: Saved,
}

fn sanitize(user: &str) -> String {
    let s: String = user.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    if s.is_empty() { "user".into() } else { s }
}

/// `png` or `jpg`, by the file's first bytes.
fn ext_of(p: &Path) -> &'static str {
    let mut b = [0u8; 2];
    let ok = std::fs::File::open(p).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b)).is_ok();
    if ok && b == [0xff, 0xd8] { "jpg" } else { "png" }
}

/// `~/.cache/lite/scan/<user>`: `window` for the pages shown there; what an
/// assistant scans has a folder of its own, so it never touches those.
pub fn cache_dir(home: &Path, user: &str) -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".cache"));
    base.join("lite/scan").join(sanitize(user))
}

impl Pages {
    pub fn open(dir: PathBuf) -> std::io::Result<Pages> {
        std::fs::create_dir_all(&dir)?;
        let saved = std::fs::read(dir.join("pages.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Saved>(&b).ok())
            .unwrap_or_default();
        let mut p = Pages { dir, saved };
        // A page whose file went missing is dropped.
        let before = p.saved.pages.len();
        let dir = p.dir.clone();
        p.saved.pages.retain(|pg| dir.join(format!("{}.{}", pg.name, pg.ext)).exists());
        if p.saved.pages.len() != before {
            p.store()?;
        }
        Ok(p)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn list(&self) -> &[Page] {
        &self.saved.pages
    }

    pub fn preview(&self) -> Option<&Preview> {
        self.saved.preview.as_ref()
    }

    fn store(&self) -> std::io::Result<()> {
        let tmp = self.dir.join("pages.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(&self.saved).unwrap_or_default())?;
        std::fs::rename(tmp, self.dir.join("pages.json"))
    }

    /// A fresh, empty folder to scan into.
    pub fn work_dir(&self) -> std::io::Result<PathBuf> {
        let d = self.dir.join("incoming");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d)?;
        Ok(d)
    }

    /// Take a scanned picture as the preview.
    pub fn set_preview(&mut self, png: &Path, device: &str, stamp: u64) -> Result<(), String> {
        let ext = ext_of(png);
        let (width, height) = image::io::Reader::open(png).ok().and_then(|r| r.with_guessed_format().ok()).and_then(|r| r.into_dimensions().ok()).ok_or("unreadable scan")?;
        std::fs::rename(png, self.dir.join(format!("preview.{ext}"))).map_err(|e| e.to_string())?;
        self.saved.preview = Some(Preview { ext: ext.into(), width, height, stamp, device: device.into() });
        self.store().map_err(|e| e.to_string())
    }

    /// Add scanned pictures as pages, after the existing ones.
    pub fn add(&mut self, pngs: &[PathBuf], dpi: u32, mode: ModeKind) -> Result<Vec<Page>, String> {
        let mut added = Vec::new();
        for png in pngs {
            let ext = ext_of(png);
            let bytes = std::fs::read(png).map_err(|e| e.to_string())?;
            let img = image::load_from_memory(&bytes).map_err(|e| format!("unreadable scan: {e}"))?;
            drop(bytes);
            self.saved.next += 1;
            let name = format!("p-{}", self.saved.next);
            std::fs::rename(png, self.dir.join(format!("{name}.{ext}"))).map_err(|e| e.to_string())?;
            let thumb = img.thumbnail(THUMB_PX, THUMB_PX).to_rgb8();
            let mut f = std::fs::File::create(self.dir.join(format!("{name}-thumb.jpg"))).map_err(|e| e.to_string())?;
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut f, 80)
                .encode_image(&DynamicImage::ImageRgb8(thumb))
                .map_err(|e| e.to_string())?;
            let page = Page { name, ext: ext.into(), width: img.width(), height: img.height(), dpi, mode };
            self.saved.pages.push(page.clone());
            added.push(page);
        }
        self.store().map_err(|e| e.to_string())?;
        Ok(added)
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let Some(i) = self.saved.pages.iter().position(|p| p.name == name) else { return false };
        let p = self.saved.pages.remove(i);
        self.drop_files(&p);
        self.store().is_ok()
    }

    /// Move a page to position `to` (clamped).
    pub fn move_to(&mut self, name: &str, to: usize) -> bool {
        let Some(i) = self.saved.pages.iter().position(|p| p.name == name) else { return false };
        let page = self.saved.pages.remove(i);
        let to = to.min(self.saved.pages.len());
        self.saved.pages.insert(to, page);
        self.store().is_ok()
    }

    /// Forget every page (the preview stays).
    pub fn clear(&mut self) {
        for p in std::mem::take(&mut self.saved.pages) {
            self.drop_files(&p);
        }
        let _ = self.store();
    }

    fn drop_files(&self, p: &Page) {
        let _ = std::fs::remove_file(self.file(p));
        let _ = std::fs::remove_file(self.thumb(p));
    }

    pub fn file(&self, p: &Page) -> PathBuf {
        self.dir.join(format!("{}.{}", p.name, p.ext))
    }

    pub fn thumb(&self, p: &Page) -> PathBuf {
        self.dir.join(format!("{}-thumb.jpg", p.name))
    }

    pub fn preview_file(&self) -> Option<PathBuf> {
        self.saved.preview.as_ref().map(|p| self.dir.join(format!("preview.{}", p.ext)))
    }

    /// Write the pages to `folder` as `format`; returns the files made.
    pub fn save(&self, folder: &Path, base: &str, format: Format) -> Result<Vec<PathBuf>, String> {
        let pages: Vec<(PathBuf, Page)> =
            self.saved.pages.iter().map(|p| (self.file(p), p.clone())).collect();
        write(&pages, folder, base, format)
    }
}

/// Write scanned pages to `folder` as one PDF or one image per page; returns
/// the files made (never overwriting: `base (2).pdf`, …).
pub fn write(pages: &[(PathBuf, Page)], folder: &Path, base: &str, format: Format) -> Result<Vec<PathBuf>, String> {
    if pages.is_empty() {
        return Err("there are no pages to save".into());
    }
    std::fs::create_dir_all(folder).map_err(|e| format!("could not make {}: {e}", folder.display()))?;
    match format {
        Format::Pdf => {
            let path = free_path(folder, base, "pdf");
            let refs: Vec<(PathBuf, &Page)> = pages.iter().map(|(p, pg)| (p.clone(), pg)).collect();
            let bytes = pdf(&refs)?;
            write_new(&path, &bytes)?;
            Ok(vec![path])
        }
        Format::Jpeg | Format::Png => {
            let ext = if format == Format::Jpeg { "jpg" } else { "png" };
            let many = pages.len() > 1;
            let mut out = Vec::new();
            for (i, (src, page)) in pages.iter().enumerate() {
                let name = if many { format!("{base} {}", i + 1) } else { base.to_string() };
                let path = free_path(folder, &name, ext);
                // Black and white is thresholded here when the scanner gave grey.
                let as_is = page.ext == ext && page.mode != ModeKind::Lineart;
                if as_is || (format == Format::Png && page.ext == "png") {
                    std::fs::copy(src, &path).map_err(|e| e.to_string())?;
                } else if format == Format::Png {
                    let img = image::open(src).map_err(|e| e.to_string())?;
                    let img = if page.mode == ModeKind::Lineart { DynamicImage::ImageLuma8(threshold(&img)) } else { img };
                    img.save_with_format(&path, image::ImageFormat::Png).map_err(|e| e.to_string())?;
                } else {
                    let img = image::open(src).map_err(|e| e.to_string())?;
                    write_new(&path, &jpeg(&img, page.mode)?)?;
                }
                out.push(path);
            }
            Ok(out)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Pdf,
    Jpeg,
    Png,
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("could not write {}: {e}", path.display()))?;
    f.write_all(bytes).map_err(|e| e.to_string())
}

/// `folder/base.ext`, or `base (2).ext`, … when taken.
pub fn free_path(folder: &Path, base: &str, ext: &str) -> PathBuf {
    let first = folder.join(format!("{base}.{ext}"));
    if !first.exists() {
        return first;
    }
    (2..10_000).map(|n| folder.join(format!("{base} ({n}).{ext}"))).find(|p| !p.exists()).unwrap_or(first)
}

/// A name the user typed, safe as a file name (no extension).
pub fn clean_base(name: &str) -> Option<String> {
    let s: String = name.trim().chars().filter(|c| !c.is_control() && !matches!(c, '/' | '\\')).collect();
    let s = s.trim().trim_start_matches('.').trim();
    let s = s
        .strip_suffix(".pdf")
        .or_else(|| s.strip_suffix(".jpg"))
        .or_else(|| s.strip_suffix(".png"))
        .unwrap_or(s);
    let s: String = s.chars().take(120).collect();
    (!s.trim().is_empty()).then(|| s.trim().to_string())
}

/// `$XDG_DOCUMENTS_DIR` from `~/.config/user-dirs.dirs`, else `~/Documents`.
pub fn documents_dir(home: &Path) -> PathBuf {
    if let Ok(s) = std::fs::read_to_string(home.join(".config/user-dirs.dirs")) {
        for line in s.lines() {
            if let Some(v) = line.trim().strip_prefix("XDG_DOCUMENTS_DIR=") {
                let v = v.trim().trim_matches('"').replace("$HOME", &home.display().to_string());
                let p = PathBuf::from(v);
                if p.is_absolute() && p != home && p.starts_with(home) {
                    return p;
                }
            }
        }
    }
    home.join("Documents")
}

/// Where scans are saved: `Scans` in the Documents folder.
pub fn scans_dir(home: &Path) -> PathBuf {
    documents_dir(home).join("Scans")
}

fn jpeg(img: &DynamicImage, mode: ModeKind) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
    let r = if mode == ModeKind::Color {
        let mut enc = enc;
        enc.encode_image(&DynamicImage::ImageRgb8(img.to_rgb8()))
    } else {
        let mut enc = enc;
        enc.encode_image(&DynamicImage::ImageLuma8(img.to_luma8()))
    };
    r.map_err(|e| e.to_string())?;
    Ok(out)
}

/// Black and white from grey.
fn threshold(img: &DynamicImage) -> image::GrayImage {
    let mut g = img.to_luma8();
    g.pixels_mut().for_each(|p| p.0[0] = if p.0[0] >= 128 { 255 } else { 0 });
    g
}

/// The PDF entries of a JPEG taken as it is; `None` for one that has to be
/// made again (CMYK).
pub(crate) fn jpeg_dict(img: &DynamicImage) -> Option<&'static str> {
    match img.color() {
        image::ColorType::Rgb8 => Some("/ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode"),
        image::ColorType::L8 => Some("/ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode"),
        _ => None,
    }
}

pub fn deflate(data: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    let _ = z.write_all(data);
    z.finish().unwrap_or_default()
}

/// One image XObject: its dictionary entries and data.
fn pdf_image(img: &DynamicImage, mode: ModeKind) -> Result<(String, Vec<u8>), String> {
    let (w, h) = img.dimensions();
    match mode {
        ModeKind::Lineart => {
            // 1 bit per pixel, 1 = white, rows padded to a byte, then deflated.
            let g = img.to_luma8();
            let row = w.div_ceil(8) as usize;
            let mut bits = vec![0u8; row * h as usize];
            for (x, y, p) in g.enumerate_pixels() {
                if p.0[0] >= 128 {
                    bits[y as usize * row + (x / 8) as usize] |= 0x80 >> (x % 8);
                }
            }
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            z.write_all(&bits).map_err(|e| e.to_string())?;
            let data = z.finish().map_err(|e| e.to_string())?;
            Ok((format!("/Width {w} /Height {h} /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /FlateDecode"), data))
        }
        ModeKind::Gray => Ok((
            format!("/Width {w} /Height {h} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode"),
            jpeg(img, mode)?,
        )),
        ModeKind::Color => Ok((
            format!("/Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode"),
            jpeg(img, mode)?,
        )),
    }
}

/// A PDF with one page per scan, each the size of the paper it came from.
pub fn pdf(pages: &[(PathBuf, &Page)]) -> Result<Vec<u8>, String> {
    let n = pages.len();
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 3 + i * 3)).collect();
    // Objects: 1 catalog, 2 pages, then per page: page, content, image.
    let mut objects = vec![b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(), format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")).into_bytes()];
    for (i, (path, page)) in pages.iter().enumerate() {
        let bytes = std::fs::read(path).map_err(|e| format!("unreadable page: {e}"))?;
        let dpi = if page.dpi > 0 { page.dpi as f64 } else { 300.0 };
        let (mut w, mut h) = (page.width, page.height);
        // A JPEG in the right colours goes in untouched, without even being
        // decoded: its header says what it is.
        let color = image::io::Reader::new(std::io::Cursor::new(&bytes)).with_guessed_format().ok().filter(|_| page.ext == "jpg" && page.mode != ModeKind::Lineart).and_then(|r| {
            let d = image::codecs::jpeg::JpegDecoder::new(r.into_inner()).ok()?;
            use image::ImageDecoder;
            ((w, h) == d.dimensions()).then(|| d.color_type())
        });
        let (dict, data) = match color {
            Some(image::ColorType::Rgb8) => (format!("/Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode"), bytes),
            Some(image::ColorType::L8) => (format!("/Width {w} /Height {h} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode"), bytes),
            _ => {
                let img = image::load_from_memory(&bytes).map_err(|e| format!("unreadable page: {e}"))?;
                (w, h) = img.dimensions();
                pdf_image(&img, page.mode)?
            }
        };
        let (pw, ph) = (w as f64 * 72.0 / dpi, h as f64 * 72.0 / dpi);
        let me = 3 + i * 3;
        objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.2} {ph:.2}] /Contents {} 0 R /Resources << /XObject << /Im0 {} 0 R >> >> >>", me + 1, me + 2).into_bytes());
        let content = format!("q {pw:.2} 0 0 {ph:.2} 0 0 cm /Im0 Do Q");
        objects.push(format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()).into_bytes());
        let mut body = format!("<< /Type /XObject /Subtype /Image {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        body.extend_from_slice(&data);
        body.extend_from_slice(b"\nendstream");
        objects.push(body);
    }
    Ok(assemble(&objects))
}

/// A PDF file from its objects, the catalog first.
pub(crate) fn assemble(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out: Vec<u8> = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::with_capacity(objects.len());
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes());
    for o in &offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offsets.len() + 1).as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("scanprint-pages-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn png(dir: &Path, name: &str, w: u32, h: u32) -> PathBuf {
        let mut img = RgbImage::from_pixel(w, h, Rgb([255, 255, 255]));
        for x in 0..w {
            img.put_pixel(x, h / 2, Rgb([200, 30, 30]));
        }
        let p = dir.join(name);
        img.save(&p).unwrap();
        p
    }

    #[test]
    fn pages_are_kept_ordered_and_saved() {
        let home = tmp("home");
        let mut pages = Pages::open(home.join("cache")).unwrap();
        let work = pages.work_dir().unwrap();
        let a = png(&work, "page-1.png", 300, 400);
        let b = png(&work, "page-2.png", 300, 400);
        let added = pages.add(&[a, b], 100, ModeKind::Color).unwrap();
        assert_eq!(added.len(), 2);
        let work = pages.work_dir().unwrap();
        let c = png(&work, "page.png", 300, 400);
        pages.add(&[c], 100, ModeKind::Lineart).unwrap();
        assert!(pages.move_to("p-3", 0));
        assert_eq!(pages.list().iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["p-3", "p-1", "p-2"]);
        assert!(pages.remove("p-1"));
        assert!(pages.thumb(&pages.list()[1]).exists());

        // Reopened (the plugin restarted), the pages are still there.
        let pages = Pages::open(home.join("cache")).unwrap();
        assert_eq!(pages.list().len(), 2);

        let folder = scans_dir(&home);
        let made = pages.save(&folder, "Scan", Format::Pdf).unwrap();
        assert_eq!(made, [home.join("Documents/Scans/Scan.pdf")]);
        let bytes = std::fs::read(&made[0]).unwrap();
        assert!(bytes.starts_with(b"%PDF-1.4"));
        let text = String::from_utf8_lossy(&bytes);
        assert_eq!(text.matches("/Type /Page ").count(), 2);
        assert!(text.contains("/MediaBox [0 0 216.00 288.00]"), "3 x 4 inches at 100 dpi");
        assert!(text.contains("/BitsPerComponent 1"));
        assert!(text.contains("/DCTDecode"));

        let again = pages.save(&folder, "Scan", Format::Pdf).unwrap();
        assert_eq!(again, [home.join("Documents/Scans/Scan (2).pdf")]);
        let jpgs = pages.save(&folder, "Scan", Format::Jpeg).unwrap();
        assert_eq!(jpgs.len(), 2);
        assert!(jpgs[1].ends_with("Scan 2.jpg"));
        assert!(image::open(&jpgs[0]).is_ok());
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn a_jpeg_page_goes_into_the_pdf_untouched() {
        let home = tmp("jpeg");
        let mut pages = Pages::open(home.join("cache")).unwrap();
        // The scanner's JPEG, whatever the file is called.
        let work = pages.work_dir().unwrap();
        let f = work.join("page-1.jpg");
        RgbImage::from_fn(300, 400, |x, y| Rgb([x as u8, y as u8, 90])).save(&f).unwrap();
        let bytes = std::fs::read(&f).unwrap();
        let made = pages.add(&[f], 100, ModeKind::Color).unwrap();
        assert_eq!(made[0].ext, "jpg");
        let pdf = std::fs::read(&pages.save(&home, "a", Format::Pdf).unwrap()[0]).unwrap();
        assert!(pdf.windows(bytes.len()).any(|w| w == bytes));
        assert_eq!(std::fs::read(&pages.save(&home, "a", Format::Jpeg).unwrap()[0]).unwrap(), bytes);
        // Black and white asked for, grey given: made two-coloured on saving.
        let work = pages.work_dir().unwrap();
        let f = work.join("page.jpg");
        image::GrayImage::from_fn(300, 400, |x, _| image::Luma([x as u8])).save(&f).unwrap();
        pages.clear();
        pages.add(&[f], 100, ModeKind::Lineart).unwrap();
        let png = image::open(&pages.save(&home, "b", Format::Png).unwrap()[0]).unwrap().to_luma8();
        assert!(png.pixels().all(|p| p.0[0] == 0 || p.0[0] == 255));
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn names_and_folders() {
        assert_eq!(clean_base("  ../Tax return.pdf "), Some("Tax return".into()));
        assert_eq!(clean_base("a/b\\c"), Some("abc".into()));
        assert_eq!(clean_base(" . "), None);
        let home = tmp("xdg");
        std::fs::create_dir_all(home.join(".config")).unwrap();
        std::fs::write(home.join(".config/user-dirs.dirs"), "XDG_DOCUMENTS_DIR=\"$HOME/Documenti\"\n").unwrap();
        assert_eq!(scans_dir(&home), home.join("Documenti/Scans"));
        let _ = std::fs::remove_dir_all(home);
    }
}
