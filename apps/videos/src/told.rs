//! What plays, told to the desktop ([`lite_sys::mpris`]): the dock and the lock screen show
//! it, their buttons and the media keys come back as this window's own messages.

use std::sync::{Arc, Mutex};

use lite_sys::mpris::{App, Ask, Now, Teller};

use crate::engine::State;
use crate::player::Player;
use crate::{art, model, t, APP};

/// The picture made last: its source, and its file once there is one.
type Picture = Arc<Mutex<(String, Option<String>)>>;

#[derive(Default)]
pub struct Told {
    teller: Option<Teller>,
    picture: Picture,
}

/// The message to this window for what was asked.
fn message(a: Ask) -> String {
    let (command, value) = match a {
        Ask::Show => return "show".into(),
        Ask::Play => ("play", None),
        Ask::Pause => ("pause", None),
        Ask::Toggle => ("toggle", None),
        Ask::Stop => ("stop", None),
        Ask::Next => ("next", None),
        Ask::Previous => ("previous", None),
        Ask::Skip(s) => ("forward", Some(s)),
        Ask::Seek(s) => ("seek", Some(s)),
    };
    format!("control {}", serde_json::json!({ "command": command, "value": value }))
}

impl Told {
    /// Says what the player does now; only a change goes further.
    pub fn tell(&mut self, p: &Player) {
        let now = p.current().filter(|_| !matches!(p.st.state, State::Error | State::Ended)).map(|it| Now {
            title: p.title(),
            artist: p.subtitle(),
            cover: self.cover(&model::item_art(it)),
            playing: p.playing(),
            length: p.duration(),
            next: p.has_next(),
            previous: p.has_prev(),
        });
        if self.teller.is_none() && now.is_some() {
            let app = App { bus: "lite_videos", name: t("plugin.videos.title").into(), desktop: APP };
            self.teller = Teller::new(app, |a| {
                lite_core::bus::send(APP, &message(a));
            });
        }
        if let Some(b) = &self.teller {
            b.set(now, p.position());
        }
    }

    /// The file of a picture: made on a thread the first time, then the window is told.
    fn cover(&self, source: &str) -> String {
        let Ok(mut p) = self.picture.lock() else { return String::new() };
        if p.0 == source {
            return p.1.clone().unwrap_or_default();
        }
        *p = (source.to_string(), None);
        if source.is_empty() {
            return String::new();
        }
        let (source, out) = (source.to_string(), self.picture.clone());
        std::thread::spawn(move || {
            let Some(f) = art::file(&source) else { return };
            if let Ok(mut p) = out.lock() {
                if p.0 != source {
                    return;
                }
                p.1 = Some(f.to_string_lossy().into_owned());
            }
            lite_core::bus::send(APP, "told");
        });
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_asked_becomes_a_command() {
        assert_eq!(message(Ask::Toggle), r#"control {"command":"toggle","value":null}"#);
        assert_eq!(message(Ask::Skip(-10.0)), r#"control {"command":"forward","value":-10.0}"#);
        assert_eq!(message(Ask::Show), "show");
    }
}
