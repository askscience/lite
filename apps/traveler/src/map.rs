//! The map worker: finds the tiles a picture needs (in memory, on disk, from
//! OpenFreeMap), draws it ([`crate::render`]) and hands it to the window.
//!
//! One picture at a time: a new request replaces the one waiting. With tiles
//! missing it first draws what there is (coarser tiles stretched), then the
//! whole. The thread starts with the first request and ends after a minute
//! with none, its tiles with it.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use futures::StreamExt;
use lite_traveler_core::mvt::{self, Tile};
use lite_traveler_core::tiles::{self, Key, Source};
use lite_ui::mapview::{Picture, Wanted};
use lite_ui::Text;

use crate::render::{self, Line, Look, Piece};

const IDLE: Duration = Duration::from_secs(60);
/// The tiles kept on disk.
const DISK: u64 = 200 * 1024 * 1024;

/// A picture asked for.
#[derive(Clone)]
pub struct Ask {
    pub want: Wanted,
    pub scale: f32,
    pub look: Look,
    pub lang: String,
    pub lines: Arc<Vec<Line>>,
}

pub struct Drawn {
    pub picture: Picture,
    /// Tiles were missing and could not be downloaded.
    pub offline: bool,
    /// The whole one follows.
    pub partial: bool,
}

#[derive(Default)]
struct Slot {
    ask: Option<Ask>,
    running: bool,
}

type Shared = Arc<(Mutex<Slot>, Condvar)>;

pub struct MapWorker {
    shared: Shared,
    tx: Sender<Drawn>,
    rx: Receiver<Drawn>,
    wake: UnixStream,
    tell: Arc<UnixStream>,
}

impl MapWorker {
    pub fn new() -> std::io::Result<MapWorker> {
        let (wake, tell) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        tell.set_nonblocking(true)?;
        let (tx, rx) = channel();
        Ok(MapWorker { shared: Arc::default(), tx, rx, wake, tell: Arc::new(tell) })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    pub fn ask(&self, a: Ask) {
        let mut s = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        s.ask = Some(a);
        if !s.running {
            let (sh, tx, tell) = (self.shared.clone(), self.tx.clone(), self.tell.clone());
            s.running = std::thread::Builder::new().name("map".into()).spawn(move || worker(&sh, &tx, &tell)).is_ok();
        }
        self.shared.1.notify_one();
    }

    /// The newest picture, if one came.
    pub fn take(&mut self) -> Option<Drawn> {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        self.rx.try_iter().last()
    }
}

/// Decoded tiles, the least used dropped first.
pub struct Memory {
    tiles: HashMap<Key, (Arc<Tile>, u64)>,
    bytes: usize,
    clock: u64,
    max: usize,
    lang: String,
}

impl Memory {
    pub fn new(max: usize) -> Memory {
        Memory { tiles: HashMap::new(), bytes: 0, clock: 0, max, lang: String::new() }
    }

    fn get(&mut self, k: Key) -> Option<Arc<Tile>> {
        self.clock += 1;
        let t = self.tiles.get_mut(&k)?;
        t.1 = self.clock;
        Some(t.0.clone())
    }

    fn put(&mut self, k: Key, t: Tile) -> Arc<Tile> {
        self.clock += 1;
        let t = Arc::new(t);
        self.bytes += t.size();
        if let Some((old, _)) = self.tiles.insert(k, (t.clone(), self.clock)) {
            self.bytes -= old.size();
        }
        while self.bytes > self.max && self.tiles.len() > 1 {
            let Some(old) = self.tiles.iter().min_by_key(|(_, v)| v.1).map(|(k, _)| *k) else { break };
            if let Some((t, _)) = self.tiles.remove(&old) {
                self.bytes -= t.size();
            }
        }
        t
    }
}

/// The pieces there are now and the tiles still to download (missing, or old
/// on disk).
pub fn gather(keys: &[Key], src: &Source, mem: &mut Memory) -> (Vec<Piece>, Vec<Key>) {
    let (mut pieces, mut missing) = (Vec::new(), Vec::new());
    let lang = mem.lang.clone();
    for &key in keys {
        let mut from = Some(key);
        while let Some(k) = from {
            let tile = mem.get(k).or_else(|| {
                let (b, fresh) = src.cached(k)?;
                if k == key && !fresh {
                    missing.push(key);
                }
                Some(mem.put(k, mvt::decode(&b, &lang)))
            });
            if let Some(tile) = tile {
                pieces.push(Piece { key, from: k, tile });
                break;
            }
            if k == key {
                missing.push(key);
            }
            // Four levels up a tile says nothing about a street any more.
            from = k.parent().filter(|p| key.z - p.z <= 4);
        }
    }
    (pieces, missing)
}

fn worker(shared: &Shared, tx: &Sender<Drawn>, tell: &UnixStream) {
    crate::nice();
    let quit = || shared.0.lock().unwrap_or_else(|e| e.into_inner()).running = false;
    let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return quit() };
    let dir = tiles::cache_dir();
    let mut src = Source::new(dir.clone());
    let mut mem = Memory::new(if lite_ui::machine::is_slow() { 12 << 20 } else { 48 << 20 });
    let mut text = Text::new();
    let mut fetched = false;
    let send = |d: Drawn| {
        let _ = tx.send(d);
        let mut t = tell;
        let _ = t.write_all(b"1");
    };
    loop {
        let ask = {
            let (lock, cv) = &**shared;
            let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(a) = s.ask.take() {
                    break a;
                }
                let (g, t) = cv.wait_timeout(s, IDLE).unwrap_or_else(|e| e.into_inner());
                s = g;
                if t.timed_out() && s.ask.is_none() {
                    s.running = false;
                    drop(s);
                    if fetched {
                        tiles::prune(&dir, DISK);
                    }
                    return;
                }
            }
        };
        let replaced = || shared.0.lock().unwrap_or_else(|e| e.into_inner()).ask.is_some();
        if mem.lang != ask.lang {
            mem = Memory { lang: ask.lang.clone(), ..Memory::new(mem.max) };
        }
        let keys = render::keys(&ask.want);
        let (mut pieces, missing) = gather(&keys, &src, &mut mem);
        let mut offline = false;
        if !missing.is_empty() {
            if !pieces.is_empty() {
                if let Some(picture) = render::draw(&ask.want, ask.scale, ask.look, &pieces, &ask.lines, &mut text) {
                    send(Drawn { picture, offline: false, partial: true });
                }
            }
            if replaced() {
                continue;
            }
            offline = rt.block_on(async {
                if !src.prepare().await {
                    return true;
                }
                let mut failed = 0;
                {
                    let s = &src;
                    let mut jobs = futures::stream::iter(missing.iter().map(|&k| async move { (k, s.fetch(k).await) })).buffer_unordered(6);
                    while let Some((k, b)) = jobs.next().await {
                        match b {
                            Some(b) => {
                                mem.put(k, mvt::decode(&b, &ask.lang));
                                fetched = true;
                            }
                            None => failed += 1,
                        }
                        if replaced() {
                            return false;
                        }
                    }
                }
                if failed == missing.len() {
                    src.failed();
                }
                failed > 0
            });
            if replaced() {
                continue;
            }
            pieces = gather(&keys, &src, &mut mem).0;
        }
        if let Some(picture) = render::draw(&ask.want, ask.scale, ask.look, &pieces, &ask.lines, &mut text) {
            send(Drawn { picture, offline, partial: false });
        }
    }
}

/// Draws one picture from the tiles kept on disk alone, for the widgets: `None` when
/// there is none of the place and no line to show either.
pub fn offline(a: &Ask) -> Option<Picture> {
    crate::nice();
    let mut mem = Memory { lang: a.lang.clone(), ..Memory::new(12 << 20) };
    let (pieces, _) = gather(&render::keys(&a.want), &Source::new(tiles::cache_dir()), &mut mem);
    if pieces.is_empty() && a.lines.is_empty() {
        return None;
    }
    render::draw(&a.want, a.scale, a.look, &pieces, &a.lines, &mut Text::new())
}

/// Draws one picture from the tiles in `dir` alone, for the tests.
#[cfg(test)]
pub fn draw_from(dir: &std::path::Path, a: &Ask) -> Option<Picture> {
    let src = Source::new(dir.to_path_buf());
    let mut mem = Memory { lang: a.lang.clone(), ..Memory::new(64 << 20) };
    let (pieces, _) = gather(&render::keys(&a.want), &src, &mut mem);
    let mut text = Text::new();
    let t = std::time::Instant::now();
    let p = render::draw(&a.want, a.scale, a.look, &pieces, &a.lines, &mut text);
    eprintln!("{} tiles, drawn in {:?}, {} KB decoded", pieces.len(), t.elapsed(), mem.bytes / 1024);
    let t = std::time::Instant::now();
    render::draw(&a.want, a.scale, a.look, &pieces, &a.lines, &mut text);
    eprintln!("again in {:?}", t.elapsed());
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_ui::mapview::Camera;

    /// `LITE_MAP_SHOT="dir lon lat zoom bearing w h scale look out.png"` draws a
    /// map from a folder of tiles: to look at the style and to time it.
    #[test]
    #[ignore]
    fn shot() {
        let v = std::env::var("LITE_MAP_SHOT").expect("LITE_MAP_SHOT");
        let f: Vec<&str> = v.split_whitespace().collect();
        let n = |i: usize| f[i].parse::<f64>().unwrap();
        let look = match f[8] {
            "dark" => Look::Dark,
            "color" => Look::Color,
            _ => Look::Light,
        };
        let want = Wanted { camera: Camera { bearing: n(4), ..Camera::at(n(1), n(2), n(3)) }, w: n(5) as f32, h: n(6) as f32 };
        let p = draw_from(std::path::Path::new(f[0]), &Ask { want, scale: n(7) as f32, look, lang: "it".into(), lines: Arc::default() }).unwrap();
        p.pm.save_png(f[9]).unwrap();
    }

    #[test]
    fn a_parent_stands_in_and_memory_stays_small() {
        let dir = std::env::temp_dir().join(format!("lite-map-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("5/3")).unwrap();
        std::fs::write(dir.join("5/3/4.pbf"), b"").unwrap();
        let src = Source::new(dir.clone());
        let mut mem = Memory::new(1000);
        let child = Key { z: 7, x: 13, y: 18 };
        let far = Key { z: 7, x: 90, y: 18 };
        let (pieces, missing) = gather(&[child, far], &src, &mut mem);
        assert_eq!(missing, [child, far]);
        assert_eq!(pieces.len(), 1);
        assert_eq!(pieces[0].from, Key { z: 5, x: 3, y: 4 });
        for x in 0..50 {
            mem.put(Key { z: 10, x, y: 0 }, Tile { points: vec![(0, 0); 100], ..Tile::default() });
        }
        assert!(mem.bytes <= 1000 && mem.tiles.len() <= 3);
        let _ = std::fs::remove_dir_all(dir);
    }
}
