//! What the widgets of a board show that is not on the board: forecasts, maps, the
//! user's photos and lists. Each thing is fetched once, away from the window.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_sys::weather::{self, Weather};
use lite_tasks_core::store as tasks;
use lite_thread_core::board::Spot;
use lite_thread_core::sources::Sources;
use lite_thread_core::words;
use lite_ui::mapview::{MapView, Picture, Wanted};
use lite_ui::thumbs::{Fit, Thumb, Thumbs, Want};
use lite_ui::tiny_skia::Pixmap;

use crate::map::{Ask, MapWorker};
use crate::render::Look;

/// Read again after this long.
const STALE: Duration = Duration::from_secs(1800);
const TASKS: &str = "lite-tasks";
const USER: &str = "local";

/// One thing of a list of Tasks.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub done: bool,
}

/// A photo found by words.
#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    pub path: String,
    pub at: i64,
    /// What opens it in Photos.
    pub id: String,
}

enum Fed {
    Weather(String, Option<Weather>),
    Shot(String, Option<Shot>),
    List(String, Option<Vec<Item>>),
}

/// A map drawn, and where its places are on it.
#[derive(Clone)]
pub struct Chart {
    pub pm: Rc<Pixmap>,
    pub spots: Vec<(f32, f32)>,
}

#[derive(Clone, PartialEq)]
struct Asked {
    spots: Vec<Spot>,
    size: (u32, u32),
    scale: f32,
    look: Look,
}

/// Until when a thing is good, and the thing. `None` inside: asked for and not there yet. An empty answer is an answer too.
type Known<T> = HashMap<String, (Instant, Option<Option<T>>)>;

pub struct Feeds {
    sources: Arc<Sources>,
    tx: Sender<Fed>,
    rx: Receiver<Fed>,
    bell: UnixStream,
    ring: Arc<UnixStream>,
    weather: Known<Weather>,
    shots: Known<Shot>,
    lists: Known<Vec<Item>>,
    maps: Option<MapWorker>,
    drawn: Vec<(Asked, Option<Chart>)>,
    /// The map being drawn.
    drawing: Option<Asked>,
    thumbs: Option<Thumbs>,
}

impl Feeds {
    pub fn new(sources: Sources) -> std::io::Result<Feeds> {
        let (bell, ring) = UnixStream::pair()?;
        bell.set_nonblocking(true)?;
        ring.set_nonblocking(true)?;
        let (tx, rx) = channel();
        Ok(Feeds {
            sources: Arc::new(sources),
            tx,
            rx,
            bell,
            ring: Arc::new(ring),
            weather: HashMap::new(),
            shots: HashMap::new(),
            lists: HashMap::new(),
            maps: None,
            drawn: Vec::new(),
            drawing: None,
            thumbs: None,
        })
    }

    fn away(&self, f: impl FnOnce(&Sources) -> Fed + Send + 'static) {
        let (tx, ring, sources) = (self.tx.clone(), self.ring.clone(), self.sources.clone());
        let _ = std::thread::Builder::new().name("feed".into()).spawn(move || {
            let _ = tx.send(f(&sources));
            let _ = (&*ring).write(&[1]);
        });
    }

    /// The forecast of a town; `None` when it is not known yet, `Some(None)` when nobody knows it.
    pub fn weather(&mut self, place: &str) -> Option<Option<Weather>> {
        if due(&mut self.weather, place) {
            let p = place.to_string();
            self.away(move |_| Fed::Weather(p.clone(), weather::fetch_for(&p).map_err(|e| eprintln!("lite-thread: weather: {e}")).ok()));
        }
        self.weather.get(place)?.1.clone()
    }

    pub fn shot(&mut self, of: &str) -> Option<Option<Shot>> {
        if due(&mut self.shots, of) {
            let w = of.to_string();
            self.away(move |s| {
                let found = s.photos_of(&words::split(&w)).into_iter().find_map(|m| Some(Shot { path: m.picture?, at: m.at, id: m.id.rsplit(':').next().unwrap_or("").into() }));
                Fed::Shot(w, found)
            });
        }
        self.shots.get(of)?.1.clone()
    }

    pub fn list(&mut self, name: &str) -> Option<Option<Vec<Item>>> {
        if due(&mut self.lists, name) {
            let n = name.to_string();
            self.away(move |_| Fed::List(n.clone(), read_list(&n)));
        }
        self.lists.get(name)?.1.clone()
    }

    /// Ticks a thing of Tasks, there and here.
    pub fn tick(&mut self, list: &str, id: &str, done: bool) {
        if let Some((_, Some(Some(l)))) = self.lists.get_mut(list) {
            l.iter_mut().filter(|i| i.id == id).for_each(|i| i.done = done);
        }
        let (n, id) = (list.to_string(), id.to_string());
        self.away(move |_| {
            if let Some(db) = open_tasks() {
                match tasks::set_completed(&db, USER, &id, done, chrono::Local::now().naive_local()) {
                    Ok(_) => {
                        lite_core::bus::send(TASKS, "refresh");
                    }
                    Err(e) => eprintln!("lite-thread: tasks: {e}"),
                }
            }
            Fed::List(n.clone(), read_list(&n))
        });
    }

    /// The apps' files changed: lists and photos are read again when they are next shown.
    pub fn stale(&mut self) {
        let now = Instant::now();
        self.lists.values_mut().map(|l| &mut l.0).chain(self.shots.values_mut().map(|s| &mut s.0)).for_each(|t| *t = now);
    }

    /// A map of `spots`, `size` logical pixels wide and high.
    pub fn map(&mut self, spots: &[Spot], size: (u32, u32), scale: f32, look: Look) -> Option<Chart> {
        let a = Asked { spots: spots.to_vec(), size, scale, look };
        if let Some((_, c)) = self.drawn.iter().find(|d| d.0 == a) {
            return c.clone();
        }
        if self.drawing.is_none() {
            if self.maps.is_none() {
                self.maps = MapWorker::new().ok();
            }
            if let Some(w) = &self.maps {
                let want = Wanted { camera: place(&a).camera(), w: size.0 as f32, h: size.1 as f32 };
                w.ask(Ask { want, scale, look, lang: lite_ui::i18n::language().to_string(), lines: Arc::default() });
                self.drawing = Some(a);
            }
        }
        None
    }

    pub fn picture(&mut self, path: &str, w: u32, h: u32) -> Option<Rc<Pixmap>> {
        if self.thumbs.is_none() {
            self.thumbs = Thumbs::new().ok();
        }
        let path = PathBuf::from(path);
        let want = Want { stamp: lite_ui::thumbs::stamp(&path), path, w, h, fit: Fit::Cover, radius: 0 };
        match self.thumbs.as_mut()?.get(&want).as_deref() {
            Some(Thumb::Picture(p, _)) => Some(Rc::new(p.clone())),
            _ => None,
        }
    }

    pub fn fds(&self) -> impl Iterator<Item = BorrowedFd<'_>> {
        [Some(self.bell.as_fd()), self.maps.as_ref().map(MapWorker::fd), self.thumbs.as_ref().map(Thumbs::fd)].into_iter().flatten()
    }

    /// Takes in what came. True when something did.
    pub fn take(&mut self) -> bool {
        let mut buf = [0u8; 64];
        while matches!((&self.bell).read(&mut buf), Ok(n) if n > 0) {}
        let mut any = false;
        for f in self.rx.try_iter() {
            any = true;
            let t = Instant::now() + STALE;
            match f {
                Fed::Weather(k, v) => drop(self.weather.insert(k, (t, Some(v)))),
                Fed::Shot(k, v) => drop(self.shots.insert(k, (t, Some(v)))),
                Fed::List(k, v) => drop(self.lists.insert(k, (t, Some(v)))),
            }
        }
        if let Some(d) = self.maps.as_mut().and_then(MapWorker::take) {
            if let Some(a) = self.drawing.clone() {
                self.drawn.retain(|k| k.0 != a);
                self.drawn.push((a.clone(), Some(chart(&a, d.picture))));
                if self.drawn.len() > 6 {
                    self.drawn.remove(0);
                }
                if !d.partial {
                    self.drawing = None;
                }
                any = true;
            }
        }
        any | self.thumbs.as_mut().is_some_and(Thumbs::take)
    }
}

/// Whether `key` has to be asked for (and it is, from now on).
fn due<T>(known: &mut Known<T>, key: &str) -> bool {
    match known.get_mut(key) {
        Some(k) if k.0 > Instant::now() => false,
        Some(k) => {
            // What there was stays until the new one is here.
            k.0 = Instant::now() + STALE;
            true
        }
        None => {
            known.insert(key.into(), (Instant::now() + STALE, None));
            true
        }
    }
}

/// The view that holds every place, with room for the title under them.
fn place(a: &Asked) -> MapView {
    let mut v = MapView::default();
    let (w, h) = (a.size.0 as f32, a.size.1 as f32);
    v.layout((0.0, 0.0, w, h));
    let over = |f: fn(&Spot) -> f64| a.spots.iter().map(f).fold((f64::MAX, f64::MIN), |m, x| (m.0.min(x), m.1.max(x)));
    let ((s, n), (l, r)) = (over(|p| p.lat), over(|p| p.lon));
    let mut c = v.fitting([l, s, r, n], w.min(h) * 0.17);
    c.zoom = c.zoom.min(15.0);
    v.go(c, false);
    v
}

fn chart(a: &Asked, p: Picture) -> Chart {
    let v = place(a);
    Chart { pm: Rc::new(p.pm), spots: a.spots.iter().map(|s| v.to_screen(s.lon, s.lat)).collect() }
}

fn open_tasks() -> Option<lite_compat::Db> {
    let path = lite_core::paths::data_dir("tasks").join("tasks.db");
    path.is_file().then(|| lite_compat::Db::open_file(&path).ok()).flatten()
}

fn read_list(name: &str) -> Option<Vec<Item>> {
    let db = open_tasks()?;
    let want = words::plain(name);
    let id = tasks::lists(&db, USER).ok()?.into_iter().find(|l| words::plain(&l.name) == want).map(|l| l.id)?;
    let text = |v: &lite_compat::db::Value| if let lite_compat::db::Value::Text(s) = v { s.clone() } else { String::new() };
    let rows = db.query("SELECT id, title, completed_at FROM tasks_items WHERE list_id = ?1 ORDER BY completed_at != '', position, created_at LIMIT 7", &[lite_compat::db::Value::text(&id)]).ok()?;
    Some(rows.iter().map(|r| Item { id: text(&r[0]), title: text(&r[1]), done: !text(&r[2]).is_empty() }).collect())
}

/// Calls a tool of a Lite app's own server and does not wait for its answer.
pub fn call(program: &'static str, tool: &'static str, args: serde_json::Value) {
    let _ = std::thread::Builder::new().name("call".into()).spawn(move || {
        use serde_json::json;
        use std::process::{Command, Stdio};
        let Ok(mut c) = Command::new(program).arg("--mcp").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return };
        if let Some(mut i) = c.stdin.take() {
            for m in [
                json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": crate::NAME, "version": env!("CARGO_PKG_VERSION") } } }),
                json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
                json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": tool, "arguments": args } }),
            ] {
                let _ = writeln!(i, "{m}");
            }
        }
        let _ = c.wait();
    });
}
