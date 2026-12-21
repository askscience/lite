//! `lite-music --player`: the player process. It owns the queue and the
//! audio engine (lite-audio), listens on the bus as `lite-music-player`,
//! and keeps playing whether the window is open or not.
//!
//! It is started by the first command that needs it (the window, the
//! widget, the MCP server, Feeds) and leaves after ten minutes stopped or
//! paused; the queue, the position and the modes are kept in
//! `~/.local/share/lite/music/` and come back with the next start.
//!
//! After every change it publishes its state as `player <json>` to the
//! window, the widgets and whoever sent `subscribe <app>` (the bar could
//! show it), and writes it to `$XDG_RUNTIME_DIR/lite/music-player.json`.
//! Between changes nothing is sent: listeners move the position on their
//! own from `at`. While playing it wakes every 5 s (the play count, the
//! saved position); stopped or paused it sleeps in `poll`.

use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use lite_audio::{Engine, Event, Item, Spec, State};
use lite_compat::Db;
use lite_music_core::library::{self, Track};
use lite_music_core::store::{self, StationInfo};
use lite_music_core::{covers, paths};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::proto::{self, Entry, PlayerState, QueueFile, LISTENERS, PLAYER};
use crate::USER;

/// Leave after this long with nothing playing.
const IDLE_EXIT: Duration = Duration::from_secs(600);
const TICK: Duration = Duration::from_secs(5);
const SAVE_EVERY: Duration = Duration::from_secs(30);

/// `player.json`: everything but the items.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Session {
    index: usize,
    position: f64,
    volume: u32,
    muted: bool,
    shuffle: bool,
    repeat: String,
    station: Option<StationInfo>,
    next_u: u64,
}

impl Default for Session {
    fn default() -> Self {
        Session { index: 0, position: 0.0, volume: 80, muted: false, shuffle: false, repeat: "off".into(), station: None, next_u: 1 }
    }
}

struct Player {
    engine: Engine,
    sock: UnixDatagram,
    db: Option<Db>,
    home: PathBuf,
    q: QueueFile,
    s: Session,
    subs: Vec<String>,
    /// The engine plays (or loads) the current entry or the station.
    engaged: bool,
    /// The track playing, from the store.
    track: Option<Track>,
    stream_title: String,
    station_name: String,
    error: String,
    counted: bool,
    /// Consecutive entries that would not play.
    failures: usize,
    last_save: Instant,
    idle_since: Option<Instant>,
    /// The next entry given to the engine.
    next_key: Option<String>,
    /// A station paused: stopped, and tuned in again on play.
    paused_station: bool,
    quit: bool,
}

pub fn run(first: Option<String>) -> i32 {
    let path = lite_ui::app::socket_path(PLAYER);
    if lite_ui::app::send(PLAYER, first.as_deref().unwrap_or("state")) {
        return 0;
    }
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    let _ = std::fs::remove_file(&path);
    let sock = match UnixDatagram::bind(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("lite-music: player socket: {e}");
            return 1;
        }
    };
    let _ = sock.set_nonblocking(true);
    let home = crate::home_dir();
    let q = QueueFile::read();
    let mut s: Session = std::fs::read_to_string(proto::session_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    s.next_u = s.next_u.max(q.items.iter().map(|e| e.u + 1).max().unwrap_or(1));
    if s.index >= q.items.len() {
        s.index = 0;
    }
    let engine = Engine::start(Spec::from_env());
    let mut p = Player {
        engine,
        sock,
        db: None,
        home,
        q,
        s,
        subs: Vec::new(),
        engaged: false,
        track: None,
        stream_title: String::new(),
        station_name: String::new(),
        error: String::new(),
        counted: false,
        failures: 0,
        last_save: Instant::now(),
        idle_since: Some(Instant::now()),
        next_key: None,
        paused_station: false,
        quit: false,
    };
    p.engine.set_volume(p.volume());
    p.load_track();
    if let Some(cmd) = first {
        p.command(&cmd);
    }
    p.publish();
    p.run_loop();
    p.save();
    let _ = std::fs::remove_file(&path);
    let mut st = p.state();
    st.state = "stopped".into();
    let _ = std::fs::write(proto::state_path(), serde_json::to_string(&st).unwrap_or_default());
    0
}

impl Player {
    fn run_loop(&mut self) {
        let mut buf = vec![0u8; 9000];
        while !self.quit {
            let playing = self.engaged && self.engine.status().state == State::Playing;
            let timeout = if playing {
                TICK.as_millis() as i32
            } else {
                match self.idle_since {
                    Some(t) => IDLE_EXIT.saturating_sub(t.elapsed()).as_millis() as i32 + 1,
                    None => TICK.as_millis() as i32,
                }
            };
            let mut fds = [
                libc::pollfd { fd: self.sock.as_raw_fd(), events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: self.engine.fd().as_raw_fd(), events: libc::POLLIN, revents: 0 },
            ];
            // SAFETY: two pollfds we own.
            unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) };
            if fds[0].revents != 0 {
                while let Ok(n) = self.sock.recv(&mut buf) {
                    let msg = String::from_utf8_lossy(&buf[..n]).into_owned();
                    self.command(&msg);
                }
            }
            if fds[1].revents != 0 {
                let events = self.engine.events();
                for e in events {
                    self.event(e);
                }
                self.publish();
            }
            self.tick();
        }
    }

    fn db(&mut self) -> Option<&Db> {
        if self.db.is_none() {
            self.db = crate::open_db().ok();
        }
        self.db.as_ref()
    }

    fn volume(&self) -> f32 {
        if self.s.muted {
            0.0
        } else {
            self.s.volume.min(100) as f32 / 100.0
        }
    }

    fn current(&self) -> Option<&Entry> {
        self.q.items.get(self.s.index)
    }

    fn key_of(e: &Entry) -> String {
        format!("e{}", e.u)
    }

    /// The engine's item for an entry: a file, a Discover stream, a URL.
    fn item_of(&mut self, e: &Entry) -> Option<Item> {
        let key = Player::key_of(e);
        if !e.url.is_empty() {
            return Some(Item::url(key, e.url.clone()));
        }
        let t = library::track(self.db()?, USER, &e.id).ok().flatten()?;
        if !t.source.is_empty() {
            return (!t.remote_url.is_empty()).then(|| Item::url(key, t.remote_url.clone()));
        }
        Some(Item::file(key, t.path))
    }

    fn load_track(&mut self) {
        self.track = None;
        if self.s.station.is_some() {
            return;
        }
        let Some(e) = self.current().cloned() else { return };
        if !e.id.is_empty() {
            self.track = self.db().and_then(|db| library::track(db, USER, &e.id).ok().flatten());
        }
    }

    // ---------- playing ----------

    /// Plays the current entry from `at`.
    fn start(&mut self, at: f64, paused: bool) {
        self.counted = false;
        self.stream_title.clear();
        self.error.clear();
        self.next_key = None;
        self.paused_station = false;
        if let Some(st) = self.s.station.clone() {
            self.engaged = true;
            self.station_name = st.name.clone();
            self.engine.play(Item::url(format!("s{}", st.stationuuid), st.stream_url.clone()), 0.0, paused);
            if let Some(db) = self.db() {
                let _ = store::station_played(db, USER, &st);
            }
            self.idle_since = None;
            return;
        }
        self.load_track();
        let Some(e) = self.current().cloned() else {
            self.engaged = false;
            return;
        };
        match self.item_of(&e) {
            Some(item) => {
                self.engaged = true;
                self.s.position = at;
                self.engine.play(item, at, paused);
                self.idle_since = None;
            }
            None => {
                self.error = "not found".into();
                self.skip_failed();
            }
        }
    }

    /// The entry after `i` when a track ends on its own (`manual`: next pressed).
    fn following(&self, i: usize, manual: bool) -> Option<usize> {
        let n = self.q.items.len();
        if n == 0 {
            return None;
        }
        if !manual && self.s.repeat == "one" {
            return Some(i);
        }
        if i + 1 < n {
            Some(i + 1)
        } else if self.s.repeat == "all" {
            Some(0)
        } else {
            None
        }
    }

    /// Tells the engine what follows, for a gapless change.
    fn arm_next(&mut self) {
        if !self.engaged || self.s.station.is_some() {
            self.engine.set_next(None);
            self.next_key = None;
            return;
        }
        let next = self.following(self.s.index, false).and_then(|i| self.q.items.get(i).cloned());
        let item = next.as_ref().and_then(|e| self.item_of(e));
        self.next_key = item.as_ref().map(|i| i.key.clone());
        self.engine.set_next(item);
    }

    fn skip_failed(&mut self) {
        self.failures += 1;
        if self.failures >= self.q.items.len().clamp(1, 5) {
            self.failures = 0;
            self.engaged = false;
            self.engine.stop();
            return;
        }
        match self.following(self.s.index, true) {
            Some(i) => {
                self.s.index = i;
                self.start(0.0, false);
            }
            None => {
                self.engaged = false;
                self.engine.stop();
            }
        }
    }

    fn event(&mut self, e: Event) {
        match e {
            Event::Started { key, .. } => {
                self.failures = 0;
                if key.starts_with('e') {
                    if let Some(i) = self.q.items.iter().position(|x| Player::key_of(x) == key) {
                        if i != self.s.index || self.next_key.as_deref() == Some(key.as_str()) {
                            // A gapless change (or the same track again).
                            self.s.index = i;
                            self.s.position = 0.0;
                            self.counted = false;
                            self.load_track();
                        }
                    }
                }
                self.arm_next();
                self.save();
            }
            Event::Ended { .. } => {
                self.engaged = false;
                self.s.position = 0.0;
                self.idle_since = Some(Instant::now());
                self.save();
            }
            Event::Error { key, message } => {
                eprintln!("lite-music: {key}: {message}");
                self.error = message;
                let cur = self.current().map(Player::key_of);
                let is_station = key.starts_with('s');
                if is_station || Some(&key) == cur.as_ref() {
                    if is_station {
                        self.engaged = false;
                    } else {
                        self.skip_failed();
                    }
                } else if self.next_key.as_deref() == Some(key.as_str()) {
                    // The next one cannot play: skip it when the time comes.
                    self.next_key = None;
                }
            }
            Event::Title { title, .. } => self.stream_title = title,
            Event::Changed => {}
        }
    }

    fn tick(&mut self) {
        let st = self.engine.status();
        let playing = self.engaged && st.state == State::Playing;
        if playing {
            self.idle_since = None;
            self.s.position = st.position;
            if !self.counted && self.s.station.is_none() {
                let dur = st.duration.unwrap_or(0.0);
                let need = if dur > 0.0 { (dur / 2.0).min(30.0) } else { 30.0 };
                if st.position >= need {
                    self.counted = true;
                    if let Some(id) = self.track.as_ref().map(|t| t.id.clone()) {
                        if let Some(db) = self.db() {
                            let _ = store::record_play(db, USER, &id);
                        }
                        crate::notify_window("refresh recent");
                    }
                }
            }
            if self.last_save.elapsed() >= SAVE_EVERY {
                self.save_session();
            }
        } else if self.idle_since.is_none() {
            self.idle_since = Some(Instant::now());
        }
        if self.idle_since.is_some_and(|t| t.elapsed() >= IDLE_EXIT) {
            self.quit = true;
        }
    }

    // ---------- commands ----------

    fn command(&mut self, msg: &str) {
        let msg = msg.trim();
        let (verb, arg) = msg.split_once(' ').unwrap_or((msg, ""));
        let arg = arg.trim();
        let st = self.engine.status();
        match verb {
            "play" | "resume" => self.play(),
            "pause" => self.pause(),
            "toggle" => {
                if self.engaged && matches!(st.state, State::Playing | State::Loading) {
                    self.pause();
                } else {
                    self.play();
                }
            }
            "stop" => {
                self.engine.stop();
                self.engaged = false;
                self.paused_station = false;
                self.s.position = 0.0;
                self.idle_since = Some(Instant::now());
                self.save_session();
            }
            "next" => {
                if self.s.station.is_none() {
                    if let Some(i) = self.following(self.s.index, true) {
                        self.s.index = i;
                        self.start(0.0, false);
                    }
                }
            }
            "previous" => {
                if self.s.station.is_none() {
                    let pos = if self.engaged { st.position } else { self.s.position };
                    if pos > 3.0 || self.s.index == 0 && self.s.repeat != "all" {
                        self.seek(0.0);
                    } else {
                        let n = self.q.items.len();
                        if n > 0 {
                            self.s.index = if self.s.index == 0 { n - 1 } else { self.s.index - 1 };
                            self.start(0.0, false);
                        }
                    }
                }
            }
            "seek" => {
                let now = if self.engaged { st.position } else { self.s.position };
                if let Some(v) = relative(arg, now) {
                    self.seek(v.max(0.0));
                }
            }
            "volume" => {
                if let Some(v) = relative(arg, self.s.volume as f64) {
                    self.s.volume = v.round().clamp(0.0, 100.0) as u32;
                    self.s.muted = false;
                    self.engine.set_volume(self.volume());
                    self.save_session();
                }
            }
            "mute" | "unmute" => {
                self.s.muted = match (verb, arg) {
                    ("unmute", _) => false,
                    (_, "toggle") => !self.s.muted,
                    (_, "off") => false,
                    _ => true,
                };
                self.engine.set_volume(self.volume());
                self.save_session();
            }
            "shuffle" => {
                let on = match arg {
                    "on" | "true" | "1" => true,
                    "off" | "false" | "0" => false,
                    _ => !self.s.shuffle,
                };
                self.set_shuffle(on);
            }
            "repeat" => {
                self.s.repeat = match arg {
                    "off" | "all" | "one" => arg.to_string(),
                    _ => match self.s.repeat.as_str() {
                        "off" => "all".into(),
                        "all" => "one".into(),
                        _ => "off".into(),
                    },
                };
                self.arm_next();
                self.save_session();
            }
            "jump" => {
                if let Ok(i) = arg.parse::<usize>() {
                    if i < self.q.items.len() {
                        self.s.station = None;
                        self.s.index = i;
                        self.start(0.0, false);
                    }
                }
            }
            "remove" => {
                if let Ok(i) = arg.parse::<usize>() {
                    self.remove(i);
                }
            }
            "move" => {
                let mut it = arg.split_whitespace().filter_map(|x| x.parse::<usize>().ok());
                if let (Some(a), Some(b)) = (it.next(), it.next()) {
                    self.move_entry(a, b);
                }
            }
            "clear" => {
                let keep: Vec<Entry> = if self.engaged && self.s.station.is_none() { self.current().cloned().into_iter().collect() } else { Vec::new() };
                if keep.is_empty() {
                    self.engine.stop();
                    self.engaged = false;
                }
                self.q.items = keep;
                self.q.unshuffled = None;
                self.s.index = 0;
                self.queue_changed();
            }
            "load" => {
                if let Some(v) = proto::json_arg(arg) {
                    self.load(&v);
                }
            }
            "enqueue" => {
                if let Some(v) = proto::json_arg(arg) {
                    self.enqueue(&v);
                }
            }
            "station" => {
                if let Some(v) = proto::json_arg(arg) {
                    if let Ok(info) = serde_json::from_value::<StationInfo>(v) {
                        if !info.stream_url.is_empty() {
                            self.s.station = Some(info);
                            self.start(0.0, false);
                        }
                    }
                }
            }
            "url" => {
                if let Some(v) = proto::json_arg(arg) {
                    let e = Entry {
                        u: 0,
                        id: String::new(),
                        url: v["url"].as_str().unwrap_or("").to_string(),
                        title: v["title"].as_str().unwrap_or("").to_string(),
                        artist: v["artist"].as_str().unwrap_or("").to_string(),
                        album: v["album"].as_str().unwrap_or("").to_string(),
                        cover: v["cover"].as_str().unwrap_or("").to_string(),
                    };
                    if e.url.starts_with("http://") || e.url.starts_with("https://") || e.url.starts_with('/') {
                        let mut e = e;
                        if e.url.starts_with('/') {
                            // A local file given as a path.
                            e.url = String::new();
                            return self.open_paths(&[v["url"].as_str().unwrap_or("").to_string()], v["at"].as_f64().unwrap_or(0.0));
                        }
                        self.insert_and_play(vec![e], v["at"].as_f64().unwrap_or(0.0));
                    }
                }
            }
            "open" => {
                let paths: Vec<String> = match proto::json_arg(arg) {
                    Some(Value::Object(o)) => o.get("paths").and_then(|p| p.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
                    _ if !arg.is_empty() => vec![arg.to_string()],
                    _ => Vec::new(),
                };
                self.open_paths(&paths, 0.0);
            }
            "state" => {}
            "subscribe" => {
                if !arg.is_empty() && !self.subs.iter().any(|s| s == arg) && self.subs.len() < 16 {
                    self.subs.push(arg.to_string());
                }
            }
            "unsubscribe" => self.subs.retain(|s| s != arg),
            "refresh" => {
                // The store changed (a favourite, tags): read the track again.
                self.load_track();
            }
            "quit" => self.quit = true,
            _ => return,
        }
        self.publish();
    }

    fn play(&mut self) {
        let st = self.engine.status();
        if self.engaged && st.state == State::Paused {
            if self.s.station.is_some() {
                // A station picks up live, not from where it stopped.
                self.start(0.0, false);
            } else {
                self.engine.resume();
            }
        } else if !self.engaged || st.state == State::Idle {
            let at = self.s.position;
            self.start(at, false);
        }
        self.idle_since = None;
    }

    fn pause(&mut self) {
        if !self.engaged {
            return;
        }
        let st = self.engine.status();
        self.s.position = st.position;
        if self.s.station.is_some() {
            // No point in keeping a live stream's buffer.
            self.engine.stop();
            self.engaged = true;
            self.paused_station = true;
        } else {
            self.engine.pause();
        }
        self.idle_since = Some(Instant::now());
        self.save_session();
    }

    fn seek(&mut self, at: f64) {
        if self.s.station.is_some() {
            return;
        }
        if self.engaged {
            self.engine.seek(at);
        }
        self.s.position = at;
    }

    fn set_shuffle(&mut self, on: bool) {
        if on == self.s.shuffle {
            return;
        }
        self.s.shuffle = on;
        let cur = self.current().map(|e| e.u);
        if on {
            self.q.unshuffled = Some(self.q.items.iter().map(|e| e.u).collect());
            let mut rest: Vec<Entry> = self.q.items.iter().filter(|e| Some(e.u) != cur).cloned().collect();
            shuffle(&mut rest);
            let mut items: Vec<Entry> = self.current().cloned().into_iter().collect();
            items.extend(rest);
            self.q.items = items;
            self.s.index = 0;
        } else if let Some(order) = self.q.unshuffled.take() {
            let rank: HashMap<u64, usize> = order.iter().enumerate().map(|(i, u)| (*u, i)).collect();
            // Entries added while shuffled keep their place after the known ones.
            self.q.items.sort_by_key(|e| rank.get(&e.u).copied().unwrap_or(usize::MAX));
            self.s.index = self.q.items.iter().position(|e| Some(e.u) == cur).unwrap_or(0);
        }
        self.queue_changed();
    }

    fn entries_from(&mut self, v: &Value) -> Vec<Entry> {
        let ids: Vec<String> = v["tracks"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
        ids.into_iter()
            .map(|id| {
                let u = self.s.next_u;
                self.s.next_u += 1;
                Entry { u, id, ..Entry::default() }
            })
            .collect()
    }

    /// `load {tracks, start, shuffle, play, at}`: a new queue.
    fn load(&mut self, v: &Value) {
        let items = self.entries_from(v);
        if items.is_empty() {
            return;
        }
        self.s.station = None;
        self.q.items = items;
        self.q.unshuffled = None;
        self.s.index = (v["start"].as_u64().unwrap_or(0) as usize).min(self.q.items.len() - 1);
        let want_shuffle = v["shuffle"].as_bool().unwrap_or(false);
        self.s.shuffle = false;
        if want_shuffle {
            if v.get("start").is_none() {
                self.s.index = fastrand(self.q.items.len());
            }
            self.set_shuffle(true);
        }
        self.queue_changed();
        let at = v["at"].as_f64().unwrap_or(0.0);
        if v["play"].as_bool() != Some(false) {
            self.start(at, false);
        } else {
            self.s.position = at;
            self.engine.stop();
            self.engaged = false;
        }
    }

    /// `enqueue {tracks, position: next|end}`.
    fn enqueue(&mut self, v: &Value) {
        let items = self.entries_from(v);
        if items.is_empty() {
            return;
        }
        let at = if v["position"].as_str() == Some("next") && !self.q.items.is_empty() { self.s.index + 1 } else { self.q.items.len() };
        let at = at.min(self.q.items.len());
        self.q.items.splice(at..at, items);
        self.queue_changed();
    }

    /// Puts entries right after the one playing (or before the one waiting)
    /// and plays the first: the queue carries on after them.
    fn insert_and_play(&mut self, mut items: Vec<Entry>, at: f64) {
        for e in &mut items {
            e.u = self.s.next_u;
            self.s.next_u += 1;
        }
        let pos = if self.q.items.is_empty() { 0 } else if self.engaged && self.s.station.is_none() { self.s.index + 1 } else { self.s.index };
        let pos = pos.min(self.q.items.len());
        self.q.items.splice(pos..pos, items);
        self.s.station = None;
        self.s.index = pos;
        self.queue_changed();
        self.start(at, false);
    }

    fn open_paths(&mut self, paths: &[String], at: f64) {
        if paths.is_empty() {
            return;
        }
        let home = self.home.clone();
        let Some(db) = self.db() else { return };
        match library::open_paths_blocking(db, USER, &home, paths) {
            Ok(opened) => {
                let items = opened.tracks.iter().map(|t| Entry { id: t.id.clone(), ..Entry::default() }).collect();
                self.insert_and_play(items, at);
            }
            Err(e) => self.error = e.to_string(),
        }
    }

    fn remove(&mut self, i: usize) {
        if i >= self.q.items.len() {
            return;
        }
        let playing_it = i == self.s.index && self.engaged && self.s.station.is_none();
        self.q.items.remove(i);
        if i < self.s.index {
            self.s.index -= 1;
        }
        if self.q.items.is_empty() {
            self.s.index = 0;
            if playing_it {
                self.engine.stop();
                self.engaged = false;
            }
        } else {
            self.s.index = self.s.index.min(self.q.items.len() - 1);
            if playing_it {
                self.start(0.0, false);
            }
        }
        self.queue_changed();
    }

    fn move_entry(&mut self, a: usize, b: usize) {
        let n = self.q.items.len();
        if a >= n || b >= n || a == b {
            return;
        }
        let cur = self.current().map(|e| e.u);
        let e = self.q.items.remove(a);
        self.q.items.insert(b, e);
        self.s.index = self.q.items.iter().position(|e| Some(e.u) == cur).unwrap_or(0);
        self.queue_changed();
    }

    fn queue_changed(&mut self) {
        self.q.gen += 1;
        if let Ok(text) = serde_json::to_string(&self.q) {
            let _ = lite_core::paths::write_atomic(&proto::queue_path(), text.as_bytes());
        }
        self.arm_next();
        self.save_session();
    }

    fn save_session(&mut self) {
        if self.engaged {
            let st = self.engine.status();
            if matches!(st.state, State::Playing | State::Paused) {
                self.s.position = st.position;
            }
        }
        if let Ok(text) = serde_json::to_string(&self.s) {
            let _ = lite_core::paths::write_atomic(&proto::session_path(), text.as_bytes());
        }
        self.last_save = Instant::now();
    }

    fn save(&mut self) {
        self.save_session();
    }

    // ---------- the state ----------

    fn state(&mut self) -> PlayerState {
        let st = self.engine.status();
        let state = if !self.engaged {
            if self.s.position > 0.0 && !self.q.items.is_empty() {
                "paused"
            } else {
                "stopped"
            }
        } else {
            match st.state {
                State::Playing => "playing",
                State::Loading => "loading",
                State::Paused => "paused",
                State::Idle => {
                    if self.paused_station {
                        "paused"
                    } else {
                        "stopped"
                    }
                }
            }
        };
        let mut out = PlayerState {
            state: state.into(),
            volume: self.s.volume,
            muted: self.s.muted,
            shuffle: self.s.shuffle,
            repeat: self.s.repeat.clone(),
            index: self.s.index,
            length: self.q.items.len(),
            queue_gen: self.q.gen,
            at: proto::now_ms(),
            error: self.error.clone(),
            ..PlayerState::default()
        };
        if let Some(stn) = &self.s.station {
            out.kind = "station".into();
            out.station = stn.name.clone();
            out.stationuuid = stn.stationuuid.clone();
            out.title = stn.name.clone();
            out.stream_title = self.stream_title.clone();
            out.cover = stn.favicon.clone();
            out.live = true;
            if let Some((a, t)) = self.stream_title.split_once(" - ") {
                out.artist = a.trim().into();
                out.album = t.trim().into();
            }
            return out;
        }
        out.position = if self.engaged && matches!(st.state, State::Playing | State::Paused) { st.position } else { self.s.position };
        if let Some(e) = self.current().cloned() {
            if let Some(t) = &self.track {
                out.kind = "track".into();
                out.track_id = t.id.clone();
                out.title = t.title.clone();
                out.artist = t.artist.clone();
                out.album = t.album.clone();
                out.favorite = t.favorite;
                out.duration = t.duration_ms as f64 / 1000.0;
                out.cover = if !t.cover.is_empty() && covers::valid_key(&t.cover) {
                    covers::find(&paths::covers_dir(&self.home), &t.cover).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
                } else if t.artwork_url.starts_with("https://") {
                    t.artwork_url.clone()
                } else {
                    String::new()
                };
            } else {
                out.kind = "stream".into();
                out.title = e.title.clone();
                out.artist = e.artist.clone();
                out.album = e.album.clone();
                out.cover = e.cover.clone();
                out.stream_title = self.stream_title.clone();
            }
            if let Some(d) = st.duration.filter(|_| self.engaged) {
                out.duration = d;
            }
            out.live = self.engaged && st.live;
        }
        out
    }

    fn publish(&mut self) {
        let st = self.state();
        let text = serde_json::to_string(&st).unwrap_or_default();
        let _ = std::fs::write(proto::state_path(), &text);
        let msg = format!("player {text}");
        for name in LISTENERS.iter().map(|s| s.to_string()).chain(self.subs.clone()) {
            lite_ui::app::send(&name, &msg);
        }
    }
}

/// `"+10"`, `"-5"` relative to `now`, or an absolute number.
fn relative(arg: &str, now: f64) -> Option<f64> {
    let a = arg.trim();
    if let Some(d) = a.strip_prefix('+') {
        return d.parse::<f64>().ok().map(|d| now + d);
    }
    if a.starts_with('-') {
        return a.parse::<f64>().ok().map(|d| now + d);
    }
    a.parse().ok()
}

fn fastrand(n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    let mut x = proto::now_ms() ^ (std::process::id() as u64) << 32;
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    (x % n as u64) as usize
}

/// Fisher-Yates with a small xorshift seeded from the clock.
fn shuffle<T>(v: &mut [T]) {
    let mut x = proto::now_ms() | 1;
    for i in (1..v.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let j = (x % (i as u64 + 1)) as usize;
        v.swap(i, j);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_values() {
        assert_eq!(relative("+10", 50.0), Some(60.0));
        assert_eq!(relative("-10", 50.0), Some(40.0));
        assert_eq!(relative("30", 50.0), Some(30.0));
        assert_eq!(relative("x", 50.0), None);
    }

    #[test]
    fn shuffle_keeps_every_item() {
        let mut v: Vec<u32> = (0..50).collect();
        shuffle(&mut v);
        let mut s = v.clone();
        s.sort();
        assert_eq!(s, (0..50).collect::<Vec<_>>());
    }

}
