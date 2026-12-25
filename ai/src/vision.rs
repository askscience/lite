//! Whether a model sees pictures, and how a service wants them. Nothing here
//! talks to a server: the caller fetches the answers (the chat with curl) and
//! [`from_models`], [`from_props`], [`from_show`] and [`from_lmstudio`] read
//! them. [`known`] says what a service's documentation says when its server
//! does not (as their pages described it on 2026-12-25).
//!
//! All services take OpenAI's content parts in `/chat/completions`; a part is
//! `{"type": "image_url", "image_url": {"url": "data:image/jpeg;base64,..."}}`.
//! Mistral's page shows `image_url` as the string itself.

use serde_json::{json, Value};

use crate::url::{host_of, Url};

/// The long side pictures are sent at: no service needs more, and it keeps a
/// request well under the smallest limit (Groq's 20 MB).
pub const MAX_SIDE: u32 = 1536;

/// Pictures in one request: Groq's vision model takes 3; the others far more,
/// but each picture costs tokens on every step, so the newest 8 go.
pub fn max_images(base: &str) -> usize {
    if host_of(base).ends_with("groq.com") {
        3
    } else {
        8
    }
}

/// The content part of one picture, `url` a data URL.
pub fn image_part(base: &str, url: &str) -> Value {
    if host_of(base).ends_with("mistral.ai") {
        json!({ "type": "image_url", "image_url": url })
    } else {
        json!({ "type": "image_url", "image_url": { "url": url } })
    }
}

/// What the documentation says of `model` at `base`; `None`: ask the server.
pub fn known(base: &str, model: &str) -> Option<bool> {
    let host = host_of(base);
    let m = model.to_ascii_lowercase();
    // `vendor/model` on routers.
    let name = m.rsplit('/').next().unwrap_or(&m);
    let starts = |p: &[&str]| p.iter().any(|p| name.starts_with(p));
    if host.ends_with("deepseek.com") {
        // Only the Flash models take pictures.
        return if name.contains("flash") {
            Some(true)
        } else if name.contains("pro") {
            Some(false)
        } else {
            None
        };
    }
    if host.ends_with("googleapis.com") {
        return name.starts_with("gemini").then_some(true);
    }
    if host.ends_with("openai.com") {
        if starts(&["gpt-3.5", "o1-mini", "o1-preview", "o3-mini", "gpt-oss"]) {
            return Some(false);
        }
        return starts(&["gpt-4o", "gpt-4.1", "gpt-4-turbo", "gpt-5", "o1", "o3", "o4"]).then_some(true);
    }
    None
}

/// A list of models (`GET /models`): OpenRouter and others name the input
/// modalities, Mistral has `capabilities.vision`.
pub fn from_models(v: &Value, model: &str) -> Option<bool> {
    let list = v.get("data").or_else(|| v.get("models")).and_then(Value::as_array).or_else(|| v.as_array())?;
    let m = list.iter().find(|m| m.get("id").and_then(Value::as_str) == Some(model))?;
    for at in ["/architecture/input_modalities", "/input_modalities", "/modalities/input"] {
        if let Some(a) = m.pointer(at).and_then(Value::as_array) {
            return Some(a.iter().any(|x| x.as_str() == Some("image")));
        }
    }
    m.pointer("/capabilities/vision").and_then(Value::as_bool)
}

/// llama.cpp's `GET /props`.
pub fn from_props(v: &Value) -> Option<bool> {
    v.pointer("/modalities/vision").and_then(Value::as_bool)
}

/// Ollama's `POST /api/show`.
pub fn from_show(v: &Value) -> Option<bool> {
    let caps = v.get("capabilities").and_then(Value::as_array)?;
    Some(caps.iter().any(|c| c.as_str() == Some("vision")))
}

/// LM Studio's `GET /api/v0/models`.
pub fn from_lmstudio(v: &Value, model: &str) -> Option<bool> {
    let list = v.get("data").and_then(Value::as_array)?;
    let m = list.iter().find(|m| m.get("id").and_then(Value::as_str) == Some(model))?;
    match m.get("type").and_then(Value::as_str)? {
        "vlm" => Some(true),
        "llm" => Some(false),
        _ => None,
    }
}

/// Whether `base` is on this computer or its network, where the servers with
/// their own ways of telling (llama.cpp, Ollama, LM Studio) run.
pub fn is_nearby(base: &str) -> bool {
    let Some(u) = Url::parse(base) else { return false };
    let h = u.host.as_str();
    if h == "localhost" || h == "::1" || h.ends_with(".local") {
        return true;
    }
    match h.parse::<std::net::Ipv4Addr>() {
        Ok(ip) => ip.is_loopback() || ip.is_private() || (ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1])),
        Err(_) => false,
    }
}

/// Whether an error answer is about the pictures, so the model never takes
/// them (and not something passing).
pub fn refused(status: u32, message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    let about = ["image", "vision", "multimodal", "multi-modal", "mmproj", "content must be a string", "content should be a string", "expected a string", "valid string"].iter().any(|w| m.contains(w));
    about && matches!(status, 400 | 404 | 415 | 422 | 500 | 501)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documentation_says() {
        let k = known;
        assert_eq!(k("https://api.openai.com/v1", "gpt-4o-mini"), Some(true));
        assert_eq!(k("https://api.openai.com/v1", "o3-mini"), Some(false));
        assert_eq!(k("https://api.openai.com/v1", "a-new-one"), None);
        assert_eq!(k("https://api.deepseek.com/v1", "deepseek-flash"), Some(true));
        assert_eq!(k("https://api.deepseek.com/v1", "deepseek-v4-pro"), Some(false));
        assert_eq!(k("https://api.deepseek.com/v1", "deepseek-chat"), None);
        assert_eq!(k("https://generativelanguage.googleapis.com/v1beta/openai", "models/gemini-2.5-flash"), Some(true));
        assert_eq!(k("https://api.groq.com/openai/v1", "llama-3.3-70b-versatile"), None);
    }

    #[test]
    fn servers_say() {
        let models = json!({ "data": [
            { "id": "a/see", "architecture": { "input_modalities": ["text", "image"] } },
            { "id": "a/blind", "architecture": { "input_modalities": ["text"] } },
            { "id": "mistral-x", "capabilities": { "vision": true } },
            { "id": "bare" },
        ] });
        assert_eq!(from_models(&models, "a/see"), Some(true));
        assert_eq!(from_models(&models, "a/blind"), Some(false));
        assert_eq!(from_models(&models, "mistral-x"), Some(true));
        assert_eq!(from_models(&models, "bare"), None);
        assert_eq!(from_models(&models, "missing"), None);
        assert_eq!(from_props(&json!({ "modalities": { "vision": false } })), Some(false));
        assert_eq!(from_props(&json!({})), None);
        assert_eq!(from_show(&json!({ "capabilities": ["completion", "vision"] })), Some(true));
        assert_eq!(from_show(&json!({ "capabilities": ["completion"] })), Some(false));
        let lm = json!({ "data": [{ "id": "q", "type": "vlm" }, { "id": "l", "type": "llm" }] });
        assert_eq!((from_lmstudio(&lm, "q"), from_lmstudio(&lm, "l")), (Some(true), Some(false)));
    }

    #[test]
    fn shapes_and_limits() {
        assert_eq!(image_part("https://api.openai.com/v1", "data:x")["image_url"]["url"], "data:x");
        assert_eq!(image_part("https://api.mistral.ai/v1", "data:x")["image_url"], "data:x");
        assert_eq!(max_images("https://api.groq.com/openai/v1"), 3);
        assert_eq!(max_images("http://127.0.0.1:8080/v1"), 8);
        assert!(is_nearby("http://127.0.0.1:11434/v1") && is_nearby("http://192.168.1.4:1234/v1") && !is_nearby("https://api.x.ai/v1"));
        assert!(refused(500, "image input is not supported - hint: you may need to provide the mmproj"));
        assert!(refused(400, "messages.1.content must be a string"));
        assert!(!refused(429, "too many images per minute") && !refused(500, "out of memory"));
    }
}
