//! What the computer does for its phones: the link's engine on one side, the chat, the
//! music, the battery and the lock on the other.
//!
//! In a talk every message says whom it is `for`. From the phone: `chat` (passed on to
//! lite-chat's far.rs, a yes to an approval only when signed, see allow.rs) or `pc`
//! (`do`: `hello` with the `wallpaper` it has, `key`, `media` with `what`, `lock`, `notice`: a
//! notification with `key`, `app`, `title`, `text`; or `unnotice`, its `key`; `clip`: whether it
//! is `on`, or a `text` copied there; `things`: the files and photos `from` a time `to` another, or that a `text`
//! finds; `fetch`: one of those by its `id`). To the phone:
//! `chat` (far.rs' messages, pictures made small) or `pc` (`is`: `state`, `wallpaper`, `key`
//! with `ok`, `ring`, `things` with their `rows`, `thumb` with the `jpeg` of one, `clip` with the `text` copied here), or both ways the app whose rows are made one (`notes`, `tasks`,
//! `calendar`, `contacts`: see same.rs), when the phone's `hello` has it in `same`.
//!
//! A file for a phone that is not there waits, and goes when it is back.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lite_core::bus;
use lite_phone_link::{Ask, Device, Engine, Failure, News, Source, Way};
use lite_sys::media::{self, Do, Track};
use lite_sys::power;
use serde_json::{json, Value};

use crate::allow::{Asked, Keys};
use crate::same::Same;
use crate::small;
use crate::things::{Things, Want};

/// The battery is looked at this often while a phone talks.
const LOOK: Duration = Duration::from_secs(30);
const AGAIN: Duration = Duration::from_secs(5);
/// Whether somebody wrote a note, while a phone that wants them talks.
const WRITTEN: Duration = Duration::from_secs(2);
/// How long a phone that is not here is looked for, to let it ring.
const RING: Duration = Duration::from_secs(30);
/// Letters of a notification, at most.
const NOTICE: usize = 600;
/// Bytes of a copied text (as lite-clipboard's).
const CLIP: usize = 8000;
const PICTURE: u32 = 720;
const COVER: u32 = 480;
const WALLPAPER: u32 = 1080;
/// Files of a question that came before it, at most.
const FILES: usize = 40;

pub struct Options {
    /// The pairs and the phones' keys.
    pub data: PathBuf,
    /// The folder of all apps' data on this computer.
    pub apps: PathBuf,
    /// Where files go.
    pub inbox: PathBuf,
    /// Where lite-chat listens for screens far away.
    pub chat: PathBuf,
    /// What the window reads.
    pub status: PathBuf,
    pub name: String,
    pub way: Way,
    /// Tells the window that the status changed.
    pub told: Box<dyn Fn() + Send>,
    /// Sends a message to an app.
    pub send: fn(&str, &str) -> bool,
}

pub enum In {
    News(News),
    /// Something for a phone.
    Tell(String, Value),
    /// A line of the chat, for the talk with that number.
    Chat(u64, Value),
    ChatGone(u64),
    /// A message on the bus.
    Msg(String),
    Over,
}

/// An open talk.
struct Talk {
    n: u64,
    chat: Option<UnixStream>,
    asked: Asked,
    state: Value,
    hello: bool,
    /// It shares its clipboard.
    clip: bool,
}

struct Service {
    o: Options,
    engine: Engine,
    tx: Sender<In>,
    keys: Keys,
    same: Same,
    things: Things,
    /// Files to send, by phone, until they are there.
    waiting: Vec<(String, PathBuf)>,
    /// Those of them on their way now: one of a name at a time, as the news only tell the name.
    flying: Vec<(String, PathBuf)>,
    /// One broke off with its phone here: it goes again soon.
    again: bool,
    /// Looked for until then: it rings when it is found.
    ring: Option<(String, Instant)>,
    devices: Vec<Device>,
    talks: BTreeMap<String, Talk>,
    count: u64,
    /// Files that came for the chat, by phone and tag, until the question they go with.
    files: Vec<(String, u64, PathBuf)>,
    lite: Option<Track>,
    mpris: Arc<Mutex<Option<Track>>>,
    follows: bool,
    status: Value,
}

pub fn run(o: Options, tx: Sender<In>, rx: std::sync::mpsc::Receiver<In>) {
    let out = tx.clone();
    let engine = Engine::start(o.data.join("phone.json"), o.inbox.clone(), o.name.clone(), o.way.clone(), move |n| drop(out.send(In::News(n))));
    let keys = Keys::load(o.data.join("keys.json"));
    let same = Same::new(o.apps.clone(), o.data.clone(), o.send);
    let out = tx.clone();
    let things = Things::new(o.apps.clone(), o.data.clone(), lite_thread_core::files::roots, move |to, v| drop(out.send(In::Tell(to, v))));
    let waiting = std::fs::read(o.data.join("waiting.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let mut s = Service { keys, same, things, waiting, flying: Vec::new(), again: false, ring: None, engine, tx, devices: Vec::new(), talks: BTreeMap::new(), count: 0, files: Vec::new(), lite: None, mpris: Arc::default(), follows: false, status: json!({}), o };
    let mut look = Instant::now() + LOOK;
    let mut written = Instant::now();
    loop {
        let mut wait = if s.talks.is_empty() { Duration::from_secs(3600) } else { look.saturating_duration_since(Instant::now()) };
        if s.same.any() {
            wait = wait.min(written.saturating_duration_since(Instant::now()));
        }
        if let Some((_, end)) = s.ring {
            wait = wait.min(end.saturating_duration_since(Instant::now()));
        }
        match rx.recv_timeout(wait) {
            Ok(In::Over) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(In::News(n)) => s.news(n),
            Ok(In::Tell(to, v)) => s.say(&to, v),
            Ok(In::Chat(n, v)) => s.chat_says(n, v),
            Ok(In::ChatGone(n)) => s.chat_gone(n),
            Ok(In::Msg(m)) => s.message(&m),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if s.ring.as_ref().is_some_and(|(_, end)| Instant::now() >= *end) {
            s.ring = None;
            // (A phone in use calls again by itself.)
            s.engine.ask(Ask::Hush);
        }
        if std::mem::take(&mut s.again) {
            look = look.min(Instant::now() + AGAIN);
        }
        if s.same.any() && Instant::now() >= written {
            written = Instant::now() + WRITTEN;
            for (phone, v) in s.same.look() {
                s.say(&phone, v);
            }
        }
        if Instant::now() >= look {
            look = Instant::now() + LOOK;
            s.tell_state();
            s.give();
        }
    }
    let _ = std::fs::remove_file(&s.o.status);
}

impl Service {
    fn news(&mut self, n: News) {
        match n {
            News::Devices { devices, .. } => {
                self.devices = devices;
                let ids: Vec<String> = self.devices.iter().map(|d| key(&d.id)).collect();
                self.keys.keep_only(&ids);
                self.same.keep_only(&ids);
                self.waiting.retain(|(p, _)| ids.contains(p));
                self.show(|_| {});
            }
            News::Code { code, link, seconds } => {
                let until = now() + seconds;
                self.show(|s| s["pairing"] = json!({"code": code, "link": link, "until": until}));
            }
            News::Question { name, number } => self.show(|s| s["pairing"] = json!({"name": name, "number": number})),
            News::Paired { name, .. } => self.show(|s| s["pairing"] = json!({"paired": name})),
            News::Unpaired { why } => self.show(|s| s["pairing"] = json!({"why": why})),
            News::Progress { out, name, done, size } => self.show(|s| s["file"] = json!({"out": out, "name": name, "done": done, "size": size})),
            News::Sent { name } => {
                self.landed(&name, true);
                self.give();
                self.show(|s| s["file"] = json!({"out": true, "name": name, "end": true}));
            }
            News::Unsent { name, why } => {
                // Away or broken off: it waits. Else it never will arrive.
                let waits = matches!(why, Failure::Away | Failure::Lost);
                self.landed(&name, !waits);
                self.again |= waits;
                self.show(|s| s["file"] = json!({"out": true, "name": name, "end": true, "why": why}));
            }
            News::Got { from, name, path, tag, .. } => {
                if tag == 0 {
                    self.show(|s| s["file"] = json!({"out": false, "name": name, "end": true, "path": path}));
                } else {
                    self.files.push((key(&from), tag, path));
                    if self.files.len() > FILES {
                        self.files.remove(0);
                    }
                    self.show(|s| s["file"] = Value::Null);
                }
            }
            News::Talking { with } => {
                self.count += 1;
                self.talks.insert(key(&with), Talk { n: self.count, chat: None, asked: Asked::default(), state: Value::Null, hello: false, clip: false });
                self.show(|_| {});
                self.give();
                if self.ring.as_ref().is_some_and(|(p, _)| *p == key(&with)) {
                    self.say(&key(&with), json!({"for": "pc", "is": "ring"}));
                }
            }
            News::Silent { with, .. } => {
                self.talks.remove(&key(&with));
                self.clips();
                self.same.end(&key(&with));
                self.show(|_| {});
            }
            News::Said { from, what } => self.said(&key(&from), what),
            News::Down { why } => {
                eprintln!("lite-phone: {why}");
                self.show(|s| s["down"] = json!(why));
            }
        }
    }

    fn say(&self, phone: &str, what: Value) {
        if let Some(d) = self.devices.iter().find(|d| key(&d.id) == phone) {
            self.engine.ask(Ask::Say { to: d.id, what });
        }
    }

    /// Hears what is copied here while a phone wants it.
    fn clips(&self) {
        let on = self.talks.values().any(|t| t.clip);
        (self.o.send)(bus::CLIPBOARD, if on { "subscribe lite-phone" } else { "unsubscribe lite-phone" });
    }

    // ---------- files ----------

    /// Sends what waits for the phones that are here.
    fn give(&mut self) {
        for w in self.waiting.clone() {
            if self.talks.contains_key(&w.0) {
                self.fly(w);
            }
        }
    }

    fn fly(&mut self, w: (String, PathBuf)) {
        if self.flying.iter().any(|f| f.1.file_name() == w.1.file_name()) {
            return;
        }
        if let Some(d) = self.devices.iter().find(|d| key(&d.id) == w.0) {
            let name = w.1.file_name().unwrap_or_default().to_string_lossy().into_owned();
            self.engine.ask(Ask::Send { to: d.id, name, source: Source::Path(w.1.clone()), tag: 0 });
            self.flying.push(w);
        }
    }

    /// The one of that name flies no longer; `done`, it does not wait either.
    fn landed(&mut self, name: &str, done: bool) {
        let Some(i) = self.flying.iter().position(|(_, p)| p.file_name().is_some_and(|n| n.to_string_lossy() == name)) else { return };
        let w = self.flying.remove(i);
        if done {
            self.waiting.retain(|x| *x != w);
            self.keep_waiting();
        }
    }

    fn keep_waiting(&self) {
        write_private(&self.o.data.join("waiting.json"), json!(self.waiting).to_string().as_bytes());
    }

    fn said(&mut self, phone: &str, v: Value) {
        if !self.talks.contains_key(phone) {
            return;
        }
        match (v["for"].as_str(), v["do"].as_str().unwrap_or("")) {
            (Some("chat"), what) => self.for_chat(phone, what, &v),
            (Some(app), _) if lite_phone_same::APPS.contains(&app) => {
                for (p, m) in self.same.hear(phone, app, &v) {
                    self.say(&p, m);
                }
            }
            (_, "hello") => {
                self.follow();
                if let Some(t) = self.talks.get_mut(phone) {
                    t.hello = true;
                    t.state = Value::Null;
                }
                self.tell_state();
                for app in v["same"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    if let Some(m) = self.same.begin(phone, app) {
                        self.say(phone, m);
                    }
                }
                let mark = small::wallpaper_mark();
                if v["wallpaper"].as_str() != Some(&mark) {
                    if let Some(jpeg) = small::wallpaper(WALLPAPER) {
                        self.say(phone, json!({"for": "pc", "is": "wallpaper", "mark": mark, "jpeg": jpeg}));
                    }
                }
            }
            (_, "key") => {
                let ok = self.keys.first(phone, v["key"].as_str().unwrap_or(""));
                self.say(phone, json!({"for": "pc", "is": "key", "ok": ok}));
            }
            (_, "media") => {
                let what = match v["what"].as_str() {
                    Some("previous") => Do::Previous,
                    Some("next") => Do::Next,
                    Some("toggle") => Do::Toggle,
                    _ => return,
                };
                if let Some(t) = self.track() {
                    let send = self.o.send;
                    // (A player that hangs keeps only this thread.)
                    std::thread::spawn(move || media::act(&t.source, what, send));
                }
            }
            (_, "notice") => {
                let of = |k: &str| v[k].as_str().unwrap_or("").chars().take(NOTICE).collect::<String>();
                // Only words: nothing in it is ever opened or run here.
                let n = json!({"app": "lite-phone", "app_name": of("app"), "title": of("title"), "body": of("text"), "key": format!("{phone}/{}", of("key"))});
                (self.o.send)(bus::NOTIFICATIONS, &format!("notify {n}"));
            }
            (_, "unnotice") => {
                let k: String = v["key"].as_str().unwrap_or("").chars().take(NOTICE).collect();
                (self.o.send)(bus::NOTIFICATIONS, &format!("withdraw lite-phone {phone}/{k}"));
            }
            (_, "clip") => {
                if let Some(on) = v["on"].as_bool() {
                    if let Some(t) = self.talks.get_mut(phone) {
                        t.clip = on;
                    }
                    self.clips();
                } else if let Some(text) = v["text"].as_str().filter(|t| !t.is_empty() && t.len() <= CLIP && self.talks[phone].clip) {
                    (self.o.send)(bus::CLIPBOARD, &format!("take {text}"));
                }
            }
            (_, "things") => {
                let want = match (v["text"].as_str(), v["from"].as_i64(), v["to"].as_i64()) {
                    (Some(t), ..) => Want::Find(t.chars().take(200).collect()),
                    (_, Some(a), Some(b)) => Want::Between(a, b),
                    _ => return,
                };
                self.things.ask(phone, want);
            }
            (_, "fetch") => {
                if let Some(p) = v["id"].as_str().and_then(|id| self.things.file(id)) {
                    self.message(&format!("send {phone} {}", p.display()));
                }
            }
            (_, "lock") => {
                (self.o.send)(bus::LOCK, "lock");
            }
            _ => {}
        }
    }

    // ---------- the chat ----------

    fn for_chat(&mut self, phone: &str, what: &str, v: &Value) {
        let mut m = match what {
            "chats" | "stop" => json!({}),
            "open" | "delete" => json!({"id": v["id"]}),
            "ask" => {
                let tags: Vec<u64> = v["files"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
                let mut files = Vec::new();
                self.files.retain(|(p, tag, path)| {
                    let mine = p == phone && tags.contains(tag);
                    if mine {
                        files.push(path.clone());
                    }
                    !mine
                });
                json!({"text": v["text"], "files": files})
            }
            "answer" => {
                let mut m = json!({"ask": v["ask"], "choice": v["choice"], "i": v["i"], "text": v["text"]});
                if let Some(sign) = v["sign"].as_str() {
                    let Some(t) = self.talks.get_mut(phone) else { return };
                    match t.asked.allowed(v["ask"].as_u64().unwrap_or(u64::MAX), sign, phone, &self.keys) {
                        Some(code) => m["code"] = json!(code),
                        None => return self.say(phone, json!({"for": "chat", "is": "no", "why": "sign"})),
                    }
                }
                // (Without a code the chat allows nothing: far_answer.)
                m
            }
            _ => return,
        };
        m["do"] = json!(what);
        if !self.to_chat(phone, &m) {
            self.say(phone, json!({"for": "chat", "is": "no", "why": "off"}));
        }
    }

    fn to_chat(&mut self, phone: &str, m: &Value) -> bool {
        let Some(t) = self.talks.get_mut(phone) else { return false };
        if t.chat.is_none() {
            let Ok(s) = UnixStream::connect(&self.o.chat) else { return false };
            let Ok(read) = s.try_clone() else { return false };
            let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
            let (tx, n) = (self.tx.clone(), t.n);
            std::thread::spawn(move || {
                for l in BufReader::new(read).lines().map_while(Result::ok) {
                    if let Ok(v) = serde_json::from_str(&l) {
                        let _ = tx.send(In::Chat(n, v));
                    }
                }
                let _ = tx.send(In::ChatGone(n));
            });
            t.chat = Some(s);
        }
        t.chat.as_mut().is_some_and(|s| s.write_all(format!("{m}\n").as_bytes()).is_ok())
    }

    fn chat_says(&mut self, n: u64, mut v: Value) {
        let Some((phone, t)) = self.talks.iter_mut().find(|(_, t)| t.n == n) else { return };
        if let Some(rows) = v["rows"].as_array_mut() {
            t.asked.mark(rows);
            for r in rows.iter_mut().filter(|r| r["picture"].is_string()) {
                r["picture"] = json!(r["picture"].as_str().and_then(|p| small::picture(p.as_ref(), PICTURE)));
            }
        }
        v["for"] = json!("chat");
        let phone = phone.clone();
        self.say(&phone, v);
    }

    fn chat_gone(&mut self, n: u64) {
        if let Some((phone, t)) = self.talks.iter_mut().find(|(_, t)| t.n == n) {
            t.chat = None;
            let phone = phone.clone();
            self.say(&phone, json!({"for": "chat", "is": "no", "why": "off"}));
        }
    }

    // ---------- what the computer is doing ----------

    fn track(&self) -> Option<Track> {
        media::pick(self.lite.as_ref(), self.mpris.lock().ok().and_then(|m| m.clone()).as_ref())
    }

    /// Follows the players from the first phone on.
    fn follow(&mut self) {
        (self.o.send)(media::PLAYER, "subscribe lite-phone");
        (self.o.send)(media::PLAYER, "state");
        if !std::mem::replace(&mut self.follows, true) {
            let tx = self.tx.clone();
            media::follow(self.mpris.clone(), move || drop(tx.send(In::Msg("media".into()))));
        }
    }

    /// Tells every phone how the computer is, when it is not as it was told last.
    fn tell_state(&mut self) {
        if !self.talks.values().any(|t| t.hello) {
            return;
        }
        let track = self.track();
        let battery = power::battery().map(|b| json!({"percent": b.percent, "charging": b.charging, "plugged": b.plugged}));
        let media = track.as_ref().map(|t| json!({"title": t.title, "artist": t.artist, "playing": t.playing, "cover": t.cover}));
        let state = json!({"for": "pc", "is": "state", "battery": battery, "media": media});
        let mut cover: Option<Value> = None;
        let mut out = Vec::new();
        for (phone, t) in self.talks.iter_mut().filter(|(_, t)| t.hello && t.state != state) {
            let mut v = state.clone();
            // The cover goes once.
            if state["media"]["cover"] != t.state["media"]["cover"] {
                let jpeg = cover.get_or_insert_with(|| json!(track.as_ref().and_then(|t| media::cover_file(&t.cover)).and_then(|f| small::picture(&f, COVER))));
                v["media"]["jpeg"] = jpeg.clone();
            }
            t.state = state.clone();
            out.push((phone.clone(), v));
        }
        for (phone, v) in out {
            self.say(&phone, v);
        }
    }

    // ---------- the window ----------

    fn message(&mut self, m: &str) {
        // As it is, with its spaces.
        if let Some(text) = m.strip_prefix("copied ") {
            for (phone, _) in self.talks.iter().filter(|(_, t)| t.clip) {
                self.say(phone, json!({"for": "pc", "is": "clip", "text": text}));
            }
            return;
        }
        let m = m.trim_end();
        let (cmd, rest) = m.split_once(' ').unwrap_or((m, ""));
        match cmd {
            "show" => self.engine.ask(Ask::Show),
            "yes" | "no" => self.engine.ask(Ask::Answer { yes: cmd == "yes" }),
            "cancel" => {
                self.engine.ask(Ask::Cancel);
                self.show(|s| s["pairing"] = Value::Null);
            }
            // The window is gone: so is its code, and the service with no phone to serve.
            "closed" => {
                self.engine.ask(Ask::Cancel);
                self.show(|s| s["pairing"] = Value::Null);
                if self.devices.is_empty() {
                    let _ = self.tx.send(In::Over);
                }
            }
            "forget" => {
                if let Some(d) = self.devices.iter().find(|d| key(&d.id) == rest) {
                    self.engine.ask(Ask::Forget { id: d.id });
                }
            }
            "send" => {
                if let Some((id, path)) = rest.split_once(' ').filter(|(id, _)| self.devices.iter().any(|d| key(&d.id) == *id)) {
                    let w = (id.to_string(), PathBuf::from(path));
                    // (Sent again it goes once more, but waits once.)
                    if !self.waiting.contains(&w) {
                        self.waiting.push(w.clone());
                        self.keep_waiting();
                    }
                    self.fly(w);
                }
            }
            "ring" => {
                for d in self.devices.iter().filter(|d| rest.is_empty() || key(&d.id) == rest).map(|d| d.id).collect::<Vec<_>>() {
                    if self.talks.contains_key(&key(&d)) {
                        self.say(&key(&d), json!({"for": "pc", "is": "ring"}));
                    } else if self.ring.is_none() {
                        self.ring = Some((key(&d), Instant::now() + RING));
                        self.engine.ask(Ask::Talk { to: d });
                    }
                }
            }
            "player" => {
                self.lite = media::lite(rest);
                self.tell_state();
            }
            "media" => self.tell_state(),
            _ => {}
        }
    }

    /// Writes the status for the window, with what `change` puts in it.
    fn show(&mut self, change: impl FnOnce(&mut Value)) {
        let mut s = self.status.clone();
        change(&mut s);
        let talks = &self.talks;
        s["phones"] = self.devices.iter().map(|d| json!({"id": key(&d.id), "name": d.name, "here": talks.contains_key(&key(&d.id))})).collect();
        if s != self.status {
            self.status = s;
            write_private(&self.o.status, self.status.to_string().as_bytes());
            (self.o.told)();
        }
    }
}

/// (It holds the code of a pairing: for this user only.)
pub fn write_private(path: &std::path::Path, data: &[u8]) {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = path.with_extension("tmp");
    let ok = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).and_then(|mut f| f.write_all(data));
    if ok.is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// A device's name in messages and files.
fn key(id: &impl serde::Serialize) -> String {
    serde_json::to_value(id).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use crate::allow::tests::Chip;
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc::Receiver;

    const LONG: Duration = Duration::from_secs(20);
    /// What the service told the apps.
    static SENT: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn until<T>(rx: &Receiver<News>, f: impl Fn(&News) -> Option<T>) -> T {
        loop {
            if let Some(t) = f(&rx.recv_timeout(LONG).expect("news")) {
                return t;
            }
        }
    }

    fn hears(rx: &Receiver<News>, is: &str) -> Value {
        until(rx, |n| if let News::Said { what, .. } = n { (what["is"] == is).then(|| what.clone()) } else { None })
    }

    /// A phone's engine and a made-up chat, with the service between them.
    #[test]
    fn the_phone_talks_to_the_chat_and_only_a_signed_yes_allows() {
        let d = tempfile::tempdir().unwrap();
        let way = Way { loopback: true, ..Way::default() };
        let chat = d.path().join("chat.sock");
        let door = UnixListener::bind(&chat).unwrap();
        let status = d.path().join("status.json");
        let options = || Options { data: d.path().join("pc"), apps: d.path().join("apps"), inbox: d.path().join("in"), chat: chat.clone(), status: status.clone(), name: "pc".into(), way: way.clone(), told: Box::new(|| {}), send: |_, m| { SENT.lock().unwrap().push(m.into()); false } };
        let start = || {
            let (o, (tx, rx)) = (options(), channel());
            (tx.clone(), std::thread::spawn(move || run(o, tx, rx)))
        };
        let (to_pc, pc) = start();
        let read = |f: &dyn Fn(&Value) -> bool| {
            let end = Instant::now() + LONG;
            loop {
                let v: Value = std::fs::read(&status).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
                if f(&v) {
                    return v;
                }
                assert!(Instant::now() < end, "{v}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let (ptx, prx) = channel();
        let phone = Engine::start(d.path().join("ph/phone.json"), d.path().join("ph/in"), "phone".into(), way.clone(), move |n| drop(ptx.send(n)));
        to_pc.send(In::Msg("show".into())).unwrap();
        let link = read(&|v| v["pairing"]["link"].is_string())["pairing"]["link"].as_str().unwrap().to_string();
        phone.ask(Ask::Join { link });
        let number = until(&prx, |n| if let News::Question { number, .. } = n { Some(number.clone()) } else { None });
        assert_eq!(read(&|v| v["pairing"]["number"].is_string())["pairing"]["number"], json!(number));
        to_pc.send(In::Msg("yes".into())).unwrap();
        phone.ask(Ask::Answer { yes: true });
        let id = until(&prx, |n| if let News::Paired { id, .. } = n { Some(*id) } else { None });
        phone.ask(Ask::Talk { to: id });
        until(&prx, |n| matches!(n, News::Talking { .. }).then_some(()));
        read(&|v| v["phones"][0]["here"] == true);
        let say = |what: Value| phone.ask(Ask::Say { to: id, what });

        // A notification: only its words reach the desktop.
        say(json!({"for": "pc", "do": "notice", "key": "k", "app": "Mail", "title": "Ann", "text": "hi", "open": "rm", "actions": [{"label": "x", "cmd": "rm"}]}));
        let told = loop {
            if let Some(m) = SENT.lock().unwrap().iter().find_map(|m| m.strip_prefix("notify ").map(str::to_string)) {
                break serde_json::from_str::<Value>(&m).unwrap();
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!((&told["app_name"], &told["title"], &told["body"]), (&json!("Mail"), &json!("Ann"), &json!("hi")));
        assert!(told["open"].is_null() && told["actions"].is_null());
        to_pc.send(In::Msg("ring".into())).unwrap();
        hears(&prx, "ring");

        // A photo, then the question it goes with.
        let photo = d.path().join("photo.jpg");
        std::fs::write(&photo, b"x").unwrap();
        phone.ask(Ask::Send { to: id, name: "photo.jpg".into(), source: Source::Path(photo), tag: 9 });
        until(&prx, |n| matches!(n, News::Sent { .. }).then_some(()));
        say(json!({"for": "chat", "do": "ask", "text": "hi", "files": [9, 10]}));
        let (s, _) = door.accept().unwrap();
        s.set_read_timeout(Some(LONG)).unwrap();
        let mut lines = BufReader::new(s.try_clone().unwrap()).lines();
        let mut next = move || -> Value { serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap() };
        let m = next();
        assert_eq!((&m["do"], &m["text"], m["files"].as_array().unwrap().len()), (&json!("ask"), &json!("hi"), 1));
        assert!(m["files"][0].as_str().unwrap().ends_with("photo.jpg"));

        // The chat asks for a yes.
        let chip = Chip::new();
        say(json!({"for": "pc", "do": "key", "key": chip.key()}));
        assert_eq!(hears(&prx, "key")["ok"], true);
        writeln!(&s, "{}", json!({"is": "rows", "from": 0, "rows": [{"kind": "ask", "what": "approval", "ask": 3, "code": "rm x", "waits": true}]})).unwrap();
        let row = hears(&prx, "rows")["rows"][0].clone();
        say(json!({"for": "chat", "do": "answer", "ask": 3, "choice": "yes", "sign": Chip::new().sign(&row)}));
        assert_eq!(hears(&prx, "no")["why"], "sign");
        // Without a signature it goes on without the code, and the chat allows nothing.
        say(json!({"for": "chat", "do": "answer", "ask": 3, "choice": "yes", "code": "rm x"}));
        assert_eq!(next()["code"], Value::Null);
        say(json!({"for": "chat", "do": "answer", "ask": 3, "choice": "yes", "sign": chip.sign(&row)}));
        assert_eq!(next()["code"], "rm x");

        // A note written here is there, and one written there is here.
        use lite_notes_core::{store, sync::Far};
        use lite_phone_same::Book;
        let (here, there) = (Book::open(&d.path().join("apps"), "notes").unwrap().db, Book::open(&d.path().join("ph"), "notes").unwrap().db);
        let write = |db, title: &str| store::create(db, "local", store::NewNote { title: title.into(), body: "x".into(), ..Default::default() }).unwrap();
        let count = |db| store::list(db, "local", &store::ListQuery::default()).unwrap().len();
        write(&here, "pc");
        write(&there, "phone");
        let mut far = Far::default();
        let mut meet = |n: usize| {
            while count(&here) < n || count(&there) < n {
                let v = until(&prx, |x| if let News::Said { what, .. } = x { (what["for"] == "notes").then(|| what.clone()) } else { None });
                let mut a = far.hear(&there, "local", &v).unwrap().0.unwrap();
                a["for"] = json!("notes");
                say(a);
            }
        };
        say(json!({"for": "pc", "do": "hello", "same": ["notes", "tasks", "../x"]}));
        meet(2);
        // While they talk, too.
        write(&here, "later");
        meet(3);

        // Nothing else reaches the chat, and its end is told.
        say(json!({"for": "chat", "do": "format"}));
        say(json!({"for": "chat", "do": "stop"}));
        assert_eq!(next(), json!({"do": "stop"}));
        s.shutdown(std::net::Shutdown::Both).unwrap();
        assert_eq!(hears(&prx, "no")["why"], "off");

        // A file for a phone that is away goes when it is back.
        drop(phone);
        let me = read(&|v| v["phones"][0]["here"] == false)["phones"][0]["id"].as_str().unwrap().to_string();
        let late = d.path().join("late.txt");
        std::fs::write(&late, b"late").unwrap();
        to_pc.send(In::Msg(format!("send {me} {}", late.display()))).unwrap();
        let waits = || std::fs::read_to_string(d.path().join("pc/waiting.json")).unwrap_or_default();
        while !waits().contains("late.txt") {
            std::thread::sleep(Duration::from_millis(20));
        }
        // Even when the computer was off in the meantime.
        to_pc.send(In::Over).unwrap();
        pc.join().unwrap();
        let (to_pc, pc) = start();
        let (ptx, prx) = channel();
        let phone = Engine::start(d.path().join("ph/phone.json"), d.path().join("ph/in"), "phone".into(), Way { loopback: true, ..Way::default() }, move |n| drop(ptx.send(n)));
        phone.ask(Ask::Talk { to: id });
        assert_eq!(until(&prx, |n| if let News::Got { name, .. } = n { Some(name.clone()) } else { None }), "late.txt");
        read(&|v| v["file"]["name"] == "late.txt" && v["file"]["why"].is_null());
        assert_eq!(waits(), "[]");
        to_pc.send(In::Over).unwrap();
        pc.join().unwrap();
    }
}
