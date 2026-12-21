//! What the file chooser shows, without a display: folder listings in their
//! order, type filters, the path bar's crumbs, the places, recent locations,
//! the selection and the checks of a name to save under. Everything here is
//! plain data and std::fs, so it is tested without fonts or a compositor.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

// ---------- Listing ----------

/// One row of a folder listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// A folder, or a link to one.
    pub dir: bool,
    /// Bytes (0 for folders).
    pub size: u64,
    /// Last change, seconds since the epoch (0 when unknown).
    pub modified: i64,
}

/// The entries of `dir` in the chooser's order (folders first, then names in
/// natural, case-insensitive order). Names starting with a dot show only with
/// `hidden`; `folders_only` leaves files out (choosing a folder).
pub fn list(dir: &Path, hidden: bool, folders_only: bool) -> std::io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let Ok(e) = e else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        if !hidden && name.starts_with('.') {
            continue;
        }
        // DirEntry::metadata does not follow links (symlink_metadata); a link
        // counts as what it points at, a broken one as a file.
        let Ok(mut meta) = e.metadata() else { continue };
        if meta.file_type().is_symlink() {
            if let Ok(m) = std::fs::metadata(e.path()) {
                meta = m;
            }
        }
        let dir = meta.is_dir();
        if folders_only && !dir {
            continue;
        }
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        out.push(Entry { name, dir, size: if dir { 0 } else { meta.len() }, modified });
    }
    sort(&mut out);
    Ok(out)
}

/// Folders first, then [`natural_cmp`] by name.
pub fn sort(entries: &mut [Entry]) {
    entries.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| natural_cmp(&a.name, &b.name)));
}

fn lower(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

/// Compares names as people read them: case does not matter and runs of digits
/// compare as numbers ("photo 2" before "photo 10"). Names equal that way fall
/// back to the exact bytes, so the order is total.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (x, y) = (a.as_bytes(), b.as_bytes());
    let (mut ca, mut cb) = (a.char_indices().peekable(), b.char_indices().peekable());
    loop {
        match (ca.peek().copied(), cb.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some((i, c)), Some((j, d))) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let mut ie = i;
                while ie < x.len() && x[ie].is_ascii_digit() {
                    ie += 1;
                }
                let mut je = j;
                while je < y.len() && y[je].is_ascii_digit() {
                    je += 1;
                }
                let na = a[i..ie].trim_start_matches('0');
                let nb = b[j..je].trim_start_matches('0');
                let o = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
                if o != Ordering::Equal {
                    return o;
                }
                while ca.peek().is_some_and(|&(k, _)| k < ie) {
                    ca.next();
                }
                while cb.peek().is_some_and(|&(k, _)| k < je) {
                    cb.next();
                }
            }
            (Some((_, c)), Some((_, d))) => {
                let (lc, ld) = (lower(c), lower(d));
                if lc != ld {
                    return lc.cmp(&ld);
                }
                ca.next();
                cb.next();
            }
        }
    }
}

/// The first entry from `from` on (wrapping) whose name starts with `prefix`,
/// case-insensitive: typing a name's first letters in the list.
pub fn type_ahead(entries: &[Entry], prefix: &str, from: usize) -> Option<usize> {
    if entries.is_empty() || prefix.is_empty() {
        return None;
    }
    let p: String = prefix.chars().map(lower).collect();
    let n = entries.len();
    (0..n).map(|k| (from + k) % n).find(|&i| {
        let mut name = entries[i].name.chars().map(lower);
        p.chars().all(|c| name.next() == Some(c))
    })
}

// ---------- Names and types ----------

/// The extension of `name` (after the last dot, not a leading one).
pub fn ext_of(name: &str) -> Option<&str> {
    match name.rfind('.') {
        Some(0) | None => None,
        Some(i) if i + 1 < name.len() => Some(&name[i + 1..]),
        _ => None,
    }
}

/// The length in bytes of `name` without its extension: the part a Save dialog
/// selects first, so typing replaces the name and keeps ".vcf".
pub fn stem_len(name: &str) -> usize {
    match ext_of(name) {
        Some(e) => name.len() - e.len() - 1,
        None => name.len(),
    }
}

/// A choice of the type selector: a label and the extensions it lets through
/// (lowercase, no dot; none lets everything through).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub label: String,
    pub exts: Vec<String>,
}

impl Filter {
    /// `Filter::new("vCard", &["vcf", "vcard"])`; dots and case do not matter.
    pub fn new(label: impl Into<String>, exts: &[&str]) -> Filter {
        Filter { label: label.into(), exts: exts.iter().map(|e| e.trim_start_matches('.').to_ascii_lowercase()).collect() }
    }

    /// Pictures the image decoders read (PNG, JPEG, WebP, GIF, BMP), labelled
    /// "Images" in the active language.
    pub fn images() -> Filter {
        super::load_strings();
        Filter::new(crate::i18n::t("files.pickerImages"), &["png", "jpg", "jpeg", "webp", "gif", "bmp"])
    }

    /// Whether a file called `name` passes. Extensions may have several parts
    /// ("tar.gz").
    pub fn matches(&self, name: &str) -> bool {
        if self.exts.is_empty() {
            return true;
        }
        let n = name.to_lowercase();
        self.exts.iter().any(|e| n.len() > e.len() + 1 && n.ends_with(e.as_str()) && n.as_bytes()[n.len() - e.len() - 1] == b'.')
    }
}

/// `name` with the first extension of `filter` added when it has none of the
/// filter's: "Contacts" saved as vCard becomes "Contacts.vcf".
pub fn with_ext(name: &str, filter: Option<&Filter>) -> String {
    let name = name.trim();
    match filter {
        Some(f) if !name.is_empty() && !f.exts.is_empty() && !f.matches(name) && ext_of(name).is_none() => format!("{name}.{}", f.exts[0]),
        _ => name.to_string(),
    }
}

/// The glyph of a folder called `name`: the coloured artwork of the well-known
/// home folders, the plain folder otherwise (as LiteAura's Files and picker).
pub fn folder_icon(name: &str) -> &'static str {
    match name.to_lowercase().as_str() {
        "desktop" => "ui/folder-desktop",
        "documents" => "ui/folder-documents",
        "downloads" => "ui/folder-downloads",
        "music" => "ui/folder-music",
        "pictures" => "ui/folder-pictures",
        "public" => "ui/folder-public",
        "templates" => "ui/folder-templates",
        "videos" => "ui/folder-videos",
        _ => "ui/folder",
    }
}

/// The glyph of a file called `name`, by its extension (LiteAura's `entryIcon`).
pub fn file_icon(name: &str) -> &'static str {
    let ext = ext_of(name).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "avif" | "ico" | "tif" | "tiff" => "ui/image",
        "pdf" => "ui/doc",
        "mp4" | "m4v" | "webm" | "mkv" | "mov" | "ogv" | "avi" => "ui/video",
        "mp3" | "wav" | "ogg" | "oga" | "flac" | "m4a" | "aac" | "opus" => "ui/music",
        "zip" | "tar" | "gz" | "tgz" | "7z" | "rar" | "xz" | "bz2" | "zst" => "ui/archive",
        _ => "ui/file",
    }
}

/// A size for people: "512 B", "4.2 KB", "38 MB".
pub fn human_size(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if v < 10.0 {
        format!("{v:.1} {}", UNITS[u])
    } else {
        format!("{v:.0} {}", UNITS[u])
    }
}

// ---------- Saving ----------

/// What saving under a typed name would do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveCheck {
    /// No name yet.
    Empty,
    /// A name that cannot be a file name ("..", a slash).
    Invalid,
    /// A new file.
    Free(PathBuf),
    /// A file of that name is there: ask before replacing it.
    Exists(PathBuf),
    /// A folder of that name is there: open it instead.
    Folder(PathBuf),
}

/// Checks the name typed in folder `dir`, after [`with_ext`].
pub fn check_save(dir: &Path, name: &str, filter: Option<&Filter>) -> SaveCheck {
    let name = with_ext(name, filter);
    if name.is_empty() {
        return SaveCheck::Empty;
    }
    if name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return SaveCheck::Invalid;
    }
    let p = dir.join(&name);
    match std::fs::metadata(&p) {
        Ok(m) if m.is_dir() => SaveCheck::Folder(p),
        Ok(_) => SaveCheck::Exists(p),
        Err(_) => SaveCheck::Free(p),
    }
}

/// Whether `name` can be a new folder in `dir`.
pub fn new_folder_ok(dir: &Path, name: &str) -> bool {
    let n = name.trim();
    !n.is_empty() && n != "." && n != ".." && !n.contains('/') && !n.contains('\0') && std::fs::symlink_metadata(dir.join(n)).is_err()
}

// ---------- Path bar ----------

/// One step of the path bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crumb {
    /// The folder's name; "/" for the root; empty for home (drawn as its icon).
    pub label: String,
    pub path: PathBuf,
}

/// The path bar of `dir`: home first (empty label) when `dir` is inside it,
/// the root otherwise, then one crumb per folder.
pub fn crumbs(dir: &Path, home: &Path) -> Vec<Crumb> {
    let (mut out, rest, mut at) = match dir.strip_prefix(home) {
        Ok(rest) if home != Path::new("/") => (vec![Crumb { label: String::new(), path: home.to_path_buf() }], rest, home.to_path_buf()),
        _ => (vec![Crumb { label: "/".into(), path: PathBuf::from("/") }], dir.strip_prefix("/").unwrap_or(dir), PathBuf::from("/")),
    };
    for part in rest.components() {
        if let std::path::Component::Normal(s) = part {
            at.push(s);
            out.push(Crumb { label: s.to_string_lossy().into_owned(), path: at.clone() });
        }
    }
    out
}

// ---------- Places ----------

/// The user's well-known folders as `(key, path)`, key one of desktop,
/// documents, downloads, music, pictures, videos: from
/// `$XDG_CONFIG_HOME/user-dirs.dirs` when it names them, `~/Desktop` and so on
/// otherwise; only the ones that exist and are not home itself.
pub fn user_dirs(home: &Path, config: &Path) -> Vec<(&'static str, PathBuf)> {
    const KEYS: [(&str, &str, &str); 6] = [
        ("desktop", "XDG_DESKTOP_DIR", "Desktop"),
        ("documents", "XDG_DOCUMENTS_DIR", "Documents"),
        ("downloads", "XDG_DOWNLOAD_DIR", "Downloads"),
        ("music", "XDG_MUSIC_DIR", "Music"),
        ("pictures", "XDG_PICTURES_DIR", "Pictures"),
        ("videos", "XDG_VIDEOS_DIR", "Videos"),
    ];
    let conf = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    let named = |var: &str| -> Option<PathBuf> {
        conf.lines().find_map(|l| {
            let v = l.trim().strip_prefix(var)?.trim_start().strip_prefix('=')?.trim().trim_matches('"');
            let p = match v.strip_prefix("$HOME") {
                Some(rest) => home.join(rest.trim_start_matches('/')),
                None => PathBuf::from(v),
            };
            p.is_absolute().then_some(p)
        })
    };
    KEYS.iter()
        .filter_map(|&(key, var, dflt)| {
            let p = named(var).unwrap_or_else(|| home.join(dflt));
            (p != home && p.is_dir()).then_some((key, p))
        })
        .collect()
}

/// Mounted drives: the folders inside `bases` (`/media/$USER`,
/// `/run/media/$USER`), as `(name, path)`, sorted by name.
pub fn drives_in(bases: &[PathBuf]) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = bases
        .iter()
        .filter_map(|b| std::fs::read_dir(b).ok())
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    out.sort_by(|a, b| natural_cmp(&a.0, &b.0));
    out
}

/// Where removable drives are mounted for this user.
pub fn drive_bases() -> Vec<PathBuf> {
    let user = std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).unwrap_or_default();
    if user.is_empty() {
        return Vec::new();
    }
    vec![Path::new("/media").join(&user), Path::new("/run/media").join(&user)]
}

// ---------- Recent locations ----------

/// How many recent folders are kept.
pub const RECENT_MAX: usize = 8;

/// Where the recent folders are kept: `$XDG_DATA_HOME/lite/filechooser.json`,
/// else `~/.local/share/lite/filechooser.json`.
pub fn recent_file() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(data.join("lite/filechooser.json"))
}

/// The recent folders in `file` that still exist, newest first.
pub fn load_recent(file: &Path) -> Vec<PathBuf> {
    let Ok(s) = std::fs::read_to_string(file) else { return Vec::new() };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&s) else { return Vec::new() };
    v.get("recent")
        .and_then(|r| r.as_array())
        .map(|a| a.iter().filter_map(|p| p.as_str()).map(PathBuf::from).filter(|p| p.is_dir()).take(RECENT_MAX).collect())
        .unwrap_or_default()
}

/// Puts `dir` first in `list`, once, keeping [`RECENT_MAX`].
pub fn push_recent(list: &mut Vec<PathBuf>, dir: &Path) {
    list.retain(|p| p != dir);
    list.insert(0, dir.to_path_buf());
    list.truncate(RECENT_MAX);
}

/// Writes `list` to `file` (best effort: a chooser works without it).
pub fn save_recent(file: &Path, list: &[PathBuf]) {
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let v = serde_json::json!({ "recent": list.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>() });
    let tmp = file.with_extension("json.tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, file);
    }
}

// ---------- Selection ----------

/// Which rows are selected, with the anchor of a Shift range and the row the
/// keyboard is on.
#[derive(Clone, Debug, Default)]
pub struct Selection {
    marks: Vec<bool>,
    count: usize,
    pub anchor: Option<usize>,
    pub cursor: Option<usize>,
}

impl Selection {
    /// Nothing selected, `len` rows.
    pub fn reset(&mut self, len: usize) {
        self.marks.clear();
        self.marks.resize(len, false);
        self.count = 0;
        self.anchor = None;
        self.cursor = None;
    }

    pub fn len(&self) -> usize {
        self.marks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn is(&self, i: usize) -> bool {
        self.marks.get(i).copied().unwrap_or(false)
    }

    fn set(&mut self, i: usize, on: bool) {
        if let Some(m) = self.marks.get_mut(i) {
            if *m != on {
                *m = on;
                if on {
                    self.count += 1;
                } else {
                    self.count -= 1;
                }
            }
        }
    }

    fn clear_marks(&mut self) {
        if self.count > 0 {
            self.marks.iter_mut().for_each(|m| *m = false);
            self.count = 0;
        }
    }

    /// Only row `i`.
    pub fn only(&mut self, i: usize) {
        self.clear_marks();
        self.set(i, true);
        self.anchor = Some(i);
        self.cursor = Some(i);
    }

    /// A click on row `i`: Ctrl toggles it, Shift selects the range from the
    /// anchor (added to the rest with Ctrl too); without `multiple`, always
    /// just that row.
    pub fn click(&mut self, i: usize, ctrl: bool, shift: bool, multiple: bool) {
        if i >= self.marks.len() {
            return;
        }
        if !multiple || (!ctrl && !shift) {
            return self.only(i);
        }
        if shift {
            let a = self.anchor.unwrap_or(i);
            if !ctrl {
                self.clear_marks();
            }
            for k in a.min(i)..=a.max(i) {
                self.set(k, true);
            }
            self.anchor = Some(a);
        } else {
            let on = !self.is(i);
            self.set(i, on);
            self.anchor = Some(i);
        }
        self.cursor = Some(i);
    }

    /// Moves the keyboard row by `delta` (clamped); with Shift (and `multiple`)
    /// the range from the anchor grows, otherwise only the new row is selected.
    /// Returns the new row.
    pub fn step(&mut self, delta: isize, shift: bool, multiple: bool) -> Option<usize> {
        let n = self.marks.len();
        if n == 0 {
            return None;
        }
        let to = match self.cursor {
            None if delta >= 0 => 0,
            None => n - 1,
            Some(c) => (c as isize + delta).clamp(0, n as isize - 1) as usize,
        };
        if shift && multiple {
            let a = self.anchor.unwrap_or(to);
            self.clear_marks();
            for k in a.min(to)..=a.max(to) {
                self.set(k, true);
            }
            self.anchor = Some(a);
            self.cursor = Some(to);
        } else {
            self.only(to);
        }
        Some(to)
    }

    /// Every row.
    pub fn all(&mut self) {
        let n = self.marks.len();
        for k in 0..n {
            self.set(k, true);
        }
    }

    /// The selected rows, in order.
    pub fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.marks.iter().enumerate().filter(|(_, m)| **m).map(|(i, _)| i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lite-filechooser-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["photo 10.jpg", "Photo 2.jpg", "photo 1.jpg", "apple", "Zebra", "banana", "a02", "a1", "a3"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["a1", "a02", "a3", "apple", "banana", "photo 1.jpg", "Photo 2.jpg", "photo 10.jpg", "Zebra"]);
        assert_eq!(natural_cmp("b", "B"), "b".cmp("B"));
        assert_eq!(natural_cmp("é", "É"), "é".cmp("É"));
        assert_eq!(natural_cmp("x9y", "x10"), Ordering::Less);
    }

    #[test]
    fn listing_order_hidden_and_folders() {
        let d = tmp("list");
        for f in ["b.txt", "A.txt", ".secret", "c10.md", "c9.md"] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        for f in ["zdir", "Adir", ".hdir"] {
            std::fs::create_dir(d.join(f)).unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(d.join("zdir"), d.join("link")).unwrap();
        let names = |v: Vec<Entry>| v.into_iter().map(|e| e.name).collect::<Vec<_>>();
        assert_eq!(names(list(&d, false, false).unwrap()), ["Adir", "link", "zdir", "A.txt", "b.txt", "c9.md", "c10.md"]);
        assert_eq!(names(list(&d, true, false).unwrap())[..3], [".hdir", "Adir", "link"]);
        assert_eq!(names(list(&d, false, true).unwrap()), ["Adir", "link", "zdir"]);
        let e = list(&d, false, false).unwrap();
        assert_eq!(e[3].size, 1);
        assert!(e[3].modified > 0);
        assert!(list(&d.join("missing"), false, false).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn filters() {
        let f = Filter::new("vCard", &[".VCF", "vcard"]);
        assert!(f.matches("Ada.vcf") && f.matches("x.VCARD") && !f.matches("vcf") && !f.matches("a.txt"));
        let tgz = Filter::new("Archive", &["tar.gz"]);
        assert!(tgz.matches("a.tar.gz") && !tgz.matches("a.gz"));
        assert!(Filter::new("All", &[]).matches("anything"));
        assert_eq!(with_ext("Contacts", Some(&f)), "Contacts.vcf");
        assert_eq!(with_ext("Contacts.vcard", Some(&f)), "Contacts.vcard");
        assert_eq!(with_ext("notes.txt", Some(&f)), "notes.txt");
        assert_eq!(with_ext(" x ", None), "x");
    }

    #[test]
    fn names_and_icons() {
        assert_eq!(ext_of("a.tar.gz"), Some("gz"));
        assert_eq!(ext_of(".bashrc"), None);
        assert_eq!(ext_of("trail."), None);
        assert_eq!(stem_len("Contacts.vcf"), 8);
        assert_eq!(stem_len("README"), 6);
        assert_eq!(folder_icon("Documents"), "ui/folder-documents");
        assert_eq!(folder_icon("src"), "ui/folder");
        assert_eq!(file_icon("a.JPG"), "ui/image");
        assert_eq!(file_icon("a.pdf"), "ui/doc");
        assert_eq!(file_icon("a.mkv"), "ui/video");
        assert_eq!(file_icon("a.flac"), "ui/music");
        assert_eq!(file_icon("a.7z"), "ui/archive");
        assert_eq!(file_icon("a.vcf"), "ui/file");
        assert_eq!(human_size(10), "10 B");
        assert_eq!(human_size(4300), "4.2 KB");
        assert_eq!(human_size(40 * 1024 * 1024), "40 MB");
    }

    #[test]
    fn crumbs_from_home_and_root() {
        let home = Path::new("/home/ada");
        let c = crumbs(Path::new("/home/ada/Documents/work"), home);
        assert_eq!(c.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), ["", "Documents", "work"]);
        assert_eq!(c[2].path, Path::new("/home/ada/Documents/work"));
        assert_eq!(crumbs(home, home).len(), 1);
        let r = crumbs(Path::new("/media/ada/USB"), home);
        assert_eq!(r.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), ["/", "media", "ada", "USB"]);
        assert_eq!(r[1].path, Path::new("/media"));
        assert_eq!(crumbs(Path::new("/"), home).len(), 1);
    }

    #[test]
    fn overwrite_detection() {
        let d = tmp("save");
        std::fs::write(d.join("old.vcf"), "x").unwrap();
        std::fs::create_dir(d.join("sub")).unwrap();
        let f = Filter::new("vCard", &["vcf"]);
        assert_eq!(check_save(&d, "  ", Some(&f)), SaveCheck::Empty);
        assert_eq!(check_save(&d, "a/b", None), SaveCheck::Invalid);
        assert_eq!(check_save(&d, "..", None), SaveCheck::Invalid);
        assert_eq!(check_save(&d, "old", Some(&f)), SaveCheck::Exists(d.join("old.vcf")));
        assert_eq!(check_save(&d, "new", Some(&f)), SaveCheck::Free(d.join("new.vcf")));
        assert_eq!(check_save(&d, "sub", None), SaveCheck::Folder(d.join("sub")));
        assert!(new_folder_ok(&d, "fresh") && !new_folder_ok(&d, "sub") && !new_folder_ok(&d, ""));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn recent_list() {
        let d = tmp("recent");
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let mut v = Vec::new();
        push_recent(&mut v, &a);
        push_recent(&mut v, &b);
        push_recent(&mut v, &a);
        assert_eq!(v, [a.clone(), b.clone()]);
        for k in 0..20 {
            push_recent(&mut v, &d.join(format!("x{k}")));
        }
        assert_eq!(v.len(), RECENT_MAX);
        let file = d.join("state/filechooser.json");
        save_recent(&file, &[b.clone(), d.join("gone"), a.clone()]);
        assert_eq!(load_recent(&file), [b, a]);
        assert!(load_recent(&d.join("none.json")).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn places_and_drives() {
        let d = tmp("places");
        let home = d.join("home");
        let conf = d.join("conf");
        for p in ["Desktop", "Docs", "Music"] {
            std::fs::create_dir_all(home.join(p)).unwrap();
        }
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::write(conf.join("user-dirs.dirs"), "# x\nXDG_DOCUMENTS_DIR=\"$HOME/Docs\"\nXDG_MUSIC_DIR=\"$HOME\"\n").unwrap();
        let u = user_dirs(&home, &conf);
        assert_eq!(u, [("desktop", home.join("Desktop")), ("documents", home.join("Docs"))]);
        let media = d.join("media");
        std::fs::create_dir_all(media.join("USB 10")).unwrap();
        std::fs::create_dir_all(media.join("USB 9")).unwrap();
        let dr = drives_in(&[media.clone(), d.join("nothing")]);
        assert_eq!(dr.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["USB 9", "USB 10"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn selection_clicks_and_keys() {
        let mut s = Selection::default();
        s.reset(10);
        s.click(2, false, false, true);
        s.click(5, false, true, true);
        assert_eq!(s.indices().collect::<Vec<_>>(), [2, 3, 4, 5]);
        s.click(8, true, false, true);
        assert_eq!(s.count(), 5);
        s.click(3, true, false, true);
        assert_eq!(s.indices().collect::<Vec<_>>(), [2, 4, 5, 8]);
        s.click(6, false, false, false);
        assert_eq!(s.indices().collect::<Vec<_>>(), [6]);
        s.click(9, true, true, false);
        assert_eq!(s.indices().collect::<Vec<_>>(), [9]);
        assert_eq!(s.step(-2, false, true), Some(7));
        assert_eq!(s.step(2, true, true), Some(9));
        assert_eq!(s.indices().collect::<Vec<_>>(), [7, 8, 9]);
        assert_eq!(s.step(5, false, true), Some(9));
        s.all();
        assert_eq!(s.count(), 10);
        s.reset(3);
        assert!(s.is_empty());
        assert_eq!(s.step(-1, false, true), Some(2));
    }

    #[test]
    fn typing_finds_names() {
        let e: Vec<Entry> = ["Apple", "banana", "Berry", "cherry"].iter().map(|n| Entry { name: n.to_string(), dir: false, size: 0, modified: 0 }).collect();
        assert_eq!(type_ahead(&e, "b", 0), Some(1));
        assert_eq!(type_ahead(&e, "b", 2), Some(2));
        assert_eq!(type_ahead(&e, "BE", 0), Some(2));
        assert_eq!(type_ahead(&e, "a", 3), Some(0));
        assert_eq!(type_ahead(&e, "z", 0), None);
    }
}
