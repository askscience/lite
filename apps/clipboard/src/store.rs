//! The history: what was copied, newest first, within a memory limit; on the disk
//! only when the user wants it kept after the session.

use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use lite_ui::tiny_skia::Pixmap;
use serde_json::json;

use crate::watch::{Format, FILES, IMAGES};

/// The most items, however small.
const MAX: usize = 200;
/// How much of a text the list shows and the search looks at.
const SHOWN: usize = 400;
const SEARCHED: usize = 64 << 10;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Text,
    Image,
    Files,
}

pub struct Item {
    pub id: u64,
    pub kind: Kind,
    pub formats: Vec<Format>,
    pub pinned: bool,
    /// The first two lines, cut short.
    pub lines: (String, String),
    /// An image's own size, once looked at, and its picture for the list.
    pub size: Option<(u32, u32)>,
    pub thumb: Option<Rc<Pixmap>>,
}

impl Item {
    pub fn new(id: u64, formats: Vec<Format>, pinned: bool) -> Option<Item> {
        let f = formats.first()?;
        let kind = if IMAGES.contains(&f.mime.as_str()) {
            Kind::Image
        } else if formats.iter().any(|f| f.mime == FILES) {
            Kind::Files
        } else {
            Kind::Text
        };
        let lines = if kind == Kind::Image { Default::default() } else { lines(kind, &formats) };
        if kind != Kind::Image && lines.0.is_empty() {
            return None; // Only spaces: nothing to show or to look for.
        }
        Some(Item { id, kind, formats, pinned, lines, size: None, thumb: None })
    }

    pub fn bytes(&self) -> usize {
        self.formats.iter().map(|f| f.data.len()).sum()
    }

    fn same(&self, o: &Item) -> bool {
        self.kind == o.kind && self.formats[0].data == o.formats[0].data
    }

    /// Whether the words of `q` (lower case) are all in it.
    pub fn matches(&self, q: &str) -> bool {
        if q.trim().is_empty() {
            return true;
        }
        if self.kind == Kind::Image {
            return false;
        }
        let d = &self.formats[0].data;
        let text = String::from_utf8_lossy(&d[..d.len().min(SEARCHED)]).to_lowercase();
        q.split_whitespace().all(|w| text.contains(w))
    }
}

/// `%20` and its like in a file's address.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What the list shows of an item: its first two lines with words in them, or the
/// names of the files.
fn lines(kind: Kind, formats: &[Format]) -> (String, String) {
    let f = if kind == Kind::Files { formats.iter().find(|f| f.mime == FILES).unwrap_or(&formats[0]) } else { &formats[0] };
    let text = String::from_utf8_lossy(&f.data[..f.data.len().min(SHOWN * 4)]);
    if kind == Kind::Files {
        let mut names = text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| unescape(l.trim_end_matches('/').rsplit('/').next().unwrap_or(l)));
        let first = names.next().unwrap_or_default();
        return (first, names.collect::<Vec<_>>().join(", "));
    }
    let squeeze = |l: &str| l.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(SHOWN / 2).collect::<String>();
    let mut l = text.lines().map(squeeze).filter(|l| !l.is_empty());
    (l.next().unwrap_or_default(), l.next().unwrap_or_default())
}

#[derive(Default)]
pub struct Store {
    /// Newest first, the pinned ones before the others.
    pub items: Vec<Item>,
    /// Where they are kept, when they are.
    dir: Option<PathBuf>,
    last: u64,
}

pub fn state_dir() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into())).join(".local/state"));
    base.join("lite/clipboard")
}

impl Store {
    /// A number that grows with the time, also across sessions.
    fn new_id(&mut self) -> u64 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_micros() as u64);
        self.last = now.max(self.last + 1);
        self.last
    }

    pub fn get(&self, id: u64) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    /// Puts the newest copy on top; one already there only moves. Its id, unless the
    /// limit leaves no room for it.
    pub fn add(&mut self, formats: Vec<Format>, limit: usize) -> Option<u64> {
        let id = self.new_id();
        let mut it = Item::new(id, formats, false).filter(|i| i.bytes() <= limit)?;
        if let Some(k) = self.items.iter().position(|x| x.same(&it)) {
            let old = self.items.remove(k);
            self.erase(&old);
            (it.pinned, it.size, it.thumb) = (old.pinned, old.size, old.thumb);
        }
        self.write(&it);
        let at = if it.pinned { 0 } else { self.pins() };
        self.items.insert(at, it);
        self.trim(limit);
        self.get(id).map(|i| i.id)
    }

    fn pins(&self) -> usize {
        self.items.iter().take_while(|i| i.pinned).count()
    }

    /// Drops the oldest until the rest fits; what is pinned stays.
    pub fn trim(&mut self, limit: usize) {
        let mut sum: usize = self.items.iter().map(Item::bytes).sum();
        while (sum > limit || self.items.len() > MAX) && self.items.last().is_some_and(|i| !i.pinned) {
            let i = self.items.pop().expect("an item");
            sum -= i.bytes();
            self.erase(&i);
        }
    }

    pub fn remove(&mut self, id: u64) {
        if let Some(k) = self.items.iter().position(|i| i.id == id) {
            let i = self.items.remove(k);
            self.erase(&i);
        }
    }

    pub fn toggle_pin(&mut self, id: u64) {
        let Some(k) = self.items.iter().position(|i| i.id == id) else { return };
        let mut it = self.items.remove(k);
        self.erase(&it);
        it.pinned = !it.pinned;
        self.write(&it);
        // Among its own kind it goes where its age says.
        let at = self.items.iter().position(|x| (x.pinned, x.id) < (it.pinned, it.id)).unwrap_or(self.items.len());
        self.items.insert(at, it);
    }

    /// Forgets everything that is not pinned, or with `all` the pinned too.
    pub fn clear(&mut self, all: bool) {
        for i in std::mem::take(&mut self.items) {
            if i.pinned && !all {
                self.items.push(i);
            } else {
                self.erase(&i);
            }
        }
    }

    // ---------- the disk ----------

    /// Starts keeping the history in `dir` (reading what is there, adding what is
    /// here), or with `None` stops and removes what was kept.
    pub fn keep(&mut self, dir: Option<PathBuf>, limit: usize) {
        if dir == self.dir {
            return;
        }
        match dir {
            None => {
                if let Some(d) = self.dir.take() {
                    let _ = std::fs::remove_dir_all(d);
                }
            }
            Some(d) => {
                if std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&d).is_err() {
                    return;
                }
                let mut old: Vec<Item> = std::fs::read_dir(&d).into_iter().flatten().flatten().filter_map(|e| load(&e.path())).collect();
                self.dir = Some(d);
                for i in &self.items {
                    self.write(i);
                }
                old.retain(|o| !self.items.iter().any(|i| i.same(o)));
                self.items.append(&mut old);
                self.items.sort_by_key(|i| std::cmp::Reverse((i.pinned, i.id)));
                self.last = self.items.iter().map(|i| i.id).max().unwrap_or(0).max(self.last);
                self.trim(limit);
            }
        }
    }

    fn path(&self, i: &Item) -> Option<PathBuf> {
        Some(self.dir.as_ref()?.join(if i.pinned { format!("{}.pin", i.id) } else { i.id.to_string() }))
    }

    fn write(&self, i: &Item) {
        let Some(p) = self.path(i) else { return };
        let head = json!(i.formats.iter().map(|f| json!([f.mime, f.data.len()])).collect::<Vec<_>>()).to_string();
        // A dot: a half-written file is not an item.
        let tmp = p.with_file_name(format!(".{}", i.id));
        let done = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).and_then(|mut f| {
            writeln!(f, "{head}")?;
            i.formats.iter().try_for_each(|x| f.write_all(&x.data))
        });
        if done.and_then(|_| std::fs::rename(&tmp, &p)).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    fn erase(&self, i: &Item) {
        if let Some(p) = self.path(i) {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn load(p: &std::path::Path) -> Option<Item> {
    let name = p.file_name()?.to_str()?;
    let (id, pinned) = name.strip_suffix(".pin").map_or((name, false), |n| (n, true));
    let id = id.parse().ok()?;
    let mut all = Vec::new();
    std::fs::File::open(p).ok()?.read_to_end(&mut all).ok()?;
    let nl = all.iter().position(|b| *b == b'\n')?;
    let head: Vec<(String, usize)> = serde_json::from_slice(&all[..nl]).ok()?;
    let mut at = nl + 1;
    let mut formats = Vec::new();
    for (mime, len) in head {
        formats.push(Format { mime, data: all.get(at..at.checked_add(len)?)?.into() });
        at += len;
    }
    Item::new(id, formats, pinned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Vec<Format> {
        vec![Format { mime: "text/plain".into(), data: s.as_bytes().into() }]
    }

    fn shown(s: &Store) -> Vec<&str> {
        s.items.iter().map(|i| i.lines.0.as_str()).collect()
    }

    #[test]
    fn newest_first_and_a_second_copy_only_moves() {
        let mut s = Store::default();
        for t in ["a", "b", "a", "  \n "] {
            s.add(text(t), 100);
        }
        assert_eq!(shown(&s), ["a", "b"]);
    }

    #[test]
    fn pinned_items_stay_on_top_and_through_the_limit() {
        let mut s = Store::default();
        let a = s.add(text("aaaa"), 10).unwrap();
        s.toggle_pin(a);
        s.add(text("bbbb"), 10);
        s.add(text("cccc"), 10);
        assert_eq!(shown(&s), ["aaaa", "cccc"]);
        assert_eq!(s.add(text("much too long"), 10), None);
        s.add(text("dd"), 10);
        s.clear(false);
        assert_eq!(shown(&s), ["aaaa"]);
        s.toggle_pin(a);
        s.clear(false);
        assert!(s.items.is_empty());
    }

    #[test]
    fn lines_words_and_file_names() {
        let i = Item::new(1, text("\n  Hello   there \n\n second line\nthird"), false).unwrap();
        assert_eq!(i.lines, ("Hello there".to_string(), "second line".to_string()));
        assert!(i.matches("third hello") && !i.matches("hello x") && i.matches(" "));
        let f = vec![Format { mime: FILES.into(), data: b"file:///home/x/My%20notes.txt\r\nfile:///tmp/dir/\r\n".as_slice().into() }];
        let i = Item::new(1, f, false).unwrap();
        assert_eq!((i.kind, i.lines), (Kind::Files, ("My notes.txt".into(), "dir".into())));
    }

    #[test]
    fn kept_only_when_asked_and_gone_when_not() {
        let d = std::env::temp_dir().join(format!("lite-clipboard-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut s = Store::default();
        s.keep(Some(d.clone()), 100);
        let a = s.add(text("one"), 100).unwrap();
        s.add(text("two"), 100);
        s.toggle_pin(a);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(d.join(format!("{a}.pin"))).unwrap().permissions().mode() & 0o777, 0o600);
        let mut n = Store::default();
        n.add(text("new"), 100);
        n.keep(Some(d.clone()), 100);
        assert_eq!(shown(&n), ["one", "new", "two"]);
        n.remove(a);
        n.keep(None, 100);
        assert_eq!(shown(&n), ["new", "two"]);
        assert!(!d.exists());
    }
}
