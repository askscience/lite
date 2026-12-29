//! The thread as the home of the phone app (`LITE_UI_PHONE=1`): one window on the whole
//! screen that never closes. What Lite's desktop does around the thread, the Android app
//! does here. It starts this program and hears it by the lines on its output, one JSON
//! object each ([`say`]); it speaks by the same messages as on a computer, and `phone
//! <json>` tells what only the phone knows ([`State`]).

use std::sync::OnceLock;

use lite_sys::media::{Source, Track};
use lite_thread_core::moment::seconds;
use lite_thread_core::words;
use lite_thread_core::{Moment, Open, When};
use serde::Deserialize;

pub fn on() -> bool {
    static P: OnceLock<bool> = OnceLock::new();
    *P.get_or_init(|| std::env::var_os("LITE_UI_PHONE").is_some())
}

/// Asks the Android app for something: `{"do": what, …}`.
pub fn say(what: &str, mut with: serde_json::Value) {
    use std::io::Write;
    if !with.is_object() {
        with = serde_json::json!({});
    }
    with["do"] = what.into();
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{with}");
    let _ = out.flush();
}

/// Something that can be asked for, with its name in the phone's language.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Named {
    pub id: String,
    pub name: String,
}

/// The computer this phone is paired with, or the invitation to pair one.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Computer {
    pub name: String,
    pub how: String,
    pub actions: Vec<Named>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Music {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// The file of the cover, or nothing.
    pub cover: String,
    /// Previous, play or pause, next.
    pub actions: Vec<Named>,
}

/// What this phone did with the computer: a file that went from one to the other, a chat.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Moved {
    /// "files" or "chat".
    pub app: String,
    pub name: String,
    pub how: String,
    /// Seconds or milliseconds since the epoch.
    pub at: i64,
    /// What Android opens it by; empty when it cannot be opened here.
    pub uri: String,
    /// The folder it is in.
    pub place: String,
    /// The file of a small picture of it.
    pub picture: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct State {
    pub computer: Option<Computer>,
    pub music: Option<Music>,
    pub moved: Vec<Moved>,
    pub apps: Vec<Named>,
    /// An app has room beside the thread (a tablet).
    pub wide: bool,
}

impl State {
    pub fn track(&self) -> Option<Track> {
        self.music.as_ref().map(|m| Track { title: m.title.clone(), artist: m.artist.clone(), playing: m.playing, cover: m.cover.clone(), source: Source::Lite })
    }

    /// The computer, as a thing of now.
    pub fn computer(&self, at: i64) -> Option<Moment> {
        let c = self.computer.as_ref()?;
        Some(Moment { id: "computer".into(), app: "computer".into(), title: c.name.clone(), sub: c.how.clone(), at, when: When::Now, open: Open::Program("computer".into()), ..Default::default() })
    }

    /// The files that went, between two times.
    pub fn moved(&self, from: i64, to: i64) -> Vec<Moment> {
        self.moved.iter().map(file).filter(|m| (from..to).contains(&m.at)).collect()
    }

    /// The files whose names have these words.
    pub fn found(&self, query: &[String]) -> Vec<Moment> {
        self.moved.iter().filter(|m| words::matches(query, &m.name)).map(file).collect()
    }

    /// The apps, all of them or the ones a search starts to name.
    pub fn apps(&self, typed: &str, at: i64) -> Vec<Moment> {
        let typed = words::plain(typed.trim());
        self.apps
            .iter()
            .filter(|a| typed.is_empty() || called(&a.name, &a.id, &typed))
            .map(|a| Moment { id: format!("app:{}", a.id), app: a.id.clone(), title: a.name.clone(), at, when: When::Now, open: Open::Program(a.id.clone()), ..Default::default() })
            .collect()
    }
}

/// Whether an app is meant by what was typed (plain): the start of its name, of a word of it,
/// or of its name in English, which is in the id of Lite's own ("files" is also "File").
pub fn called(name: &str, id: &str, typed: &str) -> bool {
    let name = words::plain(name);
    name.starts_with(typed) || name.split_whitespace().any(|w| w.starts_with(typed)) || typed.len() > 2 && id.strip_prefix("lite-").is_some_and(|i| i.starts_with(typed))
}

fn file(m: &Moved) -> Moment {
    let open = if m.uri.is_empty() { Open::Nothing } else { Open::File(m.uri.clone()) };
    let app = if m.app.is_empty() { "files".into() } else { m.app.clone() };
    let id = if m.uri.starts_with("pc:") { m.uri.clone() } else { format!("moved:{}:{}", m.at, m.name) };
    Moment { id, app, title: m.name.clone(), sub: m.how.clone(), at: seconds(m.at), open, place: if m.place.is_empty() { m.how.clone() } else { m.place.clone() }, picture: Some(m.picture.clone()).filter(|p| !p.is_empty()), ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_phone_tells() {
        let s: State = serde_json::from_str(
            r#"{"computer":{"name":"Desk","how":"Connected","actions":[{"id":"chat","name":"Chat"}]},"music":{"title":"Spirals","playing":true},
                "moved":[{"name":"menu.pdf","at":100,"uri":"content://x"},{"name":"old.txt","at":5}],"apps":[{"id":"lite-notes","name":"Note"},{"id":"lite-tasks","name":"Attività"}]}"#,
        )
        .unwrap();
        assert!(s.track().unwrap().playing);
        assert_eq!(s.computer(1).unwrap().title, "Desk");
        assert_eq!(s.moved(50, 200).len(), 1);
        assert_eq!(s.moved(0, 200)[1].open, Open::Nothing);
        assert_eq!(s.found(&words::split("menu"))[0].open, Open::File("content://x".into()));
        assert_eq!(s.apps("", 0).len(), 2);
        assert_eq!(s.apps("attiv", 0)[0].app, "lite-tasks");
        assert_eq!(serde_json::from_str::<State>("{}").unwrap(), State::default());
    }

    #[test]
    fn an_app_by_either_name() {
        assert!(called("Attività", "lite-tasks", "att") && called("File", "lite-files", "files") && called("Fogli di calcolo", "lite-sheets", "calc"));
        assert!(!called("File", "lite-files", "le") && !called("Firefox", "firefox-esr", "lite"));
    }
}
