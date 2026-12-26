//! The assistant's setup: what LiteAura keeps in its user preferences
//! (`ai.provider`, `ai.openai_*`, `ai.ollama_model`, the name, AI on or off,
//! the thinking level, the model for summaries) and its saved setups
//! (`ai_profiles`), in one file, `~/.config/lite/ai.json`, mode 0600 because
//! it holds API keys.
//!
//! Settings › Assistant and the chat both read and write it. Every write is a
//! read-modify-write of the file ([`update`]), so one program's change never
//! undoes the other's. A key is never printed: [`Config`], [`Profile`] and
//! [`Endpoint`] print `***` for it in `{:?}`.
//!
//! The first time it is read on a machine where the chat already had an
//! endpoint (`~/.config/lite/chat.conf`: `base_url`, `api_key`, `model`,
//! `name`, `think`), that setup is imported once ([`import_chat_conf`]), so a
//! working chat keeps working unchanged.

use std::path::Path;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::paths;

/// The thinking levels, as LiteAura's `THINK_LEVELS`.
pub const THINK_LEVELS: [&str; 4] = ["off", "low", "medium", "high"];
/// The idle times offered, in minutes (0: never), as LiteAura's `IDLE`.
pub const IDLE: [u32; 5] = [0, 5, 10, 30, 60];
/// Where Ollama answers unless the user says otherwise.
pub const OLLAMA_URL: &str = "http://127.0.0.1:11434";

/// A saved setup, as LiteAura's `ai_profiles` row.
#[derive(Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// `openai`, or `ollama`.
    pub provider: String,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    /// The window fixed by hand, 0 = ask the server.
    pub context_tokens: i64,
    /// For a server on this machine: how to start and stop it.
    pub start_command: String,
    pub stop_command: String,
}

impl std::fmt::Debug for Profile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Profile")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("provider", &self.provider)
            .field("base_url", &self.base_url)
            .field("api_key", &redact(&self.api_key))
            .field("model", &self.model)
            .field("context_tokens", &self.context_tokens)
            .field("start_command", &self.start_command)
            .field("stop_command", &self.stop_command)
            .finish()
    }
}

pub(crate) fn redact(key: &str) -> &'static str {
    if key.is_empty() {
        ""
    } else {
        "***"
    }
}

/// Everything Settings › Assistant sets.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Off is LiteAura's "No slop": no chat, no agent, no voice.
    pub enabled: bool,
    /// The assistant's name ("Hey, …").
    pub name: String,
    /// `openai`, or `ollama` (an empty provider is Ollama, as in LiteAura).
    pub provider: String,
    pub ollama_model: String,
    pub openai_base_url: String,
    pub openai_api_key: String,
    pub openai_model: String,
    /// One of [`THINK_LEVELS`].
    pub think_level: String,
    /// The last level that was not off (the chat's brain button turns it back on).
    pub think_last: String,
    /// The model long chats are summarized with: a saved setup and one of its
    /// models; empty = the chat's own model.
    pub summary_profile: String,
    pub summary_model: String,
    /// Where Ollama answers.
    pub ollama_url: String,
    /// Minutes a local server may sit unused before it is stopped (0: never),
    /// one time for every local model, as in LiteAura.
    pub idle_minutes: u32,
    pub profiles: Vec<Profile>,
    /// Who writes songs ([`crate::music`]): nobody until the user picks one.
    pub music: crate::music::Music,
    /// Who draws pictures ([`crate::image`]): nobody until the user picks one.
    pub images: crate::image::Images,
    /// What a newer version keeps here, handed on untouched.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            enabled: true,
            name: String::new(),
            provider: "ollama".into(),
            ollama_model: String::new(),
            openai_base_url: String::new(),
            openai_api_key: String::new(),
            openai_model: String::new(),
            think_level: "medium".into(),
            think_last: "medium".into(),
            summary_profile: String::new(),
            summary_model: String::new(),
            ollama_url: OLLAMA_URL.into(),
            idle_minutes: 10,
            profiles: Vec::new(),
            music: Default::default(),
            images: Default::default(),
            extra: Default::default(),
        }
    }
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("enabled", &self.enabled)
            .field("name", &self.name)
            .field("provider", &self.provider)
            .field("ollama_model", &self.ollama_model)
            .field("openai_base_url", &self.openai_base_url)
            .field("openai_api_key", &redact(&self.openai_api_key))
            .field("openai_model", &self.openai_model)
            .field("think_level", &self.think_level)
            .field("summary_profile", &self.summary_profile)
            .field("summary_model", &self.summary_model)
            .field("ollama_url", &self.ollama_url)
            .field("idle_minutes", &self.idle_minutes)
            .field("profiles", &self.profiles)
            .field("music", &self.music)
            .field("images", &self.images)
            .finish()
    }
}

/// Where a request goes: an OpenAI-compatible base URL (up to and including
/// `/v1`, no trailing slash), its key and the model.
#[derive(Clone, PartialEq, Default)]
pub struct Endpoint {
    pub base: String,
    pub key: String,
    pub model: String,
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint").field("base", &self.base).field("key", &redact(&self.key)).field("model", &self.model).finish()
    }
}

/// A base URL without spaces and trailing slashes.
pub fn trim_base(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

impl Config {
    /// The settings file, or the chat's old setup imported once, or the defaults.
    pub fn load() -> Config {
        let path = paths::config_file();
        if let Some(c) = Config::load_from(&path) {
            return c;
        }
        if !path.exists() {
            if let Some(c) = import_chat_conf(&paths::chat_conf()) {
                // Kept even when it cannot be written now: the next load imports again.
                let _ = c.save_to(&path);
                return c;
            }
        }
        Config::default()
    }

    /// The file at `path`; `None` when it is missing or unreadable.
    pub fn load_from(path: &Path) -> Option<Config> {
        let bytes = std::fs::read(path).ok()?;
        let mut c: Config = serde_json::from_slice(&bytes).ok()?;
        c.tidy();
        Some(c)
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&paths::config_file())
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        paths::write_private(path, &json)
    }

    /// Values a hand-edited file may have wrong.
    fn tidy(&mut self) {
        if !THINK_LEVELS.contains(&self.think_level.as_str()) {
            self.think_level = "medium".into();
        }
        if !THINK_LEVELS[1..].contains(&self.think_last.as_str()) {
            self.think_last = "medium".into();
        }
        if self.ollama_url.trim().is_empty() {
            self.ollama_url = OLLAMA_URL.into();
        }
        self.idle_minutes = self.idle_minutes.min(24 * 60);
    }

    /// The provider is an OpenAI-compatible endpoint (else Ollama).
    pub fn is_openai(&self) -> bool {
        self.provider == "openai"
    }

    /// Ollama's own URL, no trailing slash.
    pub fn ollama_base(&self) -> String {
        trim_base(&self.ollama_url)
    }

    /// Ollama's OpenAI-compatible API, which is what the chat talks to.
    pub fn ollama_v1(&self) -> String {
        format!("{}/v1", self.ollama_base())
    }

    /// The model in use for the provider in use.
    pub fn model(&self) -> &str {
        if self.is_openai() {
            self.openai_model.trim()
        } else {
            self.ollama_model.trim()
        }
    }

    /// Picks the model for the provider in use.
    pub fn set_model(&mut self, model: &str) {
        let m = model.trim().to_string();
        if self.is_openai() {
            self.openai_model = m;
        } else {
            self.ollama_model = m;
        }
    }

    /// Where the chat sends its requests.
    pub fn endpoint(&self) -> Endpoint {
        if self.is_openai() {
            Endpoint { base: trim_base(&self.openai_base_url), key: self.openai_api_key.trim().to_string(), model: self.openai_model.trim().to_string() }
        } else {
            Endpoint { base: self.ollama_v1(), key: String::new(), model: self.ollama_model.trim().to_string() }
        }
    }

    /// The assistant is on and has an endpoint and a model.
    pub fn ready(&self) -> bool {
        let ep = self.endpoint();
        self.enabled && !ep.base.is_empty() && !ep.model.is_empty()
    }

    /// Thinking is asked for (any level but off).
    pub fn thinking(&self) -> bool {
        self.think_level != "off"
    }

    pub fn set_think_level(&mut self, level: &str) {
        if !THINK_LEVELS.contains(&level) {
            return;
        }
        self.think_level = level.to_string();
        if level != "off" {
            self.think_last = level.to_string();
        }
    }

    /// The chat's brain button: off, or back to the last level (medium the
    /// first time), as LiteAura's `setThinkOn`.
    pub fn set_thinking(&mut self, on: bool) {
        if on {
            let last = if THINK_LEVELS[1..].contains(&self.think_last.as_str()) { self.think_last.clone() } else { "medium".into() };
            self.think_level = last;
        } else {
            if self.think_level != "off" {
                self.think_last = self.think_level.clone();
            }
            self.think_level = "off".into();
        }
    }

    /// Where summaries go: the saved setup and model chosen for them, when
    /// they still exist; `None` = the chat's own endpoint.
    pub fn summary_endpoint(&self) -> Option<Endpoint> {
        if self.summary_profile.is_empty() {
            return None;
        }
        let p = self.profiles.iter().find(|p| p.id == self.summary_profile)?;
        let model = if self.summary_model.trim().is_empty() { p.model.trim() } else { self.summary_model.trim() };
        Some(if p.provider == "openai" {
            Endpoint { base: trim_base(&p.base_url), key: p.api_key.trim().to_string(), model: model.to_string() }
        } else {
            Endpoint { base: self.ollama_v1(), key: String::new(), model: model.to_string() }
        })
    }
}

/// True when the settings file exists (the chat then keeps no endpoint of its own).
pub fn exists() -> bool {
    paths::config_file().is_file()
}

/// Loads the settings, changes them with `f` and saves them: the one way to
/// write, so two programs never undo each other's changes.
pub fn update<T>(f: impl FnOnce(&mut Config) -> T) -> std::io::Result<(Config, T)> {
    let mut c = Config::load();
    let out = f(&mut c);
    c.save()?;
    Ok((c, out))
}

/// The chat's setup before lite-ai (`chat.conf`, `key=value` lines), as
/// settings; `None` when it held no endpoint.
pub fn import_chat_conf(path: &Path) -> Option<Config> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut c = Config::default();
    let mut base = String::new();
    let mut think = None;
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim().to_string();
        match k.trim() {
            "base_url" => base = v,
            "api_key" => c.openai_api_key = v,
            "model" => c.openai_model = v,
            "name" => c.name = v,
            "think" => think = Some(v == "1"),
            _ => {}
        }
    }
    if base.is_empty() && c.openai_api_key.is_empty() && c.openai_model.is_empty() {
        return None;
    }
    c.provider = "openai".into();
    // The chat offered OpenAI's URL as its default.
    c.openai_base_url = if base.is_empty() { "https://api.openai.com/v1".into() } else { base };
    if let Some(on) = think {
        c.set_thinking(on);
    }
    Some(c)
}

/// Notices changes of the settings file made by another program.
#[derive(Default)]
pub struct Watch {
    seen: Option<SystemTime>,
    primed: bool,
}

impl Watch {
    /// True the first time and whenever the file changed since the last call.
    pub fn changed(&mut self) -> bool {
        let now = std::fs::metadata(paths::config_file()).and_then(|m| m.modified()).ok();
        let changed = !self.primed || now != self.seen;
        self.primed = true;
        self.seen = now;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chat_setup_is_imported_once_and_keeps_its_key_private() {
        let dir = tempfile::tempdir().unwrap();
        let chat = dir.path().join("chat.conf");
        std::fs::write(&chat, "base_url=https://api.deepseek.com/v1\napi_key=sk-secret\nmodel=deepseek-chat\nname=Lipu\nthink=0\ndetached=1\ncurrent=abc\n").unwrap();
        let c = import_chat_conf(&chat).unwrap();
        assert!(c.is_openai());
        assert_eq!(c.endpoint(), Endpoint { base: "https://api.deepseek.com/v1".into(), key: "sk-secret".into(), model: "deepseek-chat".into() });
        assert_eq!(c.name, "Lipu");
        assert_eq!(c.think_level, "off");
        assert!(c.ready());
        // Nothing prints the key.
        assert!(!format!("{c:?}").contains("sk-secret"));
        assert!(!format!("{:?}", c.endpoint()).contains("sk-secret"));
        // Saved for the owner only.
        let file = dir.path().join("ai.json");
        c.save_to(&file).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(Config::load_from(&file).unwrap(), c);
        // A chat.conf with only window state has nothing to import.
        std::fs::write(&chat, "detached=0\ncurrent=x\n").unwrap();
        assert!(import_chat_conf(&chat).is_none());
    }

    #[test]
    fn thinking_remembers_its_last_level() {
        let mut c = Config::default();
        assert!(c.thinking());
        c.set_think_level("high");
        c.set_thinking(false);
        assert_eq!(c.think_level, "off");
        c.set_thinking(true);
        assert_eq!(c.think_level, "high");
        c.set_think_level("nonsense");
        assert_eq!(c.think_level, "high");
    }

    #[test]
    fn ollama_goes_through_its_openai_api() {
        let c = Config { ollama_url: "http://127.0.0.1:11434/".into(), ollama_model: "qwen3:8b".into(), ..Config::default() };
        assert_eq!(c.endpoint(), Endpoint { base: "http://127.0.0.1:11434/v1".into(), key: String::new(), model: "qwen3:8b".into() });
        let mut off = c.clone();
        off.enabled = false;
        assert!(c.ready() && !off.ready());
    }

    #[test]
    fn a_broken_file_is_tidied() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ai.json");
        std::fs::write(&file, r#"{"think_level":"max","ollama_url":"","idle_minutes":99999}"#).unwrap();
        let c = Config::load_from(&file).unwrap();
        assert_eq!((c.think_level.as_str(), c.ollama_url.as_str(), c.idle_minutes), ("medium", OLLAMA_URL, 1440));
        assert!(c.enabled);
    }
}
