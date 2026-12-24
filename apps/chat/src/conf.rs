//! Chat settings. The service, model, name and thinking are the assistant's
//! settings shared with Settings › Assistant (`lite_ai::Config`,
//! `~/.config/lite/ai.json`, mode 0600 because it holds the API key); the
//! first time, `lite_ai` imports them from the chat's old
//! `~/.config/lite/chat.conf`. The chat's own state (window or dock, the
//! chat that is open) stays in chat.conf. Conversations are kept apart, in
//! store.rs.

use std::path::PathBuf;

use crate::agent::Think;
use crate::net::Endpoint;

#[derive(Clone, PartialEq, Default, Debug)]
pub struct Conf {
    /// OpenAI-compatible base URL, up to and including `/v1` (Ollama's
    /// `/v1` when Ollama is the provider).
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    /// The assistant's name (the assistant menu's heading); empty: none.
    pub name: String,
    /// Thinking asked for (the service may not have it).
    pub think: bool,
    /// The thinking level (`lite_ai::config::THINK_LEVELS`).
    pub think_level: String,
    /// AI on (Settings › Assistant's switch).
    pub enabled: bool,
    /// The context window a saved setup fixes for this model (0: none).
    pub fixed_context: usize,
    /// The panel was last used as a separate window.
    pub detached: bool,
    /// The chat that is open (its id in the history).
    pub current: String,
    /// The saved setup and model picked in the chat (LiteAura's chat model
    /// selector); empty: the setup chosen in Settings.
    pub choice: (String, String),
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
        let mut c = Conf::default();
        if let Ok(s) = std::fs::read_to_string(conf_path()) {
            c.read_own(&s);
        }
        // The shared settings (imported from this chat.conf the first time).
        c.apply(&lite_ai::Config::load());
        c
    }

    /// The chat's own lines of chat.conf.
    fn read_own(&mut self, s: &str) {
        for line in s.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = v.trim().to_string();
            match k.trim() {
                "detached" => self.detached = v == "1",
                "current" => self.current = v,
                "ai_profile" => self.choice.0 = v,
                "ai_model" => self.choice.1 = v,
                _ => {}
            }
        }
    }

    /// Takes the assistant's settings.
    pub fn apply(&mut self, ai: &lite_ai::Config) {
        // The chat's own pick, over the setup of Settings (while it exists).
        let mut chosen = ai.clone();
        if !self.choice.0.is_empty() && lite_ai::profiles::apply(&mut chosen, &self.choice.0).is_ok() {
            chosen.set_model(&self.choice.1);
        } else {
            chosen = ai.clone();
        }
        let ai = &chosen;
        let ep = ai.endpoint();
        self.fixed_context = lite_ai::profiles::fixed_context(ai, &ep.base, &ep.model);
        self.base_url = ep.base;
        self.api_key = ep.key;
        self.model = ep.model;
        self.name = ai.name.trim().to_string();
        self.think = ai.thinking();
        self.think_level = ai.think_level.clone();
        self.enabled = ai.enabled;
    }

    /// Reads the assistant's settings again (Settings › Assistant changed
    /// them); true when something changed.
    pub fn reload(&mut self) -> bool {
        let old = self.clone();
        self.apply(&lite_ai::Config::load());
        *self != old
    }

    /// Writes the chat's own state. The assistant's settings live in
    /// `lite_ai`'s file; the old fields stay in chat.conf only while that
    /// file could not be written, so nothing is ever lost.
    pub fn save(&self) {
        let s = self.render(!lite_ai::config::exists());
        crate::store::write_private(&conf_path(), s.as_bytes());
    }

    /// chat.conf's text; `legacy`: with the service fields too.
    fn render(&self, legacy: bool) -> String {
        let b = |v: bool| if v { 1 } else { 0 };
        let one = |s: &str| s.trim().replace(['\n', '\r'], " ");
        let mut s = format!("detached={}\ncurrent={}\n", b(self.detached), one(&self.current));
        if !self.choice.0.is_empty() {
            s.push_str(&format!("ai_profile={}\nai_model={}\n", one(&self.choice.0), one(&self.choice.1)));
        }
        if legacy {
            s.push_str(&format!(
                "base_url={}\napi_key={}\nmodel={}\nname={}\nthink={}\n",
                one(&self.base_url),
                one(&self.api_key),
                one(&self.model),
                one(&self.name),
                b(self.think)
            ));
        }
        s
    }

    /// Changes the assistant's settings (shared with Settings) and reads them back.
    fn update(&mut self, f: impl FnOnce(&mut lite_ai::Config)) {
        match lite_ai::config::update(f) {
            Ok((ai, ())) => self.apply(&ai),
            Err(e) => eprintln!("lite-chat: {}: {e}", lite_ai::paths::config_file().display()),
        }
    }

    pub fn set_model(&mut self, model: &str) {
        self.update(|c| c.set_model(model));
    }

    /// Takes the chat's pick: a saved setup's model, or (no setup) a model of
    /// the service Settings chose, which changes it there.
    pub fn choose(&mut self, profile: &str, model: &str) {
        if profile.is_empty() {
            self.choice = Default::default();
            self.set_model(model);
        } else {
            self.choice = (profile.into(), model.into());
            self.apply(&lite_ai::Config::load());
        }
        self.save();
    }

    pub fn set_thinking(&mut self, on: bool) {
        self.update(|c| c.set_thinking(on));
    }

    /// The chat's own service form (used when Settings is not installed): an
    /// OpenAI-compatible endpoint. `key`: `None` keeps the one saved.
    pub fn set_service(&mut self, base: &str, key: Option<&str>, model: &str, name: &str) {
        self.update(|c| {
            c.provider = "openai".into();
            c.openai_base_url = base.trim().to_string();
            if let Some(k) = key {
                c.openai_api_key = k.trim().to_string();
            }
            c.openai_model = model.trim().to_string();
            c.name = name.trim().chars().take(32).collect();
        });
    }

    /// Base URL without a trailing slash.
    pub fn base(&self) -> String {
        self.base_url.trim().trim_end_matches('/').to_string()
    }

    pub fn ready(&self) -> bool {
        self.enabled && !self.base().is_empty() && !self.model.trim().is_empty()
    }

    pub fn endpoint(&self) -> Endpoint {
        Endpoint { base: self.base(), key: self.api_key.trim().to_string(), model: self.model.trim().to_string() }
    }

    /// What the requests ask for: the chosen level, or off.
    pub fn think_mode(&self) -> Think {
        if self.think {
            Think::of_level(&self.think_level)
        } else {
            Think::Off
        }
    }

    /// The context window for the model: a saved setup's, else known or default.
    pub fn limit(&self) -> usize {
        lite_ai::context::limit(self.fixed_context, None, self.model.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deepseek() -> lite_ai::Config {
        lite_ai::Config {
            provider: "openai".into(),
            openai_base_url: "https://api.deepseek.com/v1/".into(),
            openai_api_key: "sk-secret".into(),
            openai_model: "deepseek-chat".into(),
            name: "Ada".into(),
            ..Default::default()
        }
    }

    #[test]
    fn takes_the_shared_settings() {
        let mut c = Conf::default();
        c.read_own("base_url=https://old/v1\napi_key=old\ndetached=1\ncurrent=c42\n");
        c.apply(&deepseek());
        assert_eq!((c.base(), c.model.as_str(), c.name.as_str(), c.detached, c.current.as_str()), ("https://api.deepseek.com/v1".to_string(), "deepseek-chat", "Ada", true, "c42"));
        assert_eq!(c.api_key, "sk-secret");
        assert!(c.ready());
        assert_eq!(c.think_mode(), Think::On);
        assert_eq!(c.limit(), 1_000_000);

        let mut ai = deepseek();
        ai.set_think_level("high");
        c.apply(&ai);
        assert_eq!(c.think_mode(), Think::High);
        ai.set_thinking(false);
        c.apply(&ai);
        assert_eq!(c.think_mode(), Think::Off);

        // A saved setup's own window wins over the known one.
        let mut ai = deepseek();
        let id = lite_ai::profiles::save_current(&mut ai, "DeepSeek").unwrap();
        lite_ai::profiles::update_extras(&mut ai, &id, Some(65_536), None, None).unwrap();
        c.apply(&ai);
        assert_eq!(c.limit(), 65_536);

        // Settings turned the assistant off: the chat is not ready.
        ai.enabled = false;
        c.apply(&ai);
        assert!(!c.ready());
    }

    #[test]
    fn ollama_is_its_v1_endpoint() {
        let mut c = Conf::default();
        let ai = lite_ai::Config { ollama_model: "qwen3:4b".into(), ..Default::default() };
        c.apply(&ai);
        assert_eq!(c.endpoint().base, "http://127.0.0.1:11434/v1");
        assert_eq!(c.model, "qwen3:4b");
    }

    /// The key leaves chat.conf once the shared file holds it.
    #[test]
    fn chat_conf_keeps_only_the_chat_state() {
        let mut c = Conf::default();
        c.apply(&deepseek());
        c.current = "c42".into();
        let own = c.render(false);
        assert!(!own.contains("sk-secret") && own.contains("current=c42"), "{own}");
        assert!(c.render(true).contains("api_key=sk-secret"));
    }
}
