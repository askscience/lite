//! What lite-pdf keeps on disk, in `~/.local/share/lite/pdf/`:
//!
//! - `recent.json`: the PDFs opened lately, newest first (the window's
//!   Documents menu, the widget and `pdf_list`; LiteAura's `pdf_documents`
//!   rows, which here are the user's own files).
//! - `history/<file key>/`: earlier versions of a file, written before each
//!   save over it (by the window or the assistant), with their labels, so
//!   `pdf_undo` steps back through anyone's change (LiteAura's
//!   `pdf_revisions`, 25 steps). Versions are whole files: at most
//!   [`HISTORY_STEPS`] and [`HISTORY_BYTES`] per file.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

pub const RECENT_MAX: usize = 50;
pub const HISTORY_STEPS: usize = 25;
pub const HISTORY_BYTES: u64 = 128 * 1024 * 1024;

pub fn dir() -> PathBuf {
    lite_core::paths::data_dir("pdf")
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recent {
    pub path: PathBuf,
    pub title: String,
    pub pages: usize,
    /// Unix seconds: when it was last opened or changed.
    pub at: i64,
}

fn recent_file() -> PathBuf {
    dir().join("recent.json")
}

/// The recent PDFs that still exist, newest first.
pub fn recent() -> Vec<Recent> {
    let v: Value = std::fs::read_to_string(recent_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|e| {
                    let path = PathBuf::from(e["path"].as_str()?);
                    path.is_file().then(|| Recent {
                        title: e["title"].as_str().map(str::to_string).unwrap_or_else(|| title_of(&path)),
                        pages: e["pages"].as_u64().unwrap_or(0) as usize,
                        at: e["at"].as_i64().unwrap_or(0),
                        path,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A file's title: its name without `.pdf`.
pub fn title_of(path: &Path) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match name.len().checked_sub(4) {
        Some(i) if name.is_char_boundary(i) && name[i..].eq_ignore_ascii_case(".pdf") => name[..i].to_string(),
        _ => name,
    }
}

/// Puts `path` first in the recent list.
pub fn touch(path: &Path, pages: usize) {
    let mut list = recent();
    list.retain(|r| r.path != path);
    list.insert(0, Recent { path: path.to_path_buf(), title: title_of(path), pages, at: now() });
    list.truncate(RECENT_MAX);
    save_recent(&list);
}

/// Drops `path` from the recent list.
pub fn forget(path: &Path) {
    let mut list = recent();
    list.retain(|r| r.path != path);
    save_recent(&list);
}

fn save_recent(list: &[Recent]) {
    let v: Vec<Value> = list.iter().map(|r| json!({ "path": r.path.to_string_lossy(), "title": r.title, "pages": r.pages, "at": r.at })).collect();
    let _ = std::fs::create_dir_all(dir());
    let _ = lite_core::paths::write_atomic(&recent_file(), Value::Array(v).to_string().as_bytes());
}

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// Moves `path` to the user's Trash (the freedesktop layout in
/// `~/.local/share/Trash`, with its `.trashinfo`), so it can be put back.
pub fn trash(path: &Path) -> std::io::Result<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/share")).join("Trash");
    let (files, info) = (base.join("files"), base.join("info"));
    std::fs::create_dir_all(&files)?;
    std::fs::create_dir_all(&info)?;
    let abs = std::fs::canonicalize(path)?;
    let name = abs.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file.pdf".into());
    let (stem, ext) = match name.rsplit_once('.') {
        Some((a, b)) if !a.is_empty() => (a.to_string(), format!(".{b}")),
        _ => (name.clone(), String::new()),
    };
    let mut n = 1;
    let mut target = name.clone();
    while files.join(&target).exists() || info.join(format!("{target}.trashinfo")).exists() {
        n += 1;
        target = format!("{stem}.{n}{ext}");
    }
    let date = {
        let out = std::process::Command::new("date").arg("+%Y-%m-%dT%H:%M:%S").output().ok();
        out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
    };
    let enc: String = abs.to_string_lossy().bytes().map(|b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    std::fs::write(info.join(format!("{target}.trashinfo")), format!("[Trash Info]\nPath={enc}\nDeletionDate={date}\n"))?;
    let dest = files.join(&target);
    if let Err(e) = std::fs::rename(&abs, &dest) {
        let _ = std::fs::remove_file(info.join(format!("{target}.trashinfo")));
        return Err(e);
    }
    Ok(dest)
}

/* ── History ──────────────────────────────────────────────────── */

/// The history folder of a file (FNV-1a of its path).
fn history_dir(path: &Path) -> PathBuf {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.to_string_lossy().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    dir().join("history").join(format!("{h:016x}"))
}

/// The log: `{ "undo": [{file, label}], "redo": [...] }`, oldest first.
fn log(dir: &Path) -> Value {
    std::fs::read_to_string(dir.join("log.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| json!({ "undo": [], "redo": [] }))
}

fn write_log(dir: &Path, v: &Value) -> std::io::Result<()> {
    lite_core::paths::write_atomic(&dir.join("log.json"), v.to_string().as_bytes())
}

fn new_name(dir: &Path) -> String {
    let n = std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0);
    format!("{}-{n}.pdf", now())
}

fn drop_files(dir: &Path, list: &[Value]) {
    for e in list {
        if let Some(f) = e["file"].as_str() {
            let _ = std::fs::remove_file(dir.join(f));
        }
    }
}

/// Keeps the file's present content as an undo step labelled `label`, before
/// it is replaced; forgets the redo steps.
pub fn record(path: &Path, label: &str) -> std::io::Result<()> {
    let Ok(old) = std::fs::read(path) else { return Ok(()) };
    let dir = history_dir(path);
    std::fs::create_dir_all(&dir)?;
    let mut log = log(&dir);
    let name = new_name(&dir);
    std::fs::write(dir.join(&name), &old)?;
    let mut undo = log["undo"].as_array().cloned().unwrap_or_default();
    undo.push(json!({ "file": name, "label": label }));
    // Bounded by steps and by bytes, the oldest going first.
    let size = |e: &Value| e["file"].as_str().and_then(|f| std::fs::metadata(dir.join(f)).ok()).map_or(0, |m| m.len());
    while undo.len() > HISTORY_STEPS || (undo.len() > 1 && undo.iter().map(size).sum::<u64>() > HISTORY_BYTES) {
        let e = undo.remove(0);
        drop_files(&dir, &[e]);
    }
    drop_files(&dir, log["redo"].as_array().map(Vec::as_slice).unwrap_or(&[]));
    log["undo"] = Value::Array(undo);
    log["redo"] = json!([]);
    write_log(&dir, &log)
}

/// Steps the file back (or forward with `redo`) one version: the step's label.
pub fn step(path: &Path, redo: bool) -> Result<String, String> {
    let dir = history_dir(path);
    let mut log = log(&dir);
    let (from, to) = if redo { ("redo", "undo") } else { ("undo", "redo") };
    let mut src = log[from].as_array().cloned().unwrap_or_default();
    let Some(e) = src.pop() else {
        return Err(if redo { "Nothing to redo".into() } else { "Nothing to undo".into() });
    };
    let label = e["label"].as_str().unwrap_or("edit").to_string();
    let file = dir.join(e["file"].as_str().unwrap_or_default());
    let bytes = std::fs::read(&file).map_err(|e| e.to_string())?;
    // The present content becomes the opposite step.
    let name = new_name(&dir);
    if let Ok(cur) = std::fs::read(path) {
        std::fs::write(dir.join(&name), cur).map_err(|e| e.to_string())?;
        let mut dst = log[to].as_array().cloned().unwrap_or_default();
        dst.push(json!({ "file": name, "label": label }));
        log[to] = Value::Array(dst);
    }
    lite_core::paths::write_atomic(path, &bytes).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&file);
    log[from] = Value::Array(src);
    write_log(&dir, &log).map_err(|e| e.to_string())?;
    Ok(label)
}

/// Writes a PDF over `path` (atomically), keeping what was there as a step.
pub fn write_pdf(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_labelled(path, bytes, "save")
}

pub fn write_labelled(path: &Path, bytes: &[u8], label: &str) -> std::io::Result<()> {
    if path.is_file() {
        record(path, label)?;
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    lite_core::paths::write_atomic(path, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        assert_eq!(title_of(Path::new("/a/Report.PDF")), "Report");
        assert_eq!(title_of(Path::new("/a/notes")), "notes");
    }

    #[test]
    fn history_steps_back_and_forth() {
        let home = std::env::temp_dir().join(format!("lite-pdf-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("XDG_DATA_HOME", home.join("data"));
        let f = home.join("a.pdf");
        std::fs::write(&f, b"one").unwrap();
        write_labelled(&f, b"two", "rotate").unwrap();
        write_labelled(&f, b"three", "watermark").unwrap();
        assert_eq!(step(&f, false).unwrap(), "watermark");
        assert_eq!(std::fs::read(&f).unwrap(), b"two");
        assert_eq!(step(&f, false).unwrap(), "rotate");
        assert_eq!(std::fs::read(&f).unwrap(), b"one");
        assert!(step(&f, false).is_err());
        assert_eq!(step(&f, true).unwrap(), "rotate");
        assert_eq!(std::fs::read(&f).unwrap(), b"two");
        // A new change forgets the redo steps.
        write_labelled(&f, b"four", "note").unwrap();
        assert!(step(&f, true).is_err());
        touch(&f, 3);
        assert_eq!(recent()[0].pages, 3);
        forget(&f);
        assert!(recent().is_empty());
        let gone = trash(&f).unwrap();
        assert!(!f.exists() && gone.is_file());
        let info = std::fs::read_to_string(home.join("data/Trash/info/a.pdf.trashinfo")).unwrap();
        assert!(info.contains("Path=/") && info.contains("a.pdf"));
        let _ = std::fs::remove_dir_all(&home);
    }
}
