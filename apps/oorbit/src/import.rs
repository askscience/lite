//! Taking a planet over from LiteAura, whose server keeps it as JSON in the
//! `oorbit_planets` table of `~/.local/share/shiny/shiny.db`.
//!
//! LiteAura's database is only read, and no file is created beside it: with
//! no write-ahead log there (LiteAura is not running) it is opened as an
//! immutable file; with one, as an ordinary reader of the running database.
//! From then on the two planets live apart.
//!
//! At the first start, with no planet in Lite, this happens by itself, once;
//! `lite-oorbit --import` does it again on request, keeping Lite's own planet
//! as `planet.json.old`.

use std::path::{Path, PathBuf};

use lite_compat::db::{Db, Value};
use oorbit_sim::Planet;

use crate::store::Store;

/// The pref that says the first start has looked already.
const LOOKED: &str = "lite.liteaura";

fn liteaura_db() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join(".local/share/shiny/shiny.db")
}

/// The most recently played planet in LiteAura's database, `None` when there
/// is none.
pub fn read(db: &Path) -> Result<Option<Planet>, String> {
    let db = Db::open_read_only(db).map_err(|e| e.to_string())?;
    let rows = match db.query("SELECT state FROM oorbit_planets ORDER BY updated_at DESC LIMIT 1", &[]) {
        Ok(rows) => rows,
        // A LiteAura without Oorbit has no table: no planet.
        Err(e) if e.to_string().contains("no such table") => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    match rows.into_iter().next().and_then(|r| r.into_iter().next()) {
        Some(Value::Text(state)) => serde_json::from_str(&state).map(Some).map_err(|e| format!("LiteAura's planet is unreadable: {e}")),
        _ => Ok(None),
    }
}

/// The first start: LiteAura's planet, if there is one and Lite has none.
pub fn first_start(store: &Store) {
    first_start_from(store, &liteaura_db());
}

fn first_start_from(store: &Store, db: &Path) {
    if store.prefs().contains_key(LOOKED) || !matches!(store.load(), Ok(None)) {
        return;
    }
    let found = if db.is_file() { read(db) } else { Ok(None) };
    let result = match found {
        Ok(Some(planet)) => store.save(&planet).map(|_| "imported"),
        Ok(None) => Ok("none"),
        Err(e) => Err(e),
    };
    match result {
        // An error is tried again at the next start.
        Err(e) => eprintln!("lite-oorbit: LiteAura's planet was not taken over: {e}"),
        Ok(what) => {
            if let Err(e) = store.set_pref(LOOKED, what) {
                eprintln!("lite-oorbit: {e}");
            }
        }
    }
}

/// `lite-oorbit --import [SHINY_DB]`.
pub fn command(db: Option<&Path>) -> i32 {
    // The running game writes the planet it holds: never under its feet.
    if lite_core::bus::send(crate::APP, "ping") {
        eprintln!("lite-oorbit is running: close it first");
        return 1;
    }
    let db = db.map(Path::to_path_buf).unwrap_or_else(liteaura_db);
    let store = Store::user();
    let done = read(&db).and_then(|p| match p {
        None => Err(format!("{}: no planet there", db.display())),
        Some(planet) => {
            store.retire()?;
            store.save(&planet)?;
            store.set_pref(LOOKED, "imported")
        }
    });
    match done {
        Ok(()) => {
            println!("imported into {}", store.planet_file().display());
            0
        }
        Err(e) => {
            eprintln!("lite-oorbit: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::catalog;

    fn make_db(path: &Path, planet: Option<&Planet>) {
        // In WAL mode, as LiteAura's.
        let db = Db::open_file(path).unwrap();
        db.execute("CREATE TABLE oorbit_planets (user_id TEXT PRIMARY KEY, state TEXT NOT NULL, updated_at TEXT NOT NULL DEFAULT (datetime('now')))", &[]).unwrap();
        if let Some(p) = planet {
            db.execute("INSERT INTO oorbit_planets VALUES ('old', '{}', '2020-01-01')", &[]).unwrap();
            let state = serde_json::to_string(p).unwrap();
            db.execute("INSERT INTO oorbit_planets (user_id, state) VALUES ('u', ?1)", &[Value::text(state)]).unwrap();
        }
    }

    #[test]
    fn the_first_start_takes_the_planet_once_and_touches_nothing_there() {
        let dir = tempfile::tempdir().unwrap();
        let theirs = dir.path().join("liteaura");
        std::fs::create_dir(&theirs).unwrap();
        let db = theirs.join("shiny.db");
        let planet = Planet::new(7, "frozen", 1_794_470_400_000, catalog()).unwrap();
        make_db(&db, Some(&planet));
        let before = std::fs::read(&db).unwrap();
        let store = Store::at(dir.path().join("lite"));
        first_start_from(&store, &db);
        assert_eq!(store.load().unwrap().unwrap().climate, "frozen");
        assert_eq!(std::fs::read(&db).unwrap(), before);
        assert_eq!(std::fs::read_dir(&theirs).unwrap().count(), 1, "no file beside LiteAura's database");
        // Given up in Lite, it does not come back by itself.
        store.retire().unwrap();
        first_start_from(&store, &db);
        assert!(store.load().unwrap().is_none());
    }

    #[test]
    fn no_planet_there() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("shiny.db");
        make_db(&db, None);
        assert!(read(&db).unwrap().is_none());
        let store = Store::at(dir.path().join("lite"));
        first_start_from(&store, &db);
        assert_eq!(store.prefs()[LOOKED], "none");
        assert!(read(&dir.path().join("missing.db")).is_err());
    }
}
