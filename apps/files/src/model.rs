//! The window's model, free of drawing: folder listings, the order and the
//! filters, the selection, the clipboard plan, the path bar and the history.
//!
//! Paths are LiteAura's home-relative API paths: `""` is the home, `.Trash`
//! the trash, `@volumes/<id>/…` a removable drive and `@recent` the Recent
//! place (not a folder).

use std::cmp::Ordering;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use lite_files_core::{fs_util, preview, volumes};

/// The Recent place: the newest files of the classic folders.
pub const RECENT: &str = "@recent";
pub const TRASH: &str = fs_util::TRASH_DIR;
/// Folders whose children are counted when a folder opens ("24 items"); past
/// this a folder shows "Folder".
pub const MAX_COUNTS: usize = 24;

/// What a file is, for its glyph, its thumbnail and the type filter.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Folder,
    Image,
    Video,
    Audio,
    Pdf,
    Office,
    Text,
    Archive,
    Other,
}

impl Class {
    pub fn of(path: &Path, dir: bool) -> Class {
        if dir {
            Class::Folder
        } else if preview::is_image(path) {
            Class::Image
        } else if preview::is_video(path) {
            Class::Video
        } else if preview::is_audio(path) {
            Class::Audio
        } else if preview::is_pdf(path) {
            Class::Pdf
        } else if preview::is_office(path) {
            Class::Office
        } else if preview::is_text(path) {
            Class::Text
        } else if preview::is_archive(path) {
            Class::Archive
        } else {
            Class::Other
        }
    }

    /// A picture the gallery lays out at its own shape.
    pub fn is_media(self) -> bool {
        matches!(self, Class::Image | Class::Video)
    }
}

/// One entry of a folder.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    /// Home-relative path (`Documents/a.txt`, `@volumes/sdb1/x`, `.Trash/y`).
    pub rel: String,
    /// A folder, or a link to one.
    pub dir: bool,
    pub link: bool,
    pub size: u64,
    /// Unix seconds.
    pub modified: i64,
    pub class: Class,
    /// Lower-case extension, no dot.
    pub ext: String,
    pub hidden: bool,
    /// Children of a folder, when counted.
    pub count: Option<u32>,
    /// A picture's size in pixels, once read.
    pub dims: Option<(u32, u32)>,
    /// The name folded for sorting and type-ahead.
    pub key: String,
}

impl Entry {
    /// An entry for `path`, shown as `rel`; `None` when it cannot be read.
    pub fn read(path: &Path, rel: String) -> Option<Entry> {
        let meta = std::fs::symlink_metadata(path).ok()?;
        let link = meta.file_type().is_symlink();
        let target = if link { std::fs::metadata(path).ok() } else { None };
        let dir = meta.is_dir() || target.as_ref().is_some_and(|m| m.is_dir());
        let size = if meta.is_file() { meta.len() } else { target.as_ref().filter(|m| m.is_file()).map(|m| m.len()).unwrap_or(0) };
        let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Some(Entry {
            key: fold(&name),
            hidden: name.starts_with('.'),
            ext: if dir { String::new() } else { preview::ext_of(path) },
            class: Class::of(path, dir),
            name,
            rel,
            dir,
            link,
            size,
            modified,
            count: None,
            dims: None,
        })
    }

    /// An entry from the core's JSON (search, Recent).
    pub fn from_json(home: &Path, v: &serde_json::Value) -> Option<Entry> {
        let rel = v.get("path")?.as_str()?.to_string();
        let path = abs(home, &rel)?;
        let mut e = Entry::read(&path, rel)?;
        if let (Some(w), Some(h)) = (v.get("w").and_then(|x| x.as_u64()), v.get("h").and_then(|x| x.as_u64())) {
            e.dims = Some((w as u32, h as u32));
        }
        Some(e)
    }

    pub fn is_archive(&self) -> bool {
        !self.dir && lite_files_core::archive::Format::from_name(&self.name).is_some()
    }
}

/// Lower case, for sorting and matching.
pub fn fold(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).collect()
}

/// The absolute path of `rel`: in the home, `/…` as it is, or on a mounted drive (`None`
/// when the drive is not mounted, or for Recent).
pub fn abs(home: &Path, rel: &str) -> Option<PathBuf> {
    if rel == RECENT {
        return None;
    }
    if let Some((id, rest)) = volumes::split(rel) {
        let root = volumes::mount_root(&id)?;
        return Some(if rest.is_empty() { root } else { root.join(rest) });
    }
    Some(if rel.is_empty() { home.to_path_buf() } else { home.join(rel) })
}

/// Lists folder `rel_dir` (at `dir`), folders' children counted for the first
/// [`MAX_COUNTS`] folders. Unsorted.
pub fn list(dir: &Path, rel_dir: &str) -> std::io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for item in std::fs::read_dir(dir)? {
        let Ok(item) = item else { continue };
        let name = item.file_name();
        let name = name.to_string_lossy();
        let rel = join(rel_dir, &name);
        if let Some(e) = Entry::read(&item.path(), rel) {
            out.push(e);
        }
    }
    for e in out.iter_mut().filter(|e| e.dir).take(MAX_COUNTS) {
        e.count = Some(child_count(&dir.join(&e.name)));
    }
    Ok(out)
}

/// The children of a folder, up to 9999.
pub fn child_count(dir: &Path) -> u32 {
    std::fs::read_dir(dir).map(|rd| rd.take(9999).count() as u32).unwrap_or(0)
}

// ---------- order and filters ----------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortKey {
    Name,
    Size,
    Modified,
}

impl SortKey {
    pub fn id(self) -> &'static str {
        match self {
            SortKey::Name => "name",
            SortKey::Size => "size",
            SortKey::Modified => "modified",
        }
    }

    pub fn parse(s: &str) -> SortKey {
        match s {
            "size" => SortKey::Size,
            "modified" => SortKey::Modified,
            _ => SortKey::Name,
        }
    }
}

/// Names compared as people read them: case folded, runs of digits by value
/// (`file2` before `file10`).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(c) = x.peek().copied().filter(char::is_ascii_digit) {
                    na.push(c);
                    x.next();
                }
                let mut nb = String::new();
                while let Some(d) = y.peek().copied().filter(char::is_ascii_digit) {
                    nb.push(d);
                    y.next();
                }
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb)).then_with(|| na.len().cmp(&nb.len()));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                if c != d {
                    return c.cmp(&d);
                }
                x.next();
                y.next();
            }
        }
    }
}

/// Folders first, then by `key` (`desc` turns the order round, folders stay first).
pub fn sort(entries: &[Entry], order: &mut [usize], key: SortKey, desc: bool) {
    order.sort_by(|&i, &j| {
        let (a, b) = (&entries[i], &entries[j]);
        b.dir.cmp(&a.dir).then_with(|| {
            let o = match key {
                SortKey::Name => Ordering::Equal,
                SortKey::Size => a.size.cmp(&b.size),
                SortKey::Modified => a.modified.cmp(&b.modified),
            }
            .then_with(|| natural_cmp(&a.key, &b.key))
            .then_with(|| a.name.cmp(&b.name));
            if desc {
                o.reverse()
            } else {
                o
            }
        })
    });
}

/// The gallery's own order: folders by name, then files newest first.
pub fn gallery_order(entries: &[Entry], order: &mut [usize]) {
    order.sort_by(|&i, &j| {
        let (a, b) = (&entries[i], &entries[j]);
        b.dir.cmp(&a.dir).then_with(|| {
            if a.dir {
                natural_cmp(&a.key, &b.key)
            } else {
                b.modified.cmp(&a.modified).then_with(|| natural_cmp(&a.key, &b.key))
            }
        })
    });
}

/// The bar's type filter: everything, photos, videos or documents (folders
/// always stay, to keep the way around).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TypeFilter {
    All,
    Photo,
    Video,
    Doc,
}

impl TypeFilter {
    pub const ALL: [TypeFilter; 4] = [TypeFilter::All, TypeFilter::Photo, TypeFilter::Video, TypeFilter::Doc];

    pub fn matches(self, e: &Entry) -> bool {
        e.dir
            || match self {
                TypeFilter::All => true,
                TypeFilter::Photo => e.class == Class::Image,
                TypeFilter::Video => e.class == Class::Video,
                TypeFilter::Doc => !e.class.is_media(),
            }
    }
}

/// What shows: the indices of `entries` passing the hidden and type filters,
/// in the view's order (`keep` keeps the listing's order: Recent, search).
pub fn visible(entries: &[Entry], hidden: bool, filter: TypeFilter, gallery: bool, keep: bool, key: SortKey, desc: bool) -> Vec<usize> {
    let mut v: Vec<usize> = (0..entries.len()).filter(|&i| (hidden || !entries[i].hidden) && filter.matches(&entries[i])).collect();
    if gallery {
        gallery_order(entries, &mut v);
    } else if !keep {
        sort(entries, &mut v, key, desc);
    }
    v
}

// ---------- selection ----------

/// The selected entries by path (paths survive a new order or a reload), and
/// the anchor of a Shift range.
#[derive(Default, Debug)]
pub struct Selection {
    pub set: HashSet<String>,
    pub anchor: Option<String>,
}

impl Selection {
    pub fn contains(&self, rel: &str) -> bool {
        self.set.contains(rel)
    }

    pub fn len(&self) -> usize {
        self.set.len()
    }

    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }

    pub fn clear(&mut self) {
        self.set.clear();
        self.anchor = None;
    }

    /// Only `rel`.
    pub fn only(&mut self, rel: &str) {
        self.set.clear();
        self.set.insert(rel.to_string());
        self.anchor = Some(rel.to_string());
    }

    pub fn toggle(&mut self, rel: &str) {
        if !self.set.remove(rel) {
            self.set.insert(rel.to_string());
        }
        self.anchor = Some(rel.to_string());
    }

    /// A click on item `i` of `order` (the paths on screen): alone, with Ctrl
    /// (toggle) or with Shift (the range from the anchor).
    pub fn click(&mut self, order: &[&str], i: usize, ctrl: bool, shift: bool) {
        let Some(&rel) = order.get(i) else { return };
        if shift {
            if let Some(a) = self.anchor.as_deref().and_then(|a| order.iter().position(|r| *r == a)) {
                let (lo, hi) = if a <= i { (a, i) } else { (i, a) };
                if !ctrl {
                    self.set.clear();
                }
                self.set.extend(order[lo..=hi].iter().map(|r| r.to_string()));
                return;
            }
        }
        if ctrl {
            self.toggle(rel);
        } else {
            self.only(rel);
        }
    }

    /// Everything in `order`.
    pub fn all(&mut self, order: &[&str]) {
        self.set = order.iter().map(|r| r.to_string()).collect();
    }

    /// A rubber band: `inside` plus, with Ctrl, what was selected when it began.
    pub fn band(&mut self, base: &HashSet<String>, inside: &[&str]) {
        self.set = base.clone();
        self.set.extend(inside.iter().map(|r| r.to_string()));
    }

    /// Drops paths no longer listed.
    pub fn retain(&mut self, listed: &HashSet<&str>) {
        self.set.retain(|r| listed.contains(r.as_str()));
        if self.anchor.as_deref().is_some_and(|a| !listed.contains(a)) {
            self.anchor = None;
        }
    }

    /// One step from the anchor (keyboard): `delta` places in `order`.
    pub fn step(&mut self, order: &[&str], delta: isize, shift: bool) -> Option<usize> {
        if order.is_empty() {
            return None;
        }
        let cur = self.anchor.as_deref().and_then(|a| order.iter().position(|r| *r == a));
        let next = match cur {
            Some(c) => (c as isize + delta).clamp(0, order.len() as isize - 1) as usize,
            None if delta < 0 => order.len() - 1,
            None => 0,
        };
        if shift {
            let keep = self.anchor.clone();
            if keep.is_none() {
                self.only(order[next]);
            } else {
                self.set.insert(order[next].to_string());
                self.anchor = Some(order[next].to_string());
            }
        } else {
            self.only(order[next]);
        }
        Some(next)
    }
}

// ---------- clipboard ----------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ClipOp {
    Copy,
    Cut,
}

/// What Copy or Cut put aside (absolute paths, so a paste works anywhere).
#[derive(Clone, Debug)]
pub struct Clip {
    pub op: ClipOp,
    pub items: Vec<PathBuf>,
}

/// Where each item of a paste into `dest` goes. A copy next to its original,
/// or onto a name in use, gets a free name made with `copy_name(stem, n)`
/// ("a (copy)", "a (copy 2)"); a cut into the folder it is in moves nothing;
/// a folder is never put inside itself. Nothing is ever overwritten.
pub fn paste_plan(clip: &Clip, dest: &Path, exists: impl Fn(&Path) -> bool, copy_name: impl Fn(&str, u32) -> String) -> Vec<(PathBuf, PathBuf)> {
    let mut out: Vec<(PathBuf, PathBuf)> = Vec::new();
    for src in &clip.items {
        let Some(name) = src.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        if dest.starts_with(src) {
            continue;
        }
        if clip.op == ClipOp::Cut && src.parent() == Some(dest) {
            continue;
        }
        let taken = |p: &Path| exists(p) || out.iter().any(|(_, d)| d == p);
        let mut target = dest.join(&name);
        if taken(&target) {
            let (stem, ext) = split_ext(&name);
            for n in 1..10_000 {
                let cand = format!("{}{}", copy_name(&stem, n), ext);
                target = dest.join(cand);
                if !taken(&target) {
                    break;
                }
            }
        }
        out.push((src.clone(), target));
    }
    out
}

/// `("photo", ".jpg")`; `.tar.gz` stays whole; a dot file has no extension.
pub fn split_ext(name: &str) -> (String, String) {
    if let Some(stem) = name.strip_suffix(".tar.gz").filter(|s| !s.is_empty()) {
        return (stem.to_string(), ".tar.gz".into());
    }
    match name.rfind('.') {
        Some(i) if i > 0 => (name[..i].to_string(), name[i..].to_string()),
        _ => (name.to_string(), String::new()),
    }
}

// ---------- paths, the path bar, history ----------

pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else if dir == "/" {
        format!("/{name}")
    } else {
        format!("{dir}/{name}")
    }
}

pub fn parent_of(rel: &str) -> String {
    match rel.rfind('/') {
        Some(0) => "/".into(),
        Some(i) => rel[..i].to_string(),
        None => String::new(),
    }
}

pub fn base_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

pub fn is_trash(rel: &str) -> bool {
    fs_util::is_in_trash(rel)
}

pub fn is_volume(rel: &str) -> bool {
    volumes::is_volume_path(rel) || rel.starts_with("@volumes/")
}

/// `sdb1` for `@volumes/sdb1/x`.
pub fn volume_id(rel: &str) -> Option<&str> {
    rel.strip_prefix("@volumes/").map(|r| r.split('/').next().unwrap_or(r)).filter(|s| !s.is_empty())
}

pub fn volume_root(id: &str) -> String {
    format!("{}/{id}", volumes::PREFIX)
}

/// Whether Up can leave `rel`: not at the home, not at a drive's root, not Recent.
pub fn can_go_up(rel: &str) -> bool {
    !rel.is_empty() && rel != "/" && rel != RECENT && volume_id(rel).map(volume_root).as_deref() != Some(rel)
}

/// The path bar: (label, the path a click opens). The home and a drive's root
/// carry their names; the last crumb is the folder on screen.
pub fn crumbs(cwd: &str, home: &str, trash: &str, recent: &str, drive: Option<&str>) -> Vec<(String, String)> {
    if cwd == RECENT {
        return vec![(recent.to_string(), RECENT.to_string())];
    }
    let mut out = Vec::new();
    let mut acc;
    let segs: Vec<&str>;
    if let Some(id) = volume_id(cwd) {
        acc = volume_root(id);
        out.push((drive.unwrap_or(id).to_string(), acc.clone()));
        segs = cwd.split('/').skip(2).filter(|s| !s.is_empty()).collect();
    } else if cwd.starts_with('/') {
        // Outside the home and the drives: a folder another program opened.
        acc = "/".into();
        out.push(("/".to_string(), acc.clone()));
        segs = cwd.split('/').filter(|s| !s.is_empty()).collect();
    } else {
        acc = String::new();
        out.push((home.to_string(), String::new()));
        segs = cwd.split('/').filter(|s| !s.is_empty()).collect();
    }
    for (k, seg) in segs.iter().enumerate() {
        acc = join(&acc, seg);
        let label = if k == 0 && acc == TRASH { trash.to_string() } else { seg.to_string() };
        out.push((label, acc.clone()));
    }
    out
}

/// Back and Forward.
#[derive(Default, Debug)]
pub struct History {
    pub back: Vec<String>,
    pub forward: Vec<String>,
}

impl History {
    /// Going from `from` somewhere new.
    pub fn went(&mut self, from: &str) {
        if self.back.last().map(String::as_str) != Some(from) {
            self.back.push(from.to_string());
            if self.back.len() > 100 {
                self.back.remove(0);
            }
        }
        self.forward.clear();
    }

    pub fn go_back(&mut self, cur: &str) -> Option<String> {
        let to = self.back.pop()?;
        self.forward.push(cur.to_string());
        Some(to)
    }

    pub fn go_forward(&mut self, cur: &str) -> Option<String> {
        let to = self.forward.pop()?;
        self.back.push(cur.to_string());
        Some(to)
    }
}

// ---------- words ----------

/// "2.4 MB": LiteAura's `formatSize` (powers of 1024, one decimal under ten).
pub fn format_size(n: u64) -> String {
    if n == 0 {
        return "0 B".into();
    }
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if v < 10.0 && i > 0 {
        format!("{v:.1} {}", UNITS[i])
    } else {
        format!("{} {}", v.round() as u64, UNITS[i])
    }
}

/// `rwxr-xr-x` for a mode.
pub fn mode_string(mode: u32) -> String {
    let mut s = String::with_capacity(9);
    for shift in [6, 3, 0] {
        let b = (mode >> shift) & 7;
        s.push(if b & 4 != 0 { 'r' } else { '-' });
        s.push(if b & 2 != 0 { 'w' } else { '-' });
        s.push(if b & 1 != 0 { 'x' } else { '-' });
    }
    s
}

/// The next entry whose name starts with `prefix` (type-ahead), from `from`
/// on and round to the start.
pub fn type_ahead(entries: &[Entry], order: &[usize], from: usize, prefix: &str) -> Option<usize> {
    let p = fold(prefix);
    if p.is_empty() || order.is_empty() {
        return None;
    }
    let n = order.len();
    (0..n).map(|k| (from + k) % n).find(|&k| entries[order[k]].key.starts_with(&p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, dir: bool, size: u64, modified: i64) -> Entry {
        let p = Path::new(name);
        Entry {
            name: name.into(),
            rel: name.into(),
            dir,
            link: false,
            size,
            modified,
            class: Class::of(p, dir),
            ext: preview::ext_of(p),
            hidden: name.starts_with('.'),
            count: None,
            dims: None,
            key: fold(name),
        }
    }

    fn names(v: &[Entry], order: &[usize]) -> Vec<String> {
        order.iter().map(|&i| v[i].name.clone()).collect()
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["file10", "File2", "file1", "a", "file02"];
        v.sort_by(|a, b| natural_cmp(&fold(a), &fold(b)));
        assert_eq!(v, ["a", "file1", "File2", "file02", "file10"]);
    }

    #[test]
    fn sorting_keeps_folders_first() {
        let v = vec![e("b.txt", false, 50, 3), e("Zeta", true, 0, 1), e("a.png", false, 900, 2), e("alpha", true, 0, 5)];
        let mut o: Vec<usize> = (0..v.len()).collect();
        sort(&v, &mut o, SortKey::Name, false);
        assert_eq!(names(&v, &o), ["alpha", "Zeta", "a.png", "b.txt"]);
        sort(&v, &mut o, SortKey::Name, true);
        assert_eq!(names(&v, &o), ["Zeta", "alpha", "b.txt", "a.png"]);
        sort(&v, &mut o, SortKey::Size, true);
        assert_eq!(names(&v, &o)[2..], ["a.png", "b.txt"]);
        sort(&v, &mut o, SortKey::Modified, false);
        assert_eq!(names(&v, &o), ["Zeta", "alpha", "a.png", "b.txt"]);
        gallery_order(&v, &mut o);
        assert_eq!(names(&v, &o), ["alpha", "Zeta", "b.txt", "a.png"]);
    }

    #[test]
    fn filters_keep_folders_and_hide_dot_files() {
        let v = vec![e("Pics", true, 0, 0), e("a.jpg", false, 1, 0), e("b.mp4", false, 1, 0), e("c.pdf", false, 1, 0), e(".hid", false, 1, 0)];
        let shown = |f, hidden| names(&v, &visible(&v, hidden, f, false, false, SortKey::Name, false));
        assert_eq!(shown(TypeFilter::All, false), ["Pics", "a.jpg", "b.mp4", "c.pdf"]);
        assert_eq!(shown(TypeFilter::All, true).len(), 5);
        assert_eq!(shown(TypeFilter::Photo, false), ["Pics", "a.jpg"]);
        assert_eq!(shown(TypeFilter::Video, false), ["Pics", "b.mp4"]);
        assert_eq!(shown(TypeFilter::Doc, false), ["Pics", "c.pdf"]);
    }

    #[test]
    fn selection_clicks_ranges_and_steps() {
        let order = ["a", "b", "c", "d", "e"];
        let mut s = Selection::default();
        s.click(&order, 1, false, false);
        assert!(s.contains("b") && s.len() == 1);
        s.click(&order, 3, false, true);
        assert_eq!(s.len(), 3);
        assert!(s.contains("c") && s.contains("d"));
        s.click(&order, 0, true, false);
        assert_eq!(s.len(), 4);
        s.click(&order, 0, true, false);
        assert!(!s.contains("a"));
        s.click(&order, 4, false, false);
        assert_eq!(s.step(&order, -1, false), Some(3));
        assert!(s.contains("d") && s.len() == 1);
        s.step(&order, -1, true);
        assert!(s.contains("c") && s.contains("d"));
        assert_eq!(s.step(&order, 10, false), Some(4));
        let mut base = HashSet::new();
        base.insert("a".to_string());
        s.band(&base, &["c", "d"]);
        assert_eq!(s.len(), 3);
        let listed: HashSet<&str> = ["a", "c"].into_iter().collect();
        s.retain(&listed);
        assert_eq!(s.len(), 2);
        s.all(&order);
        assert_eq!(s.len(), 5);
    }

    #[test]
    fn paste_never_overwrites() {
        let copy = |stem: &str, n: u32| if n == 1 { format!("{stem} (copy)") } else { format!("{stem} (copy {n})") };
        let taken: HashSet<PathBuf> = ["/h/Docs/a.txt", "/h/Docs/a (copy).txt", "/h/Docs/Sub", "/h/Pics/a.txt"].iter().map(PathBuf::from).collect();
        let exists = |p: &Path| taken.contains(p);
        let clip = Clip { op: ClipOp::Copy, items: vec!["/h/Docs/a.txt".into(), "/h/Docs/Sub".into(), "/h/Pics/a.txt".into()] };
        let plan = paste_plan(&clip, Path::new("/h/Docs"), exists, copy);
        let to: Vec<&str> = plan.iter().map(|(_, d)| d.to_str().unwrap()).collect();
        assert_eq!(to, ["/h/Docs/a (copy 2).txt", "/h/Docs/Sub (copy)", "/h/Docs/a (copy 3).txt"]);
        // A cut into its own folder moves nothing; a folder never goes inside itself.
        let cut = Clip { op: ClipOp::Cut, items: vec!["/h/Docs/a.txt".into(), "/h/Docs/Sub".into()] };
        assert!(paste_plan(&cut, Path::new("/h/Docs"), exists, copy).is_empty());
        assert!(paste_plan(&cut, Path::new("/h/Docs/Sub/deeper"), exists, copy).iter().all(|(s, _)| !s.ends_with("Sub")));
        assert_eq!(split_ext("x.tar.gz"), ("x".into(), ".tar.gz".into()));
        assert_eq!(split_ext(".bashrc"), (".bashrc".into(), String::new()));
    }

    #[test]
    fn path_bar_and_up() {
        let c = crumbs("Documents/Work", "Home", "Trash", "Recent", None);
        assert_eq!(c, vec![("Home".into(), "".into()), ("Documents".into(), "Documents".into()), ("Work".into(), "Documents/Work".into())]);
        let t = crumbs(".Trash", "Home", "Trash", "Recent", None);
        assert_eq!(t[1], ("Trash".into(), ".Trash".into()));
        let d = crumbs("@volumes/sdb1/Photos", "Home", "Trash", "Recent", Some("USB"));
        assert_eq!(d, vec![("USB".into(), "@volumes/sdb1".into()), ("Photos".into(), "@volumes/sdb1/Photos".into())]);
        assert_eq!(crumbs(RECENT, "Home", "Trash", "Recent", None), vec![("Recent".into(), RECENT.into())]);
        assert!(!can_go_up(""));
        assert!(!can_go_up("@volumes/sdb1"));
        assert!(can_go_up("@volumes/sdb1/x"));
        assert!(!can_go_up(RECENT));
        assert_eq!(parent_of("a/b/c"), "a/b");
        assert_eq!(parent_of("a"), "");
        // Outside the home.
        assert_eq!((parent_of("/etc/x").as_str(), parent_of("/etc").as_str(), join("/", "etc").as_str()), ("/etc", "/", "/etc"));
        assert!(can_go_up("/etc") && !can_go_up("/"));
        assert_eq!(crumbs("/etc/x", "Home", "Trash", "Recent", None), vec![("/".into(), "/".into()), ("etc".into(), "/etc".into()), ("x".into(), "/etc/x".into())]);
        assert_eq!(abs(Path::new("/home/a"), "/etc/x"), Some("/etc/x".into()));
        assert_eq!(volume_id("@volumes/sdb1/x"), Some("sdb1"));
    }

    #[test]
    fn history_goes_both_ways() {
        let mut h = History::default();
        h.went("");
        h.went("Documents");
        assert_eq!(h.go_back("Documents/Work").as_deref(), Some("Documents"));
        assert_eq!(h.go_back("Documents").as_deref(), Some(""));
        assert_eq!(h.go_back(""), None);
        assert_eq!(h.go_forward("").as_deref(), Some("Documents"));
        h.went("Documents");
        assert!(h.forward.is_empty());
    }

    #[test]
    fn words() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2_516_582), "2.4 MB");
        assert_eq!(format_size(52_428_800), "50 MB");
        assert_eq!(mode_string(0o754), "rwxr-xr--");
        let v = vec![e("apple", false, 0, 0), e("Banana", false, 0, 0), e("berry", false, 0, 0)];
        let o = [0, 1, 2];
        assert_eq!(type_ahead(&v, &o, 0, "b"), Some(1));
        assert_eq!(type_ahead(&v, &o, 2, "b"), Some(2));
        assert_eq!(type_ahead(&v, &o, 0, "z"), None);
    }

    #[test]
    fn lists_a_real_folder() {
        let dir = std::env::temp_dir().join(format!("lite-files-model-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Sub/inner")).unwrap();
        std::fs::write(dir.join("a.txt"), b"hello").unwrap();
        std::fs::write(dir.join("Sub/x"), b"").unwrap();
        std::os::unix::fs::symlink(dir.join("Sub"), dir.join("link")).unwrap();
        let mut v = list(&dir, "Docs").unwrap();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(v.len(), 3);
        assert_eq!((v[0].name.as_str(), v[0].rel.as_str(), v[0].size, v[0].class), ("Sub", "Docs/Sub", 0, Class::Folder));
        assert_eq!(v[0].count, Some(2));
        assert_eq!((v[1].size, v[1].class, v[1].ext.as_str()), (5, Class::Text, "txt"));
        assert!(v[2].dir && v[2].link);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
