//! What the search finds besides the apps: the settings and the files of the home.
//!
//! Nothing is kept between two openings and no index is written: the first letter
//! typed starts a thread that asks Settings for its list (`lite-settings index`) and
//! reads the names in the home folder, nearest folders first, for a few seconds at
//! most. Closing the launcher stops it and gives the memory back.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_core::text::fold;

/// Names read at most, and for how long: a home on a slow disk stays searchable
/// where it matters, near its top.
const NAMES: usize = 60_000;
const TIME: Duration = Duration::from_secs(6);
/// Rows shown of each kind.
const SETTINGS: usize = 4;
const FILES: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// The category and the key of the setting.
    Setting(String, String),
    File(PathBuf),
    Folder(PathBuf),
}

/// One row under the apps.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub title: String,
    pub sub: String,
    pub act: Act,
}

impl Row {
    pub fn icon(&self) -> &'static str {
        match self.act {
            Act::Setting(..) => "ui/settings",
            Act::File(_) => "ui/doc",
            Act::Folder(_) => "ui/folder",
        }
    }

    pub fn is_setting(&self) -> bool {
        matches!(self.act, Act::Setting(..))
    }

    pub fn open(&self) {
        let quiet = |mut c: Command| c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
        // The shell puts the program in the background and ends: nothing to wait for.
        let start = |script: &str, args: &[&std::ffi::OsStr]| {
            let mut c = Command::new("sh");
            c.arg("-c").arg(script).arg("sh").args(args);
            quiet(c)
        };
        match &self.act {
            Act::Setting(cat, key) => lite_core::bus::send_or_start("lite-settings", &format!("open {cat} {key}")),
            Act::Folder(p) => {
                start("setsid lite-files \"$1\" &", &[p.as_os_str()]);
            }
            // The app of its type; when nothing opens it, Files shows it.
            Act::File(p) => {
                let p = p.to_string_lossy().into_owned();
                let _ = std::thread::Builder::new().name("open".into()).spawn(move || {
                    lite_core::open::target(&p) || lite_core::open::spawn(&["lite-files".into(), format!("look {p}")])
                });
            }
        }
    }
}

struct Setting {
    cat: String,
    key: String,
    title: String,
    group: String,
    words: String,
}

struct Name {
    /// Folded, to look in.
    low: String,
    path: PathBuf,
    folder: bool,
    depth: u8,
}

enum News {
    Settings(Vec<Setting>),
    Names(Vec<Name>),
}

pub struct Finder {
    home: PathBuf,
    settings: Vec<Setting>,
    names: Vec<Name>,
    news: Receiver<News>,
    /// Readable when there is news.
    bell: UnixStream,
    /// The thread is done: its end of the bell is closed, and would ring for ever.
    over: bool,
    stop: Arc<AtomicBool>,
}

impl Drop for Finder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Finder {
    pub fn start() -> Option<Finder> {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let (bell, mut ring) = UnixStream::pair().ok()?;
        bell.set_nonblocking(true).ok()?;
        let (tx, news) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (root, end) = (home.clone(), stop.clone());
        std::thread::Builder::new()
            .name("find".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                if tx.send(News::Settings(ask_settings())).is_err() || ring.write_all(b"s").is_err() {
                    return;
                }
                walk(&root, &end, &tx, &mut ring);
            })
            .ok()?;
        Some(Finder { home, settings: Vec::new(), names: Vec::new(), news, bell, over: false, stop })
    }

    /// What to wait on, while there is more to come.
    pub fn bell(&self) -> Option<BorrowedFd<'_>> {
        (!self.over).then(|| self.bell.as_fd())
    }

    /// Takes what the thread found; whether there was any.
    pub fn take(&mut self) -> bool {
        let mut buf = [0u8; 64];
        loop {
            match (&self.bell).read(&mut buf) {
                Ok(0) => {
                    self.over = true;
                    break;
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        let mut any = false;
        while let Ok(n) = self.news.try_recv() {
            any = true;
            match n {
                News::Settings(s) => self.settings = s,
                News::Names(mut l) => self.names.append(&mut l),
            }
        }
        any
    }

    /// The rows for `query`: settings first, then files, the closest names first.
    pub fn rows(&self, query: &str) -> Vec<Row> {
        let query = fold(query);
        let words: Vec<&str> = query.split_whitespace().collect();
        // One letter is in every name.
        if words.iter().map(|w| w.chars().count()).sum::<usize>() < 2 {
            return Vec::new();
        }
        let all = |hay: &str| words.iter().all(|w| hay.contains(w));
        let mut set: Vec<&Setting> = self.settings.iter().filter(|s| all(&s.words)).collect();
        // Those that say it in their own name before those of a page that does.
        set.sort_by_key(|s| !all(&fold(&s.title)));
        let mut out: Vec<Row> = set.into_iter().take(SETTINGS).map(|s| Row { title: s.title.clone(), sub: s.group.clone(), act: Act::Setting(s.cat.clone(), s.key.clone()) }).collect();
        let mut found: Vec<(u8, u8, usize, &Name)> = self
            .names
            .iter()
            .filter(|n| all(&n.low))
            .map(|n| {
                let begins = match words.first() {
                    Some(w) if n.low.starts_with(w) => 0,
                    Some(w) if n.low.split(|c: char| !c.is_alphanumeric()).any(|p| p.starts_with(w)) => 1,
                    _ => 2,
                };
                (begins, n.depth, n.low.len(), n)
            })
            .collect();
        found.sort_by_key(|a| (a.0, a.1, a.2));
        out.extend(found.into_iter().take(FILES).map(|(_, _, _, n)| Row {
            title: n.path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(),
            sub: short(&self.home, n.path.parent().unwrap_or(&self.home)),
            act: if n.folder { Act::Folder(n.path.clone()) } else { Act::File(n.path.clone()) },
        }));
        out
    }
}

/// The folder of a file as seen from the home: `Documents/Trips`, `~` for the home itself.
fn short(home: &Path, p: &Path) -> String {
    match p.strip_prefix(home) {
        Ok(r) if r.as_os_str().is_empty() => "~".into(),
        Ok(r) => r.display().to_string(),
        Err(_) => p.display().to_string(),
    }
}

fn ask_settings() -> Vec<Setting> {
    let out = Command::new("lite-settings").arg("index").stdin(Stdio::null()).stderr(Stdio::null()).output();
    out.map(|o| parse(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default()
}

/// Lines of `category TAB key TAB title TAB category's name TAB more words`.
fn parse(text: &str) -> Vec<Setting> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            let (cat, key, title, group) = (f.next()?, f.next()?, f.next()?, f.next()?);
            Some(Setting { cat: cat.into(), key: key.into(), title: title.into(), group: group.into(), words: fold(&format!("{title} {group} {}", f.next().unwrap_or(""))) })
        })
        .collect()
}

/// Folders no one looks for a document in.
fn skipped(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "node_modules" | "target" | "__pycache__" | "lost+found")
}

/// The names under `root`, breadth first: hidden ones, build folders and what links
/// lead to are left out.
fn walk(root: &Path, stop: &AtomicBool, tx: &Sender<News>, ring: &mut UnixStream) {
    let end = Instant::now() + TIME;
    let mut todo = VecDeque::from([(root.to_path_buf(), 0u8)]);
    let (mut part, mut total) = (Vec::new(), 0);
    while let Some((dir, depth)) = todo.pop_front() {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        if total >= NAMES || Instant::now() > end {
            break;
        }
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if skipped(&name) {
                continue;
            }
            let folder = e.file_type().is_ok_and(|t| t.is_dir());
            if folder && depth < 12 {
                todo.push_back((e.path(), depth + 1));
            }
            part.push(Name { low: fold(&name), path: e.path(), folder, depth });
            total += 1;
        }
        // In few, growing parts: each is a new look at the rows.
        if part.len() >= 4000 && (tx.send(News::Names(std::mem::take(&mut part))).is_err() || ring.write_all(b"n").is_err()) {
            return;
        }
    }
    let _ = tx.send(News::Names(part));
    let _ = ring.write_all(b"n");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finder(settings: Vec<Setting>, names: Vec<Name>) -> Finder {
        let (bell, _) = UnixStream::pair().unwrap();
        Finder { home: "/home/u".into(), settings, names, news: channel().1, bell, over: false, stop: Arc::default() }
    }

    fn name(p: &str, folder: bool) -> Name {
        let path = PathBuf::from(p);
        Name { low: fold(&path.file_name().unwrap().to_string_lossy()), depth: (p.matches('/').count() - 3) as u8, path, folder }
    }

    #[test]
    fn settings_come_first_and_by_their_own_name() {
        let s = parse("display\tk.scale\tScale\tDisplay\t\ndisplay\tk.lum\tLuminosità\tDisplay\tbrightness\nbroken line\n");
        let f = finder(s, vec![name("/home/u/luminous.txt", false)]);
        let r = f.rows("lumi");
        assert_eq!((r[0].title.as_str(), r[0].act.clone()), ("Luminosità", Act::Setting("display".into(), "k.lum".into())));
        assert_eq!((r[1].title.as_str(), r[1].sub.as_str()), ("luminous.txt", "~"));
        assert_eq!(f.rows("display").len(), 2, "a page's name finds its settings");
        assert_eq!(f.rows("bright").len(), 1);
    }

    #[test]
    fn the_closest_name_wins() {
        let f = finder(vec![], vec![name("/home/u/a/b/Report.pdf", false), name("/home/u/old_report.txt", false), name("/home/u/a/Reports", true), name("/home/u/subreport", false)]);
        let r: Vec<_> = f.rows("report").into_iter().map(|r| r.title).collect();
        assert_eq!(r, ["Reports", "Report.pdf", "old_report.txt", "subreport"]);
        assert_eq!(f.rows("REPORT pdf")[0].sub, "a/b");
        assert_eq!(f.rows("reports")[0].icon(), "ui/folder");
        assert!(f.rows("r").is_empty() && f.rows("  ").is_empty() && f.rows("nothing").is_empty());
    }

    #[test]
    fn the_walk_leaves_out_what_is_hidden() {
        let root = std::env::temp_dir().join(format!("lite-find-{}", std::process::id()));
        for d in ["Documents/deep", ".cache", "node_modules/x"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for f in ["Documents/deep/letter.odt", ".cache/letter.odt", "node_modules/x/letter.odt", ".letter"] {
            std::fs::write(root.join(f), "").unwrap();
        }
        // A link back to the top does not go round for ever.
        std::os::unix::fs::symlink(&root, root.join("Documents/up")).unwrap();
        let (tx, rx) = channel();
        let (mut a, _b) = UnixStream::pair().unwrap();
        walk(&root, &AtomicBool::new(false), &tx, &mut a);
        drop(tx);
        let found: Vec<_> = rx.iter().flat_map(|n| if let News::Names(l) = n { l } else { vec![] }).map(|n| n.path.strip_prefix(&root).unwrap().to_path_buf()).collect();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(found.iter().filter(|p| p.ends_with("letter.odt")).count(), 1);
        assert_eq!(found.len(), 4, "{found:?}");
        // Stopped, it says nothing.
        let (tx, rx) = channel();
        walk(Path::new("/"), &AtomicBool::new(true), &tx, &mut a);
        drop(tx);
        assert!(rx.iter().next().is_none());
    }
}
