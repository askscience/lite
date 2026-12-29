//! Conversations on disk: one JSON file per chat in
//! `~/.local/share/lite/chat/<id>.json` and a small list in `chats.json` for the
//! history (title, preview, time), so opening the list reads one file. JSON and
//! not SQLite: nothing to link, nothing to keep open, a chat is read only when
//! it is opened.
//!
//! A chat keeps two things: its rows, what the user sees, in visual order
//! (user, assistant, note, approval, tool, ask, error), and its log, the
//! messages the model reads (with tool calls and results), so the next turn
//! resends the same beginning and a provider's prompt cache keeps working.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    User,
    Assistant,
    /// A note for the model only, never shown (a stopped turn).
    Note,
    Approval,
    Tool,
    Ask,
    /// An error shown in the chat; never sent to the model.
    Error,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::User => "user",
            Kind::Assistant => "assistant",
            Kind::Note => "system",
            Kind::Approval => "approval",
            Kind::Tool => "tool",
            Kind::Ask => "ask",
            Kind::Error => "error",
        }
    }

    fn from_name(s: &str) -> Option<Kind> {
        Some(match s {
            "user" => Kind::User,
            "assistant" => Kind::Assistant,
            "system" => Kind::Note,
            "approval" => Kind::Approval,
            "tool" => Kind::Tool,
            "ask" => Kind::Ask,
            "error" => Kind::Error,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub kind: Kind,
    pub text: String,
    /// A tool call's record, or a card's question and outcome.
    pub data: Value,
    /// The model's reasoning before an answer.
    pub thinking: String,
    /// An answer the user stopped.
    pub stopped: bool,
}

impl Row {
    pub fn new(kind: Kind, text: impl Into<String>) -> Row {
        Row { kind, text: text.into(), data: Value::Null, thinking: String::new(), stopped: false }
    }

    pub fn with_data(kind: Kind, data: Value) -> Row {
        Row { data, ..Row::new(kind, "") }
    }

    /// What it says, else the names of its files.
    fn words(&self) -> String {
        if !self.text.trim().is_empty() {
            return self.text.clone();
        }
        crate::attach::paths(&self.data).iter().map(|p| crate::attach::name(p)).collect::<Vec<_>>().join(", ")
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut v = json!({ "role": self.kind.name() });
        if !self.text.is_empty() {
            v["text"] = json!(self.text);
        }
        if !self.data.is_null() {
            v["data"] = self.data.clone();
        }
        if !self.thinking.is_empty() {
            v["thinking"] = json!(self.thinking);
        }
        if self.stopped {
            v["stopped"] = json!(true);
        }
        v
    }

    pub(crate) fn from_json(v: &Value) -> Option<Row> {
        Some(Row {
            kind: Kind::from_name(v.get("role")?.as_str()?)?,
            text: v.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
            data: v.get("data").cloned().unwrap_or(Value::Null),
            thinking: v.get("thinking").and_then(Value::as_str).unwrap_or("").to_string(),
            stopped: v.get("stopped").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct Conversation {
    /// Empty until the first message is saved.
    pub id: String,
    pub title: String,
    pub created: u64,
    pub updated: u64,
    pub rows: Vec<Row>,
    pub log: Vec<Value>,
    pub summary: String,
    /// The apps whose tools the model loaded, in order.
    pub apps: Vec<String>,
    /// "Allow for this chat": destructive tools run without asking.
    /// The tools allowed for this chat. (Chats of before kept `allow_all`, for every
    /// tool: they ask again.)
    pub allowed: Vec<String>,
}

/// One chat in the history list.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub preview: String,
    /// The apps it used, by name.
    pub apps: Vec<String>,
    pub updated: u64,
}

impl Entry {
    /// What stands under its title: the apps it used, else the last thing said.
    pub fn small(&self) -> String {
        if self.apps.is_empty() { self.preview.clone() } else { self.apps.join(", ") }
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".local/share"))
}

pub fn dir() -> PathBuf {
    data_home().join("lite/chat")
}

fn chat_path(id: &str) -> PathBuf {
    dir().join(format!("{id}.json"))
}

fn list_path() -> PathBuf {
    dir().join("chats.json")
}

/// Writes through a private temporary file and a rename.
pub fn write_private(path: &Path, data: &[u8]) -> bool {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = path.with_extension("tmp");
    let ok = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).and_then(|mut f| f.write_all(data));
    ok.is_ok() && std::fs::rename(&tmp, path).is_ok()
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

impl Conversation {
    pub fn is_empty(&self) -> bool {
        self.rows.iter().all(|r| r.kind == Kind::Note)
    }

    /// The preview in the list: the last thing said.
    pub fn preview(&self) -> String {
        let last = self.rows.iter().rev().filter(|r| matches!(r.kind, Kind::User | Kind::Assistant)).map(Row::words).find(|w| !w.trim().is_empty());
        let s = last.unwrap_or_default();
        let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
        one.chars().take(90).collect()
    }

    /// The names of the apps it used, in order.
    pub fn used(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        // Who drew a picture is not an app.
        for l in self.rows.iter().filter(|r| r.kind == Kind::Tool && !r.data["drawn"].is_array()).filter_map(|r| r.data["app_label"].as_str()) {
            if !l.is_empty() && !out.iter().any(|o| o == l) {
                out.push(l.to_string());
            }
        }
        out.truncate(4);
        out
    }

    /// The title, else the start of the first message (LiteAura's fallback).
    pub fn shown_title(&self) -> String {
        if !self.title.trim().is_empty() {
            return self.title.clone();
        }
        let first = self.rows.iter().find(|r| r.kind == Kind::User).map(Row::words).unwrap_or_default();
        let one: String = first.split_whitespace().collect::<Vec<_>>().join(" ");
        if one.chars().count() > 48 {
            format!("{}…", one.chars().take(47).collect::<String>().trim_end())
        } else {
            one
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "version": 1,
            "id": self.id,
            "title": self.title,
            "created": self.created,
            "updated": self.updated,
            "summary": self.summary,
            "apps": self.apps,
            "allowed": self.allowed,
            "rows": self.rows.iter().map(Row::to_json).collect::<Vec<_>>(),
            "log": self.log,
        })
    }

    fn from_json(v: &Value) -> Option<Conversation> {
        Some(Conversation {
            id: v.get("id")?.as_str()?.to_string(),
            title: v.get("title").and_then(Value::as_str).unwrap_or("").to_string(),
            created: v.get("created").and_then(Value::as_u64).unwrap_or(0),
            updated: v.get("updated").and_then(Value::as_u64).unwrap_or(0),
            summary: v.get("summary").and_then(Value::as_str).unwrap_or("").to_string(),
            apps: v.get("apps").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default(),
            allowed: v.get("allowed").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default(),
            rows: v.get("rows").and_then(Value::as_array).map(|a| a.iter().filter_map(Row::from_json).collect()).unwrap_or_default(),
            log: v.get("log").and_then(Value::as_array).cloned().unwrap_or_default(),
        })
    }

    /// Saves the chat and its line in the list. A chat with nothing said is not saved.
    pub fn save(&mut self) {
        if self.is_empty() {
            return;
        }
        let t = now();
        if self.id.is_empty() {
            self.id = new_id();
            self.created = t;
        }
        self.updated = t;
        let data = serde_json::to_vec(&self.to_json()).unwrap_or_default();
        write_private(&chat_path(&self.id), &data);
        let mut list = list();
        list.retain(|e| e.id != self.id);
        list.insert(0, Entry { id: self.id.clone(), title: self.shown_title(), preview: self.preview(), apps: self.used(), updated: self.updated });
        save_list(&list);
    }
}

fn new_id() -> String {
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    format!("c{ms:x}")
}

pub fn load(id: &str) -> Option<Conversation> {
    if !valid_id(id) {
        return None;
    }
    let data = std::fs::read(chat_path(id)).ok()?;
    Conversation::from_json(&serde_json::from_slice(&data).ok()?)
}

/// The history, newest first.
pub fn list() -> Vec<Entry> {
    let Ok(data) = std::fs::read(list_path()) else { return Vec::new() };
    let Ok(Value::Array(items)) = serde_json::from_slice::<Value>(&data) else { return Vec::new() };
    let mut v: Vec<Entry> = items
        .iter()
        .filter_map(|e| {
            Some(Entry {
                id: e.get("id")?.as_str()?.to_string(),
                title: e.get("title").and_then(Value::as_str).unwrap_or("").to_string(),
                preview: e.get("preview").and_then(Value::as_str).unwrap_or("").to_string(),
                apps: e.get("apps").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default(),
                updated: e.get("updated").and_then(Value::as_u64).unwrap_or(0),
            })
        })
        .collect();
    v.sort_by_key(|e| std::cmp::Reverse(e.updated));
    v
}

fn save_list(list: &[Entry]) {
    let items: Vec<Value> = list.iter().map(|e| json!({"id": e.id, "title": e.title, "preview": e.preview, "apps": e.apps, "updated": e.updated})).collect();
    write_private(&list_path(), &serde_json::to_vec(&items).unwrap_or_default());
}

/// Gives a chat another name; it stays where it is in the list.
pub fn rename(id: &str, title: &str) {
    let Some(mut c) = load(id) else { return };
    c.title = title.to_string();
    write_private(&chat_path(id), &serde_json::to_vec(&c.to_json()).unwrap_or_default());
    let mut l = list();
    l.iter_mut().filter(|e| e.id == id).for_each(|e| e.title = title.to_string());
    save_list(&l);
}

pub fn delete(id: &str) {
    if valid_id(id) {
        let _ = std::fs::remove_file(chat_path(id));
    }
    let mut l = list();
    l.retain(|e| e.id != id);
    save_list(&l);
}

/// The single conversation the chat kept before it had a history
/// (`~/.local/share/lite/chat.json`), as the first chat of the history. The
/// old file is renamed, not deleted.
pub fn migrate() -> Option<Conversation> {
    let old = data_home().join("lite/chat.json");
    let data = std::fs::read(&old).ok()?;
    let Value::Array(items) = serde_json::from_slice::<Value>(&data).ok()? else { return None };
    let mut c = Conversation::default();
    for m in &items {
        let role = m.get("role").and_then(Value::as_str).unwrap_or("");
        let text = m.get("content").and_then(Value::as_str).unwrap_or("");
        let kind = match role {
            "user" => Kind::User,
            "assistant" => Kind::Assistant,
            _ => continue,
        };
        if text.is_empty() {
            continue;
        }
        c.rows.push(Row::new(kind, text));
        c.log.push(json!({"role": role, "content": text}));
    }
    let _ = std::fs::rename(&old, old.with_extension("json.migrated"));
    if c.is_empty() {
        return None;
    }
    c.save();
    Some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_round_trip() {
        let mut r = Row::with_data(Kind::Tool, json!({"action": "notes_create"}));
        r.stopped = true;
        r.thinking = "hm".into();
        assert_eq!(Row::from_json(&r.to_json()), Some(r));
        let c = Conversation { id: "c1".into(), rows: vec![Row::new(Kind::User, "Write a note that says hello there, it is a fine day today")], ..Default::default() };
        let back = Conversation::from_json(&c.to_json()).unwrap();
        assert_eq!(back.rows, c.rows);
        assert_eq!(c.shown_title(), "Write a note that says hello there, it is a fin…");
        assert!(valid_id("c18f") && !valid_id("../x") && !valid_id(""));
    }
}
