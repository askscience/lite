//! The apps that serve MCP, and what they serve, without starting them.
//!
//! An app says it has a server with a key in its desktop entry:
//!
//! ```ini
//! Exec=lite-notes
//! X-Lite-MCP=--mcp
//! ```
//!
//! The server command is the entry's program (the first word of `Exec`, found
//! on `PATH`) followed by the key's words. What a server answers to
//! `initialize` and `tools/list` is cached in `~/.cache/lite/mcp/<app>.json`,
//! keyed by the program's path, modification time and size (and the
//! arguments): a client builds its tool index from the cache, and a server is
//! started only when its program changed since the cache was written.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::client::{Client, McpError, ToolInfo};
use crate::DESKTOP_KEY;

/// Bumped when the cache file's layout changes: older files are ignored.
const CACHE_VERSION: u64 = 1;

/// One app with an MCP server.
#[derive(Clone, Debug, PartialEq)]
pub struct AppEntry {
    /// Desktop entry id: the file name without `.desktop` (`lite-notes`).
    pub id: String,
    /// `Name=` (or the localized name asked for).
    pub name: String,
    /// One line on what the app is for: the entry's `Comment=` (or the localized
    /// one). A client's first index lists only this and the tool names.
    pub summary: String,
    pub desktop: PathBuf,
    /// The program, resolved on `PATH`.
    pub binary: PathBuf,
    /// The `X-Lite-MCP` words.
    pub args: Vec<String>,
    /// Where this app's cache lives.
    pub cache_file: PathBuf,
}

/// What a server said about itself: its `initialize` answer and its tools.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Described {
    pub init: Value,
    pub tools: Vec<ToolInfo>,
}

impl Described {
    pub fn server_info(&self) -> &Value {
        &self.init["serverInfo"]
    }

    pub fn instructions(&self) -> &str {
        self.init.get("instructions").and_then(Value::as_str).unwrap_or("")
    }

    pub fn protocol_version(&self) -> &str {
        self.init.get("protocolVersion").and_then(Value::as_str).unwrap_or("")
    }

    /// The tool names: with the app's summary, all a first index needs.
    pub fn tool_names(&self) -> Vec<&str> {
        self.tools.iter().map(|t| t.name.as_str()).collect()
    }

    /// One tool's full description (schema, annotations), for when the model
    /// asks for it.
    pub fn tool(&self, name: &str) -> Option<&ToolInfo> {
        self.tools.iter().find(|t| t.name == name)
    }

    /// The size the model reads for this app when it loads it in full: the
    /// instructions and every tool as listed, in characters (about 4 per token).
    pub fn full_chars(&self) -> usize {
        self.instructions().chars().count() + self.tools.iter().map(|t| t.raw.to_string().chars().count()).sum::<usize>()
    }
}

impl AppEntry {
    /// The server command: program and arguments.
    pub fn command(&self) -> Vec<String> {
        std::iter::once(self.binary.to_string_lossy().into_owned()).chain(self.args.iter().cloned()).collect()
    }

    /// The cache key of the program as it is on disk now.
    fn key(&self) -> Option<Value> {
        let meta = std::fs::metadata(&self.binary).ok()?;
        let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some(json!({
            "path": self.binary.to_string_lossy(),
            "mtime_ns": mtime.as_nanos().to_string(),
            "size": meta.len(),
            "args": self.args,
        }))
    }

    /// The cached description, when it was made from the program as it is now.
    pub fn cached(&self) -> Option<Described> {
        let text = std::fs::read(&self.cache_file).ok()?;
        let v: Value = serde_json::from_slice(&text).ok()?;
        if v.get("version").and_then(Value::as_u64) != Some(CACHE_VERSION) || v.get("key") != self.key().as_ref() {
            return None;
        }
        let tools = v.get("tools")?.as_array()?.iter().cloned().filter_map(ToolInfo::from_json).collect();
        Some(Described { init: v.get("initialize")?.clone(), tools })
    }

    /// Writes the cache for the program as it is now.
    pub fn store(&self, d: &Described) -> std::io::Result<()> {
        let Some(key) = self.key() else { return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "program not found")) };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let v = json!({
            "version": CACHE_VERSION,
            "key": key,
            "described_at": now,
            "app": { "id": self.id, "name": self.name, "summary": self.summary },
            "initialize": d.init,
            "tools": d.tools.iter().map(|t| &t.raw).collect::<Vec<_>>(),
        });
        write_atomic(&self.cache_file, &serde_json::to_vec_pretty(&v).map_err(std::io::Error::other)?)
    }

    /// Starts the server, reads its description, stops it. No cache involved.
    pub fn fetch(&self, timeout: Duration) -> Result<Described, McpError> {
        let mut c = Client::spawn(&self.command(), timeout)?;
        let tools = c.list_tools(timeout)?;
        let d = Described { init: std::mem::take(&mut c.init), tools };
        c.shutdown(Duration::from_secs(1));
        Ok(d)
    }

    /// The cached description, else a fresh one (written to the cache).
    pub fn describe(&self, timeout: Duration) -> Result<Described, McpError> {
        if let Some(d) = self.cached() {
            return Ok(d);
        }
        let d = self.fetch(timeout)?;
        if let Err(e) = self.store(&d) {
            eprintln!("lite-mcp: cannot cache {}: {e}", self.id);
        }
        Ok(d)
    }
}

/// `$XDG_CACHE_HOME/lite/mcp`, else `~/.cache/lite/mcp`.
pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".cache"));
    base.join("lite").join("mcp")
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into()))
}

/// Where desktop entries are looked for, most important first: the user's,
/// then each of `XDG_DATA_DIRS`.
pub fn app_dirs() -> Vec<PathBuf> {
    let user = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".local/share"));
    let mut dirs = vec![user.join("applications")];
    let data = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for d in data.split(':').filter(|d| !d.is_empty()) {
        let p = PathBuf::from(d).join("applications");
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }
    dirs
}

/// Every installed app with an MCP server, in the usual places.
pub fn discover(lang: &str) -> Vec<AppEntry> {
    discover_in(&app_dirs(), &cache_dir(), lang, &path_dirs())
}

pub(crate) fn path_dirs() -> Vec<PathBuf> {
    std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default()
}

/// [`discover`] over chosen folders: desktop entries in `app_dirs` (an id seen
/// first hides the same id further on), programs on `path`.
pub fn discover_in(app_dirs: &[PathBuf], cache_dir: &Path, lang: &str, path: &[PathBuf]) -> Vec<AppEntry> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for dir in app_dirs {
        let Ok(rd) = std::fs::read_dir(dir) else { continue };
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "desktop")).collect();
        files.sort();
        for file in files {
            let id = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            if !seen.insert(id.clone()) {
                continue;
            }
            let Some(e) = parse_entry(&file, lang) else { continue };
            let Some(args) = e.mcp else { continue };
            let Some(binary) = resolve(&e.program, path) else { continue };
            out.push(AppEntry { cache_file: cache_dir.join(format!("{id}.json")), id, name: e.name, summary: e.summary, desktop: file, binary, args });
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

struct Entry {
    name: String,
    summary: String,
    program: String,
    mcp: Option<Vec<String>>,
}

fn parse_entry(path: &Path, lang: &str) -> Option<Entry> {
    let text = std::fs::read_to_string(path).ok()?;
    let (mut in_entry, mut app) = (false, false);
    let (mut name, mut name_l10n, mut program, mut mcp) = (None, None, None, None);
    let (mut comment, mut comment_l10n) = (None, None);
    let l10n = format!("Name[{lang}]=");
    let comment_key = format!("Comment[{lang}]=");
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some(v) = line.strip_prefix("Name=") {
            name = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix(&l10n).filter(|_| !lang.is_empty()) {
            name_l10n = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix("Comment=") {
            comment = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix(&comment_key).filter(|_| !lang.is_empty()) {
            comment_l10n = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix("Exec=") {
            program = v.split_whitespace().next().map(str::to_string);
        } else if let Some(v) = line.strip_prefix("Type=") {
            app = v == "Application";
        } else if line == "Hidden=true" {
            return None;
        } else if let Some(v) = line.strip_prefix(DESKTOP_KEY).and_then(|r| r.trim_start().strip_prefix('=')) {
            mcp = Some(v.split_whitespace().map(str::to_string).collect());
        }
    }
    if !app {
        return None;
    }
    Some(Entry { name: name_l10n.or(name)?, summary: comment_l10n.or(comment).unwrap_or_default(), program: program?, mcp })
}

/// `prog` as a path: itself when it names a folder, else the first match on `path`.
pub(crate) fn resolve(prog: &str, path: &[PathBuf]) -> Option<PathBuf> {
    if prog.contains('/') {
        let p = PathBuf::from(prog);
        return p.is_file().then_some(p);
    }
    path.iter().map(|d| d.join(prog)).find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, data)?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lite-mcp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn exe(dir: &Path, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[test]
    fn finds_entries_with_the_key() {
        let d = scratch("discover");
        let (user, system, bin) = (d.join("user"), d.join("system"), d.join("bin"));
        for p in [&user, &system, &bin] {
            std::fs::create_dir_all(p).unwrap();
        }
        let notes = exe(&bin, "lite-notes");
        exe(&bin, "lite-clock");
        std::fs::write(user.join("lite-notes.desktop"), "[Desktop Entry]\nType=Application\nName=Notes\nName[it]=Note\nComment=Markdown notes\nComment[it]=Note in markdown\nExec=lite-notes %U\nX-Lite-MCP=--mcp --quiet\n").unwrap();
        // Hidden by the user's entry of the same id.
        std::fs::write(system.join("lite-notes.desktop"), "[Desktop Entry]\nType=Application\nName=Old\nExec=/nope\nX-Lite-MCP=--mcp\n").unwrap();
        std::fs::write(system.join("lite-clock.desktop"), "[Desktop Entry]\nType=Application\nName=Clock\nExec=lite-clock\nX-Lite-MCP = --mcp\n").unwrap();
        std::fs::write(system.join("foot.desktop"), "[Desktop Entry]\nType=Application\nName=Foot\nExec=foot\n").unwrap();
        std::fs::write(system.join("gone.desktop"), "[Desktop Entry]\nType=Application\nName=Gone\nExec=lite-gone\nX-Lite-MCP=--mcp\n").unwrap();
        std::fs::write(system.join("link.desktop"), "[Desktop Entry]\nType=Link\nName=L\nExec=lite-clock\nX-Lite-MCP=--mcp\n").unwrap();
        let cache = d.join("cache");
        let apps = discover_in(&[user.clone(), system.clone()], &cache, "it", std::slice::from_ref(&bin));
        let ids: Vec<&str> = apps.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["lite-clock", "lite-notes"]);
        let n = &apps[1];
        assert_eq!(n.name, "Note");
        assert_eq!(n.summary, "Note in markdown");
        assert_eq!(n.binary, notes);
        assert_eq!(n.command(), vec![notes.to_string_lossy().into_owned(), "--mcp".into(), "--quiet".into()]);
        assert_eq!(n.cache_file, cache.join("lite-notes.json"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cache_follows_the_program() {
        let d = scratch("cache");
        let bin = exe(&d, "lite-x");
        let app = AppEntry { id: "lite-x".into(), name: "X".into(), summary: "Does x".into(), desktop: d.join("x.desktop"), binary: bin.clone(), args: vec!["--mcp".into()], cache_file: d.join("c/lite-x.json") };
        assert_eq!(app.cached(), None);
        let tool = ToolInfo::from_json(json!({"name": "x_do", "description": "Does.", "inputSchema": {"type": "object"}})).unwrap();
        let desc = Described { init: json!({"protocolVersion": "2025-06-18", "serverInfo": {"name": "lite-x"}, "instructions": "Hi"}), tools: vec![tool] };
        app.store(&desc).unwrap();
        let back = app.cached().unwrap();
        assert_eq!(back, desc);
        assert_eq!(back.instructions(), "Hi");
        // Other arguments: another server.
        let other = AppEntry { args: vec!["--other".into()], ..app.clone() };
        assert_eq!(other.cached(), None);
        // A new program (other size): the cache is stale.
        std::fs::write(&bin, "#!/bin/sh\n# v2\n").unwrap();
        assert_eq!(app.cached(), None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
