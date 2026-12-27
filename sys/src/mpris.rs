//! What this app plays, told to the desktop: an MPRIS player on the session bus. The
//! dock and the lock screen show it and work it ([`crate::media`] is their side), as do
//! media keys, headsets and other desktops.
//!
//! The name is on the bus only while something is open to play. The bus lives on a
//! thread of its own: without a session bus nothing happens and nothing waits.

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::dbus::{Answer, Bus, Message, Ty, Value};

const PATH: &str = "/org/mpris/MediaPlayer2";
const ROOT: &str = "org.mpris.MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PROPS: &str = "org.freedesktop.DBus.Properties";

/// The app: its bus name's end (`lite_videos`), its name for people, its desktop file.
#[derive(Clone, Debug)]
pub struct App {
    pub bus: &'static str,
    pub name: String,
    pub desktop: &'static str,
}

/// What plays, or is paused.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
    pub title: String,
    pub artist: String,
    /// A picture file; empty for none.
    pub cover: String,
    pub playing: bool,
    /// In seconds; 0 when not known.
    pub length: f64,
    pub next: bool,
    pub previous: bool,
}

/// What somebody asks of the player.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ask {
    Play,
    Pause,
    Toggle,
    Stop,
    Next,
    Previous,
    /// By, and to, seconds.
    Skip(f64),
    Seek(f64),
    /// Bring the window to the front.
    Show,
}

#[derive(Default)]
struct State {
    now: Option<Now>,
    /// Where it was, and when.
    at: Option<(f64, Instant)>,
}

impl State {
    fn position(&self) -> f64 {
        let Some((s, when)) = self.at else { return 0.0 };
        let on = if self.now.as_ref().is_some_and(|n| n.playing) { when.elapsed().as_secs_f64() } else { 0.0 };
        s + on
    }
}

/// Tells the bus; dropped, it leaves the bus.
pub struct Teller {
    state: Arc<Mutex<State>>,
    wake: UnixStream,
}

impl Teller {
    /// `ask` runs on the bus's thread.
    pub fn new(app: App, ask: impl FnMut(Ask) + Send + 'static) -> Option<Teller> {
        let (wake, woken) = UnixStream::pair().ok()?;
        wake.set_nonblocking(true).ok()?;
        let state = Arc::new(Mutex::new(State::default()));
        let (st, ask) = (state.clone(), Arc::new(Mutex::new(ask)));
        std::thread::Builder::new().name("mpris".into()).spawn(move || serve(&app, &st, woken, ask)).ok()?;
        Some(Teller { state, wake })
    }

    /// What plays at `position` seconds, `None` for nothing. As often as one likes: only a
    /// change goes on the bus.
    pub fn set(&self, now: Option<Now>, position: f64) {
        let Ok(mut s) = self.state.lock() else { return };
        s.at = Some((position, Instant::now()));
        if s.now != now {
            s.now = now;
            drop(s);
            let _ = (&self.wake).write(b"1");
        }
    }
}

type Asked = Arc<Mutex<dyn FnMut(Ask) + Send>>;

fn serve(app: &App, state: &Arc<Mutex<State>>, mut woken: UnixStream, ask: Asked) {
    let mut buf = [0u8; 64];
    let playing = || state.lock().ok().and_then(|s| s.now.clone());
    // Asleep until there is something to tell; the other end closed: the app is leaving.
    while matches!(woken.read(&mut buf), Ok(n) if n > 0) {
        if playing().is_none() {
            continue;
        }
        let Ok(mut bus) = Bus::session() else { continue };
        let (a, st, ask) = (app.clone(), state.clone(), ask.clone());
        bus.set_handler(Box::new(move |m| answer(m, &a, &st, &ask)));
        // Another window of the app has the plain name.
        let name = format!("{ROOT}.{}", app.bus);
        if !bus.request_name(&name).unwrap_or(false) && !bus.request_name(&format!("{name}.instance{}", std::process::id())).unwrap_or(false) {
            continue;
        }
        loop {
            let mut p = [bus.fd().as_raw_fd(), woken.as_raw_fd()].map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
            // SAFETY: two valid pollfds; both descriptors live past the call.
            if unsafe { libc::poll(p.as_mut_ptr(), 2, -1) } < 0 {
                continue;
            }
            if p[0].revents != 0 && bus.signals().is_err() {
                break;
            }
            if p[1].revents != 0 {
                if !matches!(woken.read(&mut buf), Ok(n) if n > 0) {
                    return;
                }
                // Nothing plays: off the bus until something does.
                let Some(now) = playing() else { break };
                let changed = Value::dict(player_props(Some(&now), None));
                if bus.emit(PATH, PROPS, "PropertiesChanged", vec![Value::str(PLAYER), changed, Value::Array(Ty::Str, vec![])]).is_err() {
                    break;
                }
            }
        }
    }
}

/// `file://` and the path, what is not plain in it written as `%20`.
fn file_url(path: &str) -> String {
    let mut s = String::from("file://");
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            s.push(b as char);
        } else {
            s += &format!("%{b:02X}");
        }
    }
    s
}

fn player_props(now: Option<&Now>, position: Option<f64>) -> Vec<(&'static str, Value)> {
    let none = Now::default();
    let n = now.unwrap_or(&none);
    let us = |s: f64| Value::I64((s.max(0.0) * 1e6) as i64);
    let mut meta = vec![("mpris:trackid", Value::path("/org/lite/track")), ("xesam:title", Value::str(&n.title))];
    if !n.artist.is_empty() {
        meta.push(("xesam:artist", Value::Array(Ty::Str, vec![Value::str(&n.artist)])));
    }
    if !n.cover.is_empty() {
        meta.push(("mpris:artUrl", Value::str(file_url(&n.cover))));
    }
    if n.length > 0.0 {
        meta.push(("mpris:length", us(n.length)));
    }
    let status = match now {
        None => "Stopped",
        Some(n) if n.playing => "Playing",
        _ => "Paused",
    };
    let mut v = vec![
        ("PlaybackStatus", Value::str(status)),
        ("Metadata", Value::dict(meta)),
        ("CanGoNext", Value::Bool(n.next)),
        ("CanGoPrevious", Value::Bool(n.previous)),
        ("CanPlay", Value::Bool(now.is_some())),
        ("CanPause", Value::Bool(now.is_some())),
        ("CanSeek", Value::Bool(n.length > 0.0)),
        ("CanControl", Value::Bool(true)),
        ("Rate", Value::F64(1.0)),
        ("MinimumRate", Value::F64(1.0)),
        ("MaximumRate", Value::F64(1.0)),
        ("Volume", Value::F64(1.0)),
    ];
    if let Some(p) = position {
        v.push(("Position", us(p)));
    }
    v
}

fn root_props(app: &App) -> Vec<(&'static str, Value)> {
    vec![
        ("Identity", Value::str(&app.name)),
        ("DesktopEntry", Value::str(app.desktop)),
        ("CanRaise", Value::Bool(true)),
        ("CanQuit", Value::Bool(false)),
        ("HasTrackList", Value::Bool(false)),
        ("SupportedUriSchemes", Value::Array(Ty::Str, vec![])),
        ("SupportedMimeTypes", Value::Array(Ty::Str, vec![])),
    ]
}

fn answer(m: &Message, app: &App, state: &Mutex<State>, ask: &Mutex<dyn FnMut(Ask) + Send>) -> Option<Answer> {
    if m.path != PATH {
        return None;
    }
    let arg = |i: usize| m.body.get(i).map(Value::inner);
    if m.interface == PROPS {
        let of = arg(0).and_then(Value::as_str).unwrap_or("");
        let props = match of {
            ROOT => root_props(app),
            PLAYER => {
                let s = state.lock().ok()?;
                player_props(s.now.as_ref(), Some(s.position()))
            }
            _ => return None,
        };
        return match m.member.as_str() {
            "GetAll" => Some(Ok(vec![Value::dict(props)])),
            "Get" => {
                let name = arg(1).and_then(Value::as_str).unwrap_or("");
                Some(props.into_iter().find(|p| p.0 == name).map(|p| vec![Value::var(p.1)]).ok_or_else(|| ("org.freedesktop.DBus.Error.UnknownProperty".into(), name.into())))
            }
            // Its own volume and speed are not for others to set.
            "Set" => Some(Ok(vec![])),
            _ => None,
        };
    }
    let secs = |i: usize| arg(i).and_then(Value::as_i64).unwrap_or(0) as f64 / 1e6;
    let what = match (m.interface.as_str(), m.member.as_str()) {
        (ROOT, "Raise") => Ask::Show,
        (PLAYER | "", "Play") => Ask::Play,
        (PLAYER | "", "Pause") => Ask::Pause,
        (PLAYER | "", "PlayPause") => Ask::Toggle,
        (PLAYER | "", "Stop") => Ask::Stop,
        (PLAYER | "", "Next") => Ask::Next,
        (PLAYER | "", "Previous") => Ask::Previous,
        (PLAYER | "", "Seek") => Ask::Skip(secs(0)),
        (PLAYER | "", "SetPosition") => Ask::Seek(secs(1)),
        _ => return None,
    };
    if let Ok(mut f) = ask.lock() {
        f(what);
    }
    Some(Ok(vec![]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(iface: &str, member: &str, body: Vec<Value>) -> Message {
        Message::call("x", PATH, iface, member, body)
    }

    #[test]
    fn it_answers_as_a_player() {
        let app = App { bus: "lite_videos", name: "Videos".into(), desktop: "lite-videos" };
        let now = Now { title: "Film".into(), artist: "Someone".into(), cover: "/tmp/a b.jpg".into(), playing: true, length: 90.0, next: true, previous: false };
        let state = Mutex::new(State { now: Some(now), at: Some((12.0, Instant::now())) });
        let asked = Arc::new(Mutex::new(Vec::new()));
        let a = asked.clone();
        let ask = Mutex::new(move |x| a.lock().unwrap().push(x));
        let all = answer(&call(PROPS, "GetAll", vec![Value::str(PLAYER)]), &app, &state, &ask).unwrap().unwrap();
        let get = |k: &str| all[0].get(k).cloned().unwrap();
        assert_eq!(get("PlaybackStatus").as_str(), Some("Playing"));
        assert_eq!((get("CanGoNext").as_bool(), get("CanGoPrevious").as_bool()), (Some(true), Some(false)));
        assert!(get("Position").as_i64().unwrap() >= 12_000_000);
        let meta = get("Metadata");
        assert_eq!(meta.get("mpris:artUrl").and_then(Value::as_str), Some("file:///tmp/a%20b.jpg"));
        assert_eq!(meta.get("mpris:length").and_then(Value::as_i64), Some(90_000_000));
        for (m, body) in [("PlayPause", vec![]), ("Next", vec![]), ("Seek", vec![Value::I64(-5_000_000)])] {
            assert_eq!(answer(&call(PLAYER, m, body), &app, &state, &ask), Some(Ok(vec![])));
        }
        assert_eq!(*asked.lock().unwrap(), [Ask::Toggle, Ask::Next, Ask::Skip(-5.0)]);
        assert!(answer(&call("org.other", "Next", vec![]), &app, &state, &ask).is_none());
        assert!(matches!(answer(&call(PROPS, "Get", vec![Value::str(PLAYER), Value::str("Nope")]), &app, &state, &ask), Some(Err(_))));
    }
}
