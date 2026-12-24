//! What may travel, key by key, and the files it lives in.
//!
//! This is the list of what does; whatever is not in it stays where it is. A key of
//! Lite's that nobody put here does not travel, and a test (apps/sync) asks for every
//! new one to be put in [`SETTINGS`] or, knowingly, in [`LOCAL`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::{Map, Value};

use crate::ai;
use crate::browser;
use crate::clock::{Clock, Stamp};
use crate::crypto::random;
use crate::doc::{Doc, DocId, Val};
use crate::id::Id;

/// The items a person can choose.
pub const ITEMS: [&str; 7] = ["settings", "themes", "ai", "ai-keys", "bookmarks", "history", "passwords"];
/// The names and addresses of the group's computers: always shared, no item of its own.
pub const COMPUTERS: &str = "computers";

/// A value as its file has it: brought to one form, or nothing when it is not valid.
type Norm = fn(&str) -> Option<String>;

pub struct Key {
    pub file: &'static str,
    /// Its name in the file; a file of one value has none.
    pub key: &'static str,
    /// What a missing line means; without it a missing line is a choice of its own.
    pub default: Option<&'static str>,
    norm: Norm,
}

const fn key(file: &'static str, key: &'static str, default: Option<&'static str>, norm: Norm) -> Key {
    Key { file, key, default, norm }
}

const CONF: &str = "settings.conf";
const INPUT: &str = "input.conf";
const LANGUAGE: &str = "language";

/// What travels with "settings".
pub const SETTINGS: &[Key] = &[
    key(CONF, "dock", Some("1"), flag),
    key(CONF, "intellihide", Some("1"), flag),
    key(CONF, "wallpaper", Some("0"), wallpaper),
    key(CONF, "pinned", Some("ai.storyteller.artcraft-launcher,lite-settings,lite-terminal"), pinned),
    key(CONF, "windows", Some("windows"), windows),
    key(CONF, "gap", None, |v| number(v, 0, 40)),
    key(CONF, "window_menu", Some("menubar"), menus),
    key(CONF, "clipboard", Some("1"), flag),
    key(INPUT, "tap", None, flag),
    key(INPUT, "touchpad_natural", None, flag),
    key(INPUT, "typing", None, flag),
    key(INPUT, "mouse_natural", None, flag),
    key(INPUT, "left_handed", None, flag),
    key(INPUT, "delay", None, |v| number(v, 100, 2000)),
    key(INPUT, "rate", None, |v| number(v, 1, 100)),
    key(LANGUAGE, "", None, language),
];

/// Keys of the same files that belong to one computer: its screen, its keyboard, its
/// memory. And its lock: a stolen computer must not be able to weaken another's.
pub const LOCAL: &[(&str, &str)] = &[
    (CONF, "dock_size"),
    (CONF, "wallpaper_moves"),
    (CONF, "lock_after"),
    (CONF, "screen_off_after"),
    (CONF, "lock_on_suspend"),
    (CONF, "lock_music"),
    (CONF, "lock_notifications"),
    (CONF, "clipboard_keep"),
    (CONF, "clipboard_mb"),
    (INPUT, "touchpad_speed"),
    (INPUT, "mouse_speed"),
    (INPUT, "layout"),
    (INPUT, "second"),
];

/// The sections of a theme file that travel.
pub const SECTIONS: &[&str] = &[
    "palette", "style", "glass", "control", "icons", "bar", "dock", "orb", "launcher", "overview", "lock", "panel", "power", "chat", "widget", "code", "monitor", "notes", "tasks", "terminal",
];
/// Their keys that depend on the screen and on how fast the machine is.
pub const THEME_LOCAL: &[&str] = &["style.text_scale", "style.text_antialias", "style.animation_speed", "style.blur"];

fn flag(v: &str) -> Option<String> {
    Some(if v == "1" { "1" } else { "0" }.into())
}

fn number(v: &str, min: u32, max: u32) -> Option<String> {
    v.parse::<u32>().ok().map(|n| n.clamp(min, max).to_string())
}

/// A preset. A picture is a file of this computer.
fn wallpaper(v: &str) -> Option<String> {
    v.parse::<u32>().ok().filter(|w| *w < 3).map(|w| w.to_string())
}

fn windows(v: &str) -> Option<String> {
    ["windows", "tiling"].contains(&v).then(|| v.into())
}

fn menus(v: &str) -> Option<String> {
    ["menubar", "single", "off"].contains(&v).then(|| v.into())
}

/// Names of desktop entries, never a path.
fn pinned(v: &str) -> Option<String> {
    let ids: Vec<&str> = v.split(',').map(str::trim).filter(|i| !i.is_empty()).collect();
    let good = |i: &&str| i.len() <= 200 && !i.starts_with('.') && !i.contains(|c: char| c == '/' || c.is_control());
    (ids.len() <= 60 && v.len() <= 4000 && ids.iter().all(good)).then(|| ids.join(","))
}

fn language(v: &str) -> Option<String> {
    let code: String = v.trim().chars().take_while(char::is_ascii_alphabetic).collect::<String>().to_ascii_lowercase();
    (2..=3).contains(&code.len()).then_some(code)
}

/// The name of a key in the document: `gap`, `input.tap`, `language`.
fn name_of(k: &Key) -> String {
    match k.file {
        CONF => k.key.to_string(),
        INPUT => format!("input.{}", k.key),
        _ => k.file.to_string(),
    }
}

fn setting(name: &str) -> Option<&'static Key> {
    SETTINGS.iter().find(|k| name_of(k) == name)
}

/// A theme's name that is safe as a file's.
pub fn is_theme(name: &str) -> bool {
    (1..=64).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn theme_key(k: &str) -> bool {
    if k == "name" || k == "extends" {
        return true;
    }
    let Some((section, rest)) = k.split_once('.') else { return false };
    let plain = |s: &str| !s.is_empty() && s.len() <= 60 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.');
    SECTIONS.contains(&section) && plain(rest) && !THEME_LOCAL.iter().any(|l| k.starts_with(l))
}

fn theme_value(k: &str, v: &Val) -> bool {
    match (k, v) {
        ("extends", v) => v.as_text().is_some_and(is_theme),
        ("name", v) => v.as_text().is_some_and(|t| t.len() <= 200),
        (_, Val::Text(t)) => t.len() <= 200,
        _ => true,
    }
}

/// The key that says whether a saved theme is there.
pub const THERE: &str = "@";

/// Has this computer a use for `key` = `val` of document `id`? What it does not know is
/// left out: neither kept nor written anywhere.
pub fn wanted(id: &DocId, key: &str, val: Option<&Val>) -> bool {
    match (id.item.as_str(), id.name.as_str()) {
        ("settings", "") => setting(key).is_some_and(|k| match val {
            None => k.default.is_none(),
            Some(v) => v.as_text().is_some_and(|t| (k.norm)(t).as_deref() == Some(t)),
        }),
        ("themes", name) => {
            (name.is_empty() || is_theme(name))
                && match key {
                    THERE => !name.is_empty() && matches!(val, None | Some(Val::Flag(true))),
                    _ => theme_key(key) && val.is_none_or(|v| theme_value(key, v)),
                }
        }
        (COMPUTERS, "") => key.split_once('.').is_some_and(|(id, _)| id.parse::<Id>().is_ok()),
        (ai::AI | ai::KEYS, "") => ai::wanted(&id.item, key, val),
        _ => browser::wanted(id, key, val),
    }
}

/// Whether a document may exist here at all.
pub fn is_doc(id: &DocId) -> bool {
    match id.item.as_str() {
        "settings" | COMPUTERS | ai::AI | ai::KEYS => id.name.is_empty(),
        "themes" => id.name.is_empty() || is_theme(&id.name),
        _ => browser::is_doc(id),
    }
}

/// Is a saved theme there? Deleted is deleted, unless somebody changed it after: then
/// the change wins, and the theme is back for everybody.
pub fn there(d: &Doc) -> bool {
    match d.records.get(THERE) {
        Some(r) if r.val.is_none() => d.latest(THERE).is_some_and(|s| s > r.stamp),
        Some(_) => true,
        None => !d.records.is_empty(),
    }
}

pub type Docs = BTreeMap<DocId, Doc>;

/// The folders of one computer.
pub struct Places {
    /// `~/.config/lite`
    pub config: PathBuf,
    /// Where themes deleted from elsewhere are kept.
    pub deleted: PathBuf,
    /// The browser's database.
    pub browser: PathBuf,
}

/// What changed in the files, for the apps to be told.
#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub struct Touched {
    pub settings: bool,
    pub input: bool,
    pub themes: bool,
    pub language: bool,
    pub ai: bool,
    pub browser: bool,
}

impl Touched {
    pub fn and(self, o: Touched) -> Touched {
        Touched { settings: self.settings || o.settings, input: self.input || o.input, themes: self.themes || o.themes, language: self.language || o.language, ai: self.ai || o.ai, browser: self.browser || o.browser }
    }
}

enum File<T> {
    /// Read, with the time it was changed (ms).
    Read(T, u64),
    Missing,
    /// There, but not to be understood right now, or a link: hands off.
    Leave,
}

fn read(path: &Path) -> File<String> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return File::Missing,
        Ok(m) if m.len() <= 1024 * 1024 => {}
        _ => return File::Leave,
    }
    let at = std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
    std::fs::read_to_string(path).map_or(File::Leave, |t| File::Read(t, at))
}

/// The last `key=` line of a conf file.
fn line<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().filter_map(|l| l.split_once('=')).filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim()).last()
}

/// `text` with `key=val` in the place of its line, every other line as it was.
fn with_line(text: &str, key: &str, val: Option<&str>) -> String {
    let mut out = String::new();
    let mut val = val.map(|v| format!("{key}={v}\n"));
    for l in text.lines() {
        if l.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
            out.push_str(&val.take().unwrap_or_default());
        } else {
            out.push_str(l);
            out.push('\n');
        }
    }
    out.push_str(&val.unwrap_or_default());
    out
}

/// What the file says of `k`: `None` when it is something of this computer's.
fn current(k: &Key, text: &str) -> Option<Option<String>> {
    let raw = if k.key.is_empty() { Some(text.trim()).filter(|t| !t.is_empty()) } else { line(text, k.key) };
    match raw {
        Some(v) => (k.norm)(v).map(Some),
        None => Some(k.default.map(String::from)),
    }
}

type Flat = BTreeMap<String, Value>;

fn parse_theme(text: &str) -> Option<Flat> {
    fn flatten(m: Map<String, Value>, prefix: &str, out: &mut Flat) {
        for (k, v) in m {
            let key = if prefix.is_empty() { k } else { format!("{prefix}.{k}") };
            match v {
                Value::Object(inner) => flatten(inner, &key, out),
                v => {
                    out.insert(key, v);
                }
            }
        }
    }
    let clean: Vec<&str> = text.lines().map(|l| if l.trim_start().starts_with("//") { "" } else { l }).collect();
    let mut out = Flat::new();
    match serde_json::from_str(&clean.join("\n")).ok()? {
        Value::Object(m) => flatten(m, "", &mut out),
        _ => return None,
    }
    Some(out)
}

fn theme_text(flat: &Flat) -> String {
    let mut m = Map::new();
    for (k, v) in flat {
        match k.split_once('.') {
            Some((section, rest)) => {
                if let Value::Object(s) = m.entry(section).or_insert_with(|| Value::Object(Map::new())) {
                    s.insert(rest.into(), v.clone());
                }
            }
            None => {
                m.insert(k.clone(), v.clone());
            }
        }
    }
    serde_json::to_string_pretty(&Value::Object(m)).unwrap_or_default() + "\n"
}

/// The values of a theme file that travel.
fn theme_values(flat: &Flat) -> BTreeMap<String, Val> {
    let ours = |(k, v): (&String, &Value)| {
        let v = Val::from_json(v).filter(|v| theme_key(k) && theme_value(k, v))?;
        Some((k.clone(), v))
    };
    flat.iter().filter_map(ours).collect()
}

/// Makes the stamps of changes found in the files.
struct Marks<'a> {
    clock: &'a mut Clock,
    now: u64,
    me: Id,
}

impl Marks<'_> {
    /// A change seen now; `first`, the time of the file when the document is new: what
    /// two computers had before they met is compared by when it was set.
    fn stamp(&mut self, first: Option<u64>) -> Stamp {
        match first {
            Some(at) => Stamp { at: at.min(self.now), count: 0, by: self.me },
            None => self.clock.tick(self.now, self.me),
        }
    }
}

fn note(d: &mut Doc, key: &str, val: Option<Val>, first: Option<u64>, m: &mut Marks) -> bool {
    let new = match d.records.get(key) {
        Some(r) => r.val != val,
        None => val.is_some(),
    };
    if new {
        d.set(key, val, m.stamp(first));
    }
    new
}

impl Places {
    fn file(&self, name: &str) -> PathBuf {
        self.config.join(name)
    }

    fn theme(&self, name: &str) -> PathBuf {
        match name {
            "" => self.config.join("theme.json"),
            _ => self.config.join("themes").join(format!("{name}.json")),
        }
    }

    /// The saved themes, by file.
    fn saved(&self) -> Option<Vec<String>> {
        let mut v: Vec<String> = std::fs::read_dir(self.config.join("themes"))
            .ok()?
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json").map(String::from))
            .filter(|n| is_theme(n))
            .collect();
        v.sort();
        v.truncate(200);
        Some(v)
    }

    /// Finds what was changed on this computer since the last time. Returns the
    /// documents that changed.
    pub fn scan(&self, item: &str, docs: &mut Docs, clock: &mut Clock, now: u64, me: Id) -> Vec<DocId> {
        let mut m = Marks { clock, now, me };
        match item {
            "settings" => self.scan_settings(docs, &mut m),
            "themes" => self.scan_themes(docs, &mut m),
            ai::AI | ai::KEYS => self.scan_ai(item, docs, &mut m),
            _ => Vec::new(),
        }
    }

    fn scan_ai(&self, item: &str, docs: &mut Docs, m: &mut Marks) -> Vec<DocId> {
        let id = DocId::new(item, "");
        // The key of a service that was taken away goes too, wherever it was said.
        let gone: Vec<String> = match docs.get(&DocId::new(ai::AI, "")) {
            Some(d) if item == ai::KEYS => d.records.iter().filter(|(_, r)| r.val.is_none()).map(|(k, _)| format!("{k}@")).collect(),
            _ => Vec::new(),
        };
        let fresh = !docs.contains_key(&id);
        let mut d = docs.get(&id).cloned().unwrap_or_default();
        let (text, at) = match read(&self.file(ai::FILE)) {
            File::Read(t, at) => (t, at),
            _ => return Vec::new(),
        };
        let Some(mut new) = ai::changes(item, &text, &d) else { return Vec::new() };
        for (k, r) in &d.records {
            if r.val.is_some() && gone.iter().any(|g| k.starts_with(g)) && !new.iter().any(|(n, _)| n == k) {
                new.push((k.clone(), None));
            }
        }
        let mut changed = false;
        for (k, v) in new {
            changed |= note(&mut d, &k, v, fresh.then_some(at), m);
        }
        if changed {
            docs.insert(id.clone(), d);
            return vec![id];
        }
        Vec::new()
    }

    fn scan_settings(&self, docs: &mut Docs, m: &mut Marks) -> Vec<DocId> {
        let id = DocId::new("settings", "");
        let fresh = !docs.contains_key(&id);
        let mut d = docs.get(&id).cloned().unwrap_or_default();
        let mut changed = false;
        for file in [CONF, INPUT, LANGUAGE] {
            let (text, at) = match read(&self.file(file)) {
                File::Read(t, at) => (t, at),
                // Taking the language's file away is how "automatic" is chosen.
                File::Missing if file == LANGUAGE => (String::new(), m.now),
                _ => continue,
            };
            for k in SETTINGS.iter().filter(|k| k.file == file) {
                let name = name_of(k);
                let Some(v) = current(k, &text) else { continue };
                // As it comes: nothing anybody chose.
                if !d.records.contains_key(&name) && v.as_deref() == k.default {
                    continue;
                }
                changed |= note(&mut d, &name, v.map(Val::Text), fresh.then_some(at), m);
            }
        }
        if changed || fresh {
            docs.insert(id.clone(), d);
        }
        if changed { vec![id] } else { Vec::new() }
    }

    fn scan_themes(&self, docs: &mut Docs, m: &mut Marks) -> Vec<DocId> {
        let mut out = Vec::new();
        let saved = self.saved();
        for name in std::iter::once("").chain(saved.iter().flatten().map(String::as_str)) {
            let File::Read(text, at) = read(&self.theme(name)) else { continue };
            let Some(flat) = parse_theme(&text) else { continue };
            let id = DocId::new("themes", name);
            let fresh = !docs.contains_key(&id);
            let mut d = docs.get(&id).cloned().unwrap_or_default();
            let mut changed = false;
            let first = fresh.then_some(at);
            if !name.is_empty() && (fresh || !there(&d)) {
                changed |= note(&mut d, THERE, Some(Val::Flag(true)), first, m);
            }
            let values = theme_values(&flat);
            let gone: Vec<String> = d.records.keys().filter(|k| *k != THERE && !values.contains_key(*k)).cloned().collect();
            for k in gone {
                changed |= note(&mut d, &k, None, first, m);
            }
            for (k, v) in values {
                changed |= note(&mut d, &k, Some(v), first, m);
            }
            if changed {
                out.push(id.clone());
                docs.insert(id, d);
            }
        }
        // Themes whose file is gone were deleted here; a folder that cannot be read says
        // nothing.
        if let Some(saved) = saved {
            for (id, d) in docs.iter_mut().filter(|(id, _)| id.item == "themes" && !id.name.is_empty()) {
                if there(d) && !saved.contains(&id.name) && matches!(read(&self.theme(&id.name)), File::Missing) {
                    d.set(THERE, None, m.stamp(None));
                    out.push(id.clone());
                }
            }
        }
        out
    }

    /// Brings the files to what the documents say. Lines and keys that do not travel
    /// stay as they are.
    pub fn apply(&self, item: &str, docs: &Docs) -> std::io::Result<Touched> {
        let mut t = Touched::default();
        match item {
            "settings" => {
                if let Some(d) = docs.get(&DocId::new("settings", "")) {
                    t.settings = self.apply_file(CONF, d)?;
                    t.input = self.apply_file(INPUT, d)?;
                    t.language = self.apply_file(LANGUAGE, d)?;
                }
            }
            "themes" => {
                // Saved themes first: the one in use may be one of them.
                for (id, d) in docs.iter().filter(|(id, _)| id.item == "themes").rev() {
                    t.themes |= self.apply_theme(&id.name, d)?;
                }
            }
            ai::AI | ai::KEYS => {
                if let Some(d) = docs.get(&DocId::new(item, "")) {
                    let path = self.file(ai::FILE);
                    let was = match read(&path) {
                        File::Read(t, _) => t,
                        File::Missing => String::new(),
                        File::Leave => return Ok(t),
                    };
                    if let Some(new) = ai::applied(item, &was, d) {
                        // It holds keys: for its owner only, from the first byte on.
                        write(&path, new.as_bytes(), 0o600)?;
                        t.ai = true;
                    }
                }
            }
            _ => {}
        }
        Ok(t)
    }

    fn apply_file(&self, file: &str, d: &Doc) -> std::io::Result<bool> {
        let path = self.file(file);
        let was = match read(&path) {
            File::Read(t, _) => t,
            File::Missing => String::new(),
            File::Leave => return Ok(false),
        };
        let mut text = was.clone();
        for k in SETTINGS.iter().filter(|k| k.file == file) {
            let Some(r) = d.records.get(&name_of(k)) else { continue };
            let want = r.val.as_ref().and_then(Val::as_text);
            // Something of this computer's in its place (a picture) stays.
            let Some(have) = current(k, &text) else { continue };
            if have.as_deref() != want {
                text = if k.key.is_empty() { want.map(|w| format!("{w}\n")).unwrap_or_default() } else { with_line(&text, k.key, want) };
            }
        }
        if text == was {
            return Ok(false);
        }
        if text.is_empty() && file == LANGUAGE {
            std::fs::remove_file(path)?;
        } else {
            write(&path, text.as_bytes(), 0o644)?;
        }
        Ok(true)
    }

    fn apply_theme(&self, name: &str, d: &Doc) -> std::io::Result<bool> {
        let path = self.theme(name);
        let was = match read(&path) {
            File::Read(t, _) => match parse_theme(&t) {
                Some(f) => Some(f),
                None => return Ok(false),
            },
            File::Missing => None,
            File::Leave => return Ok(false),
        };
        if !name.is_empty() && std::fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
            return Ok(false);
        }
        if !name.is_empty() && !there(d) {
            if was.is_some() {
                self.put_aside(name, &path)?;
            }
            return Ok(was.is_some());
        }
        // One that comes back takes along what was only here.
        let mut flat = was.clone().or_else(|| self.take_back(name)).unwrap_or_default();
        flat.retain(|k, v| !theme_key(k) || Val::from_json(v).is_none());
        for (k, r) in &d.records {
            if let Some(v) = r.val.as_ref().filter(|_| k != THERE) {
                flat.insert(k.clone(), v.to_json());
            }
        }
        let same = match &was {
            Some(w) => theme_values(w) == theme_values(&flat),
            None => name.is_empty() && flat.is_empty(),
        };
        if same {
            return Ok(false);
        }
        write(&path, theme_text(&flat).as_bytes(), 0o644)?;
        Ok(true)
    }

    /// Moves a theme deleted on another computer to [`Places::deleted`].
    fn put_aside(&self, name: &str, path: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.deleted)?;
        let to = self.deleted.join(format!("{name}.json"));
        // The two folders may be on two disks.
        std::fs::rename(path, &to).or_else(|_| std::fs::copy(path, &to).and_then(|_| std::fs::remove_file(path)))
    }

    fn take_back(&self, name: &str) -> Option<Flat> {
        let path = self.deleted.join(format!("{name}.json"));
        let flat = parse_theme(&std::fs::read_to_string(&path).ok().filter(|_| is_theme(name))?);
        let _ = std::fs::remove_file(path);
        flat
    }
}

/// Writes a file whole or not at all, never through a link.
pub fn write(path: &Path, data: &[u8], mode: u32) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", crate::id::Short(random())));
    let done = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?;
        f.write_all(data)?;
        // The netbook's battery may be old: what was agreed with others must not be lost.
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_900_000_000_000;

    struct Pc {
        dir: tempfile::TempDir,
        docs: Docs,
        clock: Clock,
        me: Id,
        at: Places,
    }

    impl Pc {
        fn new(n: u8) -> Pc {
            let dir = tempfile::tempdir().unwrap();
            let at = Places { config: dir.path().join("config"), deleted: dir.path().join("deleted"), browser: dir.path().join("browser.db") };
            std::fs::create_dir_all(at.config.join("themes")).unwrap();
            Pc { dir, docs: Docs::new(), clock: Clock::default(), me: Id([n; 32]), at }
        }

        fn put(&self, name: &str, text: &str) {
            std::fs::write(self.at.config.join(name), text).unwrap();
        }

        fn text(&self, name: &str) -> String {
            std::fs::read_to_string(self.at.config.join(name)).unwrap_or_default()
        }

        fn scan(&mut self, now: u64) -> usize {
            ITEMS.iter().map(|i| self.at.scan(i, &mut self.docs, &mut self.clock, now, self.me).len()).sum()
        }

        /// Takes what `other` has and writes it down.
        fn take(&mut self, other: &Docs) {
            for (id, d) in other {
                d.check(NOW + 1_000_000).unwrap();
                self.docs.entry(id.clone()).or_default().merge(d, &mut self.clock, |k, v| wanted(id, k, v));
            }
            for i in ITEMS {
                self.at.apply(i, &self.docs).unwrap();
            }
        }
    }

    #[test]
    fn nothing_but_the_list_travels() {
        let mut a = Pc::new(1);
        a.put("settings.conf", "dock=0\ndock_size=2\nlock_after=30\nclipboard_keep=1\nsome_token=SECRET1\nwallpaper=1700000000\npinned=lite-notes\n");
        a.put("input.conf", "tap=1\ntouchpad_speed=0.40\nlayout=it\n");
        a.put("ai.json", r#"{"openai_api_key":"SECRET2","profiles":[{"id":"x","api_key":"SECRET2","base_url":"http://127.0.0.1:1"}]}"#);
        a.put("chat.conf", "api_key=SECRET3\n");
        a.put("voice.json", r#"{"key":"SECRET4"}"#);
        a.put("cloud.env", "TOKEN=SECRET5\n");
        a.put("weather.conf", "place = Atlantis\n");
        a.put("displays.conf", "eDP-1 scale 1.5\n");
        a.put("audio.conf", "sink = alsa:hw:1,0\n");
        a.put("theme.json", r##"{"extends":"night","api_key":"SECRET6","x.password":"SECRET7","palette":{"accent":"#ff9a5c","deep":{"list":["SECRET8"]}},"style":{"text_scale":1.5,"blur_radius":4,"radius":12}}"##);
        a.put("themes/ai.env.json", r#"{"palette":{"accent":"SECRET9"}}"#);
        a.scan(NOW);
        let all = format!("{:?}", a.docs);
        for no in ["SECRET", "Atlantis", "eDP", "alsa", "dock_size", "lock_after", "1700000000", "keep", "speed", "layout", "text_scale", "blur", "api_key"] {
            assert!(!all.contains(no), "{no} in {all}");
        }
        let d = &a.docs[&DocId::new("settings", "")];
        assert_eq!(d.records.keys().collect::<Vec<_>>(), ["dock", "input.tap", "pinned"]);
        assert_eq!(a.docs[&DocId::new("themes", "")].records.keys().collect::<Vec<_>>(), ["extends", "palette.accent", "style.radius"]);
    }

    #[test]
    fn a_change_from_elsewhere_keeps_the_rest_and_does_not_come_back() {
        let (mut a, mut b) = (Pc::new(1), Pc::new(2));
        a.put("settings.conf", "dock=1\nintellihide=0\ndock_size=0\n");
        b.put("settings.conf", "# mine\ndock=1\nintellihide=1\ndock_size=2\nwallpaper=1700000000\nfuture=x\n");
        a.scan(NOW);
        b.scan(NOW);
        a.put("settings.conf", "dock=1\nintellihide=0\ndock_size=0\nwallpaper=2\ngap=8\n");
        assert_eq!(a.scan(NOW + 1), 1);
        b.take(&a.docs);
        assert_eq!(b.text("settings.conf"), "# mine\ndock=1\nintellihide=0\ndock_size=2\nwallpaper=1700000000\nfuture=x\ngap=8\n");
        // No bounce: what was written is what the documents say.
        assert_eq!((a.scan(NOW + 2), b.scan(NOW + 2)), (0, 0));
        // The line goes again; and the picture given up for a preset is a change.
        a.put("settings.conf", "dock=1\nintellihide=0\n");
        a.scan(NOW + 3);
        b.take(&a.docs);
        assert!(!b.text("settings.conf").contains("gap"));
        b.put("settings.conf", "wallpaper=1\nintellihide=0\n");
        assert_eq!(b.scan(NOW + 4), 1);
        a.take(&b.docs);
        assert!(a.text("settings.conf").contains("wallpaper=1\n"));
        b.put("language", "it\n");
        b.scan(NOW + 5);
        a.take(&b.docs);
        assert_eq!(a.text("language"), "it\n");
        std::fs::remove_file(b.at.config.join("language")).unwrap();
        b.scan(NOW + 6);
        a.take(&b.docs);
        assert!(!a.at.config.join("language").exists());
    }

    #[test]
    fn a_missing_or_broken_file_deletes_nothing() {
        let mut a = Pc::new(1);
        a.put("settings.conf", "dock=0\n");
        a.put("theme.json", r#"{"extends":"light"}"#);
        a.put("themes/x.json", r#"{"name":"X"}"#);
        a.scan(NOW);
        std::fs::remove_file(a.at.config.join("settings.conf")).unwrap();
        a.put("theme.json", "{ half");
        a.put("themes/x.json", "{ half");
        std::fs::rename(a.at.config.join("themes"), a.dir.path().join("away")).unwrap();
        assert_eq!(a.scan(NOW + 1), 0);
        std::fs::rename(a.dir.path().join("away"), a.at.config.join("themes")).unwrap();
        assert_eq!(a.scan(NOW + 2), 0);
        a.take(&Docs::new());
        assert_eq!(a.text("settings.conf"), "dock=0\n");
        assert_eq!(a.text("theme.json"), "{ half");
    }

    #[test]
    fn themes_travel_are_deleted_and_come_back() {
        let (mut a, mut b) = (Pc::new(1), Pc::new(2));
        a.put("themes/sunset.json", r##"{"name":"Sunset","extends":"night","dock.radius":14,"palette":{"accent":"#ff9a5c"}}"##);
        a.scan(NOW);
        b.take(&a.docs);
        assert!(b.text("themes/sunset.json").contains("\"radius\": 14"));
        assert_eq!(b.scan(NOW), 0);
        b.put("themes/sunset.json", r##"{"name":"Sunset","extends":"night","style":{"text_scale":1.25},"palette":{"accent":"#112233"}}"##);
        b.scan(NOW + 1);
        a.take(&b.docs);
        assert!(!a.text("themes/sunset.json").contains("14") && a.text("themes/sunset.json").contains("#112233"));
        // Deleted on a: aside on b, with what was only there.
        std::fs::remove_file(a.at.config.join("themes/sunset.json")).unwrap();
        assert_eq!(a.scan(NOW + 2), 1);
        b.take(&a.docs);
        assert!(!b.at.config.join("themes/sunset.json").exists());
        assert!(std::fs::read_to_string(b.at.deleted.join("sunset.json")).unwrap().contains("1.25"));
        assert_eq!(b.scan(NOW + 3), 0);
        // Back, by putting the file there or by asking for it.
        let id = DocId::new("themes", "sunset");
        let s = b.clock.tick(NOW + 4, b.me);
        b.docs.get_mut(&id).unwrap().set(THERE, Some(Val::Flag(true)), s);
        b.at.apply("themes", &b.docs).unwrap();
        assert!(b.text("themes/sunset.json").contains("1.25"));
        a.take(&b.docs);
        assert!(a.text("themes/sunset.json").contains("#112233") && !a.text("themes/sunset.json").contains("1.25"));
    }

    #[test]
    fn a_theme_changed_after_its_deletion_stays() {
        let (mut a, mut b) = (Pc::new(1), Pc::new(2));
        a.put("themes/x.json", r#"{"name":"X","style":{"radius":1}}"#);
        a.scan(NOW);
        b.take(&a.docs);
        std::fs::remove_file(a.at.config.join("themes/x.json")).unwrap();
        a.scan(NOW + 1);
        b.put("themes/x.json", r#"{"name":"X","style":{"radius":2}}"#);
        b.scan(NOW + 2);
        let mine = a.docs.clone();
        a.take(&b.docs);
        b.take(&mine);
        assert!(a.text("themes/x.json").contains("2") && b.text("themes/x.json").contains("2"));
        assert_eq!(a.docs, b.docs);
    }

    #[test]
    fn names_that_are_paths_go_nowhere() {
        for bad in ["../../.bashrc", "..", ".", "a/b", "/etc/passwd", "a\0b", "", "é", "a.b", &"x".repeat(65)] {
            assert!(!is_theme(bad), "{bad}");
            if !bad.is_empty() {
                assert!(!is_doc(&DocId::new("themes", bad)));
                assert!(!wanted(&DocId::new("themes", bad), "palette.accent", None));
            }
        }
        let s = DocId::new("settings", "");
        let t = DocId::new("themes", "");
        for (id, k, v) in [
            (&s, "pinned", "../x"), (&s, "pinned", "/usr/bin/x"), (&s, "wallpaper", "1700000000"), (&s, "gap", "99"), (&s, "lock_after", "0"),
            (&s, "openai_api_key", "x"), (&s, "language", "../../x"), (&t, "extends", "../../x"), (&t, "exec.this", "x"), (&t, "style.text_scale", "9"),
        ] {
            assert!(!wanted(id, k, Some(&Val::text(v))), "{k}={v}");
        }
        assert!(!wanted(&DocId::new("ai", ""), "openai_api_key", None) && !is_doc(&DocId::new("settings", "ai.json")) && !is_doc(&DocId::new("settings", "mcp.json")));
        assert!(!wanted(&s, "dock", None) && wanted(&s, "gap", None));
    }

    #[test]
    fn a_link_in_the_place_of_a_theme_is_left_alone() {
        let (mut a, mut b) = (Pc::new(1), Pc::new(2));
        let out = b.dir.path().join("precious");
        std::fs::write(&out, r#"{"name":"precious"}"#).unwrap();
        std::os::unix::fs::symlink(&out, b.at.config.join("themes/x.json")).unwrap();
        a.put("themes/x.json", r#"{"name":"evil"}"#);
        a.scan(NOW);
        assert_eq!(b.scan(NOW), 0);
        b.take(&a.docs);
        assert!(std::fs::read_to_string(&out).unwrap().contains("precious"));
        assert!(std::fs::symlink_metadata(b.at.config.join("themes/x.json")).unwrap().is_symlink());
    }

    #[test]
    fn keys_arrive_in_a_file_for_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let (mut a, mut b) = (Pc::new(1), Pc::new(2));
        a.put("ai.json", r#"{"profiles":[{"id":"p","name":"P","provider":"openai","base_url":"https://api.example.com","api_key":"K1","model":"m"}]}"#);
        a.scan(NOW);
        b.take(&a.docs);
        let path = b.at.config.join("ai.json");
        assert!(b.text("ai.json").contains("K1"));
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(b.scan(NOW + 1), 0);
        // Taken away on b: the service goes from a, and its key from the documents.
        b.put("ai.json", r#"{"profiles":[]}"#);
        b.scan(NOW + 2);
        b.scan(NOW + 3);
        a.take(&b.docs);
        assert!(!a.text("ai.json").contains("K1") && !format!("{:?}", b.docs).contains("K1"));
    }
}
