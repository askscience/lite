//! How many tokens a model reads (LiteAura's `services/ai_context.rs`, the
//! part Settings needs): a saved setup's own number wins; else what the server
//! says (`/v1/models` on Strata, vLLM and OpenRouter, `/props` on llama.cpp,
//! LM Studio's `/api/v0/models`, Ollama's `/api/ps` and `/api/show`); else a
//! short table of known model families; else a cautious default.

use crate::http;

/// Used when nothing says better: small enough for most local servers.
pub const DEFAULT_LIMIT: usize = 32_768;
/// The window a setup may fix by hand.
pub const MIN_TOKENS: i64 = 512;
pub const MAX_TOKENS: i64 = 10_000_000;

/// The window of well-known model families, by a lower-case substring of
/// the model's name. Only used when the server does not say.
pub fn known(model: &str) -> Option<usize> {
    let m = model.to_ascii_lowercase();
    const TABLE: &[(&str, usize)] = &[
        ("gpt-4.1", 1_000_000),
        ("gpt-5", 400_000),
        ("gpt-4o", 128_000),
        ("o3", 200_000),
        ("o4", 200_000),
        ("claude", 200_000),
        ("gemini", 1_000_000),
        ("deepseek", 1_000_000),
        ("mistral-large", 128_000),
        ("llama-3", 128_000),
        ("llama3", 128_000),
        ("kimi", 128_000),
        ("glm", 128_000),
        ("qwen", 128_000),
    ];
    TABLE.iter().find(|(k, _)| m.contains(k)).map(|(_, v)| *v)
}

/// A window fixed by hand: 0 (ask the server) or 512 to 10,000,000 tokens.
pub fn check_tokens(n: i64) -> Result<(), String> {
    if n != 0 && !(MIN_TOKENS..=MAX_TOKENS).contains(&n) {
        return Err("The context must be between 512 and 10,000,000 tokens, or 0".into());
    }
    Ok(())
}

/// The field's text as a window: empty is 0 (automatic).
pub fn parse_tokens(text: &str) -> Option<i64> {
    let t: String = text.chars().filter(|c| !c.is_whitespace() && *c != '_' && *c != '.' && *c != ',').collect();
    if t.is_empty() {
        return Some(0);
    }
    t.parse().ok()
}

/// "About N pages of a book": 500 tokens a page, at least one.
pub fn pages_of(tokens: i64) -> i64 {
    ((tokens as f64 / 500.0).round() as i64).max(1)
}

/// The window to use: `fixed` when set, else `probed`, the table or [`DEFAULT_LIMIT`].
pub fn limit(fixed: usize, probed: Option<usize>, model: &str) -> usize {
    if fixed >= MIN_TOKENS as usize {
        return fixed;
    }
    probed.or_else(|| known(model)).unwrap_or(DEFAULT_LIMIT)
}

fn first_number(v: &serde_json::Value, keys: &[&str]) -> Option<usize> {
    keys.iter().find_map(|k| v.get(*k).and_then(|n| n.as_u64())).filter(|n| *n >= 512).map(|n| n as usize)
}

const CONTEXT_KEYS: &[&str] = &["context_length", "max_model_len", "context_window", "max_context_length", "loaded_context_length", "n_ctx"];

/// Asks an OpenAI-compatible server how long `model`'s window is. Blocks
/// (a few seconds at most); never starts a server.
pub fn probe_openai(base_url: &str, api_key: &str, model: &str) -> Option<usize> {
    let base = base_url.trim().trim_end_matches('/');
    let t = std::time::Duration::from_secs(4);
    if let Ok(json) = http::get_json(&format!("{base}/models"), api_key, t) {
        if let Some(list) = json.get("data").and_then(|d| d.as_array()) {
            let entry = list.iter().find(|e| e.get("id").and_then(|i| i.as_str()) == Some(model)).or_else(|| (list.len() == 1).then(|| &list[0]));
            if let Some(n) = entry.and_then(|e| first_number(e, CONTEXT_KEYS).or_else(|| e.get("meta").and_then(|m| first_number(m, &["n_ctx_train", "n_ctx"])))) {
                return Some(n);
            }
        }
    }
    let root = base.strip_suffix("/v1").unwrap_or(base);
    if let Ok(json) = http::get_json(&format!("{root}/props"), api_key, t) {
        if let Some(n) = json.get("default_generation_settings").and_then(|g| first_number(g, &["n_ctx"])).or_else(|| first_number(&json, &["n_ctx"])) {
            return Some(n);
        }
    }
    if let Ok(json) = http::get_json(&format!("{root}/api/v0/models/{model}"), api_key, t) {
        if let Some(n) = first_number(&json, &["loaded_context_length", "max_context_length"]) {
            return Some(n);
        }
    }
    None
}

/// Asks Ollama: the loaded model's context (`/api/ps`), else what the model
/// was trained for (`/api/show`, which reads the model's file and loads
/// nothing), capped by Ollama's own default window.
pub fn probe_ollama(ollama_url: &str, model: &str) -> Option<usize> {
    let base = ollama_url.trim().trim_end_matches('/');
    let t = std::time::Duration::from_secs(4);
    if let Ok(json) = http::get_json(&format!("{base}/api/ps"), "", t) {
        if let Some(n) = json
            .get("models")
            .and_then(|m| m.as_array())
            .and_then(|list| list.iter().find(|e| e.get("name").and_then(|n| n.as_str()) == Some(model)))
            .and_then(|e| first_number(e, &["context_length"]))
        {
            return Some(n);
        }
    }
    let json = http::post_json(&format!("{base}/api/show"), "", &serde_json::json!({ "model": model }), t).ok()?;
    let trained = json.get("model_info").and_then(|info| info.as_object()?.iter().find(|(k, _)| k.ends_with(".context_length")).and_then(|(_, v)| v.as_u64()))? as usize;
    let default = std::env::var("OLLAMA_CONTEXT_LENGTH").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(8_192);
    Some(trained.min(default))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Server;

    #[test]
    fn windows_and_pages() {
        assert_eq!(pages_of(32_768), 66);
        assert_eq!(pages_of(100), 1);
        assert!(check_tokens(0).is_ok() && check_tokens(512).is_ok() && check_tokens(511).is_err() && check_tokens(10_000_001).is_err());
        assert_eq!(parse_tokens(""), Some(0));
        assert_eq!(parse_tokens("32 768"), Some(32_768));
        assert_eq!(parse_tokens("abc"), None);
        assert_eq!(limit(65_536, Some(8_192), "x"), 65_536);
        assert_eq!(limit(0, Some(8_192), "deepseek-chat"), 8_192);
        assert_eq!(limit(0, None, "deepseek-chat"), 1_000_000);
        assert_eq!(limit(0, None, "mystery"), DEFAULT_LIMIT);
    }

    #[test]
    fn servers_say_their_window() {
        let s = Server::start(vec![
            ("GET /v1/models", 200, r#"{"data":[{"id":"qwen4","max_model_len":32768}]}"#.into()),
            ("GET /api/ps", 200, r#"{"models":[]}"#.into()),
            ("POST /api/show", 200, r#"{"model_info":{"qwen3.context_length":40960}}"#.into()),
        ]);
        assert_eq!(probe_openai(&format!("{}/v1", s.url()), "", "qwen4"), Some(32_768));
        assert_eq!(probe_ollama(&s.url(), "qwen3:8b"), Some(8_192));
        // Nothing answers: nothing said.
        assert_eq!(probe_openai("http://127.0.0.1:1/v1", "", "x"), None);
    }
}
