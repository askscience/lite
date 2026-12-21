//! Opening a file in the app that owns its type, from the desktop entries:
//! the defaults of `mimeapps.list` first, then every entry whose `MimeType`
//! names the type. The `Exec` line's field codes take the file (`%f %F`) or
//! its `file://` URI (`%u %U`); the app starts detached. When no entry fits,
//! `xdg-open` gets a try; when that is missing too, the window shows its own
//! quick look.
//!
//! The entries are read once, on the first open (a few dozen small files).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use lite_files_core::preview;

/// An application that can open files.
#[derive(Clone, Debug, PartialEq)]
pub struct DesktopApp {
    /// The desktop file name (`org.gnome.eog.desktop`).
    pub id: String,
    pub name: String,
    pub exec: String,
    pub icon: String,
    pub mimes: Vec<String>,
}

#[derive(Default)]
pub struct Apps {
    apps: Vec<DesktopApp>,
    /// mime -> desktop ids, from the mimeapps.list files (first wins).
    defaults: HashMap<String, Vec<String>>,
    loaded: bool,
}

/// A file's MIME type: the core's table, plus the types it leaves out.
pub fn mime_of(path: &Path) -> String {
    let ext = preview::ext_of(path);
    let extra = match ext.as_str() {
        "md" | "markdown" => "text/markdown",
        "vcf" | "vcard" => "text/vcard",
        "ics" => "text/calendar",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "doc" => "application/msword",
        "xls" => "application/vnd.ms-excel",
        "ppt" => "application/vnd.ms-powerpoint",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "tar" => "application/x-tar",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "epub" => "application/epub+zip",
        "sh" => "application/x-shellscript",
        "desktop" => "application/x-desktop",
        "deb" => "application/vnd.debian.binary-package",
        "iso" => "application/x-cd-image",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        _ => "",
    };
    if !extra.is_empty() {
        return extra.to_string();
    }
    preview::mime_for(path).to_string()
}

fn data_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    out.push(std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/share")));
    let sys = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
    let sys = if sys.is_empty() { "/usr/local/share:/usr/share".to_string() } else { sys };
    out.extend(sys.split(':').filter(|s| !s.is_empty()).map(PathBuf::from));
    out.push(home.join(".local/share/flatpak/exports/share"));
    out.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    out
}

fn config_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let mut out = vec![std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"))];
    let sys = std::env::var("XDG_CONFIG_DIRS").unwrap_or_default();
    out.extend(if sys.is_empty() { vec![PathBuf::from("/etc/xdg")] } else { sys.split(':').map(PathBuf::from).collect() });
    out
}

/// The `[Desktop Entry]` group of a desktop file: an app that takes files.
pub fn parse_entry(id: &str, text: &str, lang: &str) -> Option<DesktopApp> {
    let mut in_entry = false;
    let (mut name, mut local, mut exec, mut icon, mut mimes) = (String::new(), String::new(), String::new(), String::new(), Vec::new());
    let (mut hidden, mut app) = (false, false);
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
            "Name" => name = v.to_string(),
            "Exec" => exec = v.to_string(),
            "Icon" => icon = v.to_string(),
            "MimeType" => mimes = v.split(';').filter(|m| !m.is_empty()).map(str::to_string).collect(),
            "Type" => app = v == "Application",
            "NoDisplay" | "Hidden" => hidden |= v == "true",
            _ if k == local_key => local = v.to_string(),
            _ => {}
        }
    }
    (app && !hidden && !exec.is_empty() && !mimes.is_empty()).then(|| DesktopApp { id: id.to_string(), name: if local.is_empty() { name } else { local }, exec, icon, mimes })
}

impl Apps {
    fn load(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let lang = std::env::var("LANG").unwrap_or_default();
        let lang = lang.split(['_', '.']).next().unwrap_or("").to_string();
        let mut seen = std::collections::HashSet::new();
        for d in data_dirs() {
            let dir = d.join("applications");
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let mut names: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "desktop")).collect();
            names.sort();
            for p in names {
                let id = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if !seen.insert(id.clone()) {
                    continue;
                }
                if let Some(app) = std::fs::read_to_string(&p).ok().and_then(|t| parse_entry(&id, &t, &lang)) {
                    self.apps.push(app);
                }
            }
        }
        let mut lists: Vec<PathBuf> = config_dirs().into_iter().map(|d| d.join("mimeapps.list")).collect();
        lists.extend(data_dirs().into_iter().map(|d| d.join("applications/mimeapps.list")));
        for f in lists {
            if let Ok(t) = std::fs::read_to_string(f) {
                parse_defaults(&t, &mut self.defaults);
            }
        }
    }

    /// The apps for `mime`: the default first.
    pub fn for_mime(&mut self, mime: &str) -> Vec<DesktopApp> {
        self.load();
        let mut out: Vec<DesktopApp> = Vec::new();
        let group = mime.split('/').next().unwrap_or("");
        let wild = format!("{group}/*");
        for id in self.defaults.get(mime).into_iter().chain(self.defaults.get(&wild)).flatten() {
            if let Some(a) = self.apps.iter().find(|a| &a.id == id) {
                if !out.contains(a) {
                    out.push(a.clone());
                }
            }
        }
        for a in &self.apps {
            if a.mimes.iter().any(|m| m == mime || *m == wild) && !out.contains(a) {
                out.push(a.clone());
            }
        }
        out
    }
}

fn parse_defaults(text: &str, out: &mut HashMap<String, Vec<String>>) {
    let mut on = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            on = line == "[Default Applications]" || line == "[Added Associations]";
            continue;
        }
        if !on {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let list = out.entry(k.trim().to_string()).or_default();
            for id in v.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                if !list.iter().any(|x| x == id) {
                    list.push(id.to_string());
                }
            }
        }
    }
}

/// The words of an `Exec` line with the files in place of its field codes.
pub fn command(exec: &str, files: &[PathBuf]) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let (mut cur, mut quoted, mut any) = (String::new(), false, false);
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            '\\' if quoted => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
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
    let uri = |p: &PathBuf| format!("file://{}", percent(&p.to_string_lossy()));
    let mut out = Vec::new();
    let mut placed = false;
    for w in words {
        match w.as_str() {
            "%f" | "%F" if !placed => {
                out.extend(files.iter().map(|p| p.to_string_lossy().into_owned()));
                placed = true;
            }
            "%u" | "%U" if !placed => {
                out.extend(files.iter().map(uri));
                placed = true;
            }
            "%f" | "%F" | "%u" | "%U" | "%i" | "%c" | "%k" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
            _ => out.push(w.replace("%%", "%")),
        }
    }
    if !placed {
        out.extend(files.iter().map(|p| p.to_string_lossy().into_owned()));
    }
    out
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

/// Starts `argv` detached from the window (its output dropped).
pub fn spawn(argv: &[String]) -> bool {
    let Some((first, _)) = argv.split_first() else { return false };
    if which(first).is_none() {
        return false;
    }
    std::process::Command::new("sh")
        .arg("-c")
        .arg("\"$0\" \"$@\" >/dev/null 2>&1 &")
        .args(argv)
        .stdin(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Opens `path` with `app`, or the default app, or `xdg-open`. False when
/// nothing could take it.
pub fn open(apps: &mut Apps, path: &Path, app: Option<&DesktopApp>) -> bool {
    let files = [path.to_path_buf()];
    if let Some(a) = app {
        return spawn(&command(&a.exec, &files));
    }
    if let Some(a) = apps.for_mime(&mime_of(path)).first() {
        if spawn(&command(&a.exec, &files)) {
            return true;
        }
    }
    which("xdg-open").is_some() && spawn(&["xdg-open".to_string(), path.to_string_lossy().into_owned()]) && has_any_handler(apps, path)
}

/// `xdg-open` with no handler for the type fails silently in the background:
/// trust it only when some entry or default exists at all.
fn has_any_handler(apps: &mut Apps, path: &Path) -> bool {
    apps.load();
    let mime = mime_of(path);
    !apps.apps.is_empty() || apps.defaults.contains_key(&mime)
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

    #[test]
    fn exec_lines() {
        let f = vec![PathBuf::from("/home/a/My file.png")];
        assert_eq!(command("eog %U", &f), ["eog", "file:///home/a/My%20file.png"]);
        assert_eq!(command("gimp-2.10 %f --new", &f), ["gimp-2.10", "/home/a/My file.png", "--new"]);
        assert_eq!(command("\"/opt/my app/run\" --x %i %F", &f), ["/opt/my app/run", "--x", "/home/a/My file.png"]);
        assert_eq!(command("viewer", &f), ["viewer", "/home/a/My file.png"]);
        assert_eq!(command("sh -c \"echo \\\"hi\\\"\" %f", &f), ["sh", "-c", "echo \"hi\"", "/home/a/My file.png"]);
    }

    #[test]
    fn entries_and_defaults() {
        let t = "[Desktop Entry]\nType=Application\nName=Viewer\nName[it]=Visore\nExec=viewer %f\nMimeType=image/png;image/jpeg;\n[Desktop Action New]\nName=Other\n";
        let a = parse_entry("viewer.desktop", t, "it").unwrap();
        assert_eq!((a.name.as_str(), a.mimes.len()), ("Visore", 2));
        assert!(parse_entry("x.desktop", "[Desktop Entry]\nType=Application\nName=X\nExec=x\nMimeType=a/b;\nNoDisplay=true\n", "en").is_none());
        let mut apps = Apps { apps: vec![a.clone(), DesktopApp { id: "paint.desktop".into(), name: "Paint".into(), exec: "paint %f".into(), icon: String::new(), mimes: vec!["image/*".into()] }], loaded: true, ..Apps::default() };
        parse_defaults("[Default Applications]\nimage/png=paint.desktop;\n", &mut apps.defaults);
        let ids: Vec<String> = apps.for_mime("image/png").into_iter().map(|a| a.id).collect();
        assert_eq!(ids, ["paint.desktop", "viewer.desktop"]);
        assert_eq!(apps.for_mime("text/plain").len(), 0);
        assert_eq!(mime_of(Path::new("a.md")), "text/markdown");
        assert_eq!(mime_of(Path::new("a.PNG")), "image/png");
    }
}
