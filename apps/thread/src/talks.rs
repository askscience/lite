//! The assistant's chats on the thread: one more screen of lite-chat, over the private
//! socket it opens for them (`lite-chat/src/far.rs`). lite-chat does the work and keeps
//! the chats; here they are only looked at, written to and answered.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use lite_ui::i18n::t;
use lite_ui::talk::Step;
use serde_json::{json, Value};

/// A chat that is starting is looked for again after this long, so many times.
const AGAIN: Duration = Duration::from_millis(700);
const TRIES: u32 = 12;

/// The assistant's name until the user gives it one in Settings.
const NAMED: &str = "Laura";

/// What the assistant is waiting for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wait {
    pub id: u64,
    pub what: String,
    pub text: String,
    pub code: String,
    /// The answers it takes: the words of a button and what to send for it.
    pub buttons: Vec<(String, Value)>,
    /// It takes words too.
    pub field: bool,
    pub secret: bool,
}

/// A question with its answer, as far as it is written.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Turn {
    pub n: usize,
    pub at: i64,
    pub ask: String,
    pub answer: String,
    pub steps: Vec<Step>,
    pub picture: Option<String>,
    pub wait: Option<Wait>,
    /// It is being written.
    pub live: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Live {
    pub step: String,
    pub text: String,
    /// Asked while it writes: read before its next step.
    pub queued: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// The assistant's name, its models, the list of chats.
    Who,
    /// The chat looked at is there: its questions are known.
    Rows,
    /// Some more of the answer.
    Text,
    /// The answer is finished.
    Ended,
    No(String),
}

#[derive(Default)]
pub struct Talks {
    sock: Option<UnixStream>,
    buf: Vec<u8>,
    again: Option<Instant>,
    tries: u32,
    pending: Vec<Value>,
    pub name: String,
    pub ready: bool,
    pub model: String,
    pub models: Vec<String>,
    /// Why there are no models.
    pub note: String,
    /// The chat looked at; empty for one that has no question yet.
    pub view: Option<String>,
    pub title: String,
    rows: Vec<Value>,
    known: bool,
    pub live: Option<Live>,
    /// Asked, and not among the rows yet.
    expect: Option<String>,
    pub turns: Vec<Turn>,
}

fn path() -> PathBuf {
    let run = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    run.join("lite/lite-chat-far.sock")
}

/// The experimental session has some programs of its own, lite-chat and lite-settings.
pub fn program(name: &str) -> String {
    let own = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.parent()?.join("lib/lite/experimental/bin").join(name)));
    own.filter(|p| p.is_file()).map_or_else(|| name.into(), |p| p.to_string_lossy().into_owned())
}

impl Talks {
    /// The turn to look at: one that waits for the user comes before a question asked after it.
    pub fn now(&self) -> Option<&Turn> {
        self.turns.iter().rev().find(|t| t.wait.is_some()).or(self.turns.last())
    }

    /// What the assistant is called.
    pub fn called(&self) -> &str {
        Some(self.name.trim()).filter(|n| !n.is_empty()).unwrap_or(NAMED)
    }

    /// Goes to lite-chat, and starts it when it does not run.
    pub fn connect(&mut self) {
        if self.sock.is_some() || self.again.is_some_and(|a| a > Instant::now()) || self.tries >= TRIES {
            return;
        }
        self.again = Some(Instant::now() + AGAIN);
        self.tries += 1;
        let Ok(s) = UnixStream::connect(path()) else {
            // (At the start of the session both come up together.)
            if self.tries == 3 {
                let _ = std::process::Command::new(program("lite-chat")).env("LITE_CHAT_ON", crate::NAME).stdin(std::process::Stdio::null()).spawn().map(|mut c| std::thread::spawn(move || c.wait()));
            }
            return;
        };
        let _ = s.set_nonblocking(true);
        self.sock = Some(s);
        self.tries = 0;
        self.buf.clear();
        self.known = false;
        self.say(json!({"do": "chats"}));
        if let Some(v) = self.view.clone() {
            self.say(json!({"do": "open", "id": v}));
        }
        for v in std::mem::take(&mut self.pending) {
            self.say(v);
        }
    }

    /// Somebody looks: a chat that was given up is looked for again.
    pub fn wake(&mut self) {
        if self.sock.is_none() {
            (self.tries, self.again) = (0, None);
            self.connect();
        }
    }

    pub fn due(&self) -> Option<Instant> {
        self.again.filter(|_| self.sock.is_none() && self.tries < TRIES)
    }

    pub fn fd(&self) -> Option<BorrowedFd<'_>> {
        self.sock.as_ref().map(|s| s.as_fd())
    }

    fn say(&mut self, v: Value) {
        let Some(s) = &mut self.sock else {
            if self.pending.len() < 20 {
                self.pending.push(v);
            }
            return;
        };
        let line = format!("{v}\n");
        let mut rest = line.as_bytes();
        let end = Instant::now() + Duration::from_millis(500);
        while !rest.is_empty() {
            match s.write(rest) {
                Ok(n) if n > 0 => rest = &rest[n..],
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < end => std::thread::sleep(Duration::from_millis(5)),
                _ => return self.lost(),
            }
        }
    }

    fn lost(&mut self) {
        self.sock = None;
        self.live = None;
        self.expect = None;
        self.again = Some(Instant::now() + AGAIN);
        self.build();
    }

    pub fn here(&self) -> bool {
        self.sock.is_some()
    }

    /// Looks at a chat from now on. True when its questions are known already.
    pub fn open(&mut self, id: &str) -> bool {
        if self.view.as_deref() == Some(id) && self.known {
            return true;
        }
        self.view = Some(id.into());
        self.title.clear();
        self.rows.clear();
        self.known = false;
        self.live = None;
        self.expect = None;
        self.build();
        self.say(json!({"do": "open", "id": id}));
        false
    }

    /// Asks in `chat` (empty: a new one).
    pub fn ask(&mut self, chat: &str, text: &str, files: &[PathBuf], note: &str) {
        self.open(chat);
        self.expect = Some(text.into());
        self.known = true;
        self.build();
        self.say(json!({"do": "ask", "text": text, "files": files, "note": note, "rules": crate::mcp::rules()}));
    }

    pub fn stop(&mut self) {
        self.say(json!({"do": "stop"}));
    }

    pub fn answer(&mut self, w: &Wait, with: &Value) {
        let mut v = with.clone();
        v["do"] = json!("answer");
        v["ask"] = json!(w.id);
        if w.what == "approval" {
            // A yes is for what was read here.
            v["code"] = json!(w.code);
        }
        self.say(v);
    }

    pub fn rename(&mut self, id: &str, title: &str) {
        self.say(json!({"do": "rename", "id": id, "title": title}));
    }

    pub fn delete(&mut self, id: &str) {
        self.say(json!({"do": "delete", "id": id}));
        if self.view.as_deref() == Some(id) {
            self.view = None;
            self.rows.clear();
            self.known = false;
            self.build();
        }
    }

    pub fn list_models(&mut self) {
        self.say(json!({"do": "models"}));
    }

    pub fn choose(&mut self, model: &str) {
        self.model = model.into();
        self.say(json!({"do": "model", "name": model}));
    }

    /// Whether an answer is on its way.
    pub fn busy(&self) -> bool {
        self.live.is_some() || self.expect.is_some()
    }

    /// Reads what came.
    pub fn take(&mut self) -> Vec<Said> {
        let mut part = [0u8; 16 * 1024];
        loop {
            let Some(s) = &mut self.sock else { break };
            match s.read(&mut part) {
                Ok(0) => {
                    self.lost();
                    return vec![Said::Rows];
                }
                Ok(n) => self.buf.extend_from_slice(&part[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => {
                    self.lost();
                    return vec![Said::Rows];
                }
            }
        }
        let mut out = Vec::new();
        while let Some(i) = self.buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=i).collect();
            if let Some(s) = serde_json::from_slice::<Value>(&line).ok().and_then(|v| self.heard(v)) {
                if out.last() != Some(&s) {
                    out.push(s);
                }
            }
        }
        if !out.is_empty() {
            self.build();
        }
        out
    }

    fn heard(&mut self, mut v: Value) -> Option<Said> {
        let word = |k: &str| v[k].as_str().unwrap_or("").to_string();
        match word("is").as_str() {
            "chats" => {
                self.name = word("name");
                self.ready = v["ready"].as_bool().unwrap_or(false);
                self.model = word("model");
                self.note = word("note");
                self.models = v["models"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
                Some(Said::Who)
            }
            "chat" => {
                // (A new chat has its name as soon as it is asked something.)
                self.view = Some(word("id"));
                self.title = word("title");
                None
            }
            "rows" => {
                let from = v["from"].as_u64().unwrap_or(0) as usize;
                self.rows.truncate(from);
                if let Some(a) = v["rows"].as_array_mut() {
                    if a.iter().any(|r| r["kind"] == "user" && self.expect.as_deref() == r["text"].as_str()) {
                        self.expect = None;
                    }
                    self.rows.append(a);
                }
                self.known = true;
                Some(Said::Rows)
            }
            "live" => {
                if v["on"].as_bool() != Some(true) {
                    return self.live.take().map(|_| Said::Ended);
                }
                let l = self.live.get_or_insert_with(Live::default);
                if v["reset"].as_bool() == Some(true) {
                    l.text.clear();
                }
                l.text.push_str(v["add"].as_str().unwrap_or(""));
                l.step = v["step"].as_str().unwrap_or("").into();
                l.queued = v["queued"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
                if self.expect.as_ref().is_some_and(|e| l.queued.contains(e)) {
                    self.expect = None;
                }
                Some(Said::Text)
            }
            "no" => {
                self.expect = None;
                Some(Said::No(word("why")))
            }
            _ => None,
        }
    }

    fn build(&mut self) {
        self.turns = turns(&self.rows);
        if let (Some(l), Some(t)) = (&self.live, self.turns.last_mut()) {
            t.live = true;
            if !l.text.trim().is_empty() {
                join(&mut t.answer, &l.text);
            }
        }
        // What is asked and not read yet comes after the answer being written.
        let later: Vec<String> = self.live.iter().flat_map(|l| l.queued.iter()).chain(&self.expect).cloned().collect();
        for ask in later {
            let n = self.turns.last().map_or(0, |t| t.n + 1);
            self.turns.push(Turn { n, at: chrono::Local::now().timestamp(), ask, live: true, ..Default::default() });
        }
    }
}

fn join(to: &mut String, text: &str) {
    if !to.is_empty() {
        to.push_str("\n\n");
    }
    to.push_str(&plain_math(text));
}

/// Formulas in one line of plain signs.
fn plain_math(text: &str) -> String {
    let (s, found) = crate::math::extract(text);
    if found.is_empty() {
        return s.into_owned();
    }
    s.chars()
        .map(|c| match crate::math::index_of(c, &found) {
            Some(i) if found[i].display => crate::math::display(&found[i].body).iter().map(|r| crate::math::flat_row(r)).collect::<Vec<_>>().join("\n\n"),
            Some(i) => crate::math::inline(&found[i].body),
            None => c.to_string(),
        })
        .collect()
}

/// The rows of a chat, one question with all that came of it.
fn turns(rows: &[Value]) -> Vec<Turn> {
    let mut out: Vec<Turn> = Vec::new();
    for r in rows {
        let word = |k: &str| r[k].as_str().unwrap_or("");
        let words = |k: &str| r[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>();
        if word("kind") == "user" {
            let steps = words("files").into_iter().map(|f| Step { icon: "ui/file".into(), text: f, failed: false }).collect();
            out.push(Turn { n: r["n"].as_u64().map_or(out.len(), |n| n as usize), at: r["at"].as_i64().unwrap_or(0), ask: word("text").into(), steps, ..Default::default() });
            continue;
        }
        let Some(turn) = out.last_mut() else { continue };
        match word("kind") {
            "assistant" => {
                if !word("text").trim().is_empty() {
                    join(&mut turn.answer, word("text"));
                }
                if r["stopped"].as_bool() == Some(true) {
                    turn.steps.push(Step { icon: "ui/stop".into(), text: t("lite.thread.talk.stopped").into(), failed: false });
                }
            }
            "error" => turn.steps.push(Step { icon: "ui/warning".into(), text: word("text").into(), failed: true }),
            "tool" => {
                let failed = !word("error").is_empty();
                let what = if failed { word("error") } else { word("title") };
                let text = [word("label"), what].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(": ");
                turn.steps.push(Step { icon: word("icon").into(), text, failed });
                if let Some(p) = r["picture"].as_str() {
                    turn.picture = Some(p.into());
                }
            }
            "ask" => {
                if let Some(o) = r["outcome"].as_object() {
                    let label = o.get("label").and_then(Value::as_str).unwrap_or("");
                    let ok = o.get("ok").and_then(Value::as_bool).unwrap_or(false);
                    let text = [word("title"), label].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(": ");
                    turn.steps.push(Step { icon: if ok { "ui/check" } else { "ui/close" }.into(), text, failed: false });
                } else if r["waits"].as_bool() == Some(true) {
                    turn.wait = Some(wait(r));
                }
            }
            _ => {}
        }
    }
    out
}

fn wait(r: &Value) -> Wait {
    let word = |k: &str| r[k].as_str().unwrap_or("").to_string();
    let mut text = [word("title"), word("text")].into_iter().filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join("\n\n");
    for (i, s) in r["steps"].as_array().into_iter().flatten().filter_map(Value::as_str).enumerate() {
        text.push_str(&format!("\n{}. {s}", i + 1));
    }
    let mut buttons = Vec::new();
    let what = word("what");
    for k in ["yes", "changes", "no"] {
        // A question is answered by its options, or in words with Enter.
        if matches!(what.as_str(), "approval" | "plan") && !word(k).is_empty() {
            buttons.push((word(k), json!({ "choice": k })));
        }
    }
    for (i, o) in r["options"].as_array().into_iter().flatten().enumerate().filter(|(_, o)| o["on"].as_bool() != Some(false)) {
        let (label, hint) = (o["label"].as_str().unwrap_or(""), o["hint"].as_str().unwrap_or(""));
        buttons.push((label.into(), json!({ "choice": "option", "i": i })));
        if !hint.is_empty() {
            text.push_str(&format!("\n- **{label}**: {hint}"));
        }
    }
    Wait { id: r["ask"].as_u64().unwrap_or(0), text, code: word("code"), buttons, field: what == "choice" || r["field"].as_bool().unwrap_or(false) && what != "plan", secret: r["secret"].as_bool().unwrap_or(false), what }
}

/// What the assistant wants to run, as a block that shows all of it: a tool's arguments
/// one a line, an id by the name of its thing (`name` knows them). The fence is longer
/// than any in the text, so nothing can close it early and hide.
pub fn shown(code: &str, name: impl Fn(&str, &str) -> Option<String>) -> String {
    let words = spelled(code, name);
    let run = words.split(|c| c != '~').map(str::len).max().unwrap_or(0);
    let fence = "~".repeat(run.max(2) + 1);
    format!("{fence}\n{words}\n{fence}")
}

/// The same, as plain words.
pub fn spelled(code: &str, name: impl Fn(&str, &str) -> Option<String>) -> String {
    let code = code.trim();
    let parts = code.split_once(' ').and_then(|(tool, a)| Some((tool, serde_json::from_str::<serde_json::Map<String, Value>>(a.trim()).ok()?)));
    match parts {
        Some((tool, args)) => {
            let app = tool.split('_').next().unwrap_or("");
            args.iter().fold(tool.to_string(), |out, (k, v)| {
                let v = v.as_str().map_or_else(|| v.to_string(), |v| if k.ends_with("id") { name(app, v).unwrap_or_else(|| v.into()) } else { v.into() });
                format!("{out}\n{k}: {v}")
            })
        }
        None => code.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talks() -> Talks {
        let mut t = Talks { view: Some("c1".into()), ..Default::default() };
        t.heard(json!({"is": "rows", "from": 0, "rows": [
            {"kind": "user", "text": "One?", "n": 4, "at": 9, "files": ["a.pdf"]},
            {"kind": "tool", "label": "Notes", "title": "Bread", "icon": "apps/notes"},
            {"kind": "assistant", "text": "It is $x^2$."},
        ]}));
        t.build();
        t
    }

    #[test]
    fn a_question_holds_all_that_came_of_it() {
        let t = talks();
        assert_eq!(t.turns.len(), 1);
        let a = &t.turns[0];
        assert_eq!((a.n, a.at, a.answer.as_str(), a.live), (4, 9, "It is x².", false));
        assert_eq!(a.steps.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["a.pdf", "Notes: Bread"]);
    }

    #[test]
    fn asked_then_written_then_finished() {
        let mut t = talks();
        t.ask("c1", "Two?", &[], "");
        assert!(t.busy() && t.turns[1].live && t.turns[1].n == 5);
        t.heard(json!({"is": "rows", "from": 3, "rows": [{"kind": "user", "text": "Two?", "n": 5, "files": []}]}));
        assert_eq!(t.heard(json!({"is": "live", "on": true, "step": "Writing", "reset": false, "add": "Ye"})), Some(Said::Text));
        t.heard(json!({"is": "live", "on": true, "step": "Writing", "reset": false, "add": "s"}));
        t.build();
        assert_eq!((t.turns.len(), t.turns[1].answer.as_str()), (2, "Yes"));
        t.heard(json!({"is": "rows", "from": 4, "rows": [{"kind": "assistant", "text": "Yes"}]}));
        assert_eq!(t.heard(json!({"is": "live", "on": false})), Some(Said::Ended));
        assert_eq!(t.heard(json!({"is": "live", "on": false})), None);
        t.build();
        assert_eq!((t.turns[1].answer.as_str(), t.busy()), ("Yes", false));
    }

    #[test]
    fn it_has_the_name_the_user_gave() {
        let mut t = talks();
        assert_eq!(t.called(), "Laura");
        t.heard(json!({"is": "chats", "name": "Ada"}));
        assert_eq!(t.called(), "Ada");
    }

    #[test]
    fn asked_while_it_writes() {
        let mut t = talks();
        t.heard(json!({"is": "live", "on": true, "step": "", "reset": false, "add": "More", "queued": []}));
        t.ask("c1", "And two?", &[], "");
        let seen = |t: &Talks| t.turns.iter().map(|t| (t.ask.clone(), t.answer.clone())).collect::<Vec<_>>();
        let want = vec![("One?".to_string(), "It is x².\n\nMore".to_string()), ("And two?".into(), String::new())];
        assert_eq!(seen(&t), want);
        t.heard(json!({"is": "live", "on": true, "step": "", "reset": false, "add": "", "queued": ["And two?"]}));
        t.build();
        assert_eq!(seen(&t), want);
        t.heard(json!({"is": "rows", "from": 3, "rows": [{"kind": "assistant", "text": "More"}, {"kind": "user", "text": "And two?", "n": 5}]}));
        t.heard(json!({"is": "live", "on": true, "step": "", "reset": true, "add": "Yes", "queued": []}));
        t.build();
        assert_eq!((seen(&t).len(), seen(&t)[1].1.as_str()), (2, "Yes"));
    }

    #[test]
    fn what_waits_has_its_buttons() {
        let mut t = talks();
        t.heard(json!({"is": "rows", "from": 3, "rows": [{"kind": "ask", "ask": 3, "what": "approval", "title": "Allow?", "code": "notes_delete", "yes": "Allow", "no": "Deny", "waits": true, "options": [], "steps": []}]}));
        t.build();
        let w = t.turns[0].wait.clone().unwrap();
        assert_eq!((w.id, w.code.as_str()), (3, "notes_delete"));
        assert_eq!(w.buttons.iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["Allow", "Deny"]);
        assert_eq!(w.buttons[0].1, json!({"choice": "yes"}));
    }

    #[test]
    fn what_waits_is_shown_whole() {
        let name = |app: &str, id: &str| (app == "notes" && id == "a1").then(|| "Buy bread".to_string());
        assert_eq!(shown(r#"notes_delete {"note_id":"a1"}"#, name), "~~~\nnotes_delete\nnote_id: Buy bread\n~~~");
        assert_eq!(shown(r#"notes_delete {"note_id":"zz"}"#, name), "~~~\nnotes_delete\nnote_id: zz\n~~~");
        assert_eq!(shown("rm -r x\n~~~~\ny", name), "~~~~~\nrm -r x\n~~~~\ny\n~~~~~");
    }
}
