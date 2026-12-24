//! Zip packages (`.odp`, `.pptx`): capped reads and a small writer, plus the
//! picture and XML helpers both formats share.

use std::io::{Cursor, Read, Write};

use lite_compat::errors::AppError;

/// Largest single XML part read from a package.
pub const MAX_XML_PART: usize = 32 * 1024 * 1024;
/// Largest picture read from a package.
pub const MAX_PICTURE: usize = 25 * 1024 * 1024;
/// Largest number of pictures taken from one imported file.
pub const MAX_PICTURES: usize = 300;

pub struct Package {
    archive: zip::ZipArchive<Cursor<Vec<u8>>>,
}

impl Package {
    pub fn open(bytes: &[u8]) -> Result<Self, AppError> {
        let archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec()))
            .map_err(|e| AppError::BadRequest(format!("not a valid package: {e}")))?;
        Ok(Package { archive })
    }

    /// Entry names in archive order.
    pub fn names(&mut self) -> Vec<String> {
        (0..self.archive.len()).filter_map(|i| self.archive.by_index_raw(i).ok().map(|f| f.name().to_string())).collect()
    }

    pub fn has(&self, name: &str) -> bool {
        self.archive.file_names().any(|n| n == name)
    }

    /// One entry's bytes, refusing anything bigger than `max` (declared or
    /// actual: the declared size can lie).
    pub fn bytes(&mut self, name: &str, max: usize) -> Result<Vec<u8>, AppError> {
        let mut file = self
            .archive
            .by_name(name)
            .map_err(|e| AppError::BadRequest(format!("missing {name}: {e}")))?;
        if file.size() as usize > max {
            return Err(AppError::BadRequest(format!("{name} is too large")));
        }
        let mut buf = Vec::new();
        file.by_ref()
            .take(max as u64 + 1)
            .read_to_end(&mut buf)
            .map_err(|e| AppError::BadRequest(format!("failed to read {name}: {e}")))?;
        if buf.len() > max {
            return Err(AppError::BadRequest(format!("{name} expands beyond the size limit")));
        }
        Ok(buf)
    }

    pub fn text(&mut self, name: &str) -> Result<String, AppError> {
        String::from_utf8(self.bytes(name, MAX_XML_PART)?)
            .map_err(|e| AppError::BadRequest(format!("{name} is not valid UTF-8: {e}")))
    }
}

/// Writes a package entry by entry.
pub struct PackageWriter {
    zip: zip::ZipWriter<Cursor<Vec<u8>>>,
}

fn werr(e: impl std::fmt::Display) -> AppError {
    AppError::Internal(format!("package write failed: {e}"))
}

impl PackageWriter {
    pub fn new() -> Self {
        PackageWriter { zip: zip::ZipWriter::new(Cursor::new(Vec::new())) }
    }

    /// An uncompressed entry (the ODF `mimetype`, already-compressed pictures).
    pub fn stored(&mut self, name: &str, data: &[u8]) -> Result<(), AppError> {
        let opts = zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
        self.zip.start_file(name, opts).map_err(werr)?;
        self.zip.write_all(data).map_err(werr)
    }

    pub fn deflated(&mut self, name: &str, data: &[u8]) -> Result<(), AppError> {
        let opts = zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        self.zip.start_file(name, opts).map_err(werr)?;
        self.zip.write_all(data).map_err(werr)
    }

    pub fn finish(mut self) -> Result<Vec<u8>, AppError> {
        Ok(self.zip.finish().map_err(werr)?.into_inner())
    }
}

impl Default for PackageWriter {
    fn default() -> Self {
        Self::new()
    }
}

/// A picture as the writers need it.
#[derive(Clone, Debug)]
pub struct Picture {
    pub bytes: Vec<u8>,
    pub mime: String,
    pub width: u32,
    pub height: u32,
}

/// The kind of a picture that is made of commands and has no dots of its own: SVG, or a
/// WMF, EMF or SVM.
pub const DRAWING: &str = "image/x-drawing";

/// The kind of a picture that is not in the file: its bytes are the address it is at, as an
/// Office file tells it. It is never fetched.
pub const LINKED: &str = "text/uri-list";

impl Picture {
    pub fn is_drawing(&self) -> bool {
        self.mime == DRAWING || self.mime == "image/svg+xml"
    }
}

/// The picture formats a slide takes, by content (never by name).
pub fn sniff_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else {
        None
    }
}

pub fn ext_for_mime(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" => "jpeg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        "image/svg+xml" => "svg",
        "image/x-wmf" => "wmf",
        "image/x-emf" => "emf",
        "image/x-svm" => "svm",
        _ => "bin",
    }
}

/// A picture's pixel size without decoding it.
pub fn picture_size(bytes: &[u8]) -> Option<(u32, u32)> {
    imagesize::blob_size(bytes).ok().map(|s| (s.width as u32, s.height as u32))
}

/// Check and describe an uploaded or imported picture.
pub fn picture_from_bytes(bytes: Vec<u8>) -> Result<Picture, AppError> {
    if bytes.len() > MAX_PICTURE {
        return Err(AppError::BadRequest("The picture is too large (max 25 MB)".into()));
    }
    let mime = sniff_mime(&bytes).ok_or_else(|| AppError::BadRequest("Not a picture (PNG, JPEG, GIF, WebP or BMP)".into()))?;
    let (width, height) = picture_size(&bytes).unwrap_or((0, 0));
    Ok(Picture { bytes, mime: mime.into(), width, height })
}

pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // Control characters are not allowed in XML 1.0.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

/// The box a picture of `pw × ph` takes inside `(x, y, w, h)` when it is
/// shown whole (letterboxed).
pub fn contain_box(x: f64, y: f64, w: f64, h: f64, pw: u32, ph: u32) -> (f64, f64, f64, f64) {
    if pw == 0 || ph == 0 || w <= 0.0 || h <= 0.0 {
        return (x, y, w, h);
    }
    let s = (w / pw as f64).min(h / ph as f64);
    let (cw, ch) = (pw as f64 * s, ph as f64 * s);
    (x + (w - cw) / 2.0, y + (h - ch) / 2.0, cw, ch)
}

/// For `cover`: the fraction of the picture cut from each side
/// (left, top, right, bottom) so that it fills `w × h`.
pub fn cover_crop(w: f64, h: f64, pw: u32, ph: u32) -> (f64, f64, f64, f64) {
    if pw == 0 || ph == 0 || w <= 0.0 || h <= 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let box_ratio = w / h;
    let pic_ratio = pw as f64 / ph as f64;
    if pic_ratio > box_ratio {
        let cut = (1.0 - box_ratio / pic_ratio) / 2.0;
        (cut, 0.0, cut, 0.0)
    } else {
        let cut = (1.0 - pic_ratio / box_ratio) / 2.0;
        (0.0, cut, 0.0, cut)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_geometry() {
        assert_eq!(contain_box(0.0, 0.0, 200.0, 100.0, 100, 100), (50.0, 0.0, 100.0, 100.0));
        let (l, t, r, b) = cover_crop(200.0, 100.0, 100, 100);
        assert_eq!((l, r), (0.0, 0.0));
        assert!((t - 0.25).abs() < 1e-9 && (b - 0.25).abs() < 1e-9);
    }

    #[test]
    fn sniffing() {
        assert_eq!(sniff_mime(b"\x89PNG\r\n\x1a\n...."), Some("image/png"));
        assert_eq!(sniff_mime(b"<svg>"), None);
        assert_eq!(xml_escape("a<b & \"c\"\u{1}"), "a&lt;b &amp; &quot;c&quot;");
    }
}
