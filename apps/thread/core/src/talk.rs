//! The questions and answers inside lite-chat's own files, for a search.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::Value;

use crate::words;

/// One question with everything that was answered to it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Said {
    /// Its number in the chat.
    pub n: usize,
    /// When it was asked; 0 when the chat did not keep it.
    pub at: i64,
    pub ask: String,
    pub answer: String,
}

/// The questions of a chat, out of its rows.
pub fn said(rows: &[Value]) -> Vec<Said> {
    let mut out: Vec<Said> = Vec::new();
    for r in rows {
        let text = r["text"].as_str().unwrap_or("");
        match r["role"].as_str() {
            Some("user") => out.push(Said { n: out.len(), at: r["data"]["at"].as_i64().unwrap_or(0), ask: text.into(), answer: String::new() }),
            Some("assistant") => {
                if let Some(s) = out.last_mut() {
                    if !s.answer.is_empty() {
                        s.answer.push_str("\n\n");
                    }
                    s.answer.push_str(text);
                }
            }
            _ => {}
        }
    }
    out
}

/// The chat `id` of `folder`, read again only when `updated` says it changed.
pub fn read(folder: &Path, id: &str, updated: i64) -> Arc<Vec<Said>> {
    type Known = HashMap<std::path::PathBuf, (i64, Arc<Vec<Said>>)>;
    static KNOWN: OnceLock<Mutex<Known>> = OnceLock::new();
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Arc::default();
    }
    let path = folder.join(format!("{id}.json"));
    let known = KNOWN.get_or_init(Mutex::default);
    if let Some((_, s)) = known.lock().ok().as_ref().and_then(|k| k.get(&path)).filter(|k| k.0 == updated) {
        return s.clone();
    }
    let v: Value = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let s = Arc::new(v["rows"].as_array().map(|r| said(r)).unwrap_or_default());
    if let Ok(mut k) = known.lock() {
        k.insert(path, (updated, s.clone()));
    }
    s
}

/// The sentence of `text` (Markdown) where one of the searched words stands, else its
/// first one.
pub fn sentence(text: &str, query: &[String]) -> String {
    let mut code = false;
    let mut first = String::new();
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            code = !code;
            continue;
        }
        let l = line.trim().trim_start_matches(['#', '>', '-', '+', '|', ' ']);
        let l: String = l.chars().filter(|c| !matches!(c, '*' | '`')).collect();
        for s in sentences(&l) {
            if query.iter().any(|q| words::matches(std::slice::from_ref(q), s)) {
                return around(s, query);
            }
            if first.is_empty() && !code {
                first = around(s, &[]);
            }
        }
    }
    first
}

/// The last question with the start of its answer, one line each, for a card.
pub fn last(said: &[Said]) -> String {
    const MOST: usize = 170;
    let Some(s) = said.last() else { return String::new() };
    let mut out = String::new();
    let mut code = false;
    for l in s.answer.lines() {
        if l.trim_start().starts_with("```") {
            code = !code;
        } else if !code && !l.contains('|') {
            for w in l.trim_start_matches(['#', '>', ' ']).split_whitespace() {
                if out.chars().count() + w.chars().count() >= MOST {
                    // A mark that was opened and is not closed any more would show.
                    return format!("{}\n{}…", one_line(&s.ask), out.replace(['*', '`'], ""));
                }
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(w);
            }
        }
    }
    if out.is_empty() && !s.answer.trim().is_empty() {
        // Only code or a table.
        out.push('…');
    }
    format!("{}\n{}", one_line(&s.ask), out.replace(['*', '`'], ""))
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn sentences(s: &str) -> impl Iterator<Item = &str> {
    let mut rest = s;
    std::iter::from_fn(move || {
        if rest.trim().is_empty() {
            return None;
        }
        // An end is a mark with a space after it, so "9.40" and "example.org" stay whole.
        let end = rest.char_indices().find(|&(i, c)| {
            let next = rest[i + c.len_utf8()..].chars().next();
            matches!(c, '。' | '！' | '？') || matches!(c, '.' | '?' | '!') && next.is_some_and(char::is_whitespace)
        });
        let at = end.map_or(rest.len(), |(i, c)| i + c.len_utf8());
        let (a, b) = rest.split_at(at);
        rest = b;
        Some(a.trim())
    })
}

/// A long sentence is cut to what stands around the word.
fn around(s: &str, query: &[String]) -> String {
    const MOST: usize = 150;
    if s.chars().count() <= MOST {
        return s.into();
    }
    let w: Vec<&str> = s.split_whitespace().collect();
    let hit = w.iter().position(|w| query.iter().any(|q| words::matches(std::slice::from_ref(q), w))).unwrap_or(0);
    let from = hit.saturating_sub(8);
    let mut out = String::from(if from > 0 { "…" } else { "" });
    for (i, w) in w[from..].iter().enumerate() {
        if out.chars().count() + w.chars().count() > MOST {
            out.push('…');
            break;
        }
        if i > 0 {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn answers_belong_to_their_question() {
        let rows = [json!({"role": "user", "text": "One?", "data": {"at": 7}}), json!({"role": "assistant", "text": "a"}), json!({"role": "tool"}), json!({"role": "assistant", "text": "b"}), json!({"role": "user", "text": "Two?"})];
        let s = said(&rows);
        assert_eq!((s.len(), s[0].at, s[0].answer.as_str()), (2, 7, "a\n\nb"));
        assert_eq!((s[1].n, s[1].at, s[1].answer.as_str()), (1, 0, ""));
    }

    #[test]
    fn the_sentence_with_the_word() {
        let q = words::split("tram");
        let text = "Yes, but it costs 3.40 on board.\n\n## Better\n- Buy the **card**: it works on the tram to Belem too. Keep it.";
        assert_eq!(sentence(text, &q), "Buy the card: it works on the tram to Belem too.");
        assert_eq!(sentence(text, &words::split("nothing")), "Yes, but it costs 3.40 on board.");
        let long = format!("{} tram {}", "before ".repeat(60), "after ".repeat(60));
        let s = sentence(&long, &q);
        assert!(s.contains("tram") && s.starts_with('…') && s.chars().count() < 160, "{s}");
    }

    #[test]
    fn the_last_words_of_a_chat() {
        let said = |ask: &str, answer: &str| Said { ask: ask.into(), answer: answer.into(), ..Default::default() };
        assert_eq!(last(&[said("One?", "No."), said("Two\nlines?", "## Yes\n\nThe **28**.\n```\ncode\n```")]), "Two lines?\nYes The 28.");
        let long = last(&[said("Long?", &"word ".repeat(100))]);
        assert!(long.ends_with('…') && long.chars().count() < 185);
        assert_eq!(last(&[]), "");
        assert_eq!(last(&[said("Table", "|a|b|\n|-|-|")]), "Table\n…");
    }
}
