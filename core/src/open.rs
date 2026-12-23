//! Which app opens a file or a link, and opening it: the one place every app of
//! Lite asks, so a double click in Files, a link in Mail and a result in the
//! launcher all end in the same program.
//!
//! The order is freedesktop's "Association between MIME types and
//! applications", with one step of Lite's own (docs/default-apps.md):
//!
//! 1. the user's choice: `~/.config/{lite-,sway-,}mimeapps.list`, and the old
//!    place in `~/.local/share/applications`;
//! 2. the administrator's: the same files in `/etc/xdg`;
//! 3. Lite's own app for the type, when installed: `lite-mimeapps.list` (which
//!    is also installed, for the programs that are not Lite's), then any `lite-*`
//!    entry that names the type;
//! 4. the distribution's `mimeapps.list` in `/usr/share/applications`: what the
//!    vendor ships for everybody is not a choice of this user;
//! 5. any other app whose entry names the type;
//! 6. the same for what the type is a kind of (a Rust source is plain text);
//! 7. `xdg-open`.
//!
//! [`choose`] writes a choice where every other program reads it.
//!
//! The entries and lists are read on the first question, and again when one of
//! their folders or files changed.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::mime;

/// Lite's own defaults: the file the session installs for other programs too.
pub const LITE_LIST: &str = include_str!("../data/lite-mimeapps.list");
/// The desktops whose lists count (`XDG_CURRENT_DESKTOP` of the session).
const DESKTOPS: [&str; 2] = ["lite", "sway"];

/// An application that can open files or links.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DesktopApp {
    /// The desktop file name (`org.gnome.eog.desktop`).
    pub id: String,
    pub name: String,
    pub exec: String,
    pub icon: String,
    pub mimes: Vec<String>,
    /// Runs in a terminal.
    pub terminal: bool,
    /// Not in menus (`NoDisplay`): opens files, but is offered last.
    pub quiet: bool,
}

impl DesktopApp {
    pub fn is_lite(&self) -> bool {
        self.id.starts_with("lite-")
    }

    /// Whether its entry names the type, under any of its names.
    pub fn opens(&self, mime: &str) -> bool {
        self.names_one(&mime::names(mime))
    }

    fn names_one(&self, names: &[String]) -> bool {
        self.mimes.iter().any(|m| names.iter().any(|n| n == m || m.strip_suffix("/*").is_some_and(|g| n.split('/').next() == Some(g))))
    }
}

/// Who an association comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Who {
    User,
    Admin,
    Vendor,
}

/// One `mimeapps.list`, read.
struct List {
    from: Who,
    defaults: HashMap<String, Vec<String>>,
    added: HashMap<String, Vec<String>>,
    removed: HashMap<String, Vec<String>>,
}

#[derive(Default)]
pub struct Apps {
    apps: Vec<DesktopApp>,
    /// The nearest to the user first.
    lists: Vec<List>,
    /// What the folders and lists looked like when read.
    stamp: Option<Vec<Option<SystemTime>>>,
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

/// `$XDG_DATA_HOME` and the system's data folders, Flatpak's exports with them.
pub(crate) fn data_dirs() -> Vec<PathBuf> {
    let home = home();
    let mut out = vec![std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"))];
    let sys = std::env::var("XDG_DATA_DIRS").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let flatpak = [home.join(".local/share/flatpak/exports/share"), PathBuf::from("/var/lib/flatpak/exports/share")];
    for d in sys.split(':').filter(|s| !s.is_empty()).map(PathBuf::from).chain(flatpak) {
        if !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".config"))
}

/// Every `mimeapps.list` that may exist, the nearest to the user first.
fn list_files() -> Vec<(PathBuf, Who)> {
    let names: Vec<String> = DESKTOPS.iter().map(|d| format!("{d}-mimeapps.list")).chain(["mimeapps.list".to_string()]).collect();
    let mut out = Vec::new();
    let mut add = |dir: PathBuf, from| out.extend(names.iter().map(|n| (dir.join(n), from)));
    add(config_home(), Who::User);
    let data = data_dirs();
    add(data[0].join("applications"), Who::User);
    let sys = std::env::var("XDG_CONFIG_DIRS").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/etc/xdg".into());
    for d in sys.split(':').filter(|s| !s.is_empty()) {
        add(PathBuf::from(d), Who::Admin);
    }
    for d in &data[1..] {
        add(d.join("applications"), Who::Vendor);
    }
    out
}

/// The `[Desktop Entry]` group of a desktop file: an app that takes files.
pub fn parse_entry(id: &str, text: &str, lang: &str) -> Option<DesktopApp> {
    let mut in_entry = false;
    let mut a = DesktopApp { id: id.to_string(), ..DesktopApp::default() };
    let (mut hidden, mut app, mut local) = (false, false, String::new());
    let local_key = format!("Name[{lang}]");
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "Name" => a.name = v.to_string(),
            "Exec" => a.exec = v.to_string(),
            "Icon" => a.icon = v.to_string(),
            "MimeType" => a.mimes = split(v),
            "Type" => app = v == "Application",
            "Terminal" => a.terminal = v == "true",
            "NoDisplay" => a.quiet = v == "true",
            "Hidden" => hidden = v == "true",
            _ if k == local_key => local = v.to_string(),
            _ => {}
        }
    }
    if !local.is_empty() {
        a.name = local;
    }
    (app && !hidden && !a.exec.is_empty() && !a.mimes.is_empty()).then_some(a)
}

fn split(v: &str) -> Vec<String> {
    v.split(';').map(str::trim).filter(|m| !m.is_empty()).map(str::to_string).collect()
}

fn parse_list(text: &str, from: Who) -> List {
    let mut l = List { from, defaults: HashMap::new(), added: HashMap::new(), removed: HashMap::new() };
    let mut group = "";
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            group = line;
            continue;
        }
        let map = match group {
            "[Default Applications]" => &mut l.defaults,
            "[Added Associations]" => &mut l.added,
            "[Removed Associations]" => &mut l.removed,
            _ => continue,
        };
        if line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            map.entry(k.trim().to_string()).or_insert_with(|| split(v));
        }
    }
    l
}

impl Apps {
    /// Reads the entries and lists, unless they are as they were.
    fn load(&mut self) {
        let files = list_files();
        let dirs: Vec<PathBuf> = data_dirs().into_iter().map(|d| d.join("applications")).collect();
        let time = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let stamp: Vec<Option<SystemTime>> = dirs.iter().map(|d| time(d)).chain(files.iter().map(|f| time(&f.0))).collect();
        if self.stamp.as_ref() == Some(&stamp) {
            return;
        }
        self.stamp = Some(stamp);
        self.apps.clear();
        let lang = lite_ui::i18n::language().to_string();
        let mut seen = std::collections::HashSet::new();
        for dir in dirs {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let mut names: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "desktop")).collect();
            names.sort();
            for p in names {
                let id = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                // The user's entry hides the system's of the same name.
                if !seen.insert(id.clone()) {
                    continue;
                }
                if let Some(app) = std::fs::read_to_string(&p).ok().and_then(|t| parse_entry(&id, &t, &lang)) {
                    // An entry whose program is gone opens nothing.
                    if command(&app.exec, &[]).first().is_some_and(|c| which(c).is_some()) {
                        self.apps.push(app);
                    }
                }
            }
        }
        self.lists = files.into_iter().filter_map(|(f, from)| std::fs::read_to_string(f).ok().map(|t| parse_list(&t, from))).collect();
    }

    fn by_id(&self, id: &str) -> Option<&DesktopApp> {
        self.apps.iter().find(|a| a.id == id)
    }

    /// The installed app `id` (`lite-pdf.desktop`), when it opens anything.
    pub fn get(&mut self, id: &str) -> Option<DesktopApp> {
        self.load();
        self.by_id(id).cloned()
    }

    /// Adds the apps for one type (all its names), the default first; entries
    /// kept out of the menus last, unless a list names them.
    fn level(&self, names: &[String], out: &mut Vec<DesktopApp>) {
        let mut add = |a: &DesktopApp| {
            if !out.iter().any(|x| x.id == a.id) {
                out.push(a.clone());
            }
        };
        let ids = |map: &HashMap<String, Vec<String>>| -> Vec<String> { names.iter().filter_map(|n| map.get(n)).flatten().cloned().collect() };
        let removed: Vec<String> = self.lists.iter().filter(|l| l.from != Who::Vendor).flat_map(|l| ids(&l.removed)).collect();
        let lists = |from: &[Who]| -> Vec<&DesktopApp> {
            let l: Vec<&List> = self.lists.iter().filter(|l| from.contains(&l.from)).collect();
            let all = l.iter().flat_map(|l| ids(&l.defaults)).chain(l.iter().flat_map(|l| ids(&l.added)));
            all.filter_map(|id| self.by_id(&id)).collect()
        };
        lists(&[Who::User]).into_iter().for_each(&mut add);
        lists(&[Who::Admin]).into_iter().for_each(&mut add);
        let mine = parse_list(LITE_LIST, Who::Vendor);
        let keep = |a: &&DesktopApp| !removed.contains(&a.id);
        ids(&mine.defaults).iter().filter_map(|id| self.by_id(id)).filter(keep).for_each(&mut add);
        let named: Vec<&DesktopApp> = self.apps.iter().filter(|a| a.names_one(names)).filter(keep).collect();
        named.iter().filter(|a| a.is_lite() && !a.quiet).for_each(|a| add(a));
        lists(&[Who::Vendor]).into_iter().filter(keep).for_each(&mut add);
        named.iter().filter(|a| !a.quiet).for_each(|a| add(a));
        named.iter().for_each(|a| add(a));
    }

    /// The apps for `mime`, the default first, then the ones for what it is a kind of.
    pub fn for_mime(&mut self, mime: &str) -> Vec<DesktopApp> {
        self.load();
        let mut out = Vec::new();
        self.level(&mime::names(mime), &mut out);
        for p in mime::parents(mime) {
            self.level(&mime::names(&p), &mut out);
        }
        out
    }

    /// The app the user chose for exactly this type, when it is installed.
    pub fn chosen(&mut self, mime: &str) -> Option<DesktopApp> {
        self.load();
        let names = mime::names(mime);
        let lists = self.lists.iter().filter(|l| l.from == Who::User);
        lists.flat_map(|l| names.iter().filter_map(|n| l.defaults.get(n)).flatten()).find_map(|id| self.by_id(id)).cloned()
    }

    /// What opens `mime` when the user chooses nothing.
    pub fn automatic(&mut self, mime: &str) -> Option<DesktopApp> {
        self.load();
        let user: Vec<List> = {
            let (user, rest): (Vec<List>, Vec<List>) = std::mem::take(&mut self.lists).into_iter().partition(|l| l.from == Who::User);
            self.lists = rest;
            user
        };
        let mut out = Vec::new();
        self.level(&mime::names(mime), &mut out);
        self.lists.splice(0..0, user);
        out.into_iter().next()
    }

    /// Installed apps whose entries name one of `mimes`, by name, Lite's first.
    pub fn openers(&mut self, mimes: &[&str]) -> Vec<DesktopApp> {
        self.load();
        let names: Vec<String> = mimes.iter().flat_map(|m| mime::names(m)).collect();
        let mut out: Vec<DesktopApp> = self.apps.iter().filter(|a| !a.quiet && a.names_one(&names)).cloned().collect();
        out.sort_by_key(|a| (!a.is_lite(), a.name.to_lowercase()));
        out
    }
}

// ---------- choosing ----------

/// Makes app `id` the user's default for `mimes` (`None`: back to automatic),
/// in `~/.config/mimeapps.list`; the rest of the file stays as it is.
pub fn choose(mimes: &[String], id: Option<&str>) -> std::io::Result<()> {
    let dir = config_home();
    // A choice in a list of this desktop alone would win over the new one.
    for d in DESKTOPS {
        let p = dir.join(format!("{d}-mimeapps.list"));
        if p.exists() {
            edit_file(&p, mimes, None)?;
        }
    }
    edit_file(&dir.join("mimeapps.list"), mimes, id)
}

fn edit_file(path: &Path, mimes: &[String], id: Option<&str>) -> std::io::Result<()> {
    // A link (dotfiles kept elsewhere) stays a link: the file it names changes.
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let old = match std::fs::read_to_string(&path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        // Unreadable, or not text: never written over.
        Err(e) => return Err(e),
    };
    let new = edited(old.as_deref().unwrap_or(""), mimes, id);
    if new == old.as_deref().unwrap_or("") {
        return Ok(());
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".mimeapps.{}.tmp", std::process::id()));
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        if let Ok(m) = std::fs::metadata(&path) {
            f.set_permissions(m.permissions())?;
        }
        f.write_all(new.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, &path)
    };
    write().inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// `text` with the default of `mimes` set to `id`, or their lines taken out.
fn edited(text: &str, mimes: &[String], id: Option<&str>) -> String {
    const GROUP: &str = "[Default Applications]";
    let mut out = String::with_capacity(text.len() + 256);
    let mut left: Vec<&String> = mimes.iter().collect();
    let line_of = |m: &str| id.map(|id| format!("{m}={id}\n"));
    let mut inside = false;
    // Where new lines of the group go: after its last line that says something.
    let mut end = None;
    for line in text.split_inclusive('\n') {
        let l = line.trim();
        if l.starts_with('[') {
            inside = l == GROUP;
        } else if inside {
            if let Some(k) = l.split_once('=').map(|(k, _)| k.trim()).filter(|k| mimes.iter().any(|m| m == k)) {
                // The first line of a type is the one that counts; others go.
                if let Some(i) = left.iter().position(|m| *m == k) {
                    left.remove(i);
                    out.push_str(&line_of(k).unwrap_or_default());
                    end = Some(out.len());
                }
                continue;
            }
        }
        out.push_str(line);
        if inside && !l.is_empty() {
            end = Some(out.len());
        }
    }
    let new: String = left.iter().filter_map(|m| line_of(m)).collect();
    if new.is_empty() {
        return out;
    }
    match end {
        Some(at) => {
            let gap = if out[..at].ends_with('\n') { "" } else { "\n" };
            out.insert_str(at, &format!("{gap}{new}"));
        }
        None => {
            if !out.is_empty() {
                out.push_str(if out.ends_with('\n') { "\n" } else { "\n\n" });
            }
            out.push_str(&format!("{GROUP}\n{new}"));
        }
    }
    out
}

/// A row of Settings > Default apps: what it opens. The first type speaks for
/// all; a choice is written for the ones the app names.
pub struct Kind {
    pub id: &'static str,
    pub mimes: &'static [&'static str],
}

#[rustfmt::skip]
pub const KINDS: &[Kind] = &[
    Kind { id: "web", mimes: &["x-scheme-handler/https", "x-scheme-handler/http", "text/html", "application/xhtml+xml"] },
    Kind { id: "mail", mimes: &["x-scheme-handler/mailto"] },
    Kind { id: "folders", mimes: &["inode/directory"] },
    Kind { id: "photos", mimes: &["image/jpeg", "image/png", "image/webp", "image/gif", "image/bmp", "image/tiff", "image/avif", "image/heif", "image/svg+xml", "image/jxl"] },
    Kind { id: "video", mimes: &["video/mp4", "video/x-matroska", "video/webm", "video/quicktime", "video/x-msvideo", "video/ogg", "video/mpeg", "video/mp2t", "video/x-ms-wmv", "video/x-flv", "video/3gpp"] },
    Kind { id: "music", mimes: &["audio/mpeg", "audio/flac", "audio/ogg", "audio/mp4", "audio/aac", "audio/x-wav", "audio/x-opus+ogg", "audio/x-ms-wma", "audio/x-aiff"] },
    Kind { id: "pdf", mimes: &["application/pdf"] },
    Kind { id: "documents", mimes: &["application/vnd.oasis.opendocument.text", "application/vnd.openxmlformats-officedocument.wordprocessingml.document", "application/msword", "application/rtf", "application/vnd.oasis.opendocument.text-template"] },
    Kind { id: "spreadsheets", mimes: &["application/vnd.oasis.opendocument.spreadsheet", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "application/vnd.ms-excel", "application/vnd.ms-excel.sheet.macroEnabled.12", "text/csv"] },
    Kind { id: "presentations", mimes: &["application/vnd.oasis.opendocument.presentation", "application/vnd.openxmlformats-officedocument.presentationml.presentation", "application/vnd.ms-powerpoint"] },
    Kind { id: "text", mimes: &["text/plain", "text/markdown", "application/json", "application/xml", "application/yaml", "application/toml", "application/x-shellscript", "text/x-python", "text/rust", "text/x-csrc", "text/x-c++src", "text/x-chdr", "text/x-c++hdr", "text/javascript", "application/typescript", "text/css", "text/x-java", "text/x-go", "text/x-patch", "text/x-ini", "application/sql"] },
    Kind { id: "archives", mimes: &["application/zip", "application/x-tar", "application/gzip", "application/x-compressed-tar", "application/x-xz-compressed-tar", "application/x-bzip2-compressed-tar", "application/x-zstd-compressed-tar", "application/x-7z-compressed", "application/vnd.rar"] },
];

/// Under every name a type has: another program may ask by any of them.
pub fn all_names<S: AsRef<str>>(mimes: impl IntoIterator<Item = S>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in mimes {
        let m = m.as_ref();
        for n in mime::names(m) {
            // 3GP's other names are of sounds too: those are not the video app's.
            let other = m.starts_with("video/") && n.starts_with("audio/");
            if !other && !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

/// Makes `app` open a kind (`None`: automatic). Types of the kind the app does
/// not open go back to automatic.
pub fn choose_kind(kind: &Kind, app: Option<&DesktopApp>) -> std::io::Result<()> {
    choose(&all_names(kind.mimes), None)?;
    match app {
        Some(a) => choose(&all_names(kind.mimes.iter().filter(|m| a.opens(m))), Some(&a.id)),
        None => Ok(()),
    }
}

// ---------- opening ----------

/// The words of an `Exec` line with `files` (paths, or links) in place of its
/// field codes.
pub fn command(exec: &str, files: &[String]) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let (mut cur, mut quoted, mut any) = (String::new(), false, false);
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            '\\' if quoted => cur.extend(chars.next()),
            ' ' | '\t' if !quoted => {
                if any || !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            _ => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        words.push(cur);
    }
    let mut out = Vec::new();
    let mut placed = false;
    for w in words {
        match w.as_str() {
            "%f" | "%F" if !placed => {
                out.extend(files.iter().cloned());
                placed = true;
            }
            "%u" | "%U" if !placed => {
                out.extend(files.iter().map(|p| if p.starts_with('/') { format!("file://{}", percent(p)) } else { p.clone() }));
                placed = true;
            }
            "%f" | "%F" | "%u" | "%U" | "%i" | "%c" | "%k" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
            _ => out.push(w.replace("%%", "%")),
        }
    }
    if !placed {
        out.extend(files.iter().cloned());
    }
    out
}

/// The `file://` address of a path.
pub fn file_url(p: &Path) -> String {
    format!("file://{}", percent(&p.to_string_lossy()))
}

fn percent(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `%20` and the like decoded.
pub fn unpercent(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |k: usize| b.get(k).and_then(|c| (*c as char).to_digit(16));
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A file named on a command line: an absolute path from a path, a path
/// relative to where the command was given, or a `file://` address.
pub fn arg_path(arg: &str) -> PathBuf {
    let p = match arg.strip_prefix("file://") {
        // `file://localhost/x` is `/x`.
        Some(rest) => PathBuf::from(unpercent(&rest[rest.find('/').unwrap_or(0)..])),
        None => PathBuf::from(arg),
    };
    if p.is_absolute() {
        return p;
    }
    std::env::current_dir().map(|d| d.join(&p)).unwrap_or(p)
}

/// Starts `argv` on its own, its output dropped. False when it is not installed.
pub fn spawn(argv: &[String]) -> bool {
    if argv.first().is_none_or(|p| which(p).is_none()) {
        return false;
    }
    // The shell puts it in the background and ends: nothing is left to wait for.
    std::process::Command::new("sh")
        .args(["-c", "setsid \"$0\" \"$@\" >/dev/null 2>&1 &"])
        .args(argv)
        .stdin(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Starts `app` with `files` (paths or links).
pub fn start(app: &DesktopApp, files: &[String]) -> bool {
    let mut argv = command(&app.exec, files);
    if app.terminal {
        let term = if which("lite-terminal").is_some() { "lite-terminal" } else { "foot" };
        argv.splice(0..0, [term.to_string(), "-e".to_string()]);
    }
    let ok = spawn(&argv);
    // One window each: when it is open already, on another workspace or behind,
    // it comes forward. (With no such window sway does nothing.)
    if ok && app.is_lite() {
        crate::sway::run_once(&format!("[app_id=\"^{}$\"] focus", app.id.trim_end_matches(".desktop")));
    }
    ok
}

/// Opens the file at `path` with `app`, or the app of its type, or `xdg-open`.
/// False when nothing opens it.
pub fn open(apps: &mut Apps, path: &Path, app: Option<&DesktopApp>) -> bool {
    let file = [path.to_string_lossy().into_owned()];
    match app {
        Some(a) => start(a, &file),
        None => {
            let mime = mime::of(path);
            apps.for_mime(&mime).iter().any(|a| start(a, &file)) || fallback(&mime, &file[0])
        }
    }
}

/// `xdg-open`, when it knows an app for the type: alone it fails without a word.
fn fallback(mime: &str, target: &str) -> bool {
    which("xdg-open").is_some() && {
        let known = std::process::Command::new("xdg-mime").args(["query", "default", mime]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
        known.is_ok_and(|o| !o.stdout.trim_ascii().is_empty()) && spawn(&["xdg-open".into(), target.into()])
    }
}

/// The scheme of a link (`https`), lower case: letters first, as the standard says.
pub fn scheme(url: &str) -> Option<String> {
    let (s, _) = url.split_once(':')?;
    let ok = s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    ok.then(|| s.to_ascii_lowercase())
}

/// Opens a link, a `file://` address or an absolute path. False when nothing
/// opens it. It reads the installed apps: an app's window uses [`later`].
pub fn target(t: &str) -> bool {
    let mut apps = Apps::default();
    if t.starts_with('/') {
        return open(&mut apps, Path::new(t), None);
    }
    match scheme(t).as_deref() {
        Some("file") => open(&mut apps, &arg_path(t), None),
        Some(s) => {
            let mime = format!("x-scheme-handler/{s}");
            let url = [t.to_string()];
            apps.for_mime(&mime).iter().any(|a| start(a, &url)) || fallback(&mime, t)
        }
        None => false,
    }
}

/// [`target`] on a thread of its own: the window does not wait.
pub fn later(t: impl Into<String>) {
    let t = t.into();
    let _ = std::thread::Builder::new().name("open".into()).spawn(move || {
        if !target(&t) {
            eprintln!("lite: nothing opens {t}");
        }
    });
}

/// Whether an app opens links of this scheme.
pub fn opens_scheme(scheme: &str) -> bool {
    !Apps::default().for_mime(&format!("x-scheme-handler/{scheme}")).is_empty()
}

/// The program `name` on PATH (or itself when it is a path).
pub fn which(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        return Path::new(name).exists().then(|| PathBuf::from(name));
    }
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(name)).find(|f| f.is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, mimes: &str) -> DesktopApp {
        DesktopApp { id: format!("{id}.desktop"), name: id.into(), exec: format!("{id} %f"), mimes: split(mimes), ..DesktopApp::default() }
    }

    /// The order without reading this machine: `for_mime` minus `load`.
    fn order(a: &Apps, mime: &str) -> Vec<String> {
        let mut out = Vec::new();
        a.level(&mime::names(mime), &mut out);
        out.into_iter().map(|a| a.name).collect()
    }

    #[test]
    fn exec_lines() {
        let f = vec!["/home/a/My file.png".to_string()];
        assert_eq!(command("eog %U", &f), ["eog", "file:///home/a/My%20file.png"]);
        assert_eq!(command("gimp-2.10 %f --new", &f), ["gimp-2.10", "/home/a/My file.png", "--new"]);
        assert_eq!(command("\"/opt/my app/run\" --x %i %F", &f), ["/opt/my app/run", "--x", "/home/a/My file.png"]);
        assert_eq!(command("viewer", &f), ["viewer", "/home/a/My file.png"]);
        assert_eq!(command("sh -c \"echo \\\"hi\\\"\" %f", &f), ["sh", "-c", "echo \"hi\"", "/home/a/My file.png"]);
        assert_eq!(command("web %u", &["https://a.b/?q=1&c=%20".to_string()]), ["web", "https://a.b/?q=1&c=%20"]);
    }

    #[test]
    fn files_on_the_command_line() {
        assert_eq!(arg_path("file:///home/a/My%20file.png"), Path::new("/home/a/My file.png"));
        assert_eq!(arg_path("file://localhost/a"), Path::new("/a"));
        assert_eq!(arg_path("/a/100%.txt"), Path::new("/a/100%.txt"));
        assert!(arg_path("b.txt").is_absolute());
    }

    #[test]
    fn entries() {
        let t = "[Desktop Entry]\nType=Application\nName=Viewer\nName[it]=Visore\nExec=viewer %f\nMimeType=image/png;image/jpeg;\n[Desktop Action New]\nName=Other\n";
        let a = parse_entry("viewer.desktop", t, "it").unwrap();
        assert_eq!((a.name.as_str(), a.mimes.len(), a.quiet), ("Visore", 2, false));
        let hidden = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nMimeType=a/b;\n";
        assert!(parse_entry("x.desktop", &format!("{hidden}NoDisplay=true\n"), "en").unwrap().quiet);
        assert!(parse_entry("x.desktop", &format!("{hidden}Hidden=true\n"), "en").is_none());
    }

    #[test]
    fn the_user_then_lite_then_the_vendor() {
        let vendor = parse_list("[Default Applications]\nimage/png=eog.desktop;\n", Who::Vendor);
        let mut a = Apps { apps: vec![app("eog", "image/png"), app("gimp", "image/*"), app("lite-photos", "image/png")], lists: vec![vendor], stamp: None };
        assert_eq!(order(&a, "image/png"), ["lite-photos", "eog", "gimp"]);
        a.lists.insert(0, parse_list("[Default Applications]\nimage/png=gone.desktop;gimp.desktop\n", Who::User));
        assert_eq!(order(&a, "image/png"), ["gimp", "lite-photos", "eog"]);
        a.lists.insert(1, parse_list("[Default Applications]\nimage/png=eog.desktop\n[Removed Associations]\nimage/png=lite-photos.desktop;\n", Who::Admin));
        assert_eq!(order(&a, "image/png"), ["gimp", "eog"]);
        // Without Lite's app the vendor's word counts, then whatever opens it.
        a.apps.pop();
        a.lists.truncate(0);
        assert_eq!(order(&a, "image/png"), ["eog", "gimp"]);
        assert!(order(&a, "text/plain").is_empty());
    }

    #[test]
    fn of_two_lite_apps_the_list_says_which() {
        let a = Apps { apps: vec![app("lite-browser", "text/html"), app("lite-editor", "text/html;text/x-markdown"), app("lite-reader", "text/markdown")], ..Apps::default() };
        assert_eq!(order(&a, "text/html"), ["lite-browser", "lite-editor"]);
        assert_eq!(order(&a, "text/markdown"), ["lite-editor", "lite-reader"]);
    }

    /// The installed list must say what the resolver does: every type a Lite app
    /// names that another program may ask for. The entries are the ones packaged.
    #[test]
    fn the_installed_list_names_only_lites_apps_that_open_the_type() {
        let list = parse_list(LITE_LIST, Who::Vendor);
        let apps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps");
        let mut entries = HashMap::new();
        for d in std::fs::read_dir(apps).unwrap().flatten() {
            for f in std::fs::read_dir(d.path().join("data")).into_iter().flatten().flatten() {
                let id = f.file_name().to_string_lossy().into_owned();
                if id.ends_with(".desktop") {
                    if let Some(a) = parse_entry(&id, &std::fs::read_to_string(f.path()).unwrap(), "en") {
                        entries.insert(id, a);
                    }
                }
            }
        }
        assert!(entries.len() > 10);
        for (m, ids) in &list.defaults {
            for id in ids {
                assert!(entries.get(id).is_some_and(|a| a.mimes.contains(m)), "{id} does not name {m}");
            }
        }
        for a in entries.values() {
            for m in &a.mimes {
                assert!(list.defaults.get(m).is_some_and(|l| l.contains(&a.id)), "lite-mimeapps.list: {m} of {}", a.id);
            }
        }
    }

    #[test]
    fn a_choice_changes_its_lines_only() {
        let m = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let old = "# mine\n[Added Associations]\nimage/png=gimp.desktop;\n\n[Default Applications]\nimage/png=eog.desktop\ntext/html=firefox.desktop\n\n[Other]\nx=y\n";
        let new = edited(old, &m(&["image/png", "image/jpeg"]), Some("lite-photos.desktop"));
        assert_eq!(new, "# mine\n[Added Associations]\nimage/png=gimp.desktop;\n\n[Default Applications]\nimage/png=lite-photos.desktop\ntext/html=firefox.desktop\nimage/jpeg=lite-photos.desktop\n\n[Other]\nx=y\n");
        assert_eq!(edited(&new, &m(&["image/png", "image/jpeg"]), None).matches("image/").count(), 1);
        assert_eq!(edited("", &m(&["a/b"]), Some("x.desktop")), "[Default Applications]\na/b=x.desktop\n");
        assert_eq!(edited("[Default Applications]\nc/d=y.desktop", &m(&["a/b"]), Some("x.desktop")), "[Default Applications]\nc/d=y.desktop\na/b=x.desktop\n");
        assert_eq!(edited("[Default Applications]\na/b=y.desktop\na/b=z.desktop\n", &m(&["a/b"]), Some("x.desktop")), "[Default Applications]\na/b=x.desktop\n");
        assert_eq!(edited(old, &m(&["a/b"]), None), old);
    }

    #[test]
    fn a_written_list_stays_a_link_and_keeps_its_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("lite-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("dots")).unwrap();
        let real = dir.join("dots/list");
        std::fs::write(&real, "[Default Applications]\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = dir.join("mimeapps.list");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        edit_file(&link, &["a/b".to_string()], Some("x.desktop")).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "[Default Applications]\na/b=x.desktop\n");
        assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(dir.join("dots")).unwrap().count(), 1);
        // Not text: left alone.
        std::fs::write(&real, b"\xff\xfe\x00").unwrap();
        assert!(edit_file(&link, &["a/b".to_string()], Some("x.desktop")).is_err());
        assert_eq!(std::fs::read(&real).unwrap(), b"\xff\xfe\x00");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn kinds_name_each_type_once() {
        let mut seen = std::collections::HashSet::new();
        for k in KINDS {
            for m in k.mimes {
                assert!(seen.insert(m), "{m}");
            }
        }
    }

    #[test]
    fn schemes() {
        assert_eq!(scheme("HTTPS://a").as_deref(), Some("https"));
        assert_eq!(scheme("--help"), None);
        assert_eq!(scheme("/a:b"), None);
    }
}
