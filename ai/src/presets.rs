//! Known OpenAI-compatible services, so a user picks "DeepSeek" instead of
//! typing its URL (LiteAura's Settings › Assistant has one generic endpoint;
//! its hint names these services, Lite offers them by name).
//!
//! Every preset is an ordinary OpenAI-compatible endpoint: the same config
//! fields (`openai_base_url`, `openai_api_key`, `openai_model`), the same
//! saved setups, the same `/models` listing. A preset only fills the base URL
//! and a starting model; [`find`] recognises a URL a user typed by hand.
//!
//! Local servers (Lite's own downloaded models, LM Studio, llama.cpp, vLLM)
//! are offered only where a local
//! model can run ([`offered`]): never on the netbook class, where only remote
//! services make sense.

use crate::config::{trim_base, Config};
use crate::machine::Tier;

/// Where a preset's server runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A service on the internet; needs an API key.
    Remote,
    /// A server on this machine (no key).
    Local,
}

/// One known service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preset {
    /// Stable id (`deepseek`), used in the Settings page's choices.
    pub id: &'static str,
    /// The service's own name, never translated.
    pub name: &'static str,
    pub base_url: &'static str,
    /// A model to start with; the page lists the real ones once a key is set.
    pub model: &'static str,
    pub kind: Kind,
    /// Where the user gets an API key (empty for local servers).
    pub key_url: &'static str,
}

/// The services, remote ones first, in the order the page shows them.
pub const PRESETS: &[Preset] = &[
    Preset { id: "openai", name: "OpenAI", base_url: "https://api.openai.com/v1", model: "gpt-4o-mini", kind: Kind::Remote, key_url: "https://platform.openai.com/api-keys" },
    Preset { id: "deepseek", name: "DeepSeek", base_url: "https://api.deepseek.com/v1", model: "deepseek-chat", kind: Kind::Remote, key_url: "https://platform.deepseek.com/api_keys" },
    Preset { id: "openrouter", name: "OpenRouter", base_url: "https://openrouter.ai/api/v1", model: "", kind: Kind::Remote, key_url: "https://openrouter.ai/keys" },
    Preset { id: "groq", name: "Groq", base_url: "https://api.groq.com/openai/v1", model: "llama-3.3-70b-versatile", kind: Kind::Remote, key_url: "https://console.groq.com/keys" },
    Preset { id: "mistral", name: "Mistral AI", base_url: "https://api.mistral.ai/v1", model: "mistral-small-latest", kind: Kind::Remote, key_url: "https://console.mistral.ai/api-keys" },
    Preset { id: "gemini", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", kind: Kind::Remote, key_url: "https://aistudio.google.com/apikey" },
    Preset { id: "xai", name: "xAI", base_url: "https://api.x.ai/v1", model: "", kind: Kind::Remote, key_url: "https://console.x.ai" },
    Preset { id: "together", name: "Together AI", base_url: "https://api.together.xyz/v1", model: "", kind: Kind::Remote, key_url: "https://api.together.ai/settings/api-keys" },
    Preset { id: "lite", name: "Lite", base_url: "http://127.0.0.1:8093/v1", model: "", kind: Kind::Local, key_url: "" },
    Preset { id: "lmstudio", name: "LM Studio", base_url: "http://127.0.0.1:1234/v1", model: "", kind: Kind::Local, key_url: "" },
    Preset { id: "llamacpp", name: "llama.cpp server", base_url: "http://127.0.0.1:8080/v1", model: "", kind: Kind::Local, key_url: "" },
    Preset { id: "vllm", name: "vLLM", base_url: "http://127.0.0.1:8000/v1", model: "", kind: Kind::Local, key_url: "" },
];

/// The preset whose base URL `base` is (trailing slashes and case of the
/// host do not matter).
pub fn find(base: &str) -> Option<&'static Preset> {
    let b = trim_base(base).to_ascii_lowercase();
    if b.is_empty() {
        return None;
    }
    PRESETS.iter().find(|p| p.base_url.eq_ignore_ascii_case(&b))
}

pub fn by_id(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

/// The presets offered on a machine of `tier`: remote services everywhere,
/// local servers only above the netbook class.
pub fn offered(tier: Tier) -> impl Iterator<Item = &'static Preset> {
    PRESETS.iter().filter(move |p| p.kind == Kind::Remote || tier != Tier::Minimal)
}

/// Whether Ollama itself is offered as a provider on `tier`. On the netbook
/// class it is not (no local model fits), unless it is already the provider
/// in use (`current`), so a working setup never disappears from the page.
pub fn ollama_offered(tier: Tier, current: bool) -> bool {
    tier != Tier::Minimal || current
}

/// Makes the OpenAI-compatible endpoint at `base` the one in use (a preset
/// picked on the page, or `""` for a custom endpoint the user types: a
/// custom URL already in use stays, a preset's is cleared for typing).
///
/// No key is ever lost: an endpoint in use whose key is in no saved setup is
/// saved first under its suggested name. A saved setup for `base` is applied
/// as it is (its key and model come back); otherwise the URL is set, the key
/// is cleared when the host changes (one service's key is useless at
/// another), and the model becomes `model`. Returns whether a setup was saved
/// or applied (the page reads the list again).
pub fn use_endpoint(cfg: &mut Config, base: &str, model: &str) -> bool {
    let base = trim_base(base);
    let mut listed = false;
    let old_base = trim_base(&cfg.openai_base_url);
    if cfg.is_openai() && !cfg.openai_api_key.trim().is_empty() && !old_base.is_empty() {
        let saved = cfg.profiles.iter().any(|p| p.provider == "openai" && trim_base(&p.base_url) == old_base && p.api_key.trim() == cfg.openai_api_key.trim());
        if !saved && crate::profiles::save_current(cfg, "").is_ok() {
            listed = true;
        }
    }
    cfg.provider = "openai".into();
    if base.is_empty() {
        // A custom endpoint: what was typed stays, a preset's URL makes room.
        if find(&old_base).is_some() {
            cfg.openai_base_url.clear();
            cfg.openai_api_key.clear();
            cfg.openai_model.clear();
        }
        return listed;
    }
    let found = cfg.profiles.iter().filter(|p| p.provider == "openai" && trim_base(&p.base_url).eq_ignore_ascii_case(&base)).max_by_key(|p| !p.api_key.trim().is_empty()).map(|p| p.id.clone());
    if let Some(id) = found {
        let _ = crate::profiles::apply(cfg, &id);
        return true;
    }
    if crate::url::host_of(&old_base) != crate::url::host_of(&base) {
        cfg.openai_api_key.clear();
    }
    cfg.openai_base_url = base;
    cfg.openai_model = model.to_string();
    listed
}

/// What the provider select shows as chosen: `ollama`, a preset's id, or
/// `custom` for any other endpoint.
pub fn choice_of(cfg: &Config) -> &'static str {
    if !cfg.is_openai() {
        return "ollama";
    }
    find(&cfg.openai_base_url).map_or("custom", |p| p.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_never_loses_a_key() {
        let mut cfg = Config { provider: "openai".into(), openai_base_url: "https://api.deepseek.com/v1".into(), openai_api_key: "k-deep".into(), openai_model: "deepseek-chat".into(), ..Config::default() };
        assert_eq!(choice_of(&cfg), "deepseek");
        // To Groq: DeepSeek's setup is saved with its key, Groq starts keyless.
        assert!(use_endpoint(&mut cfg, "https://api.groq.com/openai/v1", "llama-3.3-70b-versatile"));
        assert_eq!(cfg.profiles.len(), 1);
        assert_eq!(cfg.profiles[0].api_key, "k-deep");
        assert_eq!((cfg.openai_api_key.as_str(), cfg.openai_model.as_str()), ("", "llama-3.3-70b-versatile"));
        assert_eq!(choice_of(&cfg), "groq");
        // Back to DeepSeek: the saved setup comes back, key and model.
        assert!(use_endpoint(&mut cfg, "https://api.deepseek.com/v1", "x"));
        assert_eq!((cfg.openai_api_key.as_str(), cfg.openai_model.as_str()), ("k-deep", "deepseek-chat"));
        assert_eq!(cfg.profiles.len(), 1);
        // Custom from a preset: the fields empty for typing, the key saved.
        use_endpoint(&mut cfg, "", "");
        assert_eq!((cfg.openai_base_url.as_str(), cfg.openai_api_key.as_str()), ("", ""));
        assert_eq!(choice_of(&cfg), "custom");
        // A custom endpoint keeps what is typed.
        cfg.openai_base_url = "http://10.0.0.2:9000/v1".into();
        use_endpoint(&mut cfg, "", "");
        assert_eq!(cfg.openai_base_url, "http://10.0.0.2:9000/v1");
        cfg.provider = "ollama".into();
        assert_eq!(choice_of(&cfg), "ollama");
    }

    #[test]
    fn urls_are_recognised() {
        assert_eq!(find("https://api.deepseek.com/v1/").map(|p| p.id), Some("deepseek"));
        assert_eq!(find(" HTTPS://API.DEEPSEEK.COM/v1 ").map(|p| p.id), Some("deepseek"));
        assert_eq!(find("https://example.org/v1"), None);
        assert_eq!(find(""), None);
    }

    #[test]
    fn ids_and_urls_are_unique() {
        for (i, a) in PRESETS.iter().enumerate() {
            for b in &PRESETS[i + 1..] {
                assert_ne!(a.id, b.id);
                assert_ne!(a.base_url, b.base_url);
            }
            assert_eq!(trim_base(a.base_url), a.base_url, "{}", a.id);
            assert_eq!(a.kind == Kind::Remote, !a.key_url.is_empty(), "{}", a.id);
        }
    }

    #[test]
    fn the_netbook_gets_remote_services_only() {
        assert!(offered(Tier::Minimal).all(|p| p.kind == Kind::Remote));
        assert!(offered(Tier::Gpu).any(|p| p.kind == Kind::Local));
        assert!(!ollama_offered(Tier::Minimal, false));
        assert!(ollama_offered(Tier::Minimal, true));
        assert!(ollama_offered(Tier::Mid, false));
    }
}
