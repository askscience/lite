//! Talking to the voice daemon from another app (the dock, the chat).
//!
//! Requests go to `$XDG_RUNTIME_DIR/lite/lite-voice.sock`; a stopped daemon
//! is started with the request. Answers come back to the asking app's own
//! socket as `voice ...` messages, which [`Reply::parse`] reads:
//!
//! | Request | Does |
//! |---|---|
//! | `listen <app>` | listen once; `<app>` gets the states, levels, partial words and the text |
//! | `speak <app> <text>`, `speak <app> @<file>` | speak; `<app>` gets `speaking`, levels and `voice spoken` |
//! | `stop` | stop listening or speaking now |
//! | `preload` | load the model now (the button was pressed: the words will come) |
//! | `download <app> <lang> [small\|large]` | download a model, with progress to `<app>` |
//! | `remove <app> <lang> [small\|large]` | delete a model, then the status to `<app>` |
//! | `status <app>` | write [`crate::status::Status`] to its file, then `voice status` to `<app>` |
//! | `unload`, `reload`, `state`, `ping`, `quit` | free the model, read the settings again, write the state file, nothing, leave |

use std::os::unix::net::UnixDatagram;
use std::process::Command;

/// The daemon's name on the bus.
pub const DAEMON: &str = "lite-voice";

/// Whether the daemon is installed (on `PATH`).
pub fn installed() -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(DAEMON).is_file()))
}

/// Sends `msg` to the running daemon. False when it is not running.
pub fn send(msg: &str) -> bool {
    UnixDatagram::unbound().and_then(|s| s.send_to(msg.as_bytes(), crate::paths::socket(DAEMON))).is_ok()
}

/// Sends `msg`, starting the daemon with it when it is not running.
pub fn send_or_start(msg: &str) {
    if send(msg) {
        return;
    }
    let _ = Command::new("sh").arg("-c").arg(r#"setsid "$0" --daemon "$1" >/dev/null 2>&1 &"#).arg(DAEMON).arg(msg).status();
}

/// Listen once; the answers go to `reply_to`.
pub fn listen(reply_to: &str) {
    send_or_start(&format!("listen {reply_to}"));
}

/// Wait for "hey" and `name` from now on: `voice woke` when they are heard, then the
/// request like [`hear`]. It lasts until the daemon is told another name, or none.
/// Whether the microphone may wait is the user's setting (`Config::wake_word`).
pub fn wake(reply_to: &str, name: &str) {
    send_or_start(&format!("wake {reply_to} {name}"));
}

/// [`listen`], with the shape of the sound too ([`Reply::Wave`]).
pub fn hear(reply_to: &str) {
    send_or_start(&format!("hear {reply_to}"));
}

/// [`speak`], with the shape of the sound too.
pub fn say(reply_to: &str, text: &str) {
    speak_as("say", reply_to, text);
}

/// Speak `text`; a long text travels in a file of the runtime folder.
pub fn speak(reply_to: &str, text: &str) {
    speak_as("speak", reply_to, text);
}

fn speak_as(verb: &str, reply_to: &str, text: &str) {
    let msg = format!("{verb} {reply_to} {text}");
    if msg.len() <= 8000 {
        send_or_start(&msg);
        return;
    }
    let dir = crate::paths::runtime_dir();
    let _ = std::fs::create_dir_all(&dir);
    let p = dir.join(format!("voice-say-{}-{}.txt", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)));
    if std::fs::write(&p, text).is_ok() {
        send_or_start(&format!("{verb} {reply_to} @{}", p.display()));
    }
}

pub fn stop() {
    send("stop");
}

/// Ask for a fresh status; `reply_to` gets `voice status` when it is written.
pub fn status(reply_to: &str) {
    send_or_start(&format!("status {reply_to}"));
}

/// Download a model of `lang` (`large` or `small`); `reply_to` gets the progress.
pub fn download(reply_to: &str, lang: &str, size: &str) {
    send_or_start(&format!("download {reply_to} {lang} {size}"));
}

/// Delete a model; `reply_to` gets `voice status` after.
pub fn remove(reply_to: &str, lang: &str, size: &str) {
    send_or_start(&format!("remove {reply_to} {lang} {size}"));
}

/// Download Piper's voice `key` (and its engine the first time); progress to `reply_to`.
pub fn download_voice(reply_to: &str, key: &str) {
    send_or_start(&format!("download {reply_to} piper {key}"));
}

/// Delete Piper's voice `key`.
pub fn remove_voice(reply_to: &str, key: &str) {
    send_or_start(&format!("remove {reply_to} piper {key}"));
}

/// Download Faster Whisper's model `id` (and its engine the first time); progress to `reply_to`.
pub fn download_whisper(reply_to: &str, id: &str) {
    send_or_start(&format!("download {reply_to} whisper {id}"));
}

/// Delete Faster Whisper's model `id`.
pub fn remove_whisper(reply_to: &str, id: &str) {
    send_or_start(&format!("remove {reply_to} whisper {id}"));
}

/// The settings changed: read them again.
pub fn reload() {
    send("reload");
}

/// A `voice ...` message the daemon sends back.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    /// `idle`, `downloading`, `loading`, `listening`, `processing`, `speaking`.
    State(String),
    Download(u8),
    Level(f32),
    /// The sound itself, a point every [`crate::wave::POINT_MS`], as it is heard.
    Wave(Vec<i8>),
    /// The wake words were said: it listens to the request.
    Woke,
    Partial(String),
    /// The words heard (listening ended).
    Text(String),
    /// Nothing was said within the wait.
    Nothing,
    /// Speaking ended.
    Spoken,
    /// The status file is fresh ([`crate::status::read`]).
    Status,
    /// `code` is `no-engine`, `microphone`, `model`, `remote`, `audio`, `cancelled` or `busy`.
    Error { code: String, message: String },
}

impl Reply {
    pub fn parse(msg: &str) -> Option<Reply> {
        let rest = msg.strip_prefix("voice ")?;
        let (verb, arg) = rest.split_once(' ').unwrap_or((rest, ""));
        Some(match verb {
            "state" => Reply::State(arg.to_string()),
            "download" => Reply::Download(arg.trim().parse().ok()?),
            "level" => Reply::Level(arg.trim().parse().ok()?),
            "wave" => Reply::Wave(arg.split(',').map(|v| v.trim().parse()).collect::<Result<_, _>>().ok()?),
            "woke" => Reply::Woke,
            "partial" => Reply::Partial(arg.to_string()),
            "text" => Reply::Text(arg.to_string()),
            "none" => Reply::Nothing,
            "spoken" => Reply::Spoken,
            "status" => Reply::Status,
            "error" => {
                let (code, message) = arg.split_once(' ').unwrap_or((arg, ""));
                Reply::Error { code: code.to_string(), message: message.to_string() }
            }
            _ => return None,
        })
    }

    pub fn to_message(&self) -> String {
        match self {
            Reply::State(s) => format!("voice state {s}"),
            Reply::Download(p) => format!("voice download {p}"),
            Reply::Level(l) => format!("voice level {l:.2}"),
            Reply::Wave(v) => format!("voice wave {}", v.iter().map(i8::to_string).collect::<Vec<_>>().join(",")),
            Reply::Woke => "voice woke".into(),
            Reply::Partial(t) => format!("voice partial {t}"),
            Reply::Text(t) => format!("voice text {t}"),
            Reply::Nothing => "voice none".into(),
            Reply::Spoken => "voice spoken".into(),
            Reply::Status => "voice status".into(),
            Reply::Error { code, message } => format!("voice error {code} {message}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_round_trip() {
        for r in [
            Reply::State("listening".into()),
            Reply::Download(42),
            Reply::Level(0.5),
            Reply::Wave(vec![-127, 0, 42]),
            Reply::Woke,
            Reply::Partial("apri il".into()),
            Reply::Text("apri il calendario".into()),
            Reply::Nothing,
            Reply::Spoken,
            Reply::Status,
            Reply::Error { code: "microphone".into(), message: "no microphone".into() },
        ] {
            assert_eq!(Reply::parse(&r.to_message()), Some(r.clone()));
        }
        assert_eq!(Reply::parse("ai state idle"), None);
    }
}
