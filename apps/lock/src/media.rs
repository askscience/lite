//! What plays, for the lock screen's three buttons: Lite Music's player through its
//! messages (docs/messages.md, "The music player"), any other player through MPRIS on
//! the session bus. The bus is read on a thread, so a player that hangs never holds
//! the password field; the thread wakes the screen with a `media` message.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use lite_core::bus;
use lite_sys::dbus::{Bus, Value};

pub const PLAYER: &str = "lite-music-player";
const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const IFACE: &str = "org.mpris.MediaPlayer2.Player";

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Lite,
    /// The player's bus name.
    Mpris(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub source: Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    Previous,
    Toggle,
    Next,
}

/// Lite Music's state (`player <json>`); `None` when it is stopped.
pub fn lite(json: &str) -> Option<Track> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let state = s("state");
    if !matches!(state.as_str(), "playing" | "paused" | "loading") {
        return None;
    }
    let first = |a: String, b: String| if a.is_empty() { b } else { a };
    let title = first(first(s("title"), s("stream_title")), s("station"));
    (!title.is_empty()).then(|| Track { artist: first(s("artist"), s("station")), title, playing: state != "paused", source: Source::Lite })
}

pub fn act(source: &Source, what: Do) {
    match source {
        Source::Lite => {
            bus::send(PLAYER, match what {
                Do::Previous => "previous",
                Do::Toggle => "toggle",
                Do::Next => "next",
            });
        }
        Source::Mpris(name) => {
            let name = name.clone();
            std::thread::spawn(move || {
                let Ok(mut b) = Bus::session() else { return };
                b.timeout = Duration::from_secs(3);
                let member = match what {
                    Do::Previous => "Previous",
                    Do::Toggle => "PlayPause",
                    Do::Next => "Next",
                };
                let _ = b.call(&name, PATH, IFACE, member, vec![]);
            });
        }
    }
}

/// The player to show from `props` (`GetAll` of its Player interface).
fn track(name: &str, props: &Value) -> Option<Track> {
    let status = props.get("PlaybackStatus").and_then(Value::as_str).unwrap_or("Stopped");
    let meta = props.get("Metadata")?;
    let title = meta.get("xesam:title").and_then(Value::as_str).unwrap_or("").to_string();
    if status == "Stopped" || title.is_empty() {
        return None;
    }
    let artist = meta.get("xesam:artist").map(|v| v.strings().join(", ")).unwrap_or_default();
    Some(Track { title, artist, playing: status == "Playing", source: Source::Mpris(name.to_string()) })
}

/// Follows the MPRIS players: the one that plays, else one that is paused.
pub fn follow(out: Arc<Mutex<Option<Track>>>, wake: &'static str) {
    std::thread::spawn(move || {
        let Ok(mut b) = Bus::session() else { return };
        b.timeout = Duration::from_secs(3);
        let _ = b.add_match(&format!("type='signal',path='{PATH}',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged'"));
        let _ = b.add_match("type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0namespace='org.mpris.MediaPlayer2'");
        loop {
            let Ok(names) = b.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "ListNames", vec![]) else { return };
            let names = names.first().map(Value::strings).unwrap_or_default();
            let mut best: Option<Track> = None;
            for n in names.iter().filter(|n| n.starts_with(PREFIX)) {
                if let Some(t) = b.get_all(n, PATH, IFACE).ok().and_then(|p| track(n, &p)) {
                    if t.playing || best.is_none() {
                        let playing = t.playing;
                        best = Some(t);
                        if playing {
                            break;
                        }
                    }
                }
            }
            if let Ok(mut o) = out.lock() {
                if *o != best {
                    *o = best;
                    bus::send(wake, "media");
                }
            }
            // Asleep until a player says something; a burst counts once.
            loop {
                match b.wait_signals(Duration::from_secs(3600)) {
                    Ok(s) if s.is_empty() => {}
                    Ok(_) => break,
                    Err(_) => return,
                }
            }
            std::thread::sleep(Duration::from_millis(80));
            let _ = b.signals();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lite_music_states() {
        let t = lite(r#"{"state":"playing","title":"Song","artist":"Band","station":""}"#).unwrap();
        assert_eq!((t.title.as_str(), t.artist.as_str(), t.playing), ("Song", "Band", true));
        let r = lite(r#"{"state":"paused","title":"","stream_title":"","station":"Radio"}"#).unwrap();
        assert_eq!((r.title.as_str(), r.playing), ("Radio", false));
        assert!(lite(r#"{"state":"stopped","title":"Song"}"#).is_none());
        assert!(lite("nonsense").is_none());
    }

    #[test]
    fn mpris_properties() {
        let p = Value::dict(vec![
            ("PlaybackStatus", Value::str("Paused")),
            ("Metadata", Value::dict(vec![("xesam:title", Value::str("Film")), ("xesam:artist", Value::Array(lite_sys::dbus::Ty::Str, vec![Value::str("A"), Value::str("B")]))])),
        ]);
        let t = track("org.mpris.MediaPlayer2.x", &p).unwrap();
        assert_eq!((t.title.as_str(), t.artist.as_str(), t.playing), ("Film", "A, B", false));
        assert!(track("x", &Value::dict(vec![("PlaybackStatus", Value::str("Playing"))])).is_none());
    }
}
