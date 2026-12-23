//! The models a provider offers (LiteAura's `/api/ai/models` and
//! `/api/ai/choices`), read from the server. Every call blocks on the
//! network: run it on a worker thread.

use std::time::Duration;

use serde::Serialize;

use crate::config::{trim_base, Config};
use crate::{http, launch, ollama, profiles};

/// The models of the provider in use.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ModelList {
    /// `openai` or `ollama`.
    pub provider: String,
    pub models: Vec<String>,
    /// The server answered.
    pub available: bool,
}

/// An OpenAI-compatible endpoint's `/models`: `Ok(ids)` when it answered
/// with a list, `Err` when it did not answer or refused.
pub fn openai_models(base: &str, key: &str, timeout: Duration) -> Result<Vec<String>, String> {
    let base = trim_base(base);
    if base.is_empty() {
        return Err("no endpoint".into());
    }
    let v = http::get_json(&format!("{base}/models"), key, timeout)?;
    let mut ids: Vec<String> = v.get("data").and_then(|d| d.as_array()).map(|a| a.iter().filter_map(|m| m.get("id").and_then(|i| i.as_str()).map(str::to_string)).collect()).unwrap_or_default();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

/// What a server serves, then what it can be started with instead.
fn with(mut served: Vec<String>, others: Vec<String>) -> Vec<String> {
    for m in others {
        if !served.contains(&m) {
            served.push(m);
        }
    }
    served
}

/// The models of the provider in use, and whether its server answered. A
/// local server that Lite starts on demand is not started for this: when it
/// is down, its start command's models are listed.
pub fn list(cfg: &Config) -> ModelList {
    if cfg.is_openai() {
        let base = trim_base(&cfg.openai_base_url);
        if launch::way(cfg, &base).is_some() && !launch::answers(&base) {
            let mut models = launch::models(cfg, &base);
            if models.is_empty() && !cfg.openai_model.trim().is_empty() {
                models.push(cfg.openai_model.trim().to_string());
            }
            return ModelList { provider: "openai".into(), models, available: false };
        }
        return match openai_models(&base, cfg.openai_api_key.trim(), Duration::from_secs(8)) {
            Ok(models) => ModelList { provider: "openai".into(), models: with(models, launch::models(cfg, &base)), available: true },
            Err(_) => ModelList { provider: "openai".into(), models: Vec::new(), available: false },
        };
    }
    match ollama::models(&cfg.ollama_base()) {
        Ok(models) => ModelList { provider: "ollama".into(), models, available: true },
        Err(_) => ModelList { provider: "ollama".into(), models: Vec::new(), available: false },
    }
}

/// One saved setup with the models its server offers (the summary model
/// picker and the chat's selector).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Choice {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub host: String,
    pub model: String,
    pub active: bool,
    pub local: bool,
    pub models: Vec<String>,
    pub reachable: bool,
}

/// Every saved setup with its models, asked in parallel (5 s each at most).
/// A local server that is stopped is not started: it lists the model it was
/// saved with (and its start command's).
pub fn choices(cfg: &Config) -> Vec<Choice> {
    let (list, _) = profiles::list(cfg);
    let handles: Vec<_> = list
        .into_iter()
        .map(|p| {
            let full = cfg.profiles.iter().find(|x| x.id == p.id).cloned().unwrap_or_default();
            let cfg = cfg.clone();
            std::thread::spawn(move || {
                let t = Duration::from_secs(5);
                let fetched = if p.provider == "openai" {
                    let base = trim_base(&full.base_url);
                    if launch::way(&cfg, &base).is_some() && !launch::answers(&base) {
                        let mut m = launch::models(&cfg, &base);
                        m.retain(|x| x != &p.model);
                        Err(m)
                    } else {
                        openai_models(&base, full.api_key.trim(), t).map(|m| if m.is_empty() { m } else { with(m, launch::models(&cfg, &base)) }).map_err(|_| Vec::new())
                    }
                } else {
                    ollama::models(&cfg.ollama_base()).map_err(|_| Vec::new())
                };
                let (mut models, reachable) = match fetched {
                    Ok(m) => {
                        let ok = !m.is_empty();
                        (m, ok)
                    }
                    Err(m) => (m, false),
                };
                if !p.model.is_empty() && !models.contains(&p.model) {
                    models.insert(0, p.model.clone());
                }
                Choice { id: p.id, name: p.name, provider: p.provider, host: p.host, model: p.model, active: p.active, local: p.local, models, reachable }
            })
        })
        .collect();
    handles.into_iter().filter_map(|h| h.join().ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Profile;
    use crate::testing::Server;

    #[test]
    fn the_provider_in_use_lists_its_models() {
        let s = Server::start(vec![
            ("GET /v1/models", 200, r#"{"data":[{"id":"deepseek-reasoner"},{"id":"deepseek-chat"}]}"#.into()),
            ("GET /api/tags", 200, r#"{"models":[{"name":"qwen3:8b"}]}"#.into()),
        ]);
        let mut cfg = Config { provider: "openai".into(), openai_base_url: format!("{}/v1/", s.url()), openai_api_key: "k".into(), ..Config::default() };
        let l = list(&cfg);
        assert!(l.available);
        assert_eq!(l.models, ["deepseek-chat", "deepseek-reasoner"]);
        assert!(s.headers()[0].contains("Bearer k"));
        cfg.provider = "ollama".into();
        cfg.ollama_url = s.url();
        assert_eq!(list(&cfg), ModelList { provider: "ollama".into(), models: vec!["qwen3:8b".into()], available: true });
        cfg.ollama_url = "http://127.0.0.1:1".into();
        assert!(!list(&cfg).available);
    }

    #[test]
    fn choices_keep_the_saved_model_and_never_wake_a_stopped_server() {
        let s = Server::start(vec![("GET /v1/models", 200, r#"{"data":[{"id":"a"},{"id":"b"}]}"#.into())]);
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut cfg = Config::default();
        cfg.profiles.push(Profile { id: "1".into(), name: "Remote".into(), provider: "openai".into(), base_url: format!("{}/v1", s.url()), model: "c".into(), ..Profile::default() });
        cfg.profiles.push(Profile {
            id: "2".into(),
            name: "Strata".into(),
            provider: "openai".into(),
            base_url: format!("http://127.0.0.1:{port}/v1"),
            model: "qwen4-q4".into(),
            start_command: "false {model:qwen4-q4,qwen4-q3}".into(),
            ..Profile::default()
        });
        let c = choices(&cfg);
        assert_eq!(c.len(), 2);
        let remote = c.iter().find(|x| x.id == "1").unwrap();
        assert_eq!((remote.models.clone(), remote.reachable), (vec!["c".into(), "a".into(), "b".into()], true));
        let local = c.iter().find(|x| x.id == "2").unwrap();
        assert_eq!((local.models.clone(), local.reachable, local.local), (vec!["qwen4-q4".into(), "qwen4-q3".into()], false, true));
    }
}
