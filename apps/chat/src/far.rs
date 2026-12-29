//! The chat on a second screen: lite-phone shows it on the phone and lite-thread on the
//! thread, through a private socket, `$XDG_RUNTIME_DIR/lite/lite-chat-far.sock` (this user only). One line is one
//! JSON message, one connection is one screen, and a screen looks at one chat at a time.
//!
//! A screen asks (`do`): `chats`, `open` (`id`, empty for a new chat), `ask` (`text`,
//! `files`, a `note` for the assistant alone on what the screen shows, and the `rules` of that screen, always the same), `stop`, `answer` (`ask`, `choice`, `i`, `text`), `delete` (`id`),
//! `rename` (`id`, `title`), `models` (the list comes with the next `chats`), `model` (`name`).
//!
//! It is told (`is`):
//! - `chats`: the history, the assistant's `name`, whether it is `ready`, its `model` and,
//!   once asked for, the `models` there are;
//! - `chat`: the chat it looks at now (`id`, `title`);
//! - `rows`: from row `from` on, the chat goes on with `rows` (what was there goes). A
//!   question has its number in the chat (`n`) and, since it is kept, its time (`at`);
//! - `live`: the answer being written: `on`, the `step`, the text to `add` (after
//!   dropping what was there when `reset`), what waits to be read (`queued`);
//! - `no`: why an `ask` did nothing (`setup`, `busy`, `gone`).
//!
//! What is sent is what changed since the last time, at most every [`PACE`].

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::agent::{Ev, Outbox};
use crate::attach;
use crate::store::{Conversation, Entry, Kind, Row};
use crate::view;

/// What changed is told at most this often.
pub const PACE: Duration = Duration::from_millis(80);
/// The longest line a screen may send.
const LINE_MAX: u64 = 256 * 1024;
/// Lines waiting for a screen that does not read them; past these it is let go.
const WAITING: usize = 512;
/// A chat is shown from its last rows.
const ROWS: usize = 300;
/// One `rows` message holds about this much text.
const BATCH: usize = 128 * 1024;

pub enum Far {
    Here(u64, UnixStream),
    Says(u64, Value),
    Gone(u64),
}

/// What an answer being written looks like now.
pub struct Now<'a> {
    pub step: String,
    pub text: &'a str,
    pub queued: Vec<String>,
}

/// The assistant as a screen shows it.
#[derive(Clone, Copy, Default)]
pub struct Who<'a> {
    pub name: &'a str,
    pub ready: bool,
    pub model: &'a str,
    pub models: &'a [String],
    /// Why there are none.
    pub note: &'a str,
}

struct Screen {
    id: u64,
    out: SyncSender<String>,
    /// The chat it looks at (empty: a new one), once it opened one.
    view: Option<String>,
    head: Value,
    rows: Vec<Value>,
    /// What it has of the answer being written.
    text: String,
    live: Value,
    chats: Value,
}

#[derive(Default)]
pub struct Screens {
    list: Vec<Screen>,
    /// Something besides the answer being written may have changed.
    dirty: bool,
    /// The answer being written may have.
    flowing: bool,
    told: Option<Instant>,
}

pub fn path() -> PathBuf {
    let run = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    run.join("lite/lite-chat-far.sock")
}

/// Opens the door: each screen has a thread that reads it.
pub fn listen(out: Outbox) -> std::io::Result<()> {
    let path = path();
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let _ = std::fs::remove_file(&path);
    let door = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    std::thread::Builder::new().name("lite-chat-far".into()).spawn(move || {
        let me = rustix::process::getuid();
        for (id, s) in (1..).zip(door.incoming()) {
            let Ok(s) = s else {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            };
            if !rustix::net::sockopt::get_socket_peercred(&s).is_ok_and(|c| c.uid == me) {
                continue;
            }
            let (Ok(write), out) = (s.try_clone(), out.clone()) else { continue };
            out.send(Ev::Far(Far::Here(id, write)));
            let _ = std::thread::Builder::new().name("lite-chat-far-in".into()).spawn(move || {
                let mut r = BufReader::new(s);
                let mut line = Vec::new();
                loop {
                    line.clear();
                    match r.by_ref().take(LINE_MAX).read_until(b'\n', &mut line) {
                        Ok(n) if n > 0 && line.ends_with(b"\n") => {}
                        _ => break,
                    }
                    if let Ok(v) = serde_json::from_slice(&line) {
                        out.send(Ev::Far(Far::Says(id, v)));
                    }
                }
                out.send(Ev::Far(Far::Gone(id)));
            });
        }
    })?;
    Ok(())
}

impl Screen {
    /// `false`: it does not read any more.
    fn say(&self, v: &Value) -> bool {
        self.out.try_send(format!("{v}\n")).is_ok()
    }
}

impl Screens {
    pub fn come(&mut self, id: u64, mut s: UnixStream) {
        let (out, lines) = sync_channel::<String>(WAITING);
        let _ = std::thread::Builder::new().name("lite-chat-far-out".into()).spawn(move || {
            while let Ok(l) = lines.recv() {
                if s.write_all(l.as_bytes()).is_err() {
                    break;
                }
            }
            // (The thread that reads it ends with it.)
            let _ = s.shutdown(std::net::Shutdown::Both);
        });
        self.list.push(Screen { id, out, view: None, head: Value::Null, rows: Vec::new(), text: String::new(), live: Value::Null, chats: Value::Null });
    }

    pub fn go(&mut self, id: u64) {
        self.list.retain(|s| s.id != id);
    }

    pub fn view(&self, id: u64) -> Option<&str> {
        self.list.iter().find(|s| s.id == id)?.view.as_deref()
    }

    /// Screen `id` looks at `chat` from now on.
    pub fn look(&mut self, id: u64, chat: &str) {
        if let Some(s) = self.list.iter_mut().find(|s| s.id == id) {
            if s.view.as_deref() != Some(chat) {
                s.view = Some(chat.to_string());
                s.rows.clear();
            }
            s.head = Value::Null;
            self.dirty = true;
        }
    }

    pub fn no(&mut self, id: u64, why: &str) {
        self.list.retain(|s| s.id != id || s.say(&json!({"is": "no", "why": why})));
    }

    /// Asks for the history again.
    pub fn forget_chats(&mut self, id: u64) {
        if let Some(s) = self.list.iter_mut().find(|s| s.id == id) {
            s.chats = Value::Null;
        }
        self.dirty = true;
    }

    pub fn changed(&mut self) {
        self.dirty = !self.list.is_empty();
    }

    pub fn flows(&mut self) {
        self.flowing = !self.list.is_empty();
    }

    /// When something is to be told.
    pub fn due(&self) -> Option<Instant> {
        (self.dirty || self.flowing).then(|| self.told.map_or_else(Instant::now, |t| t + PACE))
    }

    /// Tells every screen what changed. `open` is the chat open here, `now` its turn.
    pub fn tell(&mut self, open: &Conversation, now: Option<Now>, chats: &[Entry], who: Who) {
        let all = std::mem::take(&mut self.dirty);
        self.flowing = false;
        self.told = Some(Instant::now());
        let history = all.then(|| {
            let list: Vec<Value> = chats.iter().map(|e| json!({"id": e.id, "title": e.title, "small": e.small(), "at": e.updated})).collect();
            json!({"is": "chats", "name": who.name, "ready": who.ready, "model": who.model, "models": who.models, "note": who.note, "busy": now.is_some(), "open": open.id, "chats": list})
        });
        let waits = now.is_some();
        let mut here: Option<Vec<Value>> = None;
        self.list.retain_mut(|s| {
            if let Some(h) = history.as_ref().filter(|h| **h != s.chats) {
                s.chats = h.clone();
                if !s.say(h) {
                    return false;
                }
            }
            let Some(view) = s.view.clone() else { return true };
            let mine = view == open.id;
            if all {
                let other = if mine || view.is_empty() { None } else { crate::store::load(&view) };
                let gone = !mine && !view.is_empty() && other.is_none();
                let title = if mine { open.shown_title() } else { other.as_ref().map(Conversation::shown_title).unwrap_or_default() };
                let head = json!({"is": "chat", "id": view, "title": title, "gone": gone});
                if head != s.head {
                    if !s.say(&head) {
                        return false;
                    }
                    s.head = head;
                }
                let rows = match &other {
                    _ if mine => here.get_or_insert_with(|| small(&open.rows, waits)).clone(),
                    Some(c) => small(&c.rows, false),
                    None => Vec::new(),
                };
                if !s.tell_rows(rows) {
                    return false;
                }
            }
            s.tell_live(now.as_ref().filter(|_| mine))
        });
    }
}

impl Screen {
    fn tell_rows(&mut self, rows: Vec<Value>) -> bool {
        let same = self.rows.iter().zip(&rows).take_while(|(a, b)| a == b).count();
        // (An empty chat is told too: the screen waits for its rows.)
        if same == rows.len() && same == self.rows.len() && !rows.is_empty() {
            return true;
        }
        let (mut from, mut part, mut size) = (same, Vec::new(), 0);
        for r in &rows[same..] {
            part.push(r);
            size += r.to_string().len();
            if size > BATCH {
                if !self.say(&json!({"is": "rows", "from": from, "rows": part})) {
                    return false;
                }
                from += part.len();
                (part, size) = (Vec::new(), 0);
            }
        }
        if (!part.is_empty() || from == same) && !self.say(&json!({"is": "rows", "from": from, "rows": part})) {
            return false;
        }
        self.rows = rows;
        true
    }

    fn tell_live(&mut self, now: Option<&Now>) -> bool {
        let state = now.map_or_else(|| json!({"on": false}), |n| json!({"on": true, "step": n.step, "queued": n.queued}));
        let text = now.map_or("", |n| n.text);
        let reset = !text.starts_with(&self.text);
        let add = if reset { text } else { &text[self.text.len()..] };
        if state == self.live && add.is_empty() && !reset {
            return true;
        }
        let mut v = state.clone();
        v["is"] = json!("live");
        v["reset"] = json!(reset);
        v["add"] = json!(add);
        if !self.say(&v) {
            return false;
        }
        if reset {
            self.text.clear();
        }
        self.text.push_str(add);
        self.live = state;
        true
    }
}

/// The rows as a screen shows them: words and marks, no logs. A question with no answer
/// waits only while the turn runs.
fn small(rows: &[Row], runs: bool) -> Vec<Value> {
    let skip = rows.len().saturating_sub(ROWS);
    let mut n = rows[..skip].iter().filter(|r| r.kind == Kind::User).count();
    rows[skip..]
        .iter()
        .filter_map(|r| {
            let mut v = small_row(r, runs)?;
            if r.kind == Kind::User {
                v["n"] = json!(n);
                n += 1;
            }
            Some(v)
        })
        .collect()
}

fn small_row(r: &Row, runs: bool) -> Option<Value> {
    Some(match r.kind {
        Kind::Note => return None,
        Kind::User => {
            let files: Vec<String> = attach::paths(&r.data).iter().map(|p| attach::name(p)).collect();
            let mut v = json!({"kind": "user", "text": r.text, "files": files});
            if let Some(at) = r.data["at"].as_u64() {
                v["at"] = json!(at);
            }
            v
        }
        Kind::Assistant => json!({"kind": "assistant", "text": r.text, "stopped": r.stopped}),
        Kind::Error => json!({"kind": "error", "text": r.text}),
        Kind::Tool => {
            let l = view::tool_look(&r.data);
            json!({
                "kind": "tool", "app": l.app, "icon": l.icon, "label": view::dotted(&l.app_label, &l.what), "title": l.title,
                "error": l.error, "picture": l.picture.filter(|p| p.is_absolute()),
            })
        }
        Kind::Approval | Kind::Ask => {
            let l = view::ask_look(&r.data);
            let options: Vec<Value> = l.options.iter().map(|(label, hint, on)| json!({"label": label, "hint": hint, "on": on})).collect();
            let button = |i: usize| l.buttons.get(i).map(|b| b.0.as_str());
            let (no, other, yes) = (button(0), button(1).filter(|_| l.kind == "plan"), button(2));
            json!({
                "kind": "ask", "ask": r.data["id"], "what": l.kind, "title": l.title, "text": l.text, "code": l.code, "steps": l.steps,
                "options": options, "field": l.field, "secret": l.secret, "yes": yes, "no": no, "changes": other,
                "outcome": l.outcome.as_ref().map(|(label, ok)| json!({"label": label, "ok": ok})),
                "waits": runs && l.outcome.is_none(),
            })
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: Who = Who { name: "Lite", ready: true, model: "", models: &[], note: "" };

    fn screen(all: &mut Screens) -> BufReader<UnixStream> {
        let (a, b) = UnixStream::pair().unwrap();
        b.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
        all.come(1, a);
        BufReader::new(b)
    }

    fn heard(r: &mut BufReader<UnixStream>) -> Vec<Value> {
        let mut out = Vec::new();
        let mut l = String::new();
        while r.read_line(&mut l).is_ok_and(|n| n > 0) {
            out.push(serde_json::from_str(&l).unwrap());
            l.clear();
        }
        out
    }

    fn chat(rows: Vec<Row>) -> Conversation {
        Conversation { id: "c1".into(), title: "T".into(), rows, ..Conversation::default() }
    }

    fn now(text: &str) -> Option<Now<'_>> {
        Some(Now { step: "s".into(), text, queued: Vec::new() })
    }

    #[test]
    fn only_what_changed_is_told() {
        let mut all = Screens::default();
        let mut r = screen(&mut all);
        let mut c = chat(vec![Row::new(Kind::User, "hi"), Row::new(Kind::Note, "hidden")]);
        all.look(1, "c1");
        all.tell(&c, now("Hèl"), &[], ME);
        let v = heard(&mut r);
        assert_eq!(v.iter().map(|m| m["is"].as_str().unwrap()).collect::<Vec<_>>(), ["chats", "chat", "rows", "live"]);
        assert_eq!(v[2]["rows"], json!([{"kind": "user", "text": "hi", "files": [], "n": 0}]));
        // The answer goes on, then starts again.
        all.flows();
        all.tell(&c, now("Hèllo"), &[], ME);
        all.tell(&c, now("New"), &[], ME);
        let v = heard(&mut r);
        assert_eq!((v.len(), &v[0]["add"], &v[0]["reset"]), (2, &json!("lo"), &json!(false)));
        assert_eq!((&v[1]["add"], &v[1]["reset"]), (&json!("New"), &json!(true)));
        // The end: the row that is new, and nothing is written any more.
        c.rows.push(Row::new(Kind::Assistant, "New"));
        all.changed();
        all.tell(&c, None, &[], ME);
        let v: Vec<Value> = heard(&mut r).into_iter().filter(|m| m["is"] != "chats").collect();
        assert_eq!((v.len(), &v[0]["from"], &v[1]["on"]), (2, &json!(1), &json!(false)));
        // Nothing new: nothing said.
        all.changed();
        all.tell(&c, None, &[], ME);
        assert!(heard(&mut r).is_empty());
    }

    #[test]
    fn a_long_chat_comes_in_parts() {
        let mut all = Screens::default();
        let mut r = screen(&mut all);
        let c = chat((0..9).map(|_| Row::new(Kind::Assistant, "x".repeat(60_000))).collect());
        all.look(1, "c1");
        all.tell(&c, None, &[], ME);
        let v: Vec<Value> = heard(&mut r).into_iter().filter(|m| m["is"] == "rows").collect();
        let at: Vec<(u64, usize)> = v.iter().map(|m| (m["from"].as_u64().unwrap(), m["rows"].as_array().unwrap().len())).collect();
        assert_eq!(at, [(0, 3), (3, 3), (6, 3)]);
    }

    #[test]
    fn a_question_waits_only_while_the_turn_runs() {
        let mut r = Row::with_data(Kind::Approval, json!({"kind": "approval", "id": 7, "code": "files_delete a"}));
        let waits = |r: &Row, runs| small_row(r, runs).unwrap()["waits"].clone();
        assert_eq!((waits(&r, true), waits(&r, false)), (json!(true), json!(false)));
        r.data["outcome"] = json!({"label": "ok", "ok": true});
        assert_eq!(waits(&r, true), json!(false));
    }

    #[test]
    fn who_does_not_read_is_let_go() {
        let mut all = Screens::default();
        let r = screen(&mut all);
        let c = chat(vec![Row::new(Kind::User, "hi")]);
        all.look(1, "c1");
        for n in 0..4000 {
            let t = format!("{n}{}", "y".repeat(2000));
            all.tell(&c, now(&t), &[], ME);
        }
        assert!(all.list.is_empty());
        drop(r);
    }
}
