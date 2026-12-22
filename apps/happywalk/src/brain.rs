//! The people of the case, played by the assistant's model: LiteAura's
//! `/api/happywalk/brain` route, on Lite's AI settings ([`lite_ai`]).
//!
//! The game sends who the model plays, the conversation so far and what the
//! detective says now; the model answers `{"action": ..., "say": ...}`, checked
//! here. Anything else (the assistant off, no model, a late or odd answer) is no
//! answer, and the chat says so. Each request runs on a thread of its own.

use std::time::{Duration, Instant};

use happywalk_game::bridge::{exports, Outside};
use lite_ai::ask::{ask, Ask};
use serde::Deserialize;
use serde_json::{json, Value};

/// A conversation can wait for its answer, but not for ever (the game gives
/// up after 25 s).
const WITHIN: Duration = Duration::from_secs(20);
const LINE_MAX_CHARS: usize = 600;

#[derive(Deserialize, Default)]
#[serde(default)]
struct Request {
    persona: String,
    history: Vec<Turn>,
    situation: String,
    allowed_actions: Vec<String>,
    lang: String,
}

/// One turn: `from` is `"detective"` or `"them"`.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Turn {
    from: String,
    text: String,
}

/// The languages of Lite by their English names, for the prompt.
fn language(lang: &str) -> &'static str {
    match lang.split(['-', '_']).next().unwrap_or("") {
        "bg" => "Bulgarian",
        "cs" => "Czech",
        "da" => "Danish",
        "de" => "German",
        "el" => "Greek",
        "es" => "Spanish",
        "et" => "Estonian",
        "fi" => "Finnish",
        "fr" => "French",
        "ga" => "Irish",
        "hr" => "Croatian",
        "hu" => "Hungarian",
        "it" => "Italian",
        "lt" => "Lithuanian",
        "lv" => "Latvian",
        "mt" => "Maltese",
        "nl" => "Dutch",
        "pl" => "Polish",
        "pt" => "Portuguese",
        "ro" => "Romanian",
        "ru" => "Russian",
        "sk" => "Slovak",
        "sl" => "Slovenian",
        "sv" => "Swedish",
        "uk" => "Ukrainian",
        _ => "English",
    }
}

fn system_prompt(r: &Request) -> String {
    let actions = if r.allowed_actions.is_empty() {
        "\"action\": \"\" (there is nothing to do, only something to say)".to_string()
    } else {
        let list: Vec<String> = r.allowed_actions.iter().map(|a| format!("\"{a}\"")).collect();
        format!("\"action\": one of [{}], or \"\" when none fits", list.join(", "))
    };
    format!(
        "{who}\n\
         Answer at once, without deliberating, with one JSON object and nothing else: \
         {{{actions}, \"say\": your reply, in {language}, at most 70 words}}.",
        who = r.persona,
        language = language(&r.lang),
    )
}

/// The whole exchange as chat messages: the persona, every earlier turn
/// (theirs in the answer's own shape), and what the detective says now.
fn messages(r: &Request) -> Vec<(&'static str, String)> {
    let mut out = vec![("system", system_prompt(r))];
    for turn in &r.history {
        out.push(if turn.from == "detective" {
            ("user", turn.text.clone())
        } else {
            ("assistant", json!({ "action": "", "say": turn.text }).to_string())
        });
    }
    out.push(("user", r.situation.clone()));
    out
}

/// The model's text as a checked answer: the first JSON object in it, an
/// action the game offered (else none), a line of reasonable length.
fn parse(text: &str, allowed: &[String]) -> Option<Value> {
    let (start, end) = (text.find('{')?, text.rfind('}')?);
    let v: Value = serde_json::from_str(text.get(start..=end)?).ok()?;
    // Models fill a field they have no use for in their own ways: anything that
    // is not an offered action is no action.
    let mut action = v["action"].as_str().unwrap_or_default().trim().to_lowercase();
    if !allowed.contains(&action) {
        action.clear();
    }
    let line = v["say"].as_str().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
    let say: String = line.chars().take(LINE_MAX_CHARS).collect();
    (!action.is_empty() || !say.is_empty()).then(|| json!({ "action": action, "say": say }))
}

/// The answer to one request, as the game takes it: empty for none.
fn answer(cfg: &lite_ai::Config, request_json: &str) -> String {
    let r: Request = match serde_json::from_str(request_json) {
        Ok(r) => r,
        Err(_) => return String::new(),
    };
    // Somebody must be played: the game always says who.
    if r.persona.trim().is_empty() {
        return String::new();
    }
    // Many of these models reason before they answer, and the trace counts
    // against the limit: there is room for it.
    let q = Ask { messages: messages(&r), json: true, max_tokens: 700, temperature: 0.9, timeout: WITHIN };
    match ask(cfg, &q) {
        Ok(text) => match parse(&text, &r.allowed_actions) {
            Some(v) => v.to_string(),
            None => {
                eprintln!("{}: the model's answer was not usable ({} characters)", crate::APP, text.len());
                String::new()
            }
        },
        Err(e) => {
            eprintln!("{}: no answer from the model: {e:?}", crate::APP);
            String::new()
        }
    }
}

/// The game's calls to the outside.
pub struct Host;

impl Outside for Host {
    fn brain(&self, id: u32, request_json: &str) {
        let request = request_json.to_string();
        std::thread::spawn(move || {
            let started = Instant::now();
            let text = answer(&lite_ai::Config::load(), &request);
            exports::hw_brain_answered(id, &text, started.elapsed().as_secs_f64() * 1000.0);
        });
    }

    fn log(&self, line: &str) {
        if std::env::var_os("LITE_HAPPYWALK_LOG").is_some() {
            eprintln!("{line}");
        }
    }

    fn save_clip(&self) {
        crate::clip::press();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn keeps_an_offered_action_and_a_line_of_reasonable_length() {
        let allowed = vec!["stop".to_string()];
        assert_eq!(parse(r#"Sure! {"action": "Stop", "say": "Fermo,  fermo."} "#, &allowed), Some(json!({"action": "stop", "say": "Fermo, fermo."})));
        assert_eq!(parse(r#"{"action": ["fly"], "say": "Magari."}"#, &allowed).unwrap()["action"], "");
        assert_eq!(parse("no idea", &allowed), None);
        assert_eq!(parse(r#"{"action": "", "say": ""}"#, &allowed), None);
        let long = json!({"say": "a".repeat(2000)}).to_string();
        assert_eq!(parse(&long, &[]).unwrap()["say"].as_str().unwrap().len(), LINE_MAX_CHARS);
    }

    #[test]
    fn a_fake_model_plays_a_person() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", l.local_addr().unwrap());
        let served = std::thread::spawn(move || {
            let mut post = String::new();
            for c in l.incoming().flatten() {
                let mut c = c;
                // The headers, then as much body as they say.
                let mut got = Vec::new();
                let mut buf = vec![0u8; 65536];
                loop {
                    let n = c.read(&mut buf).unwrap_or(0);
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).into_owned();
                    let whole = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                        let length = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:")?.trim().parse::<usize>().ok());
                        body.len() >= length.unwrap_or(0)
                    });
                    if n == 0 || whole {
                        break;
                    }
                }
                let body = r#"{"choices":[{"message":{"content":"{\"action\":\"\",\"say\":\"Ero al forno.\"}"}}]}"#;
                let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let text = String::from_utf8_lossy(&got).into_owned();
                if text.starts_with("POST") {
                    post = text;
                    break;
                }
            }
            post
        });
        let cfg = lite_ai::Config { provider: "openai".into(), openai_base_url: url, openai_model: "fake".into(), ..Default::default() };
        let request = json!({ "persona": "You are the baker.", "history": [{"from": "detective", "text": "Hello"}, {"from": "them", "text": "Hi"}], "situation": "Where were you?", "allowed_actions": [], "lang": "it" });
        let v: Value = serde_json::from_str(&answer(&cfg, &request.to_string())).unwrap();
        assert_eq!(v["say"], "Ero al forno.");
        let sent = served.join().unwrap();
        assert!(sent.contains("in Italian") && sent.contains("Where were you?"));
    }

    #[test]
    fn nobody_answers_without_an_assistant_or_a_persona() {
        assert_eq!(answer(&lite_ai::Config { enabled: false, ..Default::default() }, r#"{"persona": "x"}"#), "");
        assert_eq!(answer(&lite_ai::Config::default(), "{}"), "");
    }
}
