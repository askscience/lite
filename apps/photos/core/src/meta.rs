//! A photo's metadata: EXIF (date taken, camera, lens, exposure, GPS,
//! orientation) read with `kamadak-exif` from JPEG, TIFF, HEIF, PNG and
//! WebP; pixel dimensions from the image header; a date guessed from the
//! file name (`IMG_20240715_101530.jpg`, `PXL_20240715...`, `2024-07-15 ...`)
//! when the file carries none; and the in-place rewrite of a JPEG's EXIF
//! orientation, which is how a rotation stays lossless.

use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use exif::{In, Tag, Value};

/// What the scan stores for one photo.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PhotoMeta {
    /// Wall-clock time the photo was taken, `YYYY-MM-DD HH:MM:SS`.
    pub taken: Option<String>,
    /// Its UTC offset in minutes, when the camera wrote one.
    pub offset_min: Option<i32>,
    pub make: String,
    pub model: String,
    pub lens: String,
    pub focal_mm: Option<f64>,
    pub f_number: Option<f64>,
    /// Exposure time, as the camera's fraction (`1/250`).
    pub exposure: String,
    pub iso: Option<i64>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub alt: Option<f64>,
    /// EXIF orientation 1..=8 (1 when absent).
    pub orientation: i64,
    pub width: i64,
    pub height: i64,
}

fn ascii(f: &exif::Field) -> Option<String> {
    match &f.value {
        Value::Ascii(v) => v
            .first()
            .map(|b| String::from_utf8_lossy(b).trim().trim_matches('\0').trim().to_string())
            .filter(|s| !s.is_empty()),
        _ => None,
    }
}

fn rational(f: &exif::Field, i: usize) -> Option<f64> {
    match &f.value {
        Value::Rational(v) => v.get(i).filter(|r| r.denom != 0).map(|r| r.to_f64()),
        Value::SRational(v) => v.get(i).filter(|r| r.denom != 0).map(|r| r.to_f64()),
        _ => None,
    }
}

/// Degrees from the three EXIF rationals (degrees, minutes, seconds).
fn dms(f: &exif::Field) -> Option<f64> {
    let d = rational(f, 0)?;
    let m = rational(f, 1).unwrap_or(0.0);
    let s = rational(f, 2).unwrap_or(0.0);
    Some(d + m / 60.0 + s / 3600.0)
}

fn valid_date(y: u16, mo: u8, d: u8, h: u8, mi: u8, s: u8) -> bool {
    (1900..=2200).contains(&y) && (1..=12).contains(&mo) && (1..=31).contains(&d) && h < 24 && mi < 60 && s < 61
}

/// Read the EXIF block of a photo. Missing or broken EXIF is not an error:
/// the fields stay empty.
pub fn read_exif(path: &Path) -> PhotoMeta {
    let mut m = PhotoMeta { orientation: 1, ..Default::default() };
    let Ok(file) = std::fs::File::open(path) else { return m };
    let mut reader = BufReader::new(file);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut reader) else { return m };
    let get = |tag: Tag| exif.get_field(tag, In::PRIMARY);

    for tag in [Tag::DateTimeOriginal, Tag::DateTimeDigitized, Tag::DateTime] {
        let Some(f) = get(tag) else { continue };
        let Value::Ascii(v) = &f.value else { continue };
        let Some(bytes) = v.first() else { continue };
        let Ok(dt) = exif::DateTime::from_ascii(bytes) else { continue };
        if !valid_date(dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second) {
            continue;
        }
        m.taken = Some(format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second
        ));
        let offset_tag = match tag {
            Tag::DateTimeOriginal => Tag::OffsetTimeOriginal,
            Tag::DateTimeDigitized => Tag::OffsetTimeDigitized,
            _ => Tag::OffsetTime,
        };
        if let Some(Value::Ascii(o)) = get(offset_tag).map(|f| &f.value) {
            let mut dt = dt;
            if let Some(ob) = o.first() {
                if dt.parse_offset(ob).is_ok() {
                    m.offset_min = dt.offset.map(i32::from);
                }
            }
        }
        break;
    }
    m.make = get(Tag::Make).and_then(ascii).unwrap_or_default();
    m.model = get(Tag::Model).and_then(ascii).unwrap_or_default();
    m.lens = get(Tag::LensModel).and_then(ascii).unwrap_or_default();
    m.focal_mm = get(Tag::FocalLength).and_then(|f| rational(f, 0)).filter(|v| *v > 0.0);
    m.f_number = get(Tag::FNumber).and_then(|f| rational(f, 0)).filter(|v| *v > 0.0);
    if let Some(f) = get(Tag::ExposureTime) {
        if let Value::Rational(v) = &f.value {
            if let Some(r) = v.first().filter(|r| r.denom != 0 && r.num != 0) {
                m.exposure = if r.num >= r.denom {
                    format!("{}", (r.to_f64() * 10.0).round() / 10.0)
                } else {
                    format!("1/{}", (r.denom as f64 / r.num as f64).round() as u64)
                };
            }
        }
    }
    m.iso = get(Tag::PhotographicSensitivity).and_then(|f| f.value.get_uint(0)).map(i64::from).filter(|v| *v > 0);
    if let Some(o) = get(Tag::Orientation).and_then(|f| f.value.get_uint(0)) {
        if (1..=8).contains(&o) {
            m.orientation = i64::from(o);
        }
    }
    let lat = get(Tag::GPSLatitude).and_then(dms);
    let lon = get(Tag::GPSLongitude).and_then(dms);
    if let (Some(mut lat), Some(mut lon)) = (lat, lon) {
        let r = |t: Tag| get(t).and_then(ascii).unwrap_or_default().to_ascii_uppercase();
        if r(Tag::GPSLatitudeRef).starts_with('S') {
            lat = -lat;
        }
        if r(Tag::GPSLongitudeRef).starts_with('W') {
            lon = -lon;
        }
        // (0, 0) is what a phone without a fix writes.
        if lat.is_finite() && lon.is_finite() && lat.abs() <= 90.0 && lon.abs() <= 180.0 && !(lat == 0.0 && lon == 0.0) {
            m.lat = Some(lat);
            m.lon = Some(lon);
            m.alt = get(Tag::GPSAltitude).and_then(|f| rational(f, 0)).map(|a| {
                let below = get(Tag::GPSAltitudeRef).and_then(|f| f.value.get_uint(0)) == Some(1);
                if below { -a } else { a }
            });
        }
    }
    for (tag, slot) in [(Tag::PixelXDimension, 0), (Tag::PixelYDimension, 1)] {
        if let Some(v) = get(tag).and_then(|f| f.value.get_uint(0)) {
            if slot == 0 {
                m.width = i64::from(v);
            } else {
                m.height = i64::from(v);
            }
        }
    }
    m
}

/// EXIF plus the header's pixel size (stored as the file's own, before
/// orientation).
pub fn read_photo(path: &Path) -> PhotoMeta {
    let mut m = read_exif(path);
    if let Ok((w, h)) = image::image_dimensions(path) {
        m.width = i64::from(w);
        m.height = i64::from(h);
    }
    m
}

/// A date in the file name: `20240715_101530`, `2024-07-15 10.15.30`,
/// `2024-07-15`, `IMG-20240715-WA0001`. Returns `YYYY-MM-DD HH:MM:SS`.
pub fn date_from_name(name: &str) -> Option<String> {
    let bytes = name.as_bytes();
    // Runs of digits possibly separated by single '-', '_', '.', ' ' or ':'.
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() || (i > 0 && bytes[i - 1].is_ascii_digit()) {
            i += 1;
            continue;
        }
        // Collect up to 14 digits allowing single separators.
        let mut j = i;
        let mut got = String::new();
        while j < bytes.len() && got.len() < 14 {
            let b = bytes[j];
            if b.is_ascii_digit() {
                got.push(b as char);
                j += 1;
            } else if matches!(b, b'-' | b'_' | b'.' | b' ' | b':' | b'T')
                && j + 1 < bytes.len()
                && bytes[j + 1].is_ascii_digit()
                && j > i
            {
                j += 1;
            } else {
                break;
            }
        }
        if got.len() >= 8 {
            let n = |a: usize, b: usize| got.get(a..b).and_then(|s| s.parse::<u32>().ok());
            let (y, mo, d) = (n(0, 4)?, n(4, 6)?, n(6, 8)?);
            let (h, mi, s) = if got.len() >= 14 { (n(8, 10)?, n(10, 12)?, n(12, 14)?) } else { (0, 0, 0) };
            let (h, mi, s) = if h < 24 && mi < 60 && s < 60 { (h, mi, s) } else { (0, 0, 0) };
            if (1990..=2100).contains(&y) && (1..=12).contains(&mo) && (1..=31).contains(&d) {
                return Some(format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}"));
            }
        }
        i = j.max(i + 1);
    }
    None
}

/// Seconds since 1970 of a wall-clock `YYYY-MM-DD HH:MM:SS`, read as if it
/// were UTC: the timeline sorts and groups by what the clock said, never
/// shifting a photo to another day because of a time zone.
pub fn wall_ts(s: &str) -> Option<i64> {
    chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
        .ok()
        .map(|d| d.and_utc().timestamp())
}

/// The wall-clock string of a local file time.
pub fn local_wall(secs: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_opt(secs, 0)
        .single()
        .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| "1970-01-01 00:00:00".into())
}

/// A UTC `YYYY-MM-DD HH:MM:SS` (a video's creation_time) in local wall time.
pub fn utc_to_local_wall(s: &str) -> Option<String> {
    wall_ts(s).map(local_wall)
}

/* ── Orientation ─────────────────────────────────────────────── */

/// Compose an EXIF orientation with a further clockwise rotation in
/// quarter turns. Orientations 1, 6, 3, 8 are 0°, 90°, 180°, 270°; the
/// mirrored 2, 5, 4, 7 rotate the same way.
pub fn rotate_orientation(o: i64, quarter_turns_cw: i64) -> i64 {
    const PLAIN: [i64; 4] = [1, 6, 3, 8];
    const MIRRORED: [i64; 4] = [2, 7, 4, 5];
    let q = quarter_turns_cw.rem_euclid(4) as usize;
    if let Some(i) = PLAIN.iter().position(|v| *v == o) {
        PLAIN[(i + q) % 4]
    } else if let Some(i) = MIRRORED.iter().position(|v| *v == o) {
        MIRRORED[(i + q) % 4]
    } else {
        PLAIN[q]
    }
}

/// Whether an orientation swaps width and height.
pub fn swaps_axes(o: i64) -> bool {
    matches!(o, 5..=8)
}

fn u16_at(b: &[u8], at: usize, le: bool) -> Option<u16> {
    let s = b.get(at..at + 2)?;
    Some(if le { u16::from_le_bytes([s[0], s[1]]) } else { u16::from_be_bytes([s[0], s[1]]) })
}

fn u32_at(b: &[u8], at: usize, le: bool) -> Option<u32> {
    let s = b.get(at..at + 4)?;
    Some(if le { u32::from_le_bytes([s[0], s[1], s[2], s[3]]) } else { u32::from_be_bytes([s[0], s[1], s[2], s[3]]) })
}

/// Where a JPEG's EXIF APP1 lives: (offset of the TIFF header in the file,
/// length of the TIFF data). `None` when the file has no EXIF APP1.
fn find_exif_app1(file: &mut std::fs::File) -> std::io::Result<Option<(u64, usize)>> {
    let mut head = [0u8; 2];
    file.seek(SeekFrom::Start(0))?;
    file.read_exact(&mut head)?;
    if head != [0xFF, 0xD8] {
        return Ok(None);
    }
    let mut pos: u64 = 2;
    loop {
        let mut marker = [0u8; 4];
        file.seek(SeekFrom::Start(pos))?;
        if file.read_exact(&mut marker).is_err() {
            return Ok(None);
        }
        if marker[0] != 0xFF {
            return Ok(None);
        }
        let kind = marker[1];
        // Start of scan or end of image: no EXIF before the pixels.
        if kind == 0xDA || kind == 0xD9 {
            return Ok(None);
        }
        let len = u16::from_be_bytes([marker[2], marker[3]]) as u64;
        if len < 2 {
            return Ok(None);
        }
        if kind == 0xE1 && len >= 8 {
            let mut id = [0u8; 6];
            file.read_exact(&mut id)?;
            if &id == b"Exif\0\0" {
                return Ok(Some((pos + 10, (len - 8) as usize)));
            }
        }
        pos += 2 + len;
    }
}

/// The file offset of IFD0's Orientation value, if the tag is present.
fn orientation_offset(tiff: &[u8]) -> Option<(usize, bool)> {
    let le = match tiff.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    if u16_at(tiff, 2, le)? != 42 {
        return None;
    }
    let ifd = u32_at(tiff, 4, le)? as usize;
    let count = u16_at(tiff, ifd, le)? as usize;
    for i in 0..count.min(512) {
        let entry = ifd + 2 + i * 12;
        if u16_at(tiff, entry, le)? == 0x0112 {
            // SHORT, count 1: the value sits in the first two bytes of the
            // value field.
            if u16_at(tiff, entry + 2, le)? != 3 {
                return None;
            }
            return Some((entry + 8, le));
        }
    }
    None
}

/// A minimal EXIF APP1 that only says `orientation`.
fn minimal_app1(orientation: u16) -> Vec<u8> {
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"MM\0\x2A");
    tiff.extend_from_slice(&8u32.to_be_bytes());
    tiff.extend_from_slice(&1u16.to_be_bytes());
    tiff.extend_from_slice(&0x0112u16.to_be_bytes());
    tiff.extend_from_slice(&3u16.to_be_bytes());
    tiff.extend_from_slice(&1u32.to_be_bytes());
    tiff.extend_from_slice(&orientation.to_be_bytes());
    tiff.extend_from_slice(&[0, 0]);
    tiff.extend_from_slice(&0u32.to_be_bytes());
    let mut seg = vec![0xFF, 0xE1];
    seg.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
    seg.extend_from_slice(b"Exif\0\0");
    seg.extend_from_slice(&tiff);
    seg
}

/// Rewrite a JPEG's EXIF orientation without touching its pixels. Patches
/// the tag in place when it exists; adds a minimal EXIF block when the file
/// has none. Returns false (and changes nothing) when the file has EXIF
/// without an orientation tag in a form that can be patched.
pub fn write_jpeg_orientation(path: &Path, orientation: i64) -> std::io::Result<bool> {
    if !(1..=8).contains(&orientation) {
        return Ok(false);
    }
    let mut file = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    match find_exif_app1(&mut file)? {
        Some((tiff_at, len)) => {
            let mut tiff = vec![0u8; len.min(1 << 20)];
            file.seek(SeekFrom::Start(tiff_at))?;
            file.read_exact(&mut tiff)?;
            let Some((value_at, le)) = orientation_offset(&tiff) else { return Ok(false) };
            let v = orientation as u16;
            let bytes = if le { v.to_le_bytes() } else { v.to_be_bytes() };
            file.seek(SeekFrom::Start(tiff_at + value_at as u64))?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            Ok(true)
        }
        None => {
            // No EXIF: write a copy with a fresh APP1 after SOI (and after a
            // JFIF APP0, which must stay first), then swap it in.
            drop(file);
            let data = std::fs::read(path)?;
            if data.len() < 4 || data[0..2] != [0xFF, 0xD8] {
                return Ok(false);
            }
            let mut at = 2;
            if data.get(2..4) == Some(&[0xFF, 0xE0]) {
                let len = u16::from_be_bytes([data[4], data[5]]) as usize;
                at = 2 + 2 + len;
                if at > data.len() {
                    return Ok(false);
                }
            }
            let mut out = Vec::with_capacity(data.len() + 64);
            out.extend_from_slice(&data[..at]);
            out.extend_from_slice(&minimal_app1(orientation as u16));
            out.extend_from_slice(&data[at..]);
            let tmp = path.with_extension("liteaura-rotate.tmp");
            std::fs::write(&tmp, &out)?;
            std::fs::rename(&tmp, path)?;
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_from_file_names() {
        assert_eq!(date_from_name("IMG_20240715_101530.jpg").as_deref(), Some("2024-07-15 10:15:30"));
        assert_eq!(date_from_name("PXL_20231224_180102345.jpg").as_deref(), Some("2023-12-24 18:01:02"));
        assert_eq!(date_from_name("2024-07-15 10.15.30.jpg").as_deref(), Some("2024-07-15 10:15:30"));
        assert_eq!(date_from_name("IMG-20240102-WA0003.jpg").as_deref(), Some("2024-01-02 00:00:00"));
        assert_eq!(date_from_name("Screenshot from 2025-03-09 08-07-06.png").as_deref(), Some("2025-03-09 08:07:06"));
        assert_eq!(date_from_name("DSC_0042.JPG"), None);
        assert_eq!(date_from_name("holiday.jpg"), None);
        assert_eq!(date_from_name("12345678.jpg"), None);
    }

    #[test]
    fn wall_clock_timestamps() {
        assert_eq!(wall_ts("1970-01-02 00:00:00"), Some(86400));
        assert_eq!(wall_ts("nope"), None);
    }

    #[test]
    fn orientation_composes_with_rotation() {
        assert_eq!(rotate_orientation(1, 1), 6);
        assert_eq!(rotate_orientation(6, 1), 3);
        assert_eq!(rotate_orientation(8, 1), 1);
        assert_eq!(rotate_orientation(1, -1), 8);
        assert_eq!(rotate_orientation(3, 2), 1);
        assert_eq!(rotate_orientation(2, 1), 7);
        assert_eq!(rotate_orientation(0, 1), 6);
        assert!(swaps_axes(6) && !swaps_axes(3));
    }

    fn tiny_jpeg() -> Vec<u8> {
        let img = image::RgbImage::from_pixel(4, 2, image::Rgb([200, 10, 10]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img).write_to(&mut out, image::ImageOutputFormat::Jpeg(90)).unwrap();
        out.into_inner()
    }

    #[test]
    fn jpeg_orientation_is_added_then_patched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jpg");
        std::fs::write(&path, tiny_jpeg()).unwrap();
        assert_eq!(read_exif(&path).orientation, 1);
        assert!(write_jpeg_orientation(&path, 6).unwrap());
        assert_eq!(read_exif(&path).orientation, 6);
        let size = std::fs::metadata(&path).unwrap().len();
        assert!(write_jpeg_orientation(&path, 3).unwrap());
        assert_eq!(read_exif(&path).orientation, 3);
        // Patched in place: same size, pixels intact.
        assert_eq!(std::fs::metadata(&path).unwrap().len(), size);
        assert_eq!(image::image_dimensions(&path).unwrap(), (4, 2));
    }
}
