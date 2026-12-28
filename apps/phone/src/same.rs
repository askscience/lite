//! What Notes, Tasks, Calendar and Contacts keep here and on the phones made one
//! (lite-phone-same), while they talk.

use std::collections::BTreeMap;
use std::path::PathBuf;

use lite_phone_same::{Book, Lead, APPS};
use serde_json::Value;

pub struct Same {
    /// The folder of all apps' data.
    apps: PathBuf,
    /// Where what each phone and this computer last agreed on is kept.
    data: PathBuf,
    send: fn(&str, &str) -> bool,
    books: BTreeMap<&'static str, Book>,
    /// By phone and app.
    with: BTreeMap<(String, &'static str), Lead>,
}

fn to(app: &str, mut m: Value) -> Value {
    m["for"] = app.into();
    m
}

impl Same {
    pub fn new(apps: PathBuf, data: PathBuf, send: fn(&str, &str) -> bool) -> Same {
        Same { apps, data, send, books: BTreeMap::new(), with: BTreeMap::new() }
    }

    fn base(&self, phone: &str, app: &str) -> PathBuf {
        self.data.join(format!("{app}-{phone}.json"))
    }

    /// A phone that has the app is there. What to say to it.
    pub fn begin(&mut self, phone: &str, app: &str) -> Option<Value> {
        let app = *APPS.iter().find(|a| **a == app)?;
        if !self.books.contains_key(app) {
            let b = Book::open(&self.apps, app).map_err(|e| eprintln!("lite-phone: {app}: {e}")).ok()?;
            self.books.insert(app, b);
        }
        let kept = std::fs::read(self.base(phone, app)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let mut lead = Lead::new(app, &kept);
        let first = lead.start();
        self.with.insert((phone.into(), app), lead);
        first.map(|m| to(app, m))
    }

    pub fn end(&mut self, phone: &str) {
        self.with.retain(|(p, _), _| p != phone);
    }

    /// The phones that are still paired.
    pub fn keep_only(&mut self, phones: &[String]) {
        for f in std::fs::read_dir(&self.data).into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            let Some((app, phone)) = name.strip_suffix(".json").and_then(|n| n.split_once('-')) else { continue };
            if APPS.contains(&app) && !phones.iter().any(|q| q == phone) {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }

    pub fn any(&self) -> bool {
        !self.with.is_empty()
    }

    /// What to say to it, and to the others.
    pub fn hear(&mut self, phone: &str, app: &str, v: &Value) -> Vec<(String, Value)> {
        let Some(app) = APPS.into_iter().find(|a| *a == app) else { return Vec::new() };
        let (Some(book), Some(lead)) = (self.books.get(app), self.with.get_mut(&(phone.into(), app))) else { return Vec::new() };
        let done = match lead.hear(&book.db, v) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("lite-phone: {app}: {e}");
                return Vec::new();
            }
        };
        let mut say: Vec<_> = done.say.map(|m| (phone.to_string(), to(app, m))).into_iter().collect();
        if done.agreed {
            let kept = lead.base().to_string();
            crate::service::write_private(&self.base(phone, app), kept.as_bytes());
        }
        if done.changed {
            let name = format!("lite-{app}");
            (self.send)(&name, "refresh");
            (self.send)(&lite_core::widgets::bus_name(&name), "refresh");
            // Another phone wants it too.
            let others = self.with.iter_mut().filter(|((p, a), _)| p != phone && *a == app);
            say.extend(others.filter_map(|((p, _), n)| Some((p.clone(), to(app, n.start()?)))));
        }
        say
    }

    /// When something was written here since the last look: what to say to each phone.
    pub fn look(&mut self) -> Vec<(String, Value)> {
        let written: Vec<_> = self.books.iter_mut().filter_map(|(app, b)| b.written().then_some(*app)).collect();
        self.with.iter_mut().filter(|((_, a), _)| written.contains(a)).filter_map(|((p, a), n)| Some((p.clone(), to(a, n.start()?)))).collect()
    }
}
