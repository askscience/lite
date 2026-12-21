//! Saved setups (Settings › Assistant › Saved setups): the provider, the
//! endpoint, the API key and the model under a name, so the user switches
//! between a local server, a cloud API and an Ollama model without typing
//! them again. LiteAura's `services/ai_profiles.rs`, on [`Config`] instead
//! of a database: the same fields, names, ordering and rules.
//!
//! Saving copies the setup in use; applying writes a saved setup back into
//! it, which is what every AI call reads. [`ProfileSummary`], what a page
//! shows, carries the endpoint's host and whether there is a key, never the
//! key.

use serde::Serialize;

use crate::config::{trim_base, Config, Profile};
use crate::url::{host_of, local_key};

/// The longest name kept, in characters.
pub const NAME_MAX: usize = 60;

/// One saved setup as a page sees it (LiteAura's `ProfileSummary`, same JSON).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ProfileSummary {
    pub id: String,
    pub name: String,
    pub provider: String,
    /// The endpoint's host (`127.0.0.1:11435`, `api.deepseek.com`), empty for Ollama.
    pub host: String,
    pub model: String,
    /// True when it has an API key (the key itself is not sent).
    pub has_key: bool,
    /// True when the setup in use is exactly this one.
    pub active: bool,
    /// The model's window fixed by hand, 0 = ask the server.
    pub context_tokens: i64,
    /// True for an endpoint on this machine, which can be started on demand.
    pub local: bool,
    pub start_command: String,
    pub stop_command: String,
}

/// A setup in the shape a profile stores.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Setup {
    pub provider: String,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
}

impl Setup {
    /// The fields that count for its provider: an Ollama setup ignores the
    /// endpoint and key, so two of them differ only by model.
    pub fn normalized(mut self) -> Self {
        self.base_url = self.base_url.trim().to_string();
        self.api_key = self.api_key.trim().to_string();
        self.model = self.model.trim().to_string();
        if self.provider != "openai" {
            self.provider = "ollama".into();
            self.base_url.clear();
            self.api_key.clear();
        }
        self
    }

    fn of(p: &Profile) -> Setup {
        Setup { provider: p.provider.clone(), base_url: p.base_url.clone(), api_key: p.api_key.clone(), model: p.model.clone() }.normalized()
    }
}

/// The setup in use.
pub fn current(cfg: &Config) -> Setup {
    Setup {
        provider: cfg.provider.clone(),
        base_url: cfg.openai_base_url.clone(),
        api_key: cfg.openai_api_key.clone(),
        model: if cfg.is_openai() { cfg.openai_model.clone() } else { cfg.ollama_model.clone() },
    }
    .normalized()
}

/// The name offered for the setup in use: `model · host` for an endpoint,
/// `model · Ollama` for Ollama.
pub fn suggested_name(setup: &Setup) -> String {
    let model = if setup.model.is_empty() { "default" } else { setup.model.as_str() };
    let place = if setup.provider == "openai" { host_of(&setup.base_url) } else { "Ollama".into() };
    if place.is_empty() {
        model.to_string()
    } else {
        format!("{model} · {place}")
    }
}

pub fn clean_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NAME_MAX).collect()
}

fn is_local(p: &Profile) -> bool {
    p.provider == "openai" && local_key(&p.base_url).is_some()
}

/// Every saved setup, by name, and the name offered for saving the one in use.
pub fn list(cfg: &Config) -> (Vec<ProfileSummary>, String) {
    let now = current(cfg);
    let mut out: Vec<ProfileSummary> = cfg
        .profiles
        .iter()
        .map(|p| {
            let setup = Setup::of(p);
            ProfileSummary {
                id: p.id.clone(),
                name: p.name.clone(),
                host: if setup.provider == "openai" { host_of(&setup.base_url) } else { String::new() },
                has_key: !setup.api_key.is_empty(),
                active: setup == now,
                context_tokens: p.context_tokens,
                local: is_local(p),
                start_command: p.start_command.clone(),
                stop_command: p.stop_command.clone(),
                provider: setup.provider,
                model: setup.model,
            }
        })
        .collect();
    out.sort_by_key(|p| p.name.to_lowercase());
    (out, suggested_name(&now))
}

/// A new id: 16 random bytes as a UUID (version 4), as LiteAura's.
pub fn new_id() -> String {
    let mut b = [0u8; 16];
    let ok = std::fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b)).is_ok();
    if !ok {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        b = (t ^ (std::process::id() as u128) << 64).to_le_bytes();
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// The id of the setup saved under `name`, or a new one.
fn slot(cfg: &mut Config, name: &str) -> usize {
    match cfg.profiles.iter().position(|p| p.name == name) {
        Some(i) => i,
        None => {
            cfg.profiles.push(Profile { id: new_id(), name: name.to_string(), ..Profile::default() });
            cfg.profiles.len() - 1
        }
    }
}

/// Saves the setup in use under `name` (the suggested name when empty). A
/// name already saved is overwritten (its window and commands stay). Returns
/// its id.
pub fn save_current(cfg: &mut Config, name: &str) -> Result<String, String> {
    let setup = current(cfg);
    if setup.provider == "openai" && setup.base_url.is_empty() {
        return Err("Set the endpoint's base URL before saving".into());
    }
    let name = match clean_name(name) {
        n if n.is_empty() => clean_name(&suggested_name(&setup)),
        n => n,
    };
    let i = slot(cfg, &name);
    let p = &mut cfg.profiles[i];
    p.provider = setup.provider;
    p.base_url = setup.base_url;
    p.api_key = setup.api_key;
    p.model = setup.model;
    Ok(p.id.clone())
}

/// Saves an OpenAI-compatible setup with no key under `name` (overwriting
/// one of that name) and makes it the one in use, as the local model does
/// once it is ready. Returns its id.
pub fn save_endpoint_and_apply(cfg: &mut Config, name: &str, base_url: &str, model: &str) -> String {
    let name = clean_name(name);
    let i = slot(cfg, &name);
    let p = &mut cfg.profiles[i];
    p.provider = "openai".into();
    p.base_url = base_url.to_string();
    p.api_key.clear();
    p.model = model.to_string();
    let id = p.id.clone();
    let _ = apply(cfg, &id);
    id
}

/// Makes a saved setup the one in use. An Ollama setup keeps the endpoint
/// fields as they are, so switching back to the endpoint later still finds
/// them.
pub fn apply(cfg: &mut Config, id: &str) -> Result<(), String> {
    let p = cfg.profiles.iter().find(|p| p.id == id).cloned().ok_or_else(|| "No saved AI setup with that id".to_string())?;
    if p.provider == "openai" {
        cfg.provider = "openai".into();
        cfg.openai_base_url = p.base_url;
        cfg.openai_api_key = p.api_key;
        cfg.openai_model = p.model;
    } else {
        cfg.provider = "ollama".into();
        cfg.ollama_model = p.model;
    }
    Ok(())
}

/// Forgets a saved setup. The setup in use does not change.
pub fn delete(cfg: &mut Config, id: &str) -> Result<(), String> {
    let before = cfg.profiles.len();
    cfg.profiles.retain(|p| p.id != id);
    if cfg.profiles.len() == before {
        return Err("No saved AI setup with that id".into());
    }
    if cfg.summary_profile == id {
        cfg.summary_profile.clear();
        cfg.summary_model.clear();
    }
    Ok(())
}

/// Changes what a saved setup does beyond its endpoint: its window and, for
/// a server on this machine, the commands that start and stop it.
pub fn update_extras(cfg: &mut Config, id: &str, context_tokens: Option<i64>, start_command: Option<&str>, stop_command: Option<&str>) -> Result<(), String> {
    let p = cfg.profiles.iter_mut().find(|p| p.id == id).ok_or_else(|| "No saved AI setup with that id".to_string())?;
    let local = is_local(p);
    if !local && (start_command.is_some_and(|c| !c.trim().is_empty()) || stop_command.is_some_and(|c| !c.trim().is_empty())) {
        return Err("Only a server on this machine can be started and stopped".into());
    }
    if let Some(n) = context_tokens {
        crate::context::check_tokens(n)?;
        p.context_tokens = n;
    }
    let clip = |v: &str| v.trim().chars().take(1000).collect::<String>();
    if let Some(v) = start_command {
        p.start_command = clip(v);
    }
    if let Some(v) = stop_command {
        p.stop_command = clip(v);
    }
    Ok(())
}

/// The window fixed by hand for the saved setup matching this endpoint and
/// model (0 when none is, or it asks the server).
pub fn fixed_context(cfg: &Config, base_url: &str, model: &str) -> usize {
    let base = trim_base(base_url);
    cfg.profiles
        .iter()
        .find(|p| p.provider == "openai" && trim_base(&p.base_url) == base && p.model.trim() == model.trim() && p.context_tokens > 0)
        .map_or(0, |p| p.context_tokens as usize)
}

/// The start and stop commands saved for a local server (`host:port`), if any.
pub fn launch_commands(cfg: &Config, key: &str) -> Option<(String, String, String)> {
    cfg.profiles
        .iter()
        .filter(|p| p.provider == "openai" && !p.start_command.trim().is_empty())
        .find(|p| local_key(&p.base_url).as_deref() == Some(key))
        .map(|p| (p.start_command.trim().to_string(), p.stop_command.trim().to_string(), trim_base(&p.base_url)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint() -> Config {
        Config {
            provider: "openai".into(),
            openai_base_url: "https://api.deepseek.com/v1".into(),
            openai_api_key: "k".into(),
            openai_model: "deepseek-chat".into(),
            ..Config::default()
        }
    }

    #[test]
    fn names_read_well() {
        assert_eq!(suggested_name(&current(&endpoint())), "deepseek-chat · api.deepseek.com");
        let ollama = Setup { provider: String::new(), model: "qwen3:8b".into(), ..Default::default() }.normalized();
        assert_eq!(suggested_name(&ollama), "qwen3:8b · Ollama");
        assert_eq!(suggested_name(&Setup::default().normalized()), "default · Ollama");
        assert_eq!(clean_name("  Strata   casa  "), "Strata casa");
        assert_eq!(clean_name(&"x".repeat(100)).len(), NAME_MAX);
    }

    #[test]
    fn an_ollama_setup_ignores_the_endpoint_fields() {
        let a = Setup { provider: "".into(), base_url: "http://x".into(), api_key: "k".into(), model: "m".into() };
        let b = Setup { provider: "ollama".into(), model: "m".into(), ..Default::default() };
        assert_eq!(a.normalized(), b.normalized());
    }

    #[test]
    fn save_apply_and_delete() {
        let mut cfg = endpoint();
        let id = save_current(&mut cfg, "").unwrap();
        let (list, suggested) = list(&cfg);
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].name.as_str(), list[0].host.as_str(), list[0].has_key, list[0].active), ("deepseek-chat · api.deepseek.com", "api.deepseek.com", true, true));
        assert_eq!(suggested, "deepseek-chat · api.deepseek.com");
        // The summary never carries the key.
        assert!(!serde_json::to_string(&list[0]).unwrap().contains("\"k\""));
        // Saving the same name again overwrites it.
        cfg.openai_model = "deepseek-reasoner".into();
        assert_eq!(save_current(&mut cfg, "deepseek-chat · api.deepseek.com").unwrap(), id);
        assert_eq!(cfg.profiles.len(), 1);
        // Switch to Ollama, save that too, then apply the endpoint again.
        cfg.provider = "ollama".into();
        cfg.ollama_model = "qwen3:8b".into();
        let ol = save_current(&mut cfg, "Home  Ollama").unwrap();
        assert!(list_active(&cfg, &ol));
        apply(&mut cfg, &id).unwrap();
        assert!(cfg.is_openai() && cfg.openai_model == "deepseek-reasoner" && cfg.ollama_model == "qwen3:8b");
        assert!(list_active(&cfg, &id) && !list_active(&cfg, &ol));
        // Sorted by name, case-insensitively.
        let names: Vec<String> = super::list(&cfg).0.into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["deepseek-chat · api.deepseek.com", "Home Ollama"]);
        cfg.summary_profile = ol.clone();
        delete(&mut cfg, &ol).unwrap();
        assert!(cfg.summary_profile.is_empty());
        assert!(delete(&mut cfg, &ol).is_err());
        assert!(apply(&mut cfg, "nope").is_err());
    }

    fn list_active(cfg: &Config, id: &str) -> bool {
        list(cfg).0.iter().any(|p| p.id == id && p.active)
    }

    #[test]
    fn an_endpoint_needs_its_url_before_saving() {
        let mut cfg = Config { provider: "openai".into(), ..Config::default() };
        assert!(save_current(&mut cfg, "x").is_err());
    }

    #[test]
    fn extras_follow_liteauras_rules() {
        let mut cfg = endpoint();
        let remote = save_current(&mut cfg, "remote").unwrap();
        assert!(update_extras(&mut cfg, &remote, None, Some("start.sh"), None).is_err());
        assert!(update_extras(&mut cfg, &remote, Some(100), None, None).is_err());
        update_extras(&mut cfg, &remote, Some(65536), Some(""), None).unwrap();
        assert_eq!(fixed_context(&cfg, "https://api.deepseek.com/v1/", "deepseek-chat"), 65536);
        assert_eq!(fixed_context(&cfg, "https://api.deepseek.com/v1", "other"), 0);
        let local = save_endpoint_and_apply(&mut cfg, "Strata", "http://127.0.0.1:8090/v1", "qwen4");
        assert!(cfg.openai_api_key.is_empty() && cfg.openai_base_url == "http://127.0.0.1:8090/v1");
        update_extras(&mut cfg, &local, Some(0), Some("  ~/strata/start.sh {model:a,b} "), Some("pkill strata")).unwrap();
        let p = list(&cfg).0.into_iter().find(|p| p.id == local).unwrap();
        assert!(p.local && p.active && p.start_command == "~/strata/start.sh {model:a,b}");
        assert_eq!(launch_commands(&cfg, "127.0.0.1:8090").map(|c| c.1), Some("pkill strata".into()));
        assert!(launch_commands(&cfg, "127.0.0.1:9999").is_none());
    }

    #[test]
    fn ids_are_uuids() {
        let (a, b) = (new_id(), new_id());
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        assert_eq!(&a[14..15], "4");
    }
}
