//! Thumbnails and screen-sized pictures, decoded no bigger than needed.
//!
//! LiteAura's Photos kept its own cache; Lite has one thumbnail cache for
//! the desktop, `~/.cache/lite/thumbnails`, the one lite-files fills: the
//! same file names (an FNV-1a of the home-relative path, the file's size,
//! its mtime and the size asked), the same sizes (256, 384 and 1024 px on
//! the long edge) and the same content (JPEG 82, or PNG with transparency;
//! a JPEG already turned by its EXIF orientation, other formats as stored).
//! A photo Files showed opens in Photos without a decode, and the other way
//! round. A rotated or edited file has a new mtime, so a stale picture is
//! never found; a rotation kept in the library (formats other than JPEG) is
//! applied after the cache.
//!
//! JPEGs are decoded at a reduced DCT scale (an eighth, a quarter or half)
//! straight from the file, so a 12 MP photo never becomes 48 MB of pixels
//! on the netbook. Videos get a poster frame from ffmpeg; HEIC/HEIF/AVIF go
//! through libheif's command line tools or ffmpeg when one is installed.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::imageops::FilterType;
use image::DynamicImage;

use crate::media;

/// The sizes the shared cache keeps (long edge, px), Files' buckets.
pub const SIZES: [u32; 3] = [256, 384, 1024];

/// Pixels a source picture may have (decoding more would eat the netbook's RAM).
pub const MAX_PIXELS: u64 = 50_000_000;

/// The cached size for a box of `w` x `h`: 256, 384, else 1024.
pub fn bucket(w: u32, h: u32) -> u32 {
    match w.max(h) {
        0..=256 => 256,
        257..=384 => 384,
        _ => 1024,
    }
}

/// The desktop's thumbnail cache.
pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("lite").join("thumbnails")
}

/// Stable 64-bit FNV-1a, as lite-files names its cache files.
pub(crate) fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// A cache file name, the same as `lite_files_core::fs_util::thumb_cache_name`.
pub fn cache_name(rel: &str, len: u64, mtime: u64, size: u32) -> String {
    format!("{:016x}-{len}-{mtime}-{size}-j", fnv1a(rel.as_bytes()))
}

/// The path a file is known by in the cache: home-relative (as Files names
/// it), else absolute (a drive).
pub fn cache_rel(home: &Path, path: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rel) => rel.to_string_lossy().trim_matches('/').to_string(),
        Err(_) => path.to_string_lossy().into_owned(),
    }
}

/// What a picture is made from.
#[derive(Debug, Clone)]
pub struct Source {
    pub path: PathBuf,
    /// The cache's name for it ([`cache_rel`]).
    pub rel: String,
    pub ext: String,
    pub kind: media::Kind,
    pub len: u64,
    pub mtime: i64,
    /// EXIF orientation (1 to 8).
    pub orientation: i64,
    /// The library's own rotation (degrees, clockwise).
    pub rotation: i64,
    pub duration_ms: i64,
}

/// The picture for `s` at cache size `size` (a [`SIZES`] value): read from
/// the cache, else made and stored. The library's rotation (and the
/// orientation of a format Files keeps as stored) is applied. `None` when
/// no decoder reads the file. The flag says whether it was decoded now.
pub fn load(dir: &Path, s: &Source, size: u32) -> Option<(DynamicImage, bool)> {
    let name = cache_name(&s.rel, s.len, s.mtime.max(0) as u64, size);
    let cached = dir.join(&name);
    let (img, made) = match std::fs::read(&cached).ok().and_then(|b| image::load_from_memory(&b).ok()) {
        Some(img) => (img, false),
        None => {
            let img = make(s, size)?;
            let img = if img.width().max(img.height()) > size { img.thumbnail(size, size) } else { img };
            store(dir, &name, &img);
            (img, true)
        }
    };
    Some((finish(img, s), made))
}

/// The orientation Files does not apply (formats other than JPEG) and the
/// library's rotation.
fn finish(img: DynamicImage, s: &Source) -> DynamicImage {
    let img = if s.kind == media::Kind::Photo && !media::is_jpeg(&s.ext) && !media::is_heif(&s.ext) { orient(img, s.orientation) } else { img };
    rotate(img, s.rotation)
}

/// The cache's content for `s`: oriented like Files (JPEG only), at least
/// `size` on the long edge when the source is that big.
fn make(s: &Source, size: u32) -> Option<DynamicImage> {
    match s.kind {
        media::Kind::Video => {
            let jpeg = media::video_poster(&s.path, s.duration_ms, size)?;
            image::load_from_memory(&jpeg).ok()
        }
        media::Kind::Photo if media::is_heif(&s.ext) => {
            // libheif and ffmpeg already apply the orientation.
            let jpeg = media::decode_heif(&s.path)?;
            decode_jpeg_scaled(&jpeg, size, size)
        }
        media::Kind::Photo if media::is_decodable(&s.ext) => {
            if media::is_jpeg(&s.ext) {
                let img = decode_jpeg_file(&s.path, size, size)?;
                Some(orient(img, s.orientation))
            } else {
                decode_any(&s.path)
            }
        }
        media::Kind::Photo => None,
    }
}

/// A picture for a `w` x `h` box on screen (the viewer): the original
/// decoded at the smallest DCT scale that still covers the box, oriented
/// and rotated. Not cached: the viewer keeps a few in memory.
pub fn decode_for_box(s: &Source, w: u32, h: u32) -> Option<DynamicImage> {
    // The box in the file's own axes.
    let swap = crate::meta::swaps_axes(s.orientation) ^ (s.rotation.rem_euclid(180) == 90);
    let (bw, bh) = if swap { (h, w) } else { (w, h) };
    let img = match s.kind {
        media::Kind::Video => {
            let jpeg = media::video_poster(&s.path, s.duration_ms, bw.max(bh).min(2048))?;
            image::load_from_memory(&jpeg).ok()?
        }
        media::Kind::Photo if media::is_heif(&s.ext) => {
            let jpeg = media::decode_heif(&s.path)?;
            decode_jpeg_scaled(&jpeg, bw, bh)?
        }
        media::Kind::Photo if media::is_jpeg(&s.ext) => orient(decode_jpeg_file(&s.path, bw, bh)?, s.orientation),
        media::Kind::Photo if media::is_decodable(&s.ext) => orient(decode_any(&s.path)?, s.orientation),
        media::Kind::Photo => return None,
    };
    Some(rotate(img, s.rotation))
}

/// The size of an image file from its header.
pub fn dimensions(path: &Path) -> Option<(u32, u32)> {
    let (w, h) = image::io::Reader::open(path).ok()?.with_guessed_format().ok()?.into_dimensions().ok()?;
    (w > 0 && h > 0).then_some((w, h))
}

/// A JPEG file at the smallest DCT scale that covers `w` x `h` on one axis.
fn decode_jpeg_file(path: &Path, w: u32, h: u32) -> Option<DynamicImage> {
    let (sw, sh) = dimensions(path)?;
    if sw as u64 * sh as u64 > MAX_PIXELS {
        return None;
    }
    let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let mut dec = image::codecs::jpeg::JpegDecoder::new(file).ok()?;
    let _ = dec.scale(w.clamp(1, u16::MAX as u32) as u16, h.clamp(1, u16::MAX as u32) as u16);
    DynamicImage::from_decoder(dec).ok()
}

/// JPEG bytes at the smallest DCT scale that covers `w` x `h` on one axis.
pub fn decode_jpeg_scaled(bytes: &[u8], w: u32, h: u32) -> Option<DynamicImage> {
    let mut dec = image::codecs::jpeg::JpegDecoder::new(Cursor::new(bytes)).ok()?;
    let _ = dec.scale(w.clamp(1, u16::MAX as u32) as u16, h.clamp(1, u16::MAX as u32) as u16);
    DynamicImage::from_decoder(dec).ok()
}

/// Any other format, whole (refused past [`MAX_PIXELS`]).
fn decode_any(path: &Path) -> Option<DynamicImage> {
    let (w, h) = dimensions(path)?;
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return None;
    }
    image::open(path).ok()
}

/// Apply an EXIF orientation (1..=8).
pub fn orient(img: DynamicImage, o: i64) -> DynamicImage {
    match o {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

pub fn rotate(img: DynamicImage, degrees: i64) -> DynamicImage {
    match degrees.rem_euclid(360) {
        90 => img.rotate90(),
        180 => img.rotate180(),
        270 => img.rotate270(),
        _ => img,
    }
}

/// Writes a cache file as Files does: JPEG 82, PNG when it has alpha.
fn store(dir: &Path, name: &str, img: &DynamicImage) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let mut bytes = Vec::new();
    let ok = if img.color().has_alpha() {
        img.write_to(&mut Cursor::new(&mut bytes), image::ImageOutputFormat::Png).is_ok()
    } else {
        let rgb = img.to_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 82).encode(rgb.as_raw(), rgb.width(), rgb.height(), image::ColorType::Rgb8).is_ok()
    };
    if ok {
        let tmp = dir.join(format!("{name}.{}.tmp", std::process::id()));
        if std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, dir.join(name)).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

/// A picture scaled to fit `w` x `h` (never up).
pub fn fit(img: DynamicImage, w: u32, h: u32) -> DynamicImage {
    if img.width() <= w && img.height() <= h {
        return img;
    }
    img.resize(w.max(1), h.max(1), FilterType::Triangle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::fixtures;

    fn src(path: &Path, ext: &str, rotation: i64) -> Source {
        Source {
            path: path.to_path_buf(),
            rel: "Pictures/a.jpg".into(),
            ext: ext.into(),
            kind: media::Kind::Photo,
            len: 10,
            mtime: 1,
            orientation: 1,
            rotation,
            duration_ms: 0,
        }
    }

    #[test]
    fn buckets_and_names_match_files() {
        assert_eq!(bucket(178, 120), 256);
        assert_eq!(bucket(300, 178), 384);
        assert_eq!(bucket(900, 600), 1024);
        assert_eq!(cache_name("Pictures/a.jpg", 10, 1, 256), format!("{:016x}-10-1-256-j", fnv1a(b"Pictures/a.jpg")));
        assert_eq!(cache_rel(Path::new("/home/u"), Path::new("/home/u/Pictures/x.jpg")), "Pictures/x.jpg");
        assert_eq!(cache_rel(Path::new("/home/u"), Path::new("/media/u/SD/DCIM/x.jpg")), "/media/u/SD/DCIM/x.jpg");
    }

    #[test]
    fn thumbnails_are_cached_and_rotated_after_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("a.png");
        image::RgbImage::from_pixel(600, 300, image::Rgb([200, 10, 10])).save(&photo).unwrap();
        let cache = dir.path().join("cache");
        let s = src(&photo, "png", 90);
        let (img, made) = load(&cache, &s, 256).unwrap();
        assert!(made);
        // 600x300 turned a quarter, long edge 256.
        assert_eq!((img.width(), img.height()), (128, 256));
        // The cache holds it as stored (Files' content), read back without a decode.
        let (again, made) = load(&cache, &s, 256).unwrap();
        assert!(!made);
        assert_eq!((again.width(), again.height()), (128, 256));
        let cached = image::load_from_memory(&std::fs::read(cache.join(cache_name(&s.rel, 10, 1, 256))).unwrap()).unwrap();
        assert_eq!((cached.width(), cached.height()), (256, 128));
        // Unreadable: none, no error.
        let bad = dir.path().join("x.raw");
        std::fs::write(&bad, b"nope").unwrap();
        assert!(load(&cache, &Source { rel: "x".into(), ..src(&bad, "raw", 0) }, 256).is_none());
    }

    #[test]
    fn a_big_jpeg_is_decoded_at_a_reduced_scale() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("big.jpg");
        fixtures::jpeg(&photo, 2400, 1600, None);
        let s = src(&photo, "jpg", 0);
        let img = decode_for_box(&s, 600, 400).unwrap();
        // A quarter covers the box (an eighth, 300 x 200, would not).
        assert_eq!((img.width(), img.height()), (600, 400));
        let turned = decode_for_box(&Source { rotation: 90, ..s }, 400, 600).unwrap();
        assert_eq!((turned.width(), turned.height()), (400, 600));
    }

    #[test]
    fn videos_get_a_poster_when_ffmpeg_exists() {
        if !media::has_ffmpeg() || !media::has_ffprobe() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mp4");
        let ok = std::process::Command::new(media::ffmpeg_bin())
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=10", "-t", "2",
                   "-metadata", "creation_time=2024-05-01T10:00:00Z", "-metadata", "location=+41.8902+012.4923/"])
            .arg(&clip)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            return;
        }
        let info = media::video_info(&clip).unwrap();
        assert_eq!((info.width, info.height, info.duration_ms), (320, 240, 2000));
        assert_eq!(info.created.as_deref(), Some("2024-05-01 10:00:00"));
        assert_eq!(info.location, Some((41.8902, 12.4923)));
        let s = Source { kind: media::Kind::Video, ext: "mp4".into(), duration_ms: 2000, ..src(&clip, "mp4", 0) };
        let (img, _) = load(&dir.path().join("c"), &s, 256).unwrap();
        assert_eq!((img.width(), img.height()), (256, 192));
    }
}
