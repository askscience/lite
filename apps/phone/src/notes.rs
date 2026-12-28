//! The notes on the phone and here made one (lite_notes_core::sync), while they talk.

use std::collections::BTreeMap;
use std::path::PathBuf;

use lite_compat::db::Db;
use lite_notes_core::sync::{Base, Near};
use lite_notes_core::MIGRATIONS;
use serde_json::Value;

const APP: &str = "lite-notes";
const USER: &str = "local";

pub struct Notes {
    file: PathBuf,
    /// Where what each phone and this computer last agreed on is kept.
    data: PathBuf,
    send: fn(&str, &str) -> bool,
    db: Option<Db>,
    /// Changes when somebody else writes in it.
    version: i64,
    with: BTreeMap<String, Near>,
}

impl Notes {
    pub fn new(file: PathBuf, data: PathBuf, send: fn(&str, &str) -> bool) -> Notes {
        Notes { file, data, send, db: None, version: 0, with: BTreeMap::new() }
    }

    fn base(&self, phone: &str) -> PathBuf {
        self.data.join(format!("notes-{phone}.json"))
    }

    /// A phone is there. What to say to it.
    pub fn begin(&mut self, phone: &str) -> Option<Value> {
        if self.db.is_none() {
            if let Some(d) = self.file.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let db = Db::open_file(&self.file).and_then(|db| db.migrate(MIGRATIONS).map(|_| db));
            self.db = db.map_err(|e| eprintln!("lite-phone: {}: {e}", self.file.display())).ok();
            self.version = self.version();
        }
        self.db.as_ref()?;
        let kept = std::fs::read(self.base(phone)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let mut near = Near::new(Base::load(&kept));
        let first = near.start();
        self.with.insert(phone.into(), near);
        first
    }

    pub fn end(&mut self, phone: &str) {
        self.with.remove(phone);
    }

    /// The phones that are still paired.
    pub fn keep_only(&mut self, phones: &[String]) {
        for f in std::fs::read_dir(&self.data).into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            if name.strip_prefix("notes-").and_then(|n| n.strip_suffix(".json")).is_some_and(|p| !phones.iter().any(|q| q == p)) {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }

    pub fn any(&self) -> bool {
        !self.with.is_empty()
    }

    pub fn hear(&mut self, phone: &str, v: &Value) -> Option<Value> {
        let (Some(db), Some(near)) = (&self.db, self.with.get_mut(phone)) else { return None };
        let done = near.hear(db, USER, v).map_err(|e| eprintln!("lite-phone: notes: {e}")).ok()?;
        if done.agreed {
            let kept = near.base.save().to_string();
            crate::service::write_private(&self.base(phone), kept.as_bytes());
        }
        if done.changed {
            (self.send)(APP, "refresh");
            (self.send)(&lite_core::widgets::bus_name(APP), "refresh");
            // Another phone wants them too.
            for (_, n) in self.with.iter_mut().filter(|(p, _)| *p != phone) {
                n.start();
            }
        }
        done.say
    }

    fn version(&self) -> i64 {
        let r = self.db.as_ref().and_then(|db| db.query("PRAGMA data_version", &[]).ok());
        r.and_then(|r| r.first().map(|r| lite_compat::util::as_int(&r[0]))).unwrap_or(0)
    }

    /// When notes were written here since the last look: what to say to each phone.
    pub fn look(&mut self) -> Vec<(String, Value)> {
        let v = self.version();
        if v == std::mem::replace(&mut self.version, v) {
            return Vec::new();
        }
        self.with.iter_mut().filter_map(|(p, n)| Some((p.clone(), n.start()?))).collect()
    }
}

/// Notes' own file.
pub fn file() -> PathBuf {
    lite_core::paths::data_dir("notes").join("notes.db")
}
