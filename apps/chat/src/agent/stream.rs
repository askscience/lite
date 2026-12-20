//! One streamed answer of an OpenAI-compatible `/chat/completions`, put
//! together from its server-sent events: the text, the reasoning trace
//! (`reasoning_content` or `reasoning`), native tool calls (by index, their
//! arguments in pieces), the finish reason and the token usage.

use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub args: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub prompt: u64,
    /// Prompt tokens served from the provider's cache (DeepSeek's
    /// `prompt_cache_hit_tokens`, OpenAI's `prompt_tokens_details.cached_tokens`).
    pub cached: u64,
    pub completion: u64,
}

/// What one event added.
#[derive(Debug, Default, PartialEq)]
pub struct Piece {
    pub text: String,
    pub reasoning: String,
    /// A tool call is being written (its name, once known).
    pub calling: Option<String>,
}

#[derive(Debug, Default)]
pub struct Answer {
    pub text: String,
    pub reasoning: String,
    pub calls: Vec<Call>,
    pub finish: String,
    pub usage: Option<Usage>,
    /// An error sent inside the stream.
    pub error: Option<String>,
    /// Whether any event was read.
    pub got_events: bool,
}

fn usage_of(u: &Value) -> Usage {
    let n = |p: &str| u.pointer(p).and_then(Value::as_u64).unwrap_or(0);
    Usage {
        prompt: n("/prompt_tokens"),
        cached: n("/prompt_cache_hit_tokens").max(n("/prompt_tokens_details/cached_tokens")),
        completion: n("/completion_tokens"),
    }
}

impl Answer {
    /// Reads one `data:` payload.
    pub fn feed(&mut self, data: &str) -> Piece {
        let mut piece = Piece::default();
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            return piece;
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else { return piece };
        self.got_events = true;
        if let Some(e) = v.get("error") {
            self.error = Some(e.get("message").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| e.to_string()));
            return piece;
        }
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            self.usage = Some(usage_of(u));
        }
        let Some(choice) = v.pointer("/choices/0") else { return piece };
        if let Some(f) = choice.get("finish_reason").and_then(Value::as_str) {
            self.finish = f.to_string();
        }
        let Some(delta) = choice.get("delta").or_else(|| choice.get("message")) else { return piece };
        if let Some(c) = delta.get("content").and_then(Value::as_str) {
            self.text.push_str(c);
            piece.text.push_str(c);
        }
        for key in ["reasoning_content", "reasoning"] {
            if let Some(r) = delta.get(key).and_then(Value::as_str) {
                self.reasoning.push_str(r);
                piece.reasoning.push_str(r);
                break;
            }
        }
        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for (k, c) in calls.iter().enumerate() {
                let i = c.get("index").and_then(Value::as_u64).map(|i| i as usize).unwrap_or(k);
                while self.calls.len() <= i {
                    self.calls.push(Call::default());
                }
                let call = &mut self.calls[i];
                if let Some(id) = c.get("id").and_then(Value::as_str) {
                    call.id.push_str(id);
                }
                if let Some(n) = c.pointer("/function/name").and_then(Value::as_str) {
                    call.name.push_str(n);
                }
                match c.pointer("/function/arguments") {
                    Some(Value::String(a)) => call.args.push_str(a),
                    Some(a @ Value::Object(_)) => call.args.push_str(&a.to_string()),
                    _ => {}
                }
                if !call.name.is_empty() {
                    piece.calling = Some(call.name.clone());
                }
            }
        }
        piece
    }

    /// A whole answer sent at once (a server that does not stream).
    pub fn from_whole(raw: &str) -> Option<Answer> {
        let v: Value = serde_json::from_str(raw.trim()).ok()?;
        v.pointer("/choices/0/message")?;
        let mut a = Answer::default();
        a.feed(raw.trim());
        Some(a)
    }

    /// The calls that have a name, with ids filled in where the server sent none.
    pub fn named_calls(&self) -> Vec<Call> {
        self.calls
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.name.trim().is_empty())
            .map(|(i, c)| Call { id: if c.id.is_empty() { format!("call_{i}") } else { c.id.clone() }, name: c.name.trim().to_string(), args: c.args.clone() })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_tool_calls_together() {
        let mut a = Answer::default();
        a.feed(r#"{"choices":[{"delta":{"role":"assistant","content":""}}]}"#);
        let p = a.feed(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"notes_create","arguments":""}}]}}]}"#);
        assert_eq!(p.calling.as_deref(), Some("notes_create"));
        a.feed(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"body\":"}}]}}]}"#);
        a.feed(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"milk\"}"}}]},"finish_reason":"tool_calls"}]}"#);
        a.feed(r#"{"choices":[],"usage":{"prompt_tokens":1200,"completion_tokens":20,"prompt_cache_hit_tokens":1024}}"#);
        a.feed("[DONE]");
        let calls = a.named_calls();
        assert_eq!(calls, vec![Call { id: "c1".into(), name: "notes_create".into(), args: "{\"body\":\"milk\"}".into() }]);
        assert_eq!(a.finish, "tool_calls");
        assert_eq!(a.usage, Some(Usage { prompt: 1200, cached: 1024, completion: 20 }));
    }

    #[test]
    fn reads_text_reasoning_errors_and_whole_answers() {
        let mut a = Answer::default();
        let p = a.feed(r#"{"choices":[{"delta":{"reasoning_content":"hmm"}}]}"#);
        assert_eq!(p.reasoning, "hmm");
        a.feed(r#"{"choices":[{"delta":{"content":"Hi"}}]}"#);
        assert_eq!((a.text.as_str(), a.reasoning.as_str()), ("Hi", "hmm"));
        let mut e = Answer::default();
        e.feed(r#"{"error":{"message":"quota"}}"#);
        assert_eq!(e.error.as_deref(), Some("quota"));
        let w = Answer::from_whole(r#"{"choices":[{"message":{"content":"Whole"},"finish_reason":"stop"}]}"#).unwrap();
        assert_eq!(w.text, "Whole");
        assert!(Answer::from_whole("not json").is_none());
    }
}
