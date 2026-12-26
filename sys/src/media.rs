//! What plays, for the lock screen and the dock: Lite Music's player through its
//! messages (docs/messages.md, "The music player"), any other player through MPRIS on
//! the session bus. The bus is read on a thread that sleeps until a player says
//! something, so a player that hangs never holds the one who shows it.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::dbus::{Bus, Value};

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
    /// A file (`/...`) or an address (`https://...`); empty for none.
    pub cover: String,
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
    (!title.is_empty()).then(|| Track { artist: first(s("artist"), s("station")), title, cover: s("cover"), playing: state != "paused", source: Source::Lite })
}

/// Works a player; `send` is how a message goes to an app.
pub fn act(source: &Source, what: Do, send: impl Fn(&str, &str) -> bool) {
    match source {
        Source::Lite => {
            send(PLAYER, match what {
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
    // Only a file: nobody goes to the network for a small picture.
    let art = meta.get("mpris:artUrl").and_then(Value::as_str).unwrap_or("");
    let cover = art.strip_prefix("file://").map(unescaped).unwrap_or_default();
    Some(Track { title, artist, cover, playing: status == "Playing", source: Source::Mpris(name.to_string()) })
}

/// `%20` and the like decoded.
fn unescaped(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten().and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The one to show of Lite Music's track and another player's: what plays, Lite Music's
/// first.
pub fn pick(lite: Option<&Track>, other: Option<&Track>) -> Option<Track> {
    match (lite, other) {
        (Some(l), Some(o)) if o.playing && !l.playing => Some(o.clone()),
        (Some(l), _) => Some(l.clone()),
        (None, o) => o.cloned(),
    }
}

/// The file of a cover: itself, or for one from the network the small copy Lite Music
/// keeps of what it shows (its `covers.rs`). Nobody here goes to the network.
pub fn cover_file(source: &str) -> Option<std::path::PathBuf> {
    if source.starts_with('/') {
        return Some(source.into());
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in source.bytes() {
        hash = (hash ^ b as u64).wrapping_mul(0x100_0000_01b3);
    }
    let home = std::env::var_os("HOME")?;
    Some(std::path::PathBuf::from(home).join(".cache/lite/music/thumbs").join(format!("{hash:016x}"))).filter(|f| f.is_file())
}

/// Follows the MPRIS players: the one that plays, else one that is paused. `wake` runs
/// on the thread when `out` changed.
pub fn follow(out: Arc<Mutex<Option<Track>>>, wake: impl Fn() + Send + 'static) {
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
                    drop(o);
                    wake();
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
    fn what_plays_goes_first() {
        let t = |playing, title: &str| Track { title: title.into(), artist: String::new(), cover: String::new(), playing, source: Source::Lite };
        let name = |a: Option<Track>, b: Option<Track>| pick(a.as_ref(), b.as_ref()).map(|t| t.title);
        assert_eq!(name(Some(t(true, "a")), Some(t(true, "b"))).as_deref(), Some("a"));
        assert_eq!(name(Some(t(false, "a")), Some(t(true, "b"))).as_deref(), Some("b"));
        assert_eq!(name(None, Some(t(false, "b"))).as_deref(), Some("b"));
        assert_eq!(name(None, None), None);
    }

    #[test]
    fn mpris_properties() {
        let p = Value::dict(vec![
            ("PlaybackStatus", Value::str("Paused")),
            ("Metadata", Value::dict(vec![("xesam:title", Value::str("Film")), ("xesam:artist", Value::Array(crate::dbus::Ty::Str, vec![Value::str("A"), Value::str("B")])), ("mpris:artUrl", Value::str("file:///tmp/a%20b.jpg"))])),
        ]);
        let t = track("org.mpris.MediaPlayer2.x", &p).unwrap();
        assert_eq!((t.title.as_str(), t.artist.as_str(), t.playing), ("Film", "A, B", false));
        assert_eq!(t.cover, "/tmp/a b.jpg");
        assert!(track("x", &Value::dict(vec![("PlaybackStatus", Value::str("Playing"))])).is_none());
    }
}
