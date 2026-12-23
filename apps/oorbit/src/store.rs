//! The planet and what the player chose, in `~/.local/share/lite/oorbit/`:
//!
//! - `planet.json`: the planet, exactly the JSON LiteAura keeps in its
//!   `oorbit_planets` table, so a planet moves between the two as it is;
//! - `prefs.json`: small choices under the keys LiteAura's window kept in the
//!   browser (`oorbit.muted`, `oorbit.laura`, `oorbit.wonders.<seed>`).
//!
//! Every write goes through a temporary file and a rename.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use oorbit_sim::{Catalog, Planet};

/// The game's catalog, parsed once.
pub fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(Catalog::builtin)
}

/// Wall-clock milliseconds since the Unix epoch: the game's clock.
pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// A seed for a new planet: different per user and per founding time.
pub fn new_seed(user: &str, now_ms: i64) -> u64 {
    // FNV-1a over the user, mixed with the time (LiteAura's own).
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in user.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash ^ (now_ms as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn user() -> Store {
        Store::at(lite_core::paths::data_dir("oorbit"))
    }

    pub fn at(dir: PathBuf) -> Store {
        Store { dir }
    }

    pub fn planet_file(&self) -> PathBuf {
        self.dir.join("planet.json")
    }

    fn prefs_file(&self) -> PathBuf {
        self.dir.join("prefs.json")
    }

    /// The saved planet, `None` before it is founded. A file that does not
    /// read is an error, never an empty planet: nothing may be written over it.
    pub fn load(&self) -> Result<Option<Planet>, String> {
        let text = match std::fs::read_to_string(self.planet_file()) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", self.planet_file().display())),
        };
        serde_json::from_str(&text).map(Some).map_err(|e| format!("saved planet is unreadable: {e}"))
    }

    pub fn save(&self, planet: &Planet) -> Result<(), String> {
        let text = serde_json::to_string(planet).map_err(|e| format!("planet cannot be saved: {e}"))?;
        write(&self.planet_file(), &text)
    }

    /// Gives the planet up. It is kept once as `planet.json.old`.
    pub fn retire(&self) -> Result<(), String> {
        match std::fs::rename(self.planet_file(), self.dir.join("planet.json.old")) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }

    pub fn prefs(&self) -> BTreeMap<String, String> {
        std::fs::read_to_string(self.prefs_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn set_pref(&self, key: &str, value: &str) -> Result<(), String> {
        let mut prefs = self.prefs();
        prefs.insert(key.to_string(), value.to_string());
        write(&self.prefs_file(), &serde_json::to_string_pretty(&prefs).map_err(|e| e.to_string())?)
    }
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    lite_core::paths::write_atomic(path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_planet_reads_back_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::at(dir.path().join("oorbit"));
        assert!(s.load().unwrap().is_none());
        let p = Planet::new(3, "temperate", 1_794_470_400_000, catalog()).unwrap();
        s.save(&p).unwrap();
        let back = s.load().unwrap().unwrap();
        assert_eq!(serde_json::to_string(&p).unwrap(), serde_json::to_string(&back).unwrap());
        s.retire().unwrap();
        assert!(s.load().unwrap().is_none());
        assert!(dir.path().join("oorbit/planet.json.old").is_file());
    }

    #[test]
    fn a_broken_file_is_an_error_not_an_empty_planet() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::at(dir.path().to_path_buf());
        std::fs::write(s.planet_file(), "{half").unwrap();
        assert!(s.load().is_err());
    }

    #[test]
    fn prefs_keep_what_was_there() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::at(dir.path().to_path_buf());
        s.set_pref("oorbit.muted", "1").unwrap();
        s.set_pref("oorbit.laura", "gossip").unwrap();
        assert_eq!(s.prefs().len(), 2);
        assert_eq!(s.prefs()["oorbit.muted"], "1");
    }
}
