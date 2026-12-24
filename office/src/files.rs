//! The files a document app keeps track of, in `~/.local/share/lite/<app>/`:
//!
//! - `recent.json`: the documents opened lately, newest first (the documents
//!   menu, the widget and the assistant's list; LiteAura kept them in a table).
//! - `pages/`: a picture of the first page of each of them.
//! - `versions/<file key>/`: the file as it was before each save over it, at
//!   most [`VERSIONS`] and [`VERSION_BYTES`].
//! - `recovery/`: a copy of unsaved work, written while the user types and
//!   removed on save or on a clean close.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lite_ui::tiny_skia::Pixmap;
use serde_json::{json, Value};

pub const RECENT_MAX: usize = 50;
pub const VERSIONS: usize = 8;
pub const VERSION_BYTES: u64 = 64 * 1024 * 1024;

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

pub fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).ok()?.modified().ok()
}

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// The user's documents folder (made when missing).
pub fn documents() -> PathBuf {
    let named = std::fs::read_to_string(home().join(".config/user-dirs.dirs")).ok().and_then(|s| {
        let l = s.lines().find(|l| l.starts_with("XDG_DOCUMENTS_DIR="))?;
        let v = l.split_once('=')?.1.trim().trim_matches('"').replace("$HOME", &home().to_string_lossy());
        Some(PathBuf::from(v))
    });
    let d = std::env::var_os("XDG_DOCUMENTS_DIR").map(PathBuf::from).or(named).unwrap_or_else(|| home().join("Documents"));
    let _ = std::fs::create_dir_all(&d);
    if d.is_dir() {
        d
    } else {
        home()
    }
}

/// A path given by an assistant, which must lie in the user's home.
pub fn in_home(name: &str) -> Result<PathBuf, String> {
    let home = home();
    let p = match name.trim().strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => home.join(name.trim()),
    };
    // What exists of it, links followed, must be inside.
    let mut base = p.clone();
    while !base.exists() {
        base = base.parent().map(Path::to_path_buf).unwrap_or_default();
    }
    let real = std::fs::canonicalize(&base).map_err(|e| e.to_string())?;
    let root = std::fs::canonicalize(&home).unwrap_or(home);
    if real.starts_with(&root) && !p.components().any(|c| c == std::path::Component::ParentDir) {
        Ok(p)
    } else {
        Err(format!("{name} is outside the home folder"))
    }
}

/// A file's title: its name without the extension.
pub fn title_of(path: &Path) -> String {
    path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The lower case extension.
pub fn ext_of(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// A title as a file name.
pub fn file_name(title: &str, ext: &str) -> String {
    let s: String = title.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c }).take(80).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_matches('.').trim();
    format!("{}.{ext}", if s.is_empty() { "document" } else { s })
}

/// `dir/name`, numbered when it is taken.
pub fn free_path(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    (2..).map(|n| dir.join(format!("{stem} {n}.{ext}"))).find(|p| !p.exists()).unwrap_or(p)
}

/// How long after a change the recovery copy is written, when the last one took
/// `last`: 5 seconds, or more for a document that is slow to write, so that the
/// copies take at most a twentieth of one processor. Never more than a minute.
pub fn recovery_after(last: Duration) -> Duration {
    (last * 20).clamp(Duration::from_secs(5), Duration::from_secs(60))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recent {
    pub path: PathBuf,
    pub title: String,
    /// Unix seconds: when it was last opened or changed here.
    pub at: i64,
}

/// One app's files.
#[derive(Clone, Copy, Debug)]
pub struct Store {
    /// The folder under `~/.local/share/lite/`.
    pub app: &'static str,
}

impl Store {
    pub fn dir(&self) -> PathBuf {
        lite_core::paths::data_dir(self.app)
    }

    fn flags_file(&self) -> PathBuf {
        self.dir().join("view.json")
    }

    /// A switch of the app's window, kept from one start to the next.
    pub fn flag(&self, name: &str, or: bool) -> bool {
        std::fs::read_to_string(self.flags_file()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()?.get(name)?.as_bool()).unwrap_or(or)
    }

    pub fn set_flag(&self, name: &str, on: bool) {
        let mut v = std::fs::read_to_string(self.flags_file()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
        v[name] = json!(on);
        let _ = std::fs::create_dir_all(self.dir());
        let _ = lite_core::paths::write_atomic(&self.flags_file(), v.to_string().as_bytes());
    }

    fn recent_file(&self) -> PathBuf {
        self.dir().join("recent.json")
    }

    /// The recent documents that still exist, newest first.
    pub fn recent(&self) -> Vec<Recent> {
        let v: Value = std::fs::read_to_string(self.recent_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        let one = |e: &Value| {
            let path = PathBuf::from(e["path"].as_str()?);
            path.is_file().then(|| Recent { title: title_of(&path), at: e["at"].as_i64().unwrap_or(0), path })
        };
        v.as_array().map(|a| a.iter().filter_map(one).collect()).unwrap_or_default()
    }

    fn save_recent(&self, list: &[Recent]) {
        let v: Vec<Value> = list.iter().map(|r| json!({ "path": r.path.to_string_lossy(), "at": r.at })).collect();
        let _ = std::fs::create_dir_all(self.dir());
        let _ = lite_core::paths::write_atomic(&self.recent_file(), Value::Array(v).to_string().as_bytes());
    }

    /// Puts `path` first in the recent list.
    pub fn touch(&self, path: &Path) {
        let mut list = self.recent();
        list.retain(|r| r.path != path);
        list.insert(0, Recent { path: path.to_path_buf(), title: title_of(path), at: now() });
        list.truncate(RECENT_MAX);
        self.save_recent(&list);
    }

    pub fn forget(&self, path: &Path) {
        let mut list = self.recent();
        list.retain(|r| r.path != path);
        self.save_recent(&list);
    }

    /// The document an assistant's tool means: a path (`~/` and home-relative ones
    /// too) or the title of a recent one; without a name, the latest.
    pub fn target(&self, name: Option<&str>) -> Result<PathBuf, String> {
        let recent = self.recent();
        let Some(name) = name.map(str::trim).filter(|s| !s.is_empty()) else {
            return recent.first().map(|r| r.path.clone()).ok_or_else(|| "No document yet: create one first".to_string());
        };
        if let Some(r) = recent.iter().find(|r| r.title.eq_ignore_ascii_case(name)) {
            return Ok(r.path.clone());
        }
        let p = in_home(name)?;
        if p.is_file() {
            Ok(p)
        } else {
            Err(format!("Document not found: {name}"))
        }
    }

    /// Writes a document in one step (a temporary file, then a rename), after
    /// putting the file it replaces among its versions.
    pub fn write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        // A link is followed: the file it names is replaced, not the link.
        let path = &std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Ok(old) = std::fs::read(path) {
            if old == bytes {
                return Ok(());
            }
            self.keep_version(path, &old)?;
        } else if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let mode = std::fs::metadata(path).ok().map(|m| m.permissions());
        lite_core::paths::write_atomic(path, bytes)?;
        if let Some(m) = mode {
            let _ = std::fs::set_permissions(path, m);
        }
        Ok(())
    }

    /// The first page of `path` as a picture, for the start page and the widget: drawn by
    /// `draw` once for each state of the file and kept beside the recent list, readable
    /// by the user alone. Slow: for a thread. A document with a password has none.
    pub fn page_picture(&self, path: &Path, draw: fn(&Path) -> Option<Pixmap>) -> Option<Pixmap> {
        page_picture(&self.dir().join("pages"), path, draw)
    }

    fn version_dir(&self, path: &Path) -> PathBuf {
        self.dir().join("versions").join(key(path))
    }

    fn keep_version(&self, path: &Path, old: &[u8]) -> std::io::Result<()> {
        if old.len() as u64 > VERSION_BYTES {
            return Ok(());
        }
        let dir = self.version_dir(path);
        std::fs::create_dir_all(&dir)?;
        let millis = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
        std::fs::write(dir.join(format!("{millis:015}.{}", ext_of(path))), old)?;
        let mut list = self.versions(path);
        let size = |p: &PathBuf| std::fs::metadata(p).map_or(0, |m| m.len());
        while list.len() > VERSIONS || (list.len() > 1 && list.iter().map(size).sum::<u64>() > VERSION_BYTES) {
            let _ = std::fs::remove_file(list.remove(0));
        }
        Ok(())
    }

    /// The versions kept of `path`, oldest first.
    pub fn versions(&self, path: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(self.version_dir(path)).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        v.sort();
        v
    }

    fn recovery_dir(&self) -> PathBuf {
        self.dir().join("recovery")
    }

    /// Writes the recovery copy of the document `slot` names (its path, or an
    /// untitled one's own name): the bytes and what they are a copy of.
    pub fn write_recovery(&self, slot: &str, path: Option<&Path>, title: &str, ext: &str, bytes: &[u8]) {
        let dir = self.recovery_dir();
        let _ = std::fs::create_dir_all(&dir);
        let k = key(Path::new(slot));
        let _ = lite_core::paths::write_atomic(&dir.join(format!("{k}.{ext}")), bytes);
        let info = json!({ "file": format!("{k}.{ext}"), "path": path.map(|p| p.to_string_lossy()), "title": title, "at": now(), "pid": std::process::id() });
        let _ = lite_core::paths::write_atomic(&dir.join(format!("{k}.json")), info.to_string().as_bytes());
    }

    pub fn drop_recovery(&self, slot: &str) {
        self.drop_key(&key(Path::new(slot)));
    }

    fn drop_key(&self, k: &str) {
        for e in std::fs::read_dir(self.recovery_dir()).into_iter().flatten().flatten() {
            if e.path().file_stem().is_some_and(|s| s.to_string_lossy() == k) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }

    /// Unsaved work left by a process that is gone: the newest first.
    pub fn recoverable(&self) -> Vec<Recovery> {
        let dir = self.recovery_dir();
        let mut out = Vec::new();
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if ext_of(&e.path()) != "json" {
                continue;
            }
            let Some(v) = std::fs::read_to_string(e.path()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) else { continue };
            let pid = v["pid"].as_u64().unwrap_or(0);
            if pid != std::process::id() as u64 && running(pid, self.app) {
                continue;
            }
            let file = dir.join(v["file"].as_str().unwrap_or_default());
            if file.is_file() {
                out.push(Recovery { key: title_of(&e.path()), file, path: v["path"].as_str().map(PathBuf::from), title: v["title"].as_str().unwrap_or_default().to_string(), at: v["at"].as_i64().unwrap_or(0) });
            }
        }
        out.sort_by_key(|r| -r.at);
        out
    }

    pub fn drop_recovered(&self, r: &Recovery) {
        self.drop_key(&r.key);
    }
}

/// Unsaved work found at start.
#[derive(Clone, Debug, PartialEq)]
pub struct Recovery {
    key: String,
    pub file: PathBuf,
    /// The document it is a copy of (`None`: it was never saved).
    pub path: Option<PathBuf>,
    pub title: String,
    pub at: i64,
}

fn running(pid: u64, app: &str) -> bool {
    pid != 0 && std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.contains(app))
}

/// [`Store::page_picture`] in the folder `dir`.
fn page_picture(dir: &Path, path: &Path, draw: fn(&Path) -> Option<Pixmap>) -> Option<Pixmap> {
    let meta = std::fs::metadata(path).ok()?;
    let at = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    let own = format!("{}-", key(path));
    let file = dir.join(format!("{own}{at}-{}.png", meta.len()));
    // Until there is a picture the file holds a mark for each time it was begun: what ends
    // the program, or cannot be drawn, is not tried at every start.
    const TRIES: usize = 2;
    let mut tries = 0;
    if let Ok(b) = std::fs::read(&file) {
        if b.iter().any(|c| *c != b'.') {
            return Pixmap::decode_png(&b).ok();
        }
        tries = b.len();
        if tries >= TRIES {
            return None;
        }
    }
    // The pictures of what the file was before go, whether it can be drawn or not.
    let mut kept: Vec<(SystemTime, PathBuf)> = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with(&own) {
            let _ = std::fs::remove_file(e.path());
        } else {
            kept.push((e.metadata().and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH), e.path()));
        }
    }
    if kept.len() > RECENT_MAX {
        kept.sort();
        kept[..kept.len() - RECENT_MAX].iter().for_each(|k| _ = std::fs::remove_file(&k.1));
    }
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).ok()?;
    std::fs::write(&file, &b".."[..tries + 1]).ok()?;
    // Text layout goes deep in nested tables.
    let from = path.to_path_buf();
    let pm = std::thread::Builder::new().stack_size(8 << 20).spawn(move || draw(&from)).ok()?.join().ok().flatten();
    let _ = match pm.as_ref().and_then(|p| p.encode_png().ok()) {
        Some(png) => lite_core::paths::write_atomic(&file, &png),
        None => std::fs::write(&file, [b'.'; TRIES]),
    };
    pm
}

/// FNV-1a of a path, as a file name.
fn key(path: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.to_string_lossy().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Moves `path` to the user's Trash (the freedesktop layout), so it can be put back.
pub fn trash(path: &Path) -> std::io::Result<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/share")).join("Trash");
    let (files, info) = (base.join("files"), base.join("info"));
    std::fs::create_dir_all(&files)?;
    std::fs::create_dir_all(&info)?;
    let abs = std::fs::canonicalize(path)?;
    let name = abs.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut dest = free_path(&files, &name);
    while info.join(format!("{}.trashinfo", dest.file_name().unwrap_or_default().to_string_lossy())).exists() {
        dest = files.join(format!("{}-{name}", now()));
    }
    let enc: String = abs.to_string_lossy().bytes().map(|b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let i = info.join(format!("{}.trashinfo", dest.file_name().unwrap_or_default().to_string_lossy()));
    std::fs::write(&i, format!("[Trash Info]\nPath={enc}\nDeletionDate={}\n", local_time(now(), "%Y-%m-%dT%H:%M:%S")))?;
    if let Err(e) = std::fs::rename(&abs, &dest) {
        // Another file system: copy, then remove.
        if std::fs::copy(&abs, &dest).is_err() {
            let _ = std::fs::remove_file(i);
            return Err(e);
        }
        std::fs::remove_file(&abs)?;
    }
    Ok(dest)
}

/// What a document may open: nothing that could be a program.
const OPENS: &[&str] = &[
    "ods", "odt", "odp", "odg", "xlsx", "xls", "docx", "doc", "pptx", "ppt", "csv", "tsv", "rtf", "txt", "md", "pdf", "epub", "png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "tif",
    "tiff", "mp3", "ogg", "oga", "opus", "flac", "wav", "m4a", "mp4", "m4v", "webm", "mkv", "ogv", "mov",
];

/// What a link in the document at `beside` leads to: a web or mail address as it is, a
/// file that is there (`report.pdf`, `file:///...`) when it is a document, a picture,
/// a sound or a film.
pub fn linked(target: &str, beside: Option<&Path>) -> Option<PathBuf> {
    let target = target.trim();
    let low = target.to_ascii_lowercase();
    if ["http://", "https://", "mailto:"].iter().any(|s| low.starts_with(s)) {
        return Some(target.into());
    }
    // A place in the file is the file.
    let p = target.split('#').next()?;
    let p = if low.starts_with("file://") { &p[7..] } else { p };
    let mut bytes = Vec::new();
    let mut rest = p.as_bytes();
    while let [b, tail @ ..] = rest {
        let code = (*b == b'%').then(|| std::str::from_utf8(tail.get(..2)?).ok().and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        bytes.push(code.unwrap_or(*b));
        rest = if code.is_some() { &tail[2..] } else { tail };
    }
    let p = String::from_utf8(bytes).ok()?.replace('\\', "/");
    let p = beside.and_then(Path::parent).unwrap_or(Path::new("/")).join(p);
    // Behind a symbolic link is what counts.
    let p = std::fs::canonicalize(p).ok()?;
    (p.is_file() && OPENS.contains(&ext_of(&p).as_str())).then_some(p)
}

/// Opens a link of a document with the user's program for it; false when there is
/// nothing to open ([`linked`]).
pub fn open_link(target: &str, beside: Option<&Path>) -> bool {
    let Some(p) = linked(target, beside) else { return false };
    lite_core::open::later(p.to_string_lossy());
    true
}

/// A time in the local zone, formatted by strftime.
pub fn local_time(secs: i64, format: &str) -> String {
    let t = secs as _;
    let Ok(f) = std::ffi::CString::new(format) else { return String::new() };
    let mut buf = [0u8; 128];
    // SAFETY: localtime_r and strftime write only into the buffers given, whose sizes they get.
    let n = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return String::new();
        }
        libc::strftime(buf.as_mut_ptr() as *mut libc::c_char, buf.len(), f.as_ptr(), &tm)
    };
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

/// Gives freed heap pages back to the system (glibc keeps them).
pub fn trim_heap() {
    #[cfg(target_env = "gnu")]
    // SAFETY: malloc_trim only walks glibc's own arenas.
    unsafe {
        libc::malloc_trim(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(file_name("  A/B: report. ", "odt"), "A B report.odt");
        assert_eq!(file_name("///", "ods"), "document.ods");
        assert_eq!(title_of(Path::new("/x/Two words.tar.odt")), "Two words.tar");
        assert_eq!(ext_of(Path::new("/x/A.ODT")), "odt");
    }

    #[test]
    fn links_open_no_programs() {
        let d = std::env::temp_dir().join(format!("lite-links-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        for n in ["a b.pdf", "run.sh", "x.desktop"] {
            std::fs::write(d.join(n), "").unwrap();
        }
        let _ = std::os::unix::fs::symlink(d.join("run.sh"), d.join("fake.pdf"));
        let me = d.join("me.ods");
        let to = |s: &str| linked(s, Some(&me)).and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned()));
        for s in ["a b.pdf", "a%20b.pdf#page=2", &format!("file://{}/a%20b.pdf", d.display())] {
            assert_eq!(to(s).as_deref(), Some("a b.pdf"), "{s}");
        }
        for s in ["run.sh", "x.desktop", "fake.pdf", "gone.pdf", "", "javascript:alert(1)", "-x"] {
            assert_eq!(to(s), None, "{s}");
        }
        assert_eq!(linked("https://example.org/a#b", None), Some("https://example.org/a#b".into()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn write_keeps_versions_recent_and_recovery() {
        let home = std::env::temp_dir().join(format!("lite-office-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("XDG_DATA_HOME", home.join("data"));
        let st = Store { app: "office-test" };
        let f = home.join("a.odt");
        st.write(&f, b"0").unwrap();
        assert!(st.versions(&f).is_empty());
        for i in 1..12u8 {
            st.write(&f, &[i]).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        st.write(&f, &[11]).unwrap();
        let v = st.versions(&f);
        assert_eq!(v.len(), VERSIONS);
        assert_eq!(std::fs::read(v.last().unwrap()).unwrap(), [10]);
        // A symbolic link stays one.
        let l = home.join("l.odt");
        std::os::unix::fs::symlink(&f, &l).unwrap();
        st.write(&l, b"z").unwrap();
        assert!(std::fs::symlink_metadata(&l).unwrap().is_symlink());
        assert_eq!(std::fs::read(&f).unwrap(), b"z");
        st.touch(&f);
        st.touch(&l);
        st.touch(&f);
        assert_eq!(st.recent().iter().map(|r| r.path.clone()).collect::<Vec<_>>(), [f.clone(), l.clone()]);
        assert_eq!(st.target(None).unwrap(), f);
        assert_eq!(st.target(Some("L")).unwrap(), l);
        assert!(st.target(Some("nothing here")).is_err());
        st.forget(&l);
        assert_eq!(st.recent().len(), 1);
        st.write_recovery("untitled-1", None, "Letter", "odt", b"work");
        let r = st.recoverable();
        assert_eq!((r.len(), r[0].title.as_str(), r[0].path.clone()), (1, "Letter", None));
        assert_eq!(std::fs::read(&r[0].file).unwrap(), b"work");
        st.drop_recovery("untitled-1");
        assert!(st.recoverable().is_empty());
        assert_eq!(free_path(&home, "a.odt"), home.join("a 2.odt"));
        let t = trash(&f).unwrap();
        assert!(!f.exists() && t.is_file());
        assert!(st.recent().is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_page_is_drawn_once_for_each_state_of_the_file() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static DRAWN: AtomicUsize = AtomicUsize::new(0);
        fn draw(p: &Path) -> Option<Pixmap> {
            DRAWN.fetch_add(1, Ordering::Relaxed);
            let b = std::fs::read(p).ok()?;
            (b != b"broken").then(|| Pixmap::new(b.len() as u32, 4)).flatten()
        }
        let dir = std::env::temp_dir().join(format!("lite-pages-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.odt");
        std::fs::write(&f, b"123").unwrap();
        let width = || page_picture(&dir.join("pages"), &f, draw).map(|p| p.width());
        assert_eq!((width(), width(), DRAWN.load(Ordering::Relaxed)), (Some(3), Some(3), 1));
        std::fs::write(&f, b"12345").unwrap();
        assert_eq!((width(), width(), DRAWN.load(Ordering::Relaxed)), (Some(5), Some(5), 2));
        let count = || std::fs::read_dir(dir.join("pages")).unwrap().count();
        assert_eq!(count(), 1);
        std::fs::write(&f, b"broken").unwrap();
        assert_eq!((width(), width(), count(), DRAWN.load(Ordering::Relaxed)), (None, None, 1, 3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn slow_recovery_copies_come_less_often() {
        let s = Duration::from_secs;
        assert_eq!(recovery_after(Duration::ZERO), s(5));
        assert_eq!(recovery_after(Duration::from_millis(500)), s(10));
        assert_eq!(recovery_after(s(9)), s(60));
    }
}
