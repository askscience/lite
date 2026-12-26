//! The files of a message: the model reads their paths as words, and a model
//! that sees pictures also gets them, made small, as content parts
//! ([`lite_ai::vision`]). A message of the log keeps the paths only (`files`);
//! the pictures are read when a request is built.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use lite_ai::vision;
use lite_ui::filechooser::model::human_size;
use lite_ui::thumbs;
use serde_json::{json, Value};

/// The key of a message of the log that holds the paths of its files. It never
/// goes to a service.
pub const KEY: &str = "files";
/// Pictures kept encoded between the steps of a turn.
const KEPT: usize = 8;

/// Whether `path` is a picture a model can be given.
pub fn is_picture(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    matches!(ext.as_deref(), Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"))
}

/// The paths a message of the log or a row holds.
pub fn paths(v: &Value) -> Vec<PathBuf> {
    v.get(KEY).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(PathBuf::from).collect()).unwrap_or_default()
}

pub fn to_json(files: &[PathBuf]) -> Value {
    json!(files.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>())
}

/// A file's name, for a card.
pub fn name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// The list the model reads under the user's words.
pub fn note(files: &[PathBuf]) -> String {
    let mut s = String::from("## Attached files\n");
    for p in files {
        let size = std::fs::metadata(p).map(|m| human_size(m.len())).unwrap_or_default();
        let mime = lite_core::mime::of(p);
        s.push_str(&format!("- {} ({mime}, {size})\n", p.display()));
    }
    s.truncate(s.trim_end().len());
    s
}

type Cache = Mutex<HashMap<(PathBuf, (i64, u64)), Arc<String>>>;

/// The picture as a JPEG data URL, its long side at most
/// [`vision::MAX_SIDE`], turned as the camera held it, white behind what is
/// clear. `None` when it cannot be read.
pub fn data_url(path: &Path) -> Option<Arc<String>> {
    static CACHE: std::sync::OnceLock<Cache> = std::sync::OnceLock::new();
    let key = (path.to_path_buf(), thumbs::stamp(path));
    let cache = CACHE.get_or_init(Default::default);
    if let Some(u) = cache.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return Some(u);
    }
    let url = Arc::new(format!("data:image/jpeg;base64,{}", base64(&jpeg(path)?)));
    if let Ok(mut c) = cache.lock() {
        if c.len() >= KEPT {
            c.clear();
        }
        c.insert(key, url.clone());
    }
    Some(url)
}

/// A picture to be changed: as a JPEG no larger than `vision::MAX_SIDE`, with its size.
pub fn for_change(path: &Path) -> Option<(Vec<u8>, u32, u32)> {
    let b = jpeg(path)?;
    let (w, h) = image::io::Reader::with_format(std::io::Cursor::new(&b), image::ImageFormat::Jpeg).into_dimensions().ok()?;
    Some((b, w, h))
}

fn jpeg(path: &Path) -> Option<Vec<u8>> {
    if std::fs::metadata(path).ok()?.len() > thumbs::MAX_FILE {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    let format = image::guess_format(&data).ok()?;
    let (w, h) = image::io::Reader::with_format(std::io::Cursor::new(&data), format).into_dimensions().ok()?;
    if w as u64 * h as u64 > thumbs::MAX_PIXELS {
        return None;
    }
    let mut img = image::load_from_memory_with_format(&data, format).ok()?;
    let side = vision::MAX_SIDE;
    if img.width().max(img.height()) > side {
        img = img.thumbnail(side, side);
    }
    // Some services refuse pictures of a few pixels.
    if img.width() * img.height() < 1024 || img.width().min(img.height()) < 8 {
        img = img.resize_exact(img.width().max(32), img.height().max(32), image::imageops::FilterType::Nearest);
    }
    img = match thumbs::orientation(&data) {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    };
    let rgba = img.into_rgba8();
    let rgb = image::RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let p = rgba.get_pixel(x, y).0;
        let a = p[3] as u32;
        let c = |v: u8| ((v as u32 * a + 255 * (255 - a)) / 255) as u8;
        image::Rgb([c(p[0]), c(p[1]), c(p[2])])
    });
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85).encode_image(&rgb).ok()?;
    Some(out)
}

fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { ABC[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

/// Readies the messages of a request: the `files` key leaves them, and with
/// `see` the newest pictures (as many as the service takes) go with their
/// messages as content parts. A message with pictures that stay behind says
/// so. Returns how many pictures go.
pub fn expand(messages: &mut [Value], base: &str, see: bool) -> usize {
    let mut room = if see { vision::max_images(base) } else { 0 };
    let mut sent = 0;
    for m in messages.iter_mut().rev() {
        let files = paths(m);
        let Some(o) = m.as_object_mut() else { continue };
        o.remove(KEY);
        let pictures: Vec<&PathBuf> = files.iter().filter(|p| is_picture(p)).collect();
        if pictures.is_empty() {
            continue;
        }
        let mut urls = Vec::new();
        // The newest first, so the last one named is kept when the room ends.
        for p in pictures.iter().rev() {
            if room == 0 {
                break;
            }
            if let Some(u) = data_url(p) {
                urls.push(u);
                room -= 1;
            }
        }
        urls.reverse();
        let mut text = o.get("content").and_then(Value::as_str).unwrap_or("").to_string();
        if urls.len() < pictures.len() {
            text.push_str("\n(Not every attached picture is shown to you: use the tools on its path.)");
        }
        sent += urls.len();
        if urls.is_empty() {
            o.insert("content".into(), Value::String(text));
            continue;
        }
        let mut parts = vec![json!({ "type": "text", "text": text })];
        parts.extend(urls.iter().map(|u| vision::image_part(base, u)));
        o.insert("content".into(), Value::Array(parts));
    }
    sent
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(name: &str, w: u32, h: u32) -> PathBuf {
        let p = std::env::temp_dir().join(format!("lite-attach-{}-{name}", std::process::id()));
        image::RgbaImage::from_pixel(w, h, image::Rgba([200, 0, 0, 255])).save(&p).unwrap();
        p
    }

    #[test]
    fn base64_as_the_standard() {
        for (i, o) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(i.as_bytes()), o);
        }
    }

    #[test]
    fn pictures_are_made_small() {
        let p = picture("big.png", 4000, 1000);
        let j = jpeg(&p).unwrap();
        let back = image::load_from_memory(&j).unwrap();
        assert_eq!((back.width(), back.height()), (1536, 384));
        assert!(data_url(&p).unwrap().starts_with("data:image/jpeg;base64,/9j/"));
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn a_request_carries_the_newest_pictures_or_only_words() {
        let pics: Vec<PathBuf> = (0..5).map(|i| picture(&format!("{i}.png"), 40, 40)).collect();
        let text = PathBuf::from("/tmp/notes.txt");
        let log = || {
            vec![
                json!({"role": "system", "content": "s"}),
                json!({"role": "user", "content": "first", KEY: to_json(&pics[..2])}),
                json!({"role": "assistant", "content": "a"}),
                json!({"role": "user", "content": "second", KEY: to_json(&[pics[2].clone(), text.clone(), pics[3].clone(), pics[4].clone()])}),
            ]
        };
        let mut m = log();
        assert_eq!(expand(&mut m, "https://api.groq.com/openai/v1", true), 3);
        assert_eq!(m[3]["content"].as_array().unwrap().len(), 4);
        assert_eq!(m[3]["content"][0], json!({"type": "text", "text": "second"}));
        assert!(m[1]["content"].as_str().unwrap().contains("Not every attached picture"));
        assert!(m.iter().all(|x| x.get(KEY).is_none()));

        let mut m = log();
        assert_eq!(expand(&mut m, "https://api.openai.com/v1", true), 5);
        assert_eq!(m[1]["content"].as_array().unwrap().len(), 3);

        let mut m = log();
        assert_eq!(expand(&mut m, "https://api.openai.com/v1", false), 0);
        assert!(m[3]["content"].is_string() && m.iter().all(|x| x.get(KEY).is_none()));
        for p in pics {
            std::fs::remove_file(p).unwrap();
        }
    }
}
