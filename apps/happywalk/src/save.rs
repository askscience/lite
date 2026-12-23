//! What the game keeps between two plays, in
//! `~/.local/share/lite/happywalk/save.json`: LiteAura's own keys and values
//! (its page keeps them in the browser, one entry each):
//!
//! | Key | Value |
//! |---|---|
//! | `happywalk.look` | the character's look, an object of small numbers |
//! | `happywalk.city` | the town's name, which is the town |
//! | `happywalk.progress` | `{case, solved, failed, money}` |
//! | `happywalk.sound` | `on` or `off` |
//!
//! At the first start with nothing kept, LiteAura's are read, once, from the
//! local storage of its shell; `lite-happywalk --import` does it on request.
//! LiteAura's file is never written ([`lite_compat::db::Db::open_read_only`]).

use std::path::{Path, PathBuf};

use lite_compat::db::{Db, Value as Cell};
use serde_json::{Map, Value};

pub const LOOK: &str = "happywalk.look";
pub const CITY: &str = "happywalk.city";
pub const PROGRESS: &str = "happywalk.progress";
pub const SOUND: &str = "happywalk.sound";
const KEYS: [&str; 4] = [LOOK, CITY, PROGRESS, SOUND];
/// Set once the first start has looked for LiteAura's.
const LOOKED: &str = "lite.liteaura";

pub struct Save {
    file: PathBuf,
    map: Map<String, Value>,
}

impl Save {
    pub fn user() -> Save {
        Save::at(lite_core::paths::data_dir("happywalk").join("save.json"))
    }

    pub fn at(file: PathBuf) -> Save {
        let map = match std::fs::read_to_string(&file) {
            Err(_) => Map::new(),
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                // Never write over what cannot be read: it is put aside.
                eprintln!("{}: {}: {e}; kept as save.json.bad", crate::APP, file.display());
                let _ = std::fs::rename(&file, file.with_extension("json.bad"));
                Map::new()
            }),
        };
        Save { file, map }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.map.get(key)
    }

    pub fn text(&self, key: &str) -> &str {
        self.map.get(key).and_then(Value::as_str).unwrap_or("")
    }

    pub fn set(&mut self, key: &str, value: Value) {
        if self.map.get(key) == Some(&value) {
            return;
        }
        self.map.insert(key.to_string(), value);
        self.write();
    }

    fn write(&self) {
        let text = serde_json::to_string_pretty(&self.map).unwrap_or_default();
        if let Err(e) = lite_core::paths::write_atomic(&self.file, text.as_bytes()) {
            eprintln!("{}: {}: {e}", crate::APP, self.file.display());
        }
    }

    /// The first start: LiteAura's entries, when nothing is kept here.
    pub fn first_start(&mut self) {
        self.first_start_from(&storage_dir());
    }

    fn first_start_from(&mut self, dir: &Path) {
        if self.map.contains_key(LOOKED) || KEYS.iter().any(|k| self.map.contains_key(*k)) {
            return;
        }
        match read_any(dir) {
            Ok(found) => {
                self.map.extend(found);
                self.map.insert(LOOKED.into(), true.into());
                self.write();
            }
            Err(e) => eprintln!("{}: LiteAura's game was not taken over: {e}", crate::APP),
        }
    }
}

/// Where LiteAura's shell (WebKitGTK) keeps local storage: one SQLite file
/// for each origin.
fn storage_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join(".local/share/liteaura/localstorage")
}

/// The game's entries from the files of the local server's origins in `dir`.
fn read_any(dir: &Path) -> Result<Map<String, Value>, String> {
    let Ok(files) = std::fs::read_dir(dir) else { return Ok(Map::new()) };
    let mut files: Vec<PathBuf> = files
        .flatten()
        .map(|f| f.path())
        .filter(|p| {
            let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            n.ends_with(".localstorage") && (n.starts_with("http_127.0.0.1_") || n.starts_with("http_localhost_"))
        })
        .collect();
    files.sort();
    for f in files {
        let found = read(&f)?;
        if !found.is_empty() {
            return Ok(found);
        }
    }
    Ok(Map::new())
}

/// The game's entries in one local storage file. LiteAura adds the profile's
/// id to the keys (`happywalk.look.<id>`): the profile with a town wins, then
/// the first.
pub fn read(file: &Path) -> Result<Map<String, Value>, String> {
    let db = Db::open_read_only(file).map_err(|e| e.to_string())?;
    let rows = db.query("SELECT key, value FROM ItemTable WHERE key LIKE 'happywalk.%' ORDER BY key", &[]).map_err(|e| e.to_string())?;
    let entries: Vec<(String, String)> = rows
        .into_iter()
        .filter_map(|r| {
            let mut r = r.into_iter();
            let (Some(Cell::Text(key)), Some(value)) = (r.next(), r.next()) else { return None };
            let value = match value {
                Cell::Text(t) => t,
                // WebKit writes the text as UTF-16.
                Cell::Blob(b) => String::from_utf16_lossy(&b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()),
                _ => return None,
            };
            Some((key, value))
        })
        .collect();
    let profile = entries
        .iter()
        .filter_map(|(k, _)| Some((k.strip_prefix(CITY)?, 0)).or_else(|| Some((k.strip_prefix(LOOK)?, 1))))
        .min_by_key(|(_, rank)| *rank)
        .map(|(suffix, _)| suffix)
        .unwrap_or("");
    let mut out = Map::new();
    for key in KEYS {
        let value = |name: String| entries.iter().find(|(k, _)| *k == name).map(|(_, v)| v.as_str());
        let Some(text) = value(format!("{key}{profile}")).or_else(|| value(key.to_string())) else { continue };
        let value = match key {
            CITY | SOUND => Value::from(text),
            _ => match serde_json::from_str(text) {
                Ok(v @ Value::Object(_)) => v,
                _ => continue,
            },
        };
        out.insert(key.to_string(), value);
    }
    Ok(out)
}

/// `lite-happywalk --import [FILE]`.
pub fn command(file: Option<&Path>) -> i32 {
    if lite_core::bus::send(crate::APP, "ping") {
        eprintln!("{} is running: close it first", crate::APP);
        return 1;
    }
    let found = match file {
        Some(f) => read(f),
        None => read_any(&storage_dir()),
    };
    match found {
        Ok(found) if !found.is_empty() => {
            let mut save = Save::user();
            if save.file.is_file() {
                let _ = std::fs::copy(&save.file, save.file.with_extension("json.old"));
            }
            save.map.extend(found);
            save.map.insert(LOOKED.into(), true.into());
            save.write();
            println!("imported into {}", save.file.display());
            0
        }
        Ok(_) => {
            eprintln!("{}: LiteAura has no game kept", crate::APP);
            1
        }
        Err(e) => {
            eprintln!("{}: {e}", crate::APP);
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn utf16(s: &str) -> Cell {
        Cell::Blob(s.encode_utf16().flat_map(u16::to_le_bytes).collect())
    }

    #[test]
    fn the_first_start_reads_liteauras_and_writes_nothing_there() {
        let dir = tempfile::tempdir().unwrap();
        let theirs = dir.path().join("localstorage");
        let file = theirs.join("http_127.0.0.1_8080.localstorage");
        {
            let db = Db::open_file(&file).unwrap();
            db.execute("CREATE TABLE ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB NOT NULL)", &[]).unwrap();
            for (k, v) in [
                ("happywalk.city.7", "Borgo Pastello"),
                ("happywalk.progress.7", r#"{"case":3,"solved":2,"failed":1,"money":140}"#),
                ("happywalk.look.7", r#"{"skin":2,"hair":4}"#),
                ("happywalk.look", r#"{"skin":0}"#),
                ("happywalk.sound", "off"),
                ("token", "secret"),
            ] {
                db.execute("INSERT INTO ItemTable VALUES (?1, ?2)", &[Cell::text(k), utf16(v)]).unwrap();
            }
        }
        let before = std::fs::read(&file).unwrap();
        let mut s = Save::at(dir.path().join("lite/save.json"));
        s.first_start_from(&theirs);
        assert_eq!(s.text(CITY), "Borgo Pastello");
        assert_eq!(s.get(LOOK), Some(&json!({"skin": 2, "hair": 4})));
        assert_eq!(s.get(PROGRESS).unwrap()["money"], 140);
        assert_eq!(s.text(SOUND), "off");
        assert!(s.get("token").is_none());
        assert_eq!(std::fs::read(&file).unwrap(), before);
        assert_eq!(std::fs::read_dir(&theirs).unwrap().count(), 1);
        // Kept, and not looked for again.
        let again = Save::at(dir.path().join("lite/save.json"));
        assert_eq!(again.text(CITY), "Borgo Pastello");
    }

    #[test]
    fn a_file_that_does_not_read_is_put_aside() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("save.json");
        std::fs::write(&file, "{half").unwrap();
        let mut s = Save::at(file.clone());
        s.set(CITY, "Pandolce".into());
        assert_eq!(std::fs::read_to_string(dir.path().join("save.json.bad")).unwrap(), "{half");
        assert_eq!(Save::at(file).text(CITY), "Pandolce");
    }

    #[test]
    fn no_liteaura_is_no_error() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Save::at(dir.path().join("save.json"));
        s.first_start_from(&dir.path().join("nowhere"));
        assert_eq!(s.text(CITY), "");
    }
}
