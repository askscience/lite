//! What LiteAura's routes did around the core, shared by the Files window and
//! its MCP server: archives (extract, compress, list), bookmarks with their
//! `exists` flag, name checks, and a way to run the async helpers from
//! synchronous code ([`block_on`]).
//!
//! Ported from `plugins/files/src/routes.rs` (`extract_archive`,
//! `compress_paths`, `list_archive`, `bookmarks_json`, `bookmark_path`,
//! `clean_name`, `require_dir`); the JSON is the same.

use std::cell::RefCell;
use std::future::Future;
use std::path::{Path, PathBuf};

use lite_compat::db::Db;
use lite_compat::errors::AppError;
use serde_json::{json, Value};

use crate::{archive, bookmarks, fs_util};

thread_local! {
    static RT: RefCell<Option<tokio::runtime::Runtime>> = const { RefCell::new(None) };
}

/// Runs `fut` to completion on this thread's small current-thread runtime
/// (made on first use, kept for the thread's life). The core's file helpers
/// are async (they came from a server); the window and the MCP server are not.
pub fn block_on<F: Future>(fut: F) -> F::Output {
    RT.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
            *slot = Some(rt);
        }
        slot.as_ref().map(|rt| rt.block_on(fut)).expect("runtime")
    })
}

/// A folder that exists, or the error the routes gave.
pub async fn require_dir(path: &Path) -> Result<(), AppError> {
    let meta = tokio::fs::metadata(path).await.map_err(|_| AppError::NotFound("folder not found".into()))?;
    if !meta.is_dir() {
        return Err(AppError::BadRequest("not a folder".into()));
    }
    Ok(())
}

/// A leaf name: no separators, no NUL, not `.` or `..`.
pub fn clean_name(name: &str) -> Result<String, AppError> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." {
        return Err(AppError::BadRequest("invalid name".into()));
    }
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err(AppError::BadRequest("name may not contain separators".into()));
    }
    Ok(name.to_string())
}

/// An archive path: it must be an existing regular file.
pub async fn archive_file(home: &Path, rel: &str) -> Result<PathBuf, AppError> {
    if rel.trim().is_empty() {
        return Err(AppError::BadRequest("path required".into()));
    }
    let path = fs_util::resolve(home, rel).await?;
    let meta = tokio::fs::metadata(&path).await.map_err(|_| AppError::NotFound("archive not found".into()))?;
    if !meta.is_file() {
        return Err(AppError::BadRequest("not a file".into()));
    }
    Ok(path)
}

/// Extracts an archive into `to` (or the folder it is in), in a new folder:
/// `{path, files, dirs, bytes, skipped}`.
pub async fn extract_archive(home: &Path, rel: &str, to: Option<&str>) -> Result<Value, AppError> {
    let file = archive_file(home, rel).await?;
    let into = match to.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => {
            let dir = fs_util::resolve(home, t).await?;
            tokio::fs::create_dir_all(&dir).await?;
            dir
        }
        None => file.parent().map(Path::to_path_buf).unwrap_or_else(|| home.to_path_buf()),
    };
    if fs_util::is_in_trash(&fs_util::rel_display(home, &into)) {
        return Err(AppError::BadRequest("cannot extract into the trash".into()));
    }
    let out = archive::run(move || archive::extract(&file, &into)).await?;
    Ok(json!({
        "path": fs_util::rel_display(home, &out.dest),
        "files": out.files,
        "dirs": out.dirs,
        "bytes": out.bytes,
        "skipped": out.skipped,
    }))
}

/// Packs `paths` into a new archive beside the first (or in `to`), never
/// overwriting: `{path, format, files, dirs, bytes, size, skipped}`.
pub async fn compress_paths(home: &Path, paths: &[String], name: Option<&str>, format: Option<&str>, to: Option<&str>) -> Result<Value, AppError> {
    let format = match format.map(str::trim).filter(|f| !f.is_empty()) {
        Some(f) => archive::Format::parse(f).ok_or_else(|| AppError::BadRequest("format must be zip, tar or tar.gz".into()))?,
        None => archive::Format::Zip,
    };
    let mut sources = Vec::new();
    for rel in paths.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
        let path = fs_util::resolve(home, rel).await?;
        if path == home {
            return Err(AppError::BadRequest("cannot archive the home folder itself".into()));
        }
        if tokio::fs::symlink_metadata(&path).await.is_err() {
            return Err(AppError::NotFound(format!("{rel} not found")));
        }
        sources.push(path);
    }
    if sources.is_empty() {
        return Err(AppError::BadRequest("paths required".into()));
    }
    let dir = match to.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => {
            let dir = fs_util::resolve(home, t).await?;
            require_dir(&dir).await?;
            dir
        }
        None => sources[0].parent().map(Path::to_path_buf).unwrap_or_else(|| home.to_path_buf()),
    };
    let ext = format.extension();
    let base = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => {
            let n = clean_name(n)?;
            if archive::Format::from_name(&n) == Some(format) {
                n
            } else {
                format!("{n}.{ext}")
            }
        }
        None if sources.len() == 1 => {
            let own = sources[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            format!("{own}.{ext}")
        }
        None => format!("Archive.{ext}"),
    };
    let out = archive::run(move || {
        let dest = archive::free_path(&dir, &base);
        archive::create(&sources, &dest, format)
    })
    .await?;
    Ok(json!({
        "path": fs_util::rel_display(home, &out.path),
        "format": format,
        "files": out.files,
        "dirs": out.dirs,
        "bytes": out.bytes,
        "size": out.size,
        "skipped": out.skipped,
    }))
}

/// An archive's contents, read only:
/// `{path, format, entries, total_entries, total_size, truncated}`.
pub async fn list_archive(home: &Path, rel: &str) -> Result<Value, AppError> {
    let file = archive_file(home, rel).await?;
    let display = fs_util::rel_display(home, &file);
    let listing = archive::run(move || archive::list(&file)).await?;
    Ok(json!({
        "path": display,
        "format": listing.format,
        "entries": listing.entries,
        "total_entries": listing.total_entries,
        "total_size": listing.total_size,
        "truncated": listing.truncated,
    }))
}

/// The bookmarks with an `exists` flag (a folder may have gone since):
/// `{bookmarks: [{path, name, exists}]}`.
pub async fn bookmarks_json(db: &Db, owner: &str, home: &Path) -> Result<Value, AppError> {
    let mut out = Vec::new();
    for b in bookmarks::list(db, owner)? {
        let exists = match fs_util::resolve(home, &b.path).await {
            Ok(p) => tokio::fs::metadata(&p).await.map(|m| m.is_dir()).unwrap_or(false),
            Err(_) => false,
        };
        out.push(json!({ "path": b.path, "name": b.name, "exists": exists }));
    }
    Ok(json!({ "bookmarks": out }))
}

/// Checks a folder to bookmark and returns its canonical home-relative path.
pub async fn bookmark_path(home: &Path, rel: &str) -> Result<String, AppError> {
    let dir = fs_util::resolve(home, rel).await?;
    require_dir(&dir).await?;
    Ok(fs_util::rel_display(home, &dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(tag: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!("lite-files-actions-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("Documents")).unwrap();
        home
    }

    #[test]
    fn names_are_checked() {
        assert_eq!(clean_name("  a.txt ").unwrap(), "a.txt");
        for bad in ["", ".", "..", "a/b", "a\\b", "a\0b"] {
            assert!(clean_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn compress_then_extract_round_trip() {
        let home = temp_home("zip");
        std::fs::write(home.join("Documents/a.txt"), b"hello").unwrap();
        std::fs::write(home.join("Documents/b.txt"), b"world").unwrap();
        let made = block_on(compress_paths(&home, &["Documents/a.txt".into(), "Documents/b.txt".into()], None, None, None)).unwrap();
        assert_eq!(made["path"], "Documents/Archive.zip");
        assert_eq!(made["files"], 2);
        // Never overwrites: the second archive gets a number.
        let again = block_on(compress_paths(&home, &["Documents/a.txt".into()], Some("Archive"), Some("zip"), None)).unwrap();
        assert_eq!(again["path"], "Documents/Archive 2.zip");
        let listed = block_on(list_archive(&home, "Documents/Archive.zip")).unwrap();
        assert_eq!(listed["total_entries"], 2);
        let out = block_on(extract_archive(&home, "Documents/Archive.zip", None)).unwrap();
        let dir = home.join(out["path"].as_str().unwrap());
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"hello");
        assert!(block_on(extract_archive(&home, "Documents/Archive.zip", Some(".Trash"))).is_err());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn bookmarks_know_missing_folders() {
        let home = temp_home("bm");
        let db = Db::open("sqlite::memory:").unwrap();
        db.migrate(crate::MIGRATIONS).unwrap();
        let path = block_on(bookmark_path(&home, "./Documents")).unwrap();
        assert_eq!(path, "Documents");
        bookmarks::add(&db, "local", &path, "").unwrap();
        bookmarks::add(&db, "local", "Gone", "").unwrap();
        let v = block_on(bookmarks_json(&db, "local", &home)).unwrap();
        assert_eq!(v["bookmarks"][0], json!({"path": "Documents", "name": "Documents", "exists": true}));
        assert_eq!(v["bookmarks"][1]["exists"], false);
        assert!(block_on(bookmark_path(&home, "Nope")).is_err());
        let _ = std::fs::remove_dir_all(&home);
    }
}
