//! One question, one answer: a short request to the assistant's model with no
//! tools, no stream and no reasoning, for a program that is not the chat (the
//! games play their people and tell their stories with it).
//!
//! The setup is the one of Settings › Assistant. Many endpoints do not know
//! every field asked for (JSON mode, thinking off): one that refuses the
//! request gets it again without them, as LiteAura's Happy Walk does.

use std::time::Duration;

use serde_json::{json, Value};

use crate::{http, launch, Config};

/// What to ask.
#[derive(Clone, Debug)]
pub struct Ask {
    /// The conversation, oldest first: role (`system`, `user`, `assistant`)
    /// and text.
    pub messages: Vec<(&'static str, String)>,
    /// The answer must be one JSON object.
    pub json: bool,
    pub max_tokens: u32,
    pub temperature: f32,
    /// How long the model may take (a local server's start is not counted).
    pub timeout: Duration,
}

/// Why there is no answer.
#[derive(Clone, Debug, PartialEq)]
pub enum NoAnswer {
    /// The assistant is switched off or has no model chosen.
    Off,
    /// The endpoint did not answer, or answered with an error (its status
    /// only: never its text, which may repeat the key).
    Unavailable(String),
}

fn body(ask: &Ask, model: &str, plain: bool) -> Value {
    let messages: Vec<Value> = ask.messages.iter().map(|(role, text)| json!({ "role": role, "content": text })).collect();
    let mut b = json!({
        "model": model,
        "messages": messages,
        "stream": false,
        "max_tokens": ask.max_tokens,
        "temperature": ask.temperature,
    });
    if !plain {
        b["reasoning_effort"] = json!("none");
        b["thinking"] = json!({ "type": "disabled" });
        if ask.json {
            b["response_format"] = json!({ "type": "json_object" });
        }
    }
    b
}

/// Asks the model of `cfg` and returns its text. Blocks: call it from a
/// worker thread.
pub fn ask(cfg: &Config, ask: &Ask) -> Result<String, NoAnswer> {
    if !cfg.ready() {
        return Err(NoAnswer::Off);
    }
    let ep = cfg.endpoint();
    let _busy = launch::before_request(cfg, &ep.base, &ep.model).map_err(NoAnswer::Unavailable)?;
    let url = format!("{}/chat/completions", ep.base);
    let send = |plain: bool| {
        let b = body(ask, &ep.model, plain).to_string();
        http::request("POST", &url, &ep.key, Some(b.as_bytes()), ask.timeout).map_err(NoAnswer::Unavailable)
    };
    let mut reply = send(false)?;
    if matches!(reply.status, 400 | 422) {
        reply = send(true)?;
    }
    if !reply.ok() {
        return Err(NoAnswer::Unavailable(format!("HTTP {}", reply.status)));
    }
    let data = reply.json().map_err(NoAnswer::Unavailable)?;
    Ok(data["choices"][0]["message"]["content"].as_str().unwrap_or_default().trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Server;

    fn question() -> Ask {
        Ask {
            messages: vec![("system", "Be brief.".into()), ("user", "Hello?".into())],
            json: true,
            max_tokens: 100,
            temperature: 0.9,
            timeout: Duration::from_secs(5),
        }
    }

    fn setup(url: &str) -> Config {
        Config { provider: "openai".into(), openai_base_url: format!("{url}/v1"), openai_model: "fake".into(), ..Default::default() }
    }

    const OK: &[u8] = br#"{"choices":[{"message":{"content":" Hi. "}}]}"#;

    #[test]
    fn asks_once_and_trims_the_answer() {
        let s = Server::start(vec![("POST /v1/chat/completions", 200, OK.to_vec()), ("GET /v1/models", 200, b"{\"data\":[]}".to_vec())]);
        assert_eq!(ask(&setup(&s.url()), &question()), Ok("Hi.".into()));
        let posts: Vec<_> = s.requests().into_iter().filter(|(r, _)| r.starts_with("POST")).collect();
        assert_eq!(posts.len(), 1);
        let sent: Value = serde_json::from_str(&posts[0].1).unwrap();
        assert_eq!(sent["response_format"]["type"], "json_object");
        assert_eq!(sent["messages"][1]["content"], "Hello?");
    }

    #[test]
    fn an_endpoint_that_refuses_the_extras_is_asked_plainly() {
        let s = Server::start(vec![("POST /v1/chat/completions", 400, b"{}".to_vec()), ("GET /v1/models", 200, b"{\"data\":[]}".to_vec())]);
        assert_eq!(ask(&setup(&s.url()), &question()), Err(NoAnswer::Unavailable("HTTP 400".into())));
        let posts: Vec<_> = s.requests().into_iter().filter(|(r, _)| r.starts_with("POST")).collect();
        assert_eq!(posts.len(), 2);
        assert!(!posts[1].1.contains("response_format") && !posts[1].1.contains("thinking"));
    }

    #[test]
    fn off_asks_nobody() {
        assert_eq!(ask(&Config { enabled: false, ..setup("http://127.0.0.1:9") }, &question()), Err(NoAnswer::Off));
        assert_eq!(ask(&Config::default(), &question()), Err(NoAnswer::Off));
    }
}
