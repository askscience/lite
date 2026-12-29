//! The files of the home folders: an index with one row per file, refreshed by reading
//! only the folders that changed.

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Folders below this depth are not read.
const DEPTH: usize = 8;
/// Folders that hold a program's own things.
const SKIP: [&str; 7] = ["node_modules", "target", "__pycache__", "venv", "build", "dist", "vendor"];

/// The folders of the home that hold a person's own files.
pub fn roots() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return Vec::new() };
    let conf = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map_or_else(|| home.join(".config"), PathBuf::from);
    let mut v = user_dirs(&std::fs::read_to_string(conf.join("user-dirs.dirs")).unwrap_or_default(), &home);
    if v.is_empty() {
        v = ["Desktop", "Documents", "Downloads", "Pictures", "Videos"].iter().map(|n| home.join(n)).collect();
    }
    v.retain(|p| p.is_dir());
    v
}

/// The folders named in `user-dirs.dirs`, without music and templates. A folder set to
/// the home itself is one that was turned off.
fn user_dirs(text: &str, home: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = text
        .lines()
        .filter_map(|l| {
            let (key, value) = l.trim().strip_prefix("XDG_")?.split_once("_DIR=")?;
            if !matches!(key, "DESKTOP" | "DOCUMENTS" | "DOWNLOAD" | "PICTURES" | "VIDEOS") {
                return None;
            }
            let value = value.trim_matches('"');
            let p = value.strip_prefix("$HOME").map_or_else(|| PathBuf::from(value), |r| home.join(r.trim_start_matches('/')));
            (p != home).then_some(p)
        })
        .collect();
    v.dedup();
    v
}

fn mtime(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

fn text(v: &Value) -> String {
    if let Value::Text(s) = v { s.clone() } else { String::new() }
}

fn int(v: &Value) -> i64 {
    if let Value::Int(n) = v { *n } else { 0 }
}

/// Brings the index up to date with `roots`. Returns whether anything changed. With
/// `all` every folder is read again: an old file written in place changes no folder.
pub fn refresh(db: &Db, roots: &[PathBuf], all: bool) -> Result<bool, AppError> {
    let known: HashMap<String, i64> = db.query("SELECT path, mtime FROM folders", &[])?.iter().map(|r| (text(&r[0]), int(&r[1]))).collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut changed = false;
    db.execute("BEGIN IMMEDIATE", &[])?;
    let r = (|| {
        let mut todo: Vec<(PathBuf, usize)> = roots.iter().map(|r| (r.clone(), 0)).collect();
        while let Some((dir, depth)) = todo.pop() {
            let path = dir.to_string_lossy().into_owned();
            let Ok(meta) = std::fs::metadata(&dir) else { continue };
            if !seen.insert(path.clone()) {
                continue;
            }
            // A folder's time changes when a name comes or goes, not when a file inside
            // is written again: those of the last days are always read.
            let at = mtime(&meta);
            let same = known.get(&path) == Some(&at);
            let mut subs = Vec::new();
            if same && !all && !recent(db, &path)? {
                for r in db.query("SELECT path FROM folders WHERE parent = ?1", &[Value::text(&path)])? {
                    subs.push(PathBuf::from(text(&r[0])));
                }
            } else {
                changed |= read(db, &dir, &path, &mut subs)?;
                let parent = dir.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                db.execute("INSERT INTO folders(path, parent, mtime) VALUES(?1, ?2, ?3) ON CONFLICT(path) DO UPDATE SET mtime = ?3", &[Value::text(&path), Value::text(parent), Value::Int(at)])?;
            }
            if depth < DEPTH {
                todo.extend(subs.into_iter().map(|s| (s, depth + 1)));
            }
        }
        for gone in known.keys().filter(|k| !seen.contains(*k)) {
            changed = true;
            db.execute("DELETE FROM files WHERE dir = ?1", &[Value::text(gone)])?;
            db.execute("DELETE FROM folders WHERE path = ?1", &[Value::text(gone)])?;
        }
        Ok(())
    })();
    db.execute(if r.is_ok() { "COMMIT" } else { "ROLLBACK" }, &[])?;
    r.map(|()| changed)
}

/// Whether a file of this folder was written in the last week.
fn recent(db: &Db, dir: &str) -> Result<bool, AppError> {
    let r = db.query("SELECT 1 FROM files WHERE dir = ?1 AND mtime > strftime('%s','now') - 604800 LIMIT 1", &[Value::text(dir)])?;
    Ok(!r.is_empty())
}

/// Reads one folder into the index; its folders go to `subs`.
fn read(db: &Db, dir: &Path, path: &str, subs: &mut Vec<PathBuf>) -> Result<bool, AppError> {
    let mut old: HashMap<String, i64> = db.query("SELECT name, mtime FROM files WHERE dir = ?1", &[Value::text(path)])?.iter().map(|r| (text(&r[0]), int(&r[1]))).collect();
    let mut changed = false;
    let Ok(entries) = std::fs::read_dir(dir) else { return Ok(false) };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        // `file_type` does not follow links: a link to a folder above cannot go round.
        let Ok(kind) = e.file_type() else { continue };
        if name.starts_with('.') || name.ends_with('~') {
            continue;
        }
        if kind.is_dir() {
            let project = e.path().join(".git").exists();
            if !project && !SKIP.contains(&name.as_str()) {
                subs.push(e.path());
            }
        } else if kind.is_file() {
            let Ok(meta) = e.metadata() else { continue };
            let at = mtime(&meta);
            if old.remove(&name) != Some(at) {
                changed = true;
                db.execute(
                    "INSERT INTO files(path, dir, name, plain, mtime) VALUES(?1, ?2, ?3, ?4, ?5) ON CONFLICT(path) DO UPDATE SET mtime = ?5",
                    &[Value::text(e.path().to_string_lossy()), Value::text(path), Value::text(&name), Value::text(crate::words::plain(&name)), Value::Int(at)],
                )?;
            }
        }
    }
    for name in old.keys() {
        changed = true;
        db.execute("DELETE FROM files WHERE dir = ?1 AND name = ?2", &[Value::text(path), Value::text(name)])?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_what_happens_on_the_disk() {
        let root = std::env::temp_dir().join(format!("lite-thread-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("House/plans")).unwrap();
        std::fs::create_dir_all(root.join("code/.git")).unwrap();
        for f in ["a.txt", ".hidden", "House/plans/roof.pdf", "code/main.rs"] {
            std::fs::write(root.join(f), "x").unwrap();
        }
        std::os::unix::fs::symlink(&root, root.join("House/loop")).unwrap();
        let db = crate::store::memory();
        let names = |db: &Db| db.query("SELECT name FROM files ORDER BY name", &[]).unwrap().iter().map(|r| text(&r[0])).collect::<Vec<_>>();
        let roots = [root.clone()];
        assert!(refresh(&db, &roots, false).unwrap());
        assert_eq!(names(&db), ["a.txt", "roof.pdf"]);
        assert!(!refresh(&db, &roots, false).unwrap());
        std::fs::write(root.join("House/plans/walls.pdf"), "x").unwrap();
        std::fs::remove_file(root.join("a.txt")).unwrap();
        assert!(refresh(&db, &roots, false).unwrap());
        assert_eq!(names(&db), ["roof.pdf", "walls.pdf"]);
        std::fs::remove_dir_all(root.join("House")).unwrap();
        assert!(refresh(&db, &roots, false).unwrap());
        assert!(names(&db).is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_homes_folders() {
        let v = user_dirs("# x\nXDG_DESKTOP_DIR=\"$HOME/Scrivania\"\nXDG_MUSIC_DIR=\"$HOME/Musica\"\nXDG_DOCUMENTS_DIR=\"$HOME/\"\nXDG_DOWNLOAD_DIR=\"/data/dl\"\n", std::path::Path::new("/home/u"));
        assert_eq!(v, [PathBuf::from("/home/u/Scrivania"), PathBuf::from("/data/dl")]);
    }
}
