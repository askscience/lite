//! Chat settings (~/.config/lite/chat.conf, mode 0600 because it holds the API
//! key). Conversations are kept apart, in store.rs.

use std::path::PathBuf;

use crate::net::Endpoint;

pub const DEFAULT_BASE: &str = "https://api.openai.com/v1";

#[derive(Clone, PartialEq, Default, Debug)]
pub struct Conf {
    /// OpenAI-compatible base URL, up to and including `/v1`.
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    /// The assistant's name (the AI button menu's heading); empty: none.
    pub name: String,
    /// Thinking asked for (the service may not have it).
    pub think: bool,
    /// The panel was last used as a separate window.
    pub detached: bool,
    /// The chat that is open (its id in the history).
    pub current: String,
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()))
}

fn conf_path() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"))
        .join("lite/chat.conf")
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
                    "name" => c.name = v,
                    "think" => c.think = v == "1",
                    "detached" => c.detached = v == "1",
                    "current" => c.current = v,
                    _ => {}
                }
            }
        }
        c
    }

    pub fn save(&self) {
        let b = |v: bool| if v { 1 } else { 0 };
        let one = |s: &str| s.trim().replace(['\n', '\r'], " ");
        let s = format!(
            "base_url={}\napi_key={}\nmodel={}\nname={}\nthink={}\ndetached={}\ncurrent={}\n",
            one(&self.base_url),
            one(&self.api_key),
            one(&self.model),
            one(&self.name),
            b(self.think),
            b(self.detached),
            one(&self.current)
        );
        crate::store::write_private(&conf_path(), s.as_bytes());
    }

    /// Base URL without a trailing slash.
    pub fn base(&self) -> String {
        self.base_url.trim().trim_end_matches('/').to_string()
    }

    pub fn ready(&self) -> bool {
        !self.base().is_empty() && !self.model.trim().is_empty()
    }

    pub fn endpoint(&self) -> Endpoint {
        Endpoint { base: self.base(), key: self.api_key.trim().to_string(), model: self.model.trim().to_string() }
    }
}
