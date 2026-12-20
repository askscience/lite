//! The AI button's side of lite-chat (the button lives in lite-dock): the
//! commands its gestures and menu send, and what the chat reports back
//! (`ai open`, `ai state`). Kept apart from the rest of the chat on purpose: the
//! chat's internals will be rewritten, this stays. The messages are listed in
//! docs/messages.md.

use std::time::{Duration, Instant};

use lite_ui::i18n;

use super::{Place, State};

/// A command for the chat, from the dock or the command line.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    Show,
    Toggle,
    Hide,
    New,
    History,
    Think(bool),
    /// `single` or `wake`.
    Listen,
    StopListening,
    Stop,
    WakeWord(bool),
    /// The dock (re)started: tell it everything again.
    Sync,
}

/// Reads one message; `None` for anything else.
pub fn parse(msg: &str) -> Option<Cmd> {
    let msg = msg.trim();
    let (word, arg) = msg.split_once(' ').map(|(w, a)| (w, a.trim())).unwrap_or((msg, ""));
    Some(match word {
        "show" | "open" => Cmd::Show,
        "toggle" => Cmd::Toggle,
        "hide" | "close" => Cmd::Hide,
        "new" => Cmd::New,
        "history" => Cmd::History,
        "think" => Cmd::Think(arg == "on"),
        "listen" => Cmd::Listen,
        "stop-listening" => Cmd::StopListening,
        "stop" => Cmd::Stop,
        "wake-word" => Cmd::WakeWord(arg == "on"),
        "ai" if arg == "sync" => Cmd::Sync,
        _ => return None,
    })
}

/// Whether a command, sent to a chat that is not running, should start it.
pub fn starts_chat(cmd: Cmd) -> bool {
    matches!(cmd, Cmd::Show | Cmd::Toggle | Cmd::New | Cmd::History | Cmd::Listen)
}

fn send(msg: &str) {
    lite_ui::app::send("lite-dock", msg);
}

/// What the dock was last told, so only changes are sent.
#[derive(Default)]
pub struct Link {
    open: Option<bool>,
    state: Option<&'static str>,
}

impl Link {
    /// Tells the dock what changed: the panel shown or hidden, a request
    /// running or done (an answer that failed shows as an error).
    pub fn update(&mut self, st: &State) {
        if self.open.is_none() && self.state.is_none() {
            // A new chat or a new dock: no thinking switch, no step, no question.
            send("ai think unsupported");
            send("ai step");
            send("ai asks 0");
        }
        let open = st.place != Place::Hidden && !st.hiding;
        if self.open != Some(open) {
            self.open = Some(open);
            send(if open { "ai open 1" } else { "ai open 0" });
        }
        let want = if st.job.is_some() { "processing" } else { "idle" };
        if self.state != Some(want) {
            let failed = st.msgs.last().is_some_and(|m| m.role == super::Role::Error);
            // The dock shows an error for two seconds, then idles by itself.
            send(if want == "idle" && self.state == Some("processing") && failed { "ai state error" } else if want == "idle" { "ai state idle" } else { "ai state processing" });
            self.state = Some(want);
        }
    }

    /// Everything again, at the next [`Link::update`].
    fn forget(&mut self) {
        self.open = None;
        self.state = None;
    }
}

fn notice(st: &mut State, key: &str) {
    st.toast = Some((i18n::t(key).into(), Instant::now() + Duration::from_millis(2800)));
    st.mark();
}

/// Carries out a command.
pub fn apply(st: &mut State, link: &mut Link, cmd: Cmd) {
    match cmd {
        Cmd::Show => st.show(),
        Cmd::Toggle => st.toggle(),
        Cmd::Hide => st.hide(),
        Cmd::New => {
            st.new_chat();
            st.show();
            notice(st, "lite.chat.chat_started");
        }
        // No history view yet: the chat shows its conversation.
        Cmd::History => st.show(),
        Cmd::Stop => st.stop(),
        Cmd::Listen => {
            // No speech service yet: say so where the user can type instead.
            st.show();
            notice(st, "lite.chat.voice_unavailable");
            send("ai state error");
        }
        Cmd::Think(_) | Cmd::StopListening | Cmd::WakeWord(_) => {}
        Cmd::Sync => link.forget(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_dock_messages() {
        assert_eq!(parse("show"), Some(Cmd::Show));
        assert_eq!(parse("open"), Some(Cmd::Show));
        assert_eq!(parse("close"), Some(Cmd::Hide));
        assert_eq!(parse("think on"), Some(Cmd::Think(true)));
        assert_eq!(parse("think off"), Some(Cmd::Think(false)));
        assert_eq!(parse("listen single"), Some(Cmd::Listen));
        assert_eq!(parse("listen wake"), Some(Cmd::Listen));
        assert_eq!(parse("stop-listening"), Some(Cmd::StopListening));
        assert_eq!(parse("wake-word on"), Some(Cmd::WakeWord(true)));
        assert_eq!(parse("ai sync"), Some(Cmd::Sync));
        assert_eq!(parse("ai state idle"), None);
        assert_eq!(parse("bogus"), None);
        assert!(starts_chat(Cmd::New) && !starts_chat(Cmd::Hide) && !starts_chat(Cmd::Stop));
    }
}
