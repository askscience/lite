//! The operations that change files: the trash (shared with Files),
//! rotation, and export.
//!
//! **Trash.** A deleted photo moves into `<home>/.Trash`, the folder the
//! Files plugin shows as its Trash, under a free name. Its row stays, with
//! the original path, so Photos can list it in its own Trash and restore it
//! to where it was (Files would restore it to the home root). If Files
//! empties the trash first, the row goes too the next time it is read.
//!
//! **Rotation.** A JPEG turns by rewriting its EXIF orientation: the pixels
//! are not re-encoded. Any other photo keeps a rotation in the library,
//! applied to its thumbnails and in the viewer; the file is not changed.

use std::path::{Path, PathBuf};

use serde_json::{json, Value as Json};
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_opt_text};

use crate::library::{self, now_secs};
use crate::{media, meta, paths, store};

/// A free path for `name` in `dir` (`a.jpg`, `a (2).jpg`, ...).
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let p = Path::new(name);
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| name.to_string());
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for n in 2..10_000 {
        let c = dir.join(format!("{stem} ({n}){ext}"));
        if !c.exists() {
            return c;
        }
    }
    dir.join(format!("{stem}-{}{ext}", now_secs()))
}

/// Rename, or copy and remove across filesystems (a drive to the home).
pub fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(_) => {
            std::fs::copy(from, to)?;
            std::fs::remove_file(from)
        }
    }
}

/// Move items to the trash. Returns how many moved.
pub fn trash(db: &Db, uid: &str, home: &Path, ids: &[i64]) -> Result<usize, AppError> {
    let dir = paths::trash_dir(home);
    std::fs::create_dir_all(&dir)?;
    let mut n = 0;
    for id in ids {
        let Some(it) = store::item(db, uid, *id)? else { continue };
        if it.trashed_at.is_some() {
            continue;
        }
        let src = PathBuf::from(&it.path);
        let dest = unique_path(&dir, &it.name);
        if src.exists() {
            move_file(&src, &dest).map_err(|e| AppError::Internal(format!("could not move {} to the trash: {e}", it.name)))?;
        }
        db.execute(
            "UPDATE photos_items SET trashed_at = ?3, trash_path = ?4 WHERE user_id = ?1 AND id = ?2",
            &[Value::text(uid), Value::Int(*id), Value::Int(now_secs()), Value::text(dest.to_string_lossy())],
        )?;
        n += 1;
    }
    if n > 0 {
        crate::search::refresh(db, uid);
    }
    Ok(n)
}

/// Rows whose trash copy is gone (Files emptied its trash) leave the library.
pub fn prune_trash(db: &Db, uid: &str, home: &Path) -> Result<usize, AppError> {
    let rows = db.query(
        "SELECT id, trash_path FROM photos_items WHERE user_id = ?1 AND trashed_at IS NOT NULL",
        &[Value::text(uid)],
    )?;
    let gone: Vec<i64> = rows
        .iter()
        .filter(|r| as_opt_text(&r[1]).map(|p| !Path::new(&p).exists()).unwrap_or(true))
        .map(|r| as_int(&r[0]))
        .collect();
    let _ = home;
    library::remove_items(db, uid, &gone)?;
    if !gone.is_empty() {
        crate::search::refresh(db, uid);
    }
    Ok(gone.len())
}

/// Put trashed items back where they were. Returns their new paths.
pub fn restore(db: &Db, uid: &str, home: &Path, ids: &[i64]) -> Result<Vec<String>, AppError> {
    let mut out = Vec::new();
    for id in ids {
        let Some(it) = store::item(db, uid, *id)? else { continue };
        let Some(from) = it.trash_path.clone().filter(|_| it.trashed_at.is_some()) else { continue };
        let from = PathBuf::from(from);
        if !from.exists() {
            library::remove_items(db, uid, &[*id])?;
            continue;
        }
        let original = PathBuf::from(&it.path);
        let dir = original.parent().map(Path::to_path_buf).unwrap_or_else(|| home.to_path_buf());
        // A drive that is not plugged in: back to the home's Pictures.
        let dir = if paths::is_removable(&dir) && !dir.exists() { home.join("Pictures") } else { dir };
        let dest = unique_path(&dir, &it.name);
        move_file(&from, &dest).map_err(|e| AppError::Internal(format!("could not restore {}: {e}", it.name)))?;
        let d = dest.to_string_lossy().into_owned();
        // The original path may have been taken meanwhile by a new file the
        // scan indexed; then the restored copy keeps a fresh name.
        db.execute(
            "UPDATE photos_items SET trashed_at = NULL, trash_path = NULL, path = ?3, folder = ?4, name = ?5 \
             WHERE user_id = ?1 AND id = ?2",
            &[
                Value::text(uid),
                Value::Int(*id),
                Value::text(&d),
                Value::text(dir.to_string_lossy()),
                Value::text(dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
            ],
        )?;
        out.push(paths::display(home, &dest));
    }
    crate::search::refresh(db, uid);
    Ok(out)
}

/// Delete trashed items for good (file and row).
pub fn delete_forever(db: &Db, uid: &str, home: &Path, ids: &[i64]) -> Result<usize, AppError> {
    let _ = home;
    let mut gone = Vec::new();
    for id in ids {
        let Some(it) = store::item(db, uid, *id)? else { continue };
        if it.trashed_at.is_none() {
            continue;
        }
        if let Some(p) = &it.trash_path {
            let _ = std::fs::remove_file(p);
        }
        gone.push(*id);
    }
    library::remove_items(db, uid, &gone)?;
    if !gone.is_empty() {
        crate::search::refresh(db, uid);
    }
    Ok(gone.len())
}

pub fn empty_trash(db: &Db, uid: &str, home: &Path) -> Result<usize, AppError> {
    let ids: Vec<i64> = db
        .query("SELECT id FROM photos_items WHERE user_id = ?1 AND trashed_at IS NOT NULL", &[Value::text(uid)])?
        .iter()
        .map(|r| as_int(&r[0]))
        .collect();
    delete_forever(db, uid, home, &ids)
}

/* ── Rotation ────────────────────────────────────────────────── */

/// Turn a photo by quarter turns (positive: clockwise). Returns whether the
/// file itself was rewritten (lossless EXIF) or only the library's rotation.
pub fn rotate(db: &Db, uid: &str, home: &Path, id: i64, quarter_turns: i64) -> Result<Json, AppError> {
    let it = store::require(db, uid, id)?;
    if it.is_video() {
        return Err(AppError::BadRequest("videos cannot be rotated here".into()));
    }
    if it.trashed_at.is_some() {
        return Err(AppError::BadRequest("restore the photo before rotating it".into()));
    }
    let q = quarter_turns.rem_euclid(4);
    if q == 0 {
        return Ok(json!({ "id": id, "lossless": false }));
    }
    // The thumbnail cache is keyed by the file's mtime: a rewritten JPEG
    // gets new ones, a library rotation is applied after the cache.
    let _ = home;
    let path = PathBuf::from(&it.path);
    if media::is_jpeg(&it.ext) && it.rotation.rem_euclid(360) == 0 {
        let next = meta::rotate_orientation(it.orientation, q);
        let written = meta::write_jpeg_orientation(&path, next).unwrap_or(false);
        if written {
            library::reread(db, uid, id)?;
            return Ok(json!({ "id": id, "lossless": true, "orientation": next }));
        }
    }
    let rotation = (it.rotation + q * 90).rem_euclid(360);
    db.execute(
        "UPDATE photos_items SET rotation = ?3 WHERE user_id = ?1 AND id = ?2",
        &[Value::text(uid), Value::Int(id), Value::Int(rotation)],
    )?;
    Ok(json!({ "id": id, "lossless": false, "rotation": rotation }))
}

/* ── Export ──────────────────────────────────────────────────── */

/// Largest archive built in memory.
pub const EXPORT_LIMIT: u64 = 512 * 1024 * 1024;

/// A stored (not deflated) ZIP of the items' files, names made unique.
pub fn export_zip(items: &[store::Item]) -> Result<Vec<u8>, AppError> {
    use std::io::Write;
    let total: u64 = items.iter().map(|i| i.size.max(0) as u64).sum();
    if total > EXPORT_LIMIT {
        return Err(AppError::BadRequest("too many photos to export at once (over 512 MB)".into()));
    }
    let mut buf = std::io::Cursor::new(Vec::with_capacity(total as usize + 4096));
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::FileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .large_file(total > u32::MAX as u64);
        let mut used = std::collections::HashSet::new();
        for it in items {
            let Ok(bytes) = std::fs::read(it.file_path()) else { continue };
            let mut name = it.name.clone();
            let mut n = 2;
            while !used.insert(name.to_lowercase()) {
                let p = Path::new(&it.name);
                let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
                name = format!("{stem} ({n}){ext}");
                n += 1;
            }
            zip.start_file(name, opts).map_err(|e| AppError::Internal(e.to_string()))?;
            zip.write_all(&bytes)?;
        }
        zip.finish().map_err(|e| AppError::Internal(e.to_string()))?;
    }
    Ok(buf.into_inner())
}

/// Copy items into a folder in the home (export to Files).
pub fn export_to_folder(home: &Path, items: &[store::Item], folder: &str) -> Result<(String, usize), AppError> {
    let dir = paths::resolve_folder(home, folder).map_err(AppError::BadRequest)?;
    std::fs::create_dir_all(&dir)?;
    let mut n = 0;
    for it in items {
        let dest = unique_path(&dir, &it.name);
        if std::fs::copy(it.file_path(), &dest).is_ok() {
            n += 1;
        }
    }
    Ok((paths::display(home, &dir), n))
}

/// Text name of the trash for messages.
pub fn trash_display(home: &Path) -> String {
    paths::display(home, &paths::trash_dir(home))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{fixtures, test_db};

    #[test]
    fn trash_restore_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let db = test_db::open(dir.path());
        let uid = "u-trash";
        fixtures::jpeg(&home.join("Pictures/a.jpg"), 20, 20, None);
        fixtures::jpeg(&home.join("Pictures/b.jpg"), 20, 20, None);
        assert!(library::begin_scan(uid));
        library::scan(&db, uid, &home, false).unwrap();
        let id = |n: &str| as_int(&db.query("SELECT id FROM photos_items WHERE name = ?1", &[Value::text(n)]).unwrap()[0][0]);
        let (a, b) = (id("a.jpg"), id("b.jpg"));
        assert_eq!(trash(&db, uid, &home, &[a, b]).unwrap(), 2);
        assert!(!home.join("Pictures/a.jpg").exists());
        assert!(home.join(".Trash/a.jpg").exists());
        // The scan leaves trashed items alone.
        assert!(library::begin_scan(uid));
        library::scan(&db, uid, &home, false).unwrap();
        let f = store::Filter { view: Some("trash".into()), ..Default::default() };
        assert_eq!(store::count(&db, uid, &f).unwrap(), 2);
        assert_eq!(store::count(&db, uid, &store::Filter::default()).unwrap(), 0);
        assert_eq!(restore(&db, uid, &home, &[a]).unwrap(), vec!["~/Pictures/a.jpg".to_string()]);
        assert!(home.join("Pictures/a.jpg").exists());
        assert_eq!(delete_forever(&db, uid, &home, &[b]).unwrap(), 1);
        assert!(!home.join(".Trash/b.jpg").exists());
        // Files emptied its trash: the row goes.
        trash(&db, uid, &home, &[a]).unwrap();
        std::fs::remove_file(home.join(".Trash/a.jpg")).unwrap();
        assert_eq!(prune_trash(&db, uid, &home).unwrap(), 1);
        assert_eq!(store::summary(&db, uid).unwrap()["trash"], 0);
    }

    #[test]
    fn rotation_is_lossless_for_jpeg_and_stored_for_png() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let db = test_db::open(dir.path());
        let uid = "u-rot";
        fixtures::jpeg(&home.join("Pictures/a.jpg"), 30, 20, None);
        image::RgbImage::new(30, 20).save(home.join("Pictures/b.png")).unwrap();
        assert!(library::begin_scan(uid));
        library::scan(&db, uid, &home, false).unwrap();
        let id = |n: &str| as_int(&db.query("SELECT id FROM photos_items WHERE name = ?1", &[Value::text(n)]).unwrap()[0][0]);
        let r = rotate(&db, uid, &home, id("a.jpg"), 1).unwrap();
        assert_eq!(r["lossless"], true);
        let it = store::require(&db, uid, id("a.jpg")).unwrap();
        assert_eq!(it.orientation, 6);
        assert_eq!(it.shown_size(), (20, 30));
        let r = rotate(&db, uid, &home, id("b.png"), -1).unwrap();
        assert_eq!(r["lossless"], false);
        assert_eq!(store::require(&db, uid, id("b.png")).unwrap().rotation, 270);
    }

    #[test]
    fn export_zips_with_unique_names() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let db = test_db::open(dir.path());
        fixtures::jpeg(&home.join("Pictures/x/a.jpg"), 8, 8, None);
        fixtures::jpeg(&home.join("Pictures/y/a.jpg"), 8, 8, None);
        assert!(library::begin_scan("u-exp"));
        library::scan(&db, "u-exp", &home, false).unwrap();
        let items = store::list_full(&db, "u-exp", &home, &store::Filter::default(), 10).unwrap();
        let bytes = export_zip(&items).unwrap();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        assert_eq!(z.len(), 2);
        let names: Vec<String> = (0..2).map(|i| z.by_index(i).unwrap().name().to_string()).collect();
        assert!(names.contains(&"a.jpg".to_string()) && names.contains(&"a (2).jpg".to_string()));
        let (shown, n) = export_to_folder(&home, &items, "~/Export").unwrap();
        assert_eq!((shown.as_str(), n), ("~/Export", 2));
    }
}
