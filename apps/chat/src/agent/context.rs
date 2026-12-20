//! The model's window (LiteAura's `ai_context.rs`, `agent_steps.rs`,
//! `chat_summary.rs`): token estimates, keeping a request within 80 % of the
//! window, clipping old tool results, when to summarize and what to fold.
//!
//! Messages are OpenAI chat messages as JSON: `{role, content, tool_calls?,
//! tool_call_id?}`.

use serde_json::Value;

/// Used when nothing says better: small enough for most local servers.
pub const DEFAULT_LIMIT: usize = 32_768;
/// The share of the window a request may fill; the rest is the answer's.
const PROMPT_SHARE: f64 = 0.80;
/// Above this share of the window a chat is summarized.
pub const SUMMARY_AT: f64 = 0.60;
/// Past this many tokens a chat is summarized whatever the window.
pub const SUMMARY_CAP: usize = 256_000;
/// More user and assistant messages than this since the summary: summarize.
pub const FOLD_AT_MESSAGES: usize = 40;
/// The newest part kept word for word by a summary.
pub const KEEP_TOKENS: usize = 15_000;
const KEEP_MAX_MESSAGES: usize = 20;

/// Long tool results: past `RESULTS_WHOLE + RESULTS_BATCH` of them, all but the
/// newest five are cut to head and tail, five at a time (so a cached prompt
/// changes rarely).
const RESULT_CLIP_AT: usize = 2_000;
const RESULT_HEAD: usize = 1_200;
const RESULT_TAIL: usize = 500;
const RESULTS_WHOLE: usize = 5;
const RESULTS_BATCH: usize = 5;
pub const RESULT_CUT_MARK: &str = "characters of this result cut; run the tool again if you need them";

/// A rough token count that leans high: about three characters per token for
/// prose, fewer for JSON.
pub fn estimate_tokens(text: &str) -> usize {
    let chars = text.chars().count();
    let punct = text.chars().filter(|c| "{}[]\":,<>/\\=_".contains(*c)).count();
    (chars + punct) / 3 + 4
}

fn content(m: &Value) -> &str {
    m.get("content").and_then(Value::as_str).unwrap_or("")
}

fn role(m: &Value) -> &str {
    m.get("role").and_then(Value::as_str).unwrap_or("")
}

pub fn message_tokens(m: &Value) -> usize {
    let calls = m.get("tool_calls").map(|c| estimate_tokens(&c.to_string())).unwrap_or(0);
    estimate_tokens(content(m)) + calls + 4
}

pub fn estimate_messages(ms: &[Value]) -> usize {
    ms.iter().map(message_tokens).sum()
}

pub fn prompt_budget(limit: usize) -> usize {
    ((limit as f64) * PROMPT_SHARE) as usize
}

/// The size the gauge measures against.
pub fn gauge_scale(limit: usize) -> usize {
    limit.min((SUMMARY_CAP as f64 / SUMMARY_AT) as usize)
}

/// The request size at which a chat with this window is summarized.
pub fn summary_threshold(limit: usize) -> usize {
    ((limit as f64 * SUMMARY_AT) as usize).min(SUMMARY_CAP)
}

/// The window of well-known model families (LiteAura's table), else
/// [`DEFAULT_LIMIT`].
pub fn window_of(model: &str) -> usize {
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
    TABLE.iter().find(|(k, _)| m.contains(k)).map(|(_, v)| *v).unwrap_or(DEFAULT_LIMIT)
}

fn head_tail(text: &str, head: usize, tail: usize, note: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= head + tail {
        return text.to_string();
    }
    let h: String = chars[..head].iter().collect();
    let t: String = chars[chars.len() - tail..].iter().collect();
    format!("{h}\n[… {} {note} …]\n{t}", chars.len() - head - tail)
}

/// Whether message `i` must go with the one before it (a tool result after its
/// call), so dropping never splits a call from its results.
fn bound_to_previous(ms: &[Value], i: usize) -> bool {
    role(&ms[i]) == "tool"
}

/// Fits `ms` (system first) under `limit`: the system prompt and the newest
/// message stay whole; older long messages are cut to head and tail, oldest
/// first; then the oldest go, a call always with its results, and the history
/// never opens with an assistant message or a tool result. Returns the
/// messages and their estimated size.
pub fn fit(mut ms: Vec<Value>, limit: usize) -> (Vec<Value>, usize) {
    let budget = prompt_budget(limit);
    let mut used = estimate_messages(&ms);
    if used <= budget || ms.len() <= 2 {
        return (ms, used);
    }
    let first = 1;
    let last = ms.len() - 1;
    for m in ms.iter_mut().take(last).skip(first) {
        if used <= budget {
            break;
        }
        let c = content(m);
        if c.chars().count() > 1_600 {
            let before = message_tokens(m);
            let short = head_tail(c, 800, 400, "characters left out to fit the model's context");
            m["content"] = Value::String(short);
            used = used - before + message_tokens(m);
        }
    }
    while used > budget && ms.len() > first + 1 {
        // The oldest message and everything bound to it.
        let mut n = 1;
        while first + n < ms.len() - 1 && bound_to_previous(&ms, first + n) {
            n += 1;
        }
        if first + n >= ms.len() {
            break;
        }
        for gone in ms.drain(first..first + n) {
            used -= message_tokens(&gone);
        }
        while ms.len() > first + 1 && matches!(role(&ms[first]), "assistant" | "tool") {
            let gone = ms.remove(first);
            used -= message_tokens(&gone);
        }
    }
    (ms, used)
}

fn is_result(m: &Value) -> bool {
    role(m) == "tool" || (role(m) == "user" && content(m).starts_with("[Done]"))
}

/// Cuts all but the newest long tool results to head and tail, in batches.
/// True when something was cut.
pub fn clip_old_results(ms: &mut [Value]) -> bool {
    let long: Vec<usize> = ms
        .iter()
        .enumerate()
        .filter(|(_, m)| is_result(m) && content(m).chars().count() > RESULT_CLIP_AT && !content(m).contains(RESULT_CUT_MARK))
        .map(|(i, _)| i)
        .collect();
    if long.len() < RESULTS_WHOLE + RESULTS_BATCH {
        return false;
    }
    for &i in &long[..long.len() - RESULTS_WHOLE] {
        let short = head_tail(content(&ms[i]), RESULT_HEAD, RESULT_TAIL, RESULT_CUT_MARK);
        ms[i]["content"] = Value::String(short);
    }
    true
}

/// Whether a turn starts at log message `i`: a user message that is not a tool
/// result and not a note.
pub fn turn_start(m: &Value) -> bool {
    role(m) == "user" && content(m).starts_with("## Context")
}

/// Whether the log should be summarized now: the last request used more than
/// the threshold, or there are many messages.
pub fn wants_summary(log: &[Value], used: usize, limit: usize) -> bool {
    let talk = log.iter().filter(|m| matches!(role(m), "user" | "assistant") && !content(m).is_empty()).count();
    let turns = log.iter().filter(|m| turn_start(m)).count();
    turns >= 2 && (used >= summary_threshold(limit) || talk > FOLD_AT_MESSAGES)
}

/// Where the part kept word for word starts: at a turn's first message, the
/// newest turns up to [`KEEP_TOKENS`] (15 % of a small window) and 20 messages,
/// never fewer than the last turn. `None` when there is nothing to fold.
pub fn keep_from(log: &[Value], limit: usize) -> Option<usize> {
    let budget = KEEP_TOKENS.min(limit * 15 / 100);
    let starts: Vec<usize> = (0..log.len()).filter(|&i| turn_start(&log[i])).collect();
    let mut keep = *starts.last()?;
    for &s in starts.iter().rev().skip(1) {
        let size = estimate_messages(&log[s..]);
        let count = log[s..].iter().filter(|m| matches!(role(m), "user" | "assistant")).count();
        if size > budget || count > KEEP_MAX_MESSAGES {
            break;
        }
        keep = s;
    }
    (keep > 0).then_some(keep)
}

/// The folded part as the summarizer reads it: user and assistant words, and
/// each tool call as one line with its arguments (never its output).
pub fn fold_text(part: &[Value]) -> String {
    let mut out = String::new();
    for m in part {
        match role(m) {
            "user" => {
                let c = content(m);
                if c.starts_with("[Done]") {
                    continue;
                }
                // The user's words, without the context block.
                let words = c.split_once("## The user's message\n").map(|(_, w)| w).unwrap_or(c);
                out.push_str("USER: ");
                out.push_str(words.trim());
                out.push('\n');
            }
            "assistant" => {
                let c = content(m).trim();
                if !c.is_empty() {
                    out.push_str("ASSISTANT: ");
                    out.push_str(c);
                    out.push('\n');
                }
                for call in m.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
                    let name = call.pointer("/function/name").and_then(Value::as_str).unwrap_or("");
                    let args = call.pointer("/function/arguments").and_then(Value::as_str).unwrap_or("");
                    let line: String = format!("TOOL {name} {args}").chars().take(240).collect();
                    out.push_str(&line);
                    out.push('\n');
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn m(role: &str, c: &str) -> Value {
        json!({ "role": role, "content": c })
    }

    #[test]
    fn fit_keeps_system_and_newest_and_never_splits_calls() {
        let big = "x".repeat(6_000);
        let mut ms = vec![m("system", "rules")];
        for _ in 0..6 {
            ms.push(m("user", "## Context\nq"));
            ms.push(json!({"role": "assistant", "content": "", "tool_calls": [{"id": "1", "type": "function", "function": {"name": "a", "arguments": "{}"}}]}));
            ms.push(json!({"role": "tool", "tool_call_id": "1", "content": big}));
            ms.push(m("assistant", "done"));
        }
        ms.push(m("user", "newest"));
        let (out, used) = fit(ms, 4_000);
        assert_eq!(role(&out[0]), "system");
        assert_eq!(content(out.last().unwrap()), "newest");
        assert!(used <= prompt_budget(4_000));
        // No tool result without its call right before it.
        for i in 1..out.len() {
            if role(&out[i]) == "tool" {
                assert!(matches!(role(&out[i - 1]), "assistant" | "tool"));
            }
        }
        assert!(!matches!(role(&out[1]), "assistant" | "tool"));
    }

    #[test]
    fn old_results_are_clipped_in_batches() {
        let r = || json!({"role": "tool", "tool_call_id": "1", "content": "y".repeat(5_000)});
        let mut ms: Vec<Value> = (0..9).map(|_| r()).collect();
        assert!(!clip_old_results(&mut ms));
        ms.push(r());
        assert!(clip_old_results(&mut ms));
        assert!(content(&ms[0]).contains(RESULT_CUT_MARK));
        assert!(!content(&ms[9]).contains(RESULT_CUT_MARK));
        assert!(!clip_old_results(&mut ms));
    }

    #[test]
    fn summary_folds_older_turns_only() {
        let mut log = Vec::new();
        for i in 0..30 {
            log.push(m("user", &format!("## Context\nnow\n\n## The user's message\nquestion {i}")));
            log.push(m("assistant", &"answer ".repeat(200)));
        }
        assert!(wants_summary(&log, 0, 1_000_000));
        let k = keep_from(&log, 32_768).unwrap();
        assert!(k > 0 && turn_start(&log[k]));
        let text = fold_text(&log[..k]);
        assert!(text.starts_with("USER: question 0"));
        assert!(!text.contains("## Context"));
        assert_eq!(keep_from(&log[..2], 32_768), None);
    }

    #[test]
    fn windows_by_family() {
        assert_eq!(window_of("deepseek-chat"), 1_000_000);
        assert_eq!(window_of("my-local"), DEFAULT_LIMIT);
        assert_eq!(summary_threshold(1_000_000), SUMMARY_CAP);
    }
}
