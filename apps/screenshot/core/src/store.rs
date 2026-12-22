//! The screenshot history: one `screenshot_shots` row per shot plus its
//! files, shared by the routes and the agent tools so the window and the
//! assistant always behave the same.
//!
//! Files live in `$XDG_DATA_HOME/lite/screenshot/<user>/`: the
//! original `<id>.png` (never drawn on) and the history thumbnail `<id>.jpg`
//! (the edited picture, small). Saving renders the edit into
//! `~/Pictures/Screenshots/Screenshot <date> <time>.png`; that copy belongs
//! to the user and stays when the shot leaves the history.

use std::path::{Path, PathBuf};

use image::RgbaImage;
use serde_json::{json, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_text, sanitize_user};

use crate::render;
use crate::Rect;

/// Shots kept in the history; older ones (and their working files) go.
pub const HISTORY_CAP: usize = 100;
/// Longest side of a history thumbnail.
pub const THUMB_MAX: u32 = 360;
pub const MODES: &[&str] = &["full", "region", "window"];

const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";
const COLS: &str = "id, mode, source, width, height, items, crop, saved_path, by_assistant, created_at, updated_at";

#[derive(Debug, Clone, PartialEq)]
pub struct Shot {
    pub id: String,
    pub mode: String,
    /// The window's title for a window shot, else ''.
    pub source: String,
    pub width: u32,
    pub height: u32,
    pub items: Vec<Json>,
    pub crop: Option<Rect>,
    pub saved_path: String,
    pub by_assistant: bool,
    pub created_at: String,
    pub updated_at: String,
}

impl Shot {
    fn from_row(r: &[Value]) -> Self {
        let items = serde_json::from_str::<Vec<Json>>(&as_text(&r[5])).unwrap_or_default();
        let crop = serde_json::from_str::<Json>(&as_text(&r[6])).ok().and_then(|v| Rect::from_json(&v));
        Shot {
            id: as_text(&r[0]),
            mode: as_text(&r[1]),
            source: as_text(&r[2]),
            width: as_int(&r[3]).max(0) as u32,
            height: as_int(&r[4]).max(0) as u32,
            items,
            crop,
            saved_path: as_text(&r[7]),
            by_assistant: as_int(&r[8]) != 0,
            created_at: as_text(&r[9]),
            updated_at: as_text(&r[10]),
        }
    }

    /// Size of the exported picture (after the crop).
    pub fn output_size(&self) -> (u32, u32) {
        match render::clip_crop(self.crop, self.width, self.height) {
            Some(c) => (c.w, c.h),
            None => (self.width, self.height),
        }
    }

    /// The window's form: everything, with the URLs of its pictures.
    pub fn to_json(&self, home: &Path) -> Json {
        let (ow, oh) = self.output_size();
        json!({
            "id": self.id,
            "mode": self.mode,
            "source": self.source,
            "width": self.width,
            "height": self.height,
            "output_width": ow,
            "output_height": oh,
            "items": self.items,
            "crop": self.crop,
            "saved": !self.saved_path.is_empty(),
            "saved_path": self.saved_path,
            "home_path": home_relative(home, Path::new(&self.saved_path)),
            "by_assistant": self.by_assistant,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
            "image_url": format!("/api/screenshot/shots/{}/original", self.id),
            "thumb_url": format!("/api/screenshot/shots/{}/thumb?v={}", self.id, enc(&self.updated_at)),
            "render_url": format!("/api/screenshot/shots/{}/image?v={}", self.id, enc(&self.updated_at)),
        })
    }

    /// The model's form: what it needs to refer to the shot and draw on it.
    pub fn brief(&self) -> Json {
        let (ow, oh) = self.output_size();
        json!({
            "shot_id": self.id,
            "mode": self.mode,
            "window": if self.source.is_empty() { Json::Null } else { json!(self.source) },
            "width": self.width,
            "height": self.height,
            "output_size": format!("{ow}x{oh}"),
            "crop": self.crop,
            "annotations": self.items.iter().map(render::describe).collect::<Vec<_>>(),
            "saved_path": if self.saved_path.is_empty() { Json::Null } else { json!(self.saved_path) },
            "created_at": self.created_at,
        })
    }
}

fn enc(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/* ── Paths ──────────────────────────────────────────────────── */

/// The folder holding one user's working files.
pub fn shots_dir(home: &Path, uid: &str) -> PathBuf {
    let base = std::env::var_os("LITE_SCREENSHOT_DATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).map(|d| d.join("lite/screenshot")))
        .unwrap_or_else(|| home.join(".local/share/lite/screenshot"));
    base.join(sanitize_user(uid))
}

fn safe_id(id: &str) -> Result<&str, AppError> {
    if id.is_empty() || id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(AppError::BadRequest("invalid shot id".into()));
    }
    Ok(id)
}

pub fn original_path(home: &Path, uid: &str, id: &str) -> Result<PathBuf, AppError> {
    Ok(shots_dir(home, uid).join(format!("{}.png", safe_id(id)?)))
}

pub fn thumb_path(home: &Path, uid: &str, id: &str) -> Result<PathBuf, AppError> {
    Ok(shots_dir(home, uid).join(format!("{}.jpg", safe_id(id)?)))
}

/// `$XDG_PICTURES_DIR` from `~/.config/user-dirs.dirs`, else `~/Pictures`.
pub fn pictures_dir(home: &Path) -> PathBuf {
    if let Ok(s) = std::fs::read_to_string(home.join(".config/user-dirs.dirs")) {
        for line in s.lines() {
            if let Some(v) = line.trim().strip_prefix("XDG_PICTURES_DIR=") {
                let v = v.trim().trim_matches('"').replace("$HOME", &home.display().to_string());
                let p = PathBuf::from(v);
                if p.is_absolute() && p != home && p.starts_with(home) {
                    return p;
                }
            }
        }
    }
    home.join("Pictures")
}

/// Where Save puts screenshots by default.
pub fn default_save_dir(home: &Path) -> PathBuf {
    pictures_dir(home).join("Screenshots")
}

/// `path` relative to `home` ("Pictures/Screenshots/x.png"), when inside it.
pub fn home_relative(home: &Path, path: &Path) -> Option<String> {
    if path.as_os_str().is_empty() {
        return None;
    }
    path.strip_prefix(home).ok().map(|p| p.to_string_lossy().into_owned())
}

/// A folder the caller named (absolute, `~/…` or relative to home), kept
/// inside home.
pub fn resolve_folder(home: &Path, folder: &str) -> Result<PathBuf, AppError> {
    let f = folder.trim();
    let p = if let Some(rest) = f.strip_prefix("~/") {
        home.join(rest)
    } else if f == "~" {
        home.to_path_buf()
    } else if Path::new(f).is_absolute() {
        PathBuf::from(f)
    } else {
        home.join(f)
    };
    if p.components().any(|c| matches!(c, std::path::Component::ParentDir)) || !p.starts_with(home) {
        return Err(AppError::BadRequest("the folder must be inside the home folder".into()));
    }
    Ok(p)
}

/// "Screenshot 2026-12-05 10-04-12.png" in local time.
pub fn default_file_name(now: chrono::DateTime<chrono::Local>) -> String {
    format!("Screenshot {}.png", now.format("%Y-%m-%d %H-%M-%S"))
}

/// A file name the user typed, made safe and ending in `.png`.
pub fn clean_file_name(name: &str) -> Option<String> {
    let stem: String = name
        .trim()
        .trim_end_matches(".png")
        .trim_end_matches(".PNG")
        .chars()
        .map(|c| if c == '/' || c == '\\' || c.is_control() { '-' } else { c })
        .take(120)
        .collect();
    let stem = stem.trim().trim_start_matches('.').trim().to_string();
    (!stem.is_empty()).then(|| format!("{stem}.png"))
}

/// `dir/name`, or `dir/stem (2).png` and so on when taken.
pub fn free_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let stem = name.strip_suffix(".png").unwrap_or(name);
    (2..10_000)
        .map(|n| dir.join(format!("{stem} ({n}).png")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/* ── Pictures ───────────────────────────────────────────────── */

/// PNG for files the user keeps (saved shots, the clipboard): the usual
/// compression. Opaque pictures are written as RGB, a quarter smaller.
pub fn encode_png(img: &RgbaImage) -> Result<Vec<u8>, AppError> {
    png_with(img, image::codecs::png::CompressionType::Default)
}

/// PNG for the working originals: fast compression (about three times
/// quicker on the netbook's Atom, files a little larger).
pub fn encode_png_fast(img: &RgbaImage) -> Result<Vec<u8>, AppError> {
    png_with(img, image::codecs::png::CompressionType::Fast)
}

fn png_with(img: &RgbaImage, c: image::codecs::png::CompressionType) -> Result<Vec<u8>, AppError> {
    use image::ImageEncoder;
    let mut out = Vec::with_capacity(img.as_raw().len() / 4);
    let enc = image::codecs::png::PngEncoder::new_with_quality(&mut out, c, image::codecs::png::FilterType::Adaptive);
    let opaque = img.as_raw().chunks_exact(4).all(|p| p[3] == 255);
    let r = if opaque {
        let rgb: Vec<u8> = img.as_raw().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        enc.write_image(&rgb, img.width(), img.height(), image::ColorType::Rgb8)
    } else {
        enc.write_image(img.as_raw(), img.width(), img.height(), image::ColorType::Rgba8)
    };
    r.map_err(|e| AppError::Internal(format!("png: {e}")))?;
    Ok(out)
}

fn load_original(home: &Path, uid: &str, id: &str) -> Result<RgbaImage, AppError> {
    let p = original_path(home, uid, id)?;
    let img = image::open(&p).map_err(|_| AppError::NotFound("the screenshot file is missing".into()))?;
    Ok(img.to_rgba8())
}

/// The shot with its edit drawn, as pixels. `skipped_text` > 0 when a text
/// annotation could not be drawn (no font installed).
pub fn render_shot(home: &Path, uid: &str, shot: &Shot) -> Result<(RgbaImage, usize), AppError> {
    let orig = load_original(home, uid, &shot.id)?;
    let (img, rep) = render::render(&orig, &shot.items, shot.crop);
    Ok((img, rep.skipped_text))
}

pub fn render_png(home: &Path, uid: &str, shot: &Shot) -> Result<Vec<u8>, AppError> {
    let (img, _) = render_shot(home, uid, shot)?;
    encode_png(&img)
}

fn write_thumb(home: &Path, uid: &str, shot: &Shot, rendered: &RgbaImage) -> Result<(), AppError> {
    let (w, h) = (rendered.width(), rendered.height());
    let k = (THUMB_MAX as f64 / w.max(h) as f64).min(1.0);
    let (tw, th) = (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1));
    let small = image::imageops::thumbnail(rendered, tw, th);
    let rgb = image::DynamicImage::ImageRgba8(small).to_rgb8();
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(rgb)
        .write_to(&mut out, image::ImageOutputFormat::Jpeg(80))
        .map_err(|e| AppError::Internal(format!("thumbnail: {e}")))?;
    std::fs::write(thumb_path(home, uid, &shot.id)?, out.into_inner())
        .map_err(|e| AppError::Internal(format!("thumbnail: {e}")))
}

/* ── Rows ───────────────────────────────────────────────────── */

pub fn get(db: &Db, uid: &str, id: &str) -> Result<Shot, AppError> {
    let rows = db.query(
        &format!("SELECT {COLS} FROM screenshot_shots WHERE user_id = ?1 AND id = ?2"),
        &[Value::text(uid), Value::text(id)],
    )?;
    rows.first().map(|r| Shot::from_row(r)).ok_or_else(|| AppError::NotFound(format!("no screenshot {id}")))
}

/// A shot by id, or `latest`/`last` (also an empty key) for the newest one.
pub fn resolve(db: &Db, uid: &str, key: &str) -> Result<Shot, AppError> {
    let k = key.trim();
    if k.is_empty() || k.eq_ignore_ascii_case("latest") || k.eq_ignore_ascii_case("last") {
        return list(db, uid, 1)?
            .into_iter()
            .next()
            .ok_or_else(|| AppError::NotFound("there are no screenshots yet".into()));
    }
    get(db, uid, k)
}

pub fn list(db: &Db, uid: &str, limit: usize) -> Result<Vec<Shot>, AppError> {
    let rows = db.query(
        &format!("SELECT {COLS} FROM screenshot_shots WHERE user_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2"),
        &[Value::text(uid), Value::Int(limit.clamp(1, HISTORY_CAP) as i64)],
    )?;
    Ok(rows.iter().map(|r| Shot::from_row(r)).collect())
}

pub fn count(db: &Db, uid: &str) -> Result<i64, AppError> {
    let rows = db.query("SELECT COUNT(*) FROM screenshot_shots WHERE user_id = ?1", &[Value::text(uid)])?;
    Ok(rows.first().map(|r| as_int(&r[0])).unwrap_or(0))
}

/// Store a new shot: the original file, its thumbnail and the row. Then the
/// history is trimmed to [`HISTORY_CAP`].
pub fn create(db: &Db, uid: &str, home: &Path, img: &RgbaImage, mode: &str, source: &str, by_assistant: bool) -> Result<Shot, AppError> {
    let mode = if MODES.contains(&mode) { mode } else { "full" };
    let id = uuid::Uuid::new_v4().simple().to_string();
    let dir = shots_dir(home, uid);
    std::fs::create_dir_all(&dir).map_err(|e| AppError::Internal(format!("cannot create {}: {e}", dir.display())))?;
    std::fs::write(original_path(home, uid, &id)?, encode_png_fast(img)?)
        .map_err(|e| AppError::Internal(format!("cannot write the screenshot: {e}")))?;
    let source: String = source.trim().chars().take(200).collect();
    db.execute(
        "INSERT INTO screenshot_shots (id, user_id, mode, source, width, height, by_assistant) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        &[
            Value::text(&id),
            Value::text(uid),
            Value::text(mode),
            Value::text(&source),
            Value::Int(img.width() as i64),
            Value::Int(img.height() as i64),
            Value::Int(by_assistant as i64),
        ],
    )?;
    let shot = get(db, uid, &id)?;
    write_thumb(home, uid, &shot, img)?;
    prune(db, uid, home)?;
    Ok(shot)
}

/// Keep the newest [`HISTORY_CAP`] shots; remove the rest with their
/// working files (a saved copy in Pictures stays).
pub fn prune(db: &Db, uid: &str, home: &Path) -> Result<usize, AppError> {
    let rows = db.query(
        "SELECT id FROM screenshot_shots WHERE user_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT -1 OFFSET ?2",
        &[Value::text(uid), Value::Int(HISTORY_CAP as i64)],
    )?;
    for r in &rows {
        remove_files(home, uid, &as_text(&r[0]));
        db.execute("DELETE FROM screenshot_shots WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), r[0].clone()])?;
    }
    Ok(rows.len())
}

fn remove_files(home: &Path, uid: &str, id: &str) {
    if let Ok(p) = original_path(home, uid, id) {
        let _ = std::fs::remove_file(p);
    }
    if let Ok(p) = thumb_path(home, uid, id) {
        let _ = std::fs::remove_file(p);
    }
}

/// Replace the edit (annotations and crop). Items are normalised here.
pub fn set_edit(db: &Db, uid: &str, home: &Path, id: &str, items: &[Json], crop: Option<Rect>) -> Result<Shot, AppError> {
    let mut shot = get(db, uid, id)?;
    let items = render::normalize_all(items).map_err(AppError::BadRequest)?;
    let crop = render::clip_crop(crop, shot.width, shot.height);
    let crop_text = crop.map(|c| json!(c).to_string()).unwrap_or_default();
    db.execute(
        &format!("UPDATE screenshot_shots SET items = ?1, crop = ?2, updated_at = {NOW} WHERE user_id = ?3 AND id = ?4"),
        &[Value::text(Json::Array(items.clone()).to_string()), Value::text(crop_text), Value::text(uid), Value::text(id)],
    )?;
    shot = get(db, uid, id)?;
    let (rendered, _) = render_shot(home, uid, &shot)?;
    write_thumb(home, uid, &shot, &rendered)?;
    Ok(shot)
}

/// Cut the original itself down to `r` (the region of a region shot, chosen
/// over the frozen full screen). Any edit is dropped: it was drawn in the
/// old coordinates.
pub fn crop_original(db: &Db, uid: &str, home: &Path, id: &str, r: Rect, mode: &str) -> Result<Shot, AppError> {
    let shot = get(db, uid, id)?;
    let c = r.intersect(&Rect::new(0, 0, shot.width, shot.height));
    if c.w < 2 || c.h < 2 {
        return Err(AppError::BadRequest("the region is empty".into()));
    }
    let orig = load_original(home, uid, id)?;
    let cut = image::imageops::crop_imm(&orig, c.x as u32, c.y as u32, c.w, c.h).to_image();
    std::fs::write(original_path(home, uid, id)?, encode_png_fast(&cut)?)
        .map_err(|e| AppError::Internal(format!("cannot write the screenshot: {e}")))?;
    let mode = if MODES.contains(&mode) { mode } else { shot.mode.as_str() };
    db.execute(
        &format!("UPDATE screenshot_shots SET width = ?1, height = ?2, mode = ?3, items = '[]', crop = '', updated_at = {NOW} WHERE user_id = ?4 AND id = ?5"),
        &[Value::Int(c.w as i64), Value::Int(c.h as i64), Value::text(mode), Value::text(uid), Value::text(id)],
    )?;
    let shot = get(db, uid, id)?;
    write_thumb(home, uid, &shot, &cut)?;
    Ok(shot)
}

/// Write the edited picture to a file. `folder` defaults to
/// `~/Pictures/Screenshots`, `name` to "Screenshot <date> <time>.png"; an
/// existing file is never overwritten (a number is added).
pub fn save(db: &Db, uid: &str, home: &Path, id: &str, folder: Option<&str>, name: Option<&str>) -> Result<(Shot, PathBuf, usize), AppError> {
    let shot = get(db, uid, id)?;
    let dir = match folder.map(str::trim).filter(|f| !f.is_empty()) {
        Some(f) => resolve_folder(home, f)?,
        None => default_save_dir(home),
    };
    std::fs::create_dir_all(&dir).map_err(|e| AppError::Internal(format!("cannot create {}: {e}", dir.display())))?;
    let file = name.and_then(clean_file_name).unwrap_or_else(|| default_file_name(chrono::Local::now()));
    let path = free_path(&dir, &file);
    let (img, skipped) = render_shot(home, uid, &shot)?;
    std::fs::write(&path, encode_png(&img)?).map_err(|e| AppError::Internal(format!("cannot save {}: {e}", path.display())))?;
    db.execute(
        &format!("UPDATE screenshot_shots SET saved_path = ?1, updated_at = {NOW} WHERE user_id = ?2 AND id = ?3"),
        &[Value::text(path.to_string_lossy()), Value::text(uid), Value::text(id)],
    )?;
    Ok((get(db, uid, id)?, path, skipped))
}

/// Remove a shot from the history with its working files. A saved copy is
/// removed too only when `with_saved` is set.
pub fn delete(db: &Db, uid: &str, home: &Path, id: &str, with_saved: bool) -> Result<Shot, AppError> {
    let shot = get(db, uid, id)?;
    remove_files(home, uid, id);
    if with_saved && !shot.saved_path.is_empty() {
        let p = PathBuf::from(&shot.saved_path);
        if p.starts_with(home) {
            let _ = std::fs::remove_file(p);
        }
    }
    db.execute("DELETE FROM screenshot_shots WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id)])?;
    Ok(shot)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use image::Rgba;

    pub fn test_db() -> Db {
        let path = std::env::temp_dir().join(format!("screenshot-test-{}.db", uuid::Uuid::new_v4()));
        let db = Db::open(path.to_str().unwrap()).unwrap();
        let sql = include_str!("../migrations/001_init.sql");
        let no_comments: String = sql.lines().filter(|l| !l.trim_start().starts_with("--")).collect::<Vec<_>>().join("\n");
        for stmt in no_comments.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            db.execute(stmt, &[]).unwrap();
        }
        db
    }

    pub fn temp_home() -> PathBuf {
        let p = std::env::temp_dir().join(format!("screenshot-home-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn pic(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba([200, 200, 200, 255]))
    }

    #[test]
    fn create_edit_save_delete() {
        let db = test_db();
        let home = temp_home();
        let s = create(&db, "u1", &home, &pic(64, 48), "window", "Files", false).unwrap();
        assert!(original_path(&home, "u1", &s.id).unwrap().exists());
        assert!(thumb_path(&home, "u1", &s.id).unwrap().exists());
        assert_eq!(s.source, "Files");
        assert_eq!(resolve(&db, "u1", "latest").unwrap().id, s.id);
        assert!(resolve(&db, "u2", "latest").is_err());

        let items = vec![json!({ "kind": "rect", "x": 2, "y": 2, "w": 20, "h": 10 })];
        let s = set_edit(&db, "u1", &home, &s.id, &items, Some(Rect::new(0, 0, 32, 24))).unwrap();
        assert_eq!(s.items.len(), 1);
        assert_eq!(s.output_size(), (32, 24));
        assert!(set_edit(&db, "u1", &home, &s.id, &[json!({ "kind": "zap" })], None).is_err());

        let (s, path, _) = save(&db, "u1", &home, &s.id, None, None).unwrap();
        assert!(path.starts_with(home.join("Pictures/Screenshots")));
        let saved = image::open(&path).unwrap();
        assert_eq!((saved.width(), saved.height()), (32, 24));
        assert_eq!(s.saved_path, path.to_string_lossy());
        let (_, again, _) = save(&db, "u1", &home, &s.id, None, Some(path.file_name().unwrap().to_str().unwrap())).unwrap();
        assert_ne!(again, path);
        assert!(save(&db, "u1", &home, &s.id, Some("/etc"), None).is_err());

        delete(&db, "u1", &home, &s.id, false).unwrap();
        assert!(path.exists());
        assert!(!original_path(&home, "u1", &s.id).unwrap().exists());
        assert_eq!(count(&db, "u1").unwrap(), 0);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn region_crop_replaces_the_original() {
        let db = test_db();
        let home = temp_home();
        let s = create(&db, "u1", &home, &pic(100, 80), "full", "", false).unwrap();
        let s = crop_original(&db, "u1", &home, &s.id, Rect::new(10, 10, 300, 20), "region").unwrap();
        assert_eq!((s.width, s.height, s.mode.as_str()), (90, 20, "region"));
        assert!(crop_original(&db, "u1", &home, &s.id, Rect::new(500, 500, 10, 10), "region").is_err());
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn history_is_capped() {
        let db = test_db();
        let home = temp_home();
        let first = create(&db, "u1", &home, &pic(4, 4), "full", "", false).unwrap();
        for _ in 0..HISTORY_CAP {
            create(&db, "u1", &home, &pic(4, 4), "full", "", false).unwrap();
        }
        assert_eq!(count(&db, "u1").unwrap(), HISTORY_CAP as i64);
        assert!(get(&db, "u1", &first.id).is_err());
        assert!(!original_path(&home, "u1", &first.id).unwrap().exists());
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn names_and_folders() {
        let home = PathBuf::from("/home/x");
        assert_eq!(clean_file_name(" a/b.png "), Some("a-b.png".into()));
        assert_eq!(clean_file_name("..."), None);
        assert!(resolve_folder(&home, "~/Desktop").unwrap().ends_with("Desktop"));
        assert!(resolve_folder(&home, "../y").is_err());
        assert!(resolve_folder(&home, "/tmp").is_err());
        assert_eq!(home_relative(&home, Path::new("/home/x/Pictures/a.png")).as_deref(), Some("Pictures/a.png"));
        let t = chrono::TimeZone::with_ymd_and_hms(&chrono::Local, 2026, 12, 5, 9, 4, 3).unwrap();
        assert_eq!(default_file_name(t), "Screenshot 2026-12-05 09-04-03.png");
        assert!(safe_id("../x").is_err());
    }
}
