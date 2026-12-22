//! Laura, the chronicler: a few lines retelling what happened on the planet
//! lately, written by the assistant's model in a voice the player picks.
//! LiteAura's `laura.rs`, on Lite's AI settings ([`lite_ai`]).
//!
//! The game never waits for her: it gets at once what she last wrote (or
//! nothing) and, when the Chronicle has moved on since, the model is asked on
//! a thread; the game asks again a little later. With the assistant switched
//! off, or no answer, the Chronicle still reads from its own sentences.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use lite_ai::ask::{ask, Ask};
use oorbit_sim::{Catalog, Planet};
use serde_json::{json, Value};

use crate::store::catalog;

/// How many of the latest Chronicle entries Laura retells.
const ENTRIES: usize = 20;
/// The voices she can take.
const PERSONAS: [&str; 4] = ["historian", "gossip", "grandpa", "scientist"];
const TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Desk {
    /// What the last text was about, and the text.
    told: Option<(String, String)>,
    writing: bool,
}

#[derive(Default)]
pub struct Laura {
    desk: Arc<Mutex<Desk>>,
}

impl Laura {
    /// What Laura has to say. `status` is `ready` (about the latest entries),
    /// `writing` (a new text is on its way; `text` is the previous one), `off`
    /// (no assistant) or `empty` (nothing has happened).
    pub fn tell(&self, planet: Option<&Planet>, persona: &str, lang: &str) -> Value {
        self.tell_with(lite_ai::Config::load(), planet, persona, lang)
    }

    fn tell_with(&self, cfg: lite_ai::Config, planet: Option<&Planet>, persona: &str, lang: &str) -> Value {
        if !cfg.ready() {
            return json!({ "status": "off", "text": "" });
        }
        let Some((planet, last)) = planet.and_then(|p| Some((p, p.chronicle.last()?))) else {
            return json!({ "status": "empty", "text": "" });
        };
        let persona = PERSONAS.into_iter().find(|p| *p == persona).unwrap_or(PERSONAS[0]);
        let lang = if lang.is_empty() { "en" } else { lang };
        let key = format!("{}:{}:{persona}:{lang}", last.step, planet.chronicle.len());
        let Ok(mut desk) = self.desk.lock() else {
            return json!({ "status": "off", "text": "" });
        };
        let mut previous = "";
        if let Some((about, text)) = &desk.told {
            if *about == key {
                return json!({ "status": "ready", "text": text, "persona": persona });
            }
            previous = text;
        }
        let reply = json!({ "status": "writing", "text": previous, "persona": persona });
        if !desk.writing {
            desk.writing = true;
            let (system, user) = prompt(planet, catalog(), persona, lang);
            let desk = self.desk.clone();
            std::thread::spawn(move || {
                let q = Ask { messages: vec![("system", system), ("user", user)], json: false, max_tokens: 700, temperature: 0.8, timeout: TIMEOUT };
                let text = ask(&cfg, &q);
                let Ok(mut desk) = desk.lock() else { return };
                desk.writing = false;
                match text {
                    Ok(t) if !t.is_empty() => desk.told = Some((key, t)),
                    Ok(_) => {}
                    Err(e) => eprintln!("lite-oorbit: Laura got no answer: {e:?}"),
                }
            });
        }
        reply
    }
}

fn persona_voice(persona: &str) -> &'static str {
    match persona {
        "gossip" => "the village gossip: warm, chatty, a little nosy, delighted by small news",
        "grandpa" => "a grumpy old grandpa: grumbles, compares everything to the old days, secretly proud",
        "scientist" => "a keen young scientist: curious, enthusiastic, notices causes and numbers",
        _ => "a solemn historian: measured, a little grand, as if writing for the ages",
    }
}

/// The game itself speaks only English and Italian, so Laura follows it (the
/// game sends the language it shows).
fn language(lang: &str) -> &'static str {
    match lang {
        "it" => "Italian",
        "fr" => "French",
        "de" => "German",
        "es" => "Spanish",
        _ => "English",
    }
}

/// A catalog id's English name, or the id itself.
fn name_of(catalog: &Catalog, id: &str) -> String {
    catalog
        .tech(id)
        .map(|t| t.name.clone())
        .or_else(|| catalog.building(id).map(|b| b.name.clone()))
        .or_else(|| catalog.resource(id).map(|r| r.name.clone()))
        .or_else(|| catalog.eras.iter().find(|e| e.id == id).map(|e| e.name.clone()))
        .unwrap_or_else(|| id.replace('_', " "))
}

/// The prompt: who Laura is, how the planet stands, and the latest entries
/// (oldest first) with how long ago each happened.
fn prompt(planet: &Planet, catalog: &Catalog, persona: &str, lang: &str) -> (String, String) {
    let system = format!(
        "You are Laura, the chronicler of a tiny planet in the game Oorbit. Speak as {voice}. \
         Write in {language}. Write 3 to 5 short sentences of plain prose: no lists, no headings, \
         no emoji, no quotation marks around the whole text, no dashes as punctuation. Retell only \
         what the chronicle entries say; you may add colour, feeling and a little opinion, but never \
         invent events, names, places or numbers. Mention the newest things first or build up to them.",
        voice = persona_voice(persona),
        language = language(lang),
    );
    let era = catalog.era(planet.era).map(|e| e.name.clone()).unwrap_or_default();
    let cities: Vec<String> = planet.cities.iter().map(|c| c.name.clone()).collect();
    let mut lines = Vec::new();
    let start = planet.chronicle.len().saturating_sub(ENTRIES);
    for e in &planet.chronicle[start..] {
        let hours = (planet.step - e.step) as f64 / 6.0;
        let ago = if hours < 1.0 {
            "just now".to_string()
        } else if hours < 48.0 {
            format!("{} hours ago", hours.round())
        } else {
            format!("{} days ago", (hours / 24.0).round())
        };
        let params: Vec<String> = e.params.iter().map(|(k, v)| format!("{k}: {}", name_of(catalog, v))).collect();
        lines.push(format!("- {ago}: {} ({})", e.key.replace('_', " "), params.join(", ")));
    }
    let user = format!(
        "The planet is in the {era}, with {people} people (mood {mood}%) in {count} cities: {cities}.\n\
         Chronicle entries, oldest first (planet time):\n{lines}\n\n\
         Tell the player what has happened lately.",
        people = planet.population.round(),
        mood = (planet.mood * 100.0).round(),
        count = cities.len(),
        cities = cities.join(", "),
        lines = lines.join("\n"),
    );
    (system, user)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn planet() -> Planet {
        let mut planet = Planet::new(3, "temperate", 1_794_470_400_000, catalog()).unwrap();
        planet.log(catalog(), planet.step, "tech_done", &[("tech", "fire")]);
        planet
    }

    #[test]
    fn the_prompt_names_things_and_keeps_to_the_entries() {
        let (system, user) = prompt(&planet(), catalog(), "gossip", "it");
        assert!(system.contains("Italian") && system.contains("gossip"));
        assert!(user.contains("Fire"), "ids become names: {user}");
        assert!(user.contains("tech done"));
    }

    /// A stand-in model: answers every request the same.
    fn fake_model() -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let mut c = c;
                let mut buf = [0u8; 65536];
                let _ = c.read(&mut buf);
                let body = r#"{"choices":[{"message":{"content":"Fire at last."}}]}"#;
                let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        url
    }

    #[test]
    fn she_writes_in_the_background_and_then_is_ready() {
        let cfg = lite_ai::Config { provider: "openai".into(), openai_base_url: fake_model(), openai_model: "fake".into(), ..Default::default() };
        let (laura, p) = (Laura::default(), planet());
        assert_eq!(laura.tell_with(cfg.clone(), None, "", "en")["status"], "empty");
        assert_eq!(laura.tell_with(cfg.clone(), Some(&p), "gossip", "en")["status"], "writing");
        for _ in 0..200 {
            std::thread::sleep(Duration::from_millis(20));
            let v = laura.tell_with(cfg.clone(), Some(&p), "gossip", "en");
            if v["status"] == "ready" {
                assert_eq!(v["text"], "Fire at last.");
                // Another voice starts again, keeping the old text meanwhile.
                let v = laura.tell_with(cfg, Some(&p), "grandpa", "en");
                assert_eq!((&v["status"], &v["text"]), (&json!("writing"), &json!("Fire at last.")));
                return;
            }
        }
        panic!("no text");
    }

    #[test]
    fn without_an_assistant_she_is_off() {
        let cfg = lite_ai::Config { enabled: false, ..Default::default() };
        assert_eq!(Laura::default().tell_with(cfg, Some(&planet()), "", "en")["status"], "off");
    }
}
