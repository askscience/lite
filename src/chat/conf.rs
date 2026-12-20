//! Chat configuration (~/.config/aura-lite/chat.conf, mode 0600 because it holds the
//! API key) and the saved conversation (~/.local/share/aura-lite/chat.json).

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

use serde_json::{json, Value};

pub const DEFAULT_BASE: &str = "https://api.openai.com/v1";

#[derive(Clone, PartialEq, Default)]
pub struct Conf {
    /// OpenAI-compatible base URL, up to and including `/v1`.
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    /// The panel was last used as a separate window.
    pub detached: bool,
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()))
}

fn conf_path() -> PathBuf {
    std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home().join(".config"))
        .join("aura-lite/chat.conf")
}

fn history_path() -> PathBuf {
    std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home().join(".local/share"))
        .join("aura-lite/chat.json")
}

/// Writes `data` to `path` through a private temporary file and a rename.
fn write_private(path: &PathBuf, data: &[u8]) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("tmp");
    let ok = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(data));
    if ok.is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

impl Conf {
    pub fn load() -> Conf {
        let mut c = Conf { base_url: DEFAULT_BASE.into(), ..Default::default() };
        if let Ok(s) = std::fs::read_to_string(conf_path()) {
            for line in s.lines() {
                let Some((k, v)) = line.split_once('=') else { continue };
                let v = v.trim().to_string();
                match k.trim() {
                    "base_url" if !v.is_empty() => c.base_url = v,
                    "api_key" => c.api_key = v,
                    "model" => c.model = v,
                    "detached" => c.detached = v == "1",
                    _ => {}
                }
            }
        }
        c
    }

    pub fn save(&self) {
        let s = format!(
            "base_url={}\napi_key={}\nmodel={}\ndetached={}\n",
            self.base_url.trim(),
            self.api_key.trim(),
            self.model.trim(),
            if self.detached { 1 } else { 0 }
        );
        write_private(&conf_path(), s.as_bytes());
    }

    /// Base URL without a trailing slash.
    pub fn base(&self) -> String {
        self.base_url.trim().trim_end_matches('/').to_string()
    }

    pub fn ready(&self) -> bool {
        !self.base().is_empty() && !self.model.trim().is_empty()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    User,
    Assistant,
    /// An error shown in the conversation; never sent to the API.
    Error,
}

#[derive(Clone)]
pub struct Msg {
    pub role: Role,
    pub content: String,
}

pub fn load_history() -> Vec<Msg> {
    let Ok(s) = std::fs::read_to_string(history_path()) else { return Vec::new() };
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&s) else { return Vec::new() };
    items
        .iter()
        .filter_map(|m| {
            let role = match m.get("role")?.as_str()? {
                "user" => Role::User,
                "assistant" => Role::Assistant,
                _ => return None,
            };
            Some(Msg { role, content: m.get("content")?.as_str()?.to_string() })
        })
        .collect()
}

pub fn save_history(msgs: &[Msg]) {
    let items: Vec<Value> = msgs
        .iter()
        .filter(|m| m.role != Role::Error && !m.content.is_empty())
        .map(|m| json!({ "role": if m.role == Role::User { "user" } else { "assistant" }, "content": m.content }))
        .collect();
    write_private(&history_path(), serde_json::to_string(&items).unwrap_or_default().as_bytes());
}
