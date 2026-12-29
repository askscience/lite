//! The computer's files and photos on the phone's thread: which there were between two
//! times, which a search finds, and small pictures of them. The phone gets their names; a
//! file itself goes only when somebody touches it there, and only one that was named to a phone.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

use lite_thread_core::files;
use lite_thread_core::moment::day_of;
use lite_thread_core::sources::Sources;
use lite_thread_core::store::Store;
use lite_thread_core::{words, Moment, Open};
use serde_json::{json, Value};

use crate::small;

/// Things in one answer, and pictures of them, at most.
const MANY: usize = 120;
const PICTURES: usize = 24;
const SIDE: u32 = 480;
/// The longest time asked for at once: a month and a bit.
const SPAN: i64 = 40 * 86_400;
/// Names kept for later requests.
const NAMED: usize = 20_000;

pub enum Want {
    Between(i64, i64),
    Find(String),
}

pub struct Things {
    jobs: Sender<(String, Want)>,
    /// What was named to a phone, by id.
    named: Arc<Mutex<HashMap<String, PathBuf>>>,
}

impl Things {
    /// `own`: the folder of the index; `say` hands an answer to a phone.
    pub fn new(apps: PathBuf, own: PathBuf, roots: fn() -> Vec<PathBuf>, say: impl Fn(String, Value) + Send + 'static) -> Things {
        let (jobs, todo) = channel::<(String, Want)>();
        let named: Arc<Mutex<HashMap<String, PathBuf>>> = Arc::default();
        let names = named.clone();
        let _ = std::thread::Builder::new().name("things".into()).spawn(move || {
            let sources = Sources { data: apps };
            // Made only for the first phone that asks.
            let mut store: Option<Store> = None;
            let mut shown: Vec<String> = Vec::new();
            while let Ok((phone, want)) = todo.recv() {
                let first = store.is_none();
                if first {
                    store = Store::open(&own.join("files.db")).map_err(|e| eprintln!("lite-phone: {e:?}")).ok();
                }
                let Some(s) = &store else { continue };
                if let Err(e) = files::refresh(&s.db, &roots(), first) {
                    eprintln!("lite-phone: {e:?}");
                }
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
                let (all, asked) = match want {
                    Want::Between(a, b) => (sources.between(Some(&s.db), a, b.min(a.saturating_add(SPAN)), now), json!([a, b])),
                    Want::Find(q) => (sources.search(Some(&s.db), &words::split(&q), now), json!(q)),
                };
                let all = pick(all);
                let rows: Vec<Value> = all
                    .iter()
                    .map(|(m, _)| json!({"id": m.id, "app": m.app, "name": m.title, "place": m.place, "at": m.at, "day": day_of(m.at).to_string()}))
                    .collect();
                let pictures: Vec<(String, PathBuf)> = all.iter().filter(|(m, _)| m.picture.is_some()).take(PICTURES).map(|(m, p)| (m.id.clone(), p.clone())).collect();
                if let Ok(mut n) = names.lock() {
                    if n.len() > NAMED {
                        n.clear();
                    }
                    n.extend(all.into_iter().map(|(m, p)| (m.id, p)));
                }
                say(phone.clone(), json!({"for": "pc", "is": "things", "asked": asked, "rows": rows}));
                for (id, path) in pictures {
                    let key = format!("{phone} {id}");
                    if shown.contains(&key) {
                        continue;
                    }
                    if let Some(jpeg) = small::picture(&path, SIDE) {
                        say(phone.clone(), json!({"for": "pc", "is": "thumb", "id": id, "jpeg": jpeg}));
                        shown.push(key);
                    }
                }
                if shown.len() > NAMED {
                    shown.clear();
                }
            }
        });
        Things { jobs, named }
    }

    pub fn ask(&self, phone: &str, want: Want) {
        let _ = self.jobs.send((phone.into(), want));
    }

    /// The file of an id, when a phone was told of it and it is still there.
    pub fn file(&self, id: &str) -> Option<PathBuf> {
        self.named.lock().ok()?.get(id).filter(|p| p.is_file()).cloned()
    }
}

/// The files and the photos, the newest first, each file once.
fn pick(all: Vec<Moment>) -> Vec<(Moment, PathBuf)> {
    let mut v: Vec<(Moment, PathBuf)> = all
        .into_iter()
        .filter_map(|m| {
            let path = match (m.app.as_str(), &m.open, &m.picture) {
                ("files", Open::File(p), _) => PathBuf::from(p),
                ("photos", _, Some(p)) => PathBuf::from(p),
                _ => return None,
            };
            Some((m, path))
        })
        .collect();
    // (Photos knows when a picture was taken, the files only when it was written.)
    v.sort_by_key(|(m, _)| m.app != "photos");
    let mut seen = std::collections::HashSet::new();
    v.retain(|(_, p)| seen.insert(p.clone()));
    v.sort_by_key(|(m, _)| std::cmp::Reverse(m.at));
    v.truncate(MANY);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

    #[test]
    fn a_phone_finds_files_and_only_those_named_go() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("Menu.txt"), "x").unwrap();
        std::fs::write(home.join("Secret.key"), "x").unwrap();
        image::RgbImage::new(900, 600).save_with_format(home.join("Lake.jpg"), image::ImageFormat::Jpeg).unwrap();
        ROOT.set(home.clone()).unwrap();
        let (tx, rx) = channel();
        let t = Things::new(d.path().join("apps"), d.path().join("own"), || vec![ROOT.get().unwrap().clone()], move |_, v| drop(tx.send(v)));
        t.ask("p", Want::Find("men".into()));
        let v = rx.recv().unwrap();
        assert_eq!((v["rows"].as_array().unwrap().len(), &v["rows"][0]["name"]), (1, &json!("Menu.txt")));
        let id = |n: &str| format!("files:{}", home.join(n).display());
        assert_eq!(t.file(&id("Menu.txt")), Some(home.join("Menu.txt")));
        assert_eq!(t.file(&id("Secret.key")), None);
        t.ask("p", Want::Find("lake".into()));
        assert_eq!(rx.recv().unwrap()["rows"][0]["app"], "files");
        let small = rx.recv().unwrap();
        assert!(small["is"] == "thumb" && small["jpeg"].as_str().unwrap().len() > 100);
        t.ask("p", Want::Between(0, 10));
        assert!(rx.recv().unwrap()["rows"].as_array().unwrap().is_empty());
    }
}
