//! The AI button's side of lite-chat (the button lives in lite-dock): the
//! commands its gestures and menu send, and what the chat reports back. Only
//! changes are sent. The messages are listed in docs/messages.md.

/// A command for the chat, from the dock, another app or the command line.
#[derive(Clone, PartialEq, Eq, Debug)]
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
    /// `ask <text>`: open the panel and send the text.
    Ask(String),
    /// The dock (re)started: tell it everything again.
    Sync,
    /// Settings › Assistant saved: read the shared settings again.
    Reload,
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
        "ask" if !arg.is_empty() => Cmd::Ask(arg.to_string()),
        "ai" if arg == "sync" => Cmd::Sync,
        "reload" => Cmd::Reload,
        _ => return None,
    })
}

/// Whether a command, sent to a chat that is not running, should start it.
pub fn starts_chat(cmd: &Cmd) -> bool {
    matches!(cmd, Cmd::Show | Cmd::Toggle | Cmd::New | Cmd::History | Cmd::Listen | Cmd::Ask(_))
}

/// What the dock shows of the chat.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// The panel is on screen.
    pub open: bool,
    /// A turn runs.
    pub busy: bool,
    /// The last turn failed (read as the turn ends).
    pub failed: bool,
    /// The tool that runs, by its name (`notes_create`); empty for none.
    pub step: String,
    /// A card waits for the user while the panel is closed.
    pub asks: bool,
    /// Thinking on or off; `None` when the service cannot think.
    pub think: Option<bool>,
    pub name: String,
    /// What the voice does between turns: `""`, `listening`, `warming` (a
    /// model downloads or loads) or `speaking`.
    pub voice: &'static str,
}

fn send(msg: &str) {
    lite_ui::app::send("lite-dock", msg);
}

/// What the dock was last told.
#[derive(Default)]
pub struct Link {
    last: Option<Status>,
}

impl Link {
    /// Tells the dock what changed since the last call.
    pub fn update(&mut self, st: &Status) {
        if self.last.as_ref() == Some(st) {
            return;
        }
        let old = self.last.take();
        let fresh = old.is_none();
        let old = old.unwrap_or_default();
        if fresh || old.think != st.think {
            send(match st.think {
                None => "ai think unsupported",
                Some(true) => "ai think on",
                Some(false) => "ai think off",
            });
        }
        if fresh || old.name != st.name {
            send(format!("ai name {}", st.name.trim()).trim_end());
        }
        if fresh || old.step != st.step {
            send(format!("ai step {}", st.step).trim_end());
        }
        if fresh || old.asks != st.asks {
            send(if st.asks { "ai asks 1" } else { "ai asks 0" });
        }
        if fresh || old.open != st.open {
            send(if st.open { "ai open 1" } else { "ai open 0" });
        }
        if fresh || old.busy != st.busy || old.voice != st.voice {
            // The dock shows an error for two seconds, then idles by itself.
            let voice = format!("ai state {}", st.voice);
            send(if st.busy {
                "ai state processing"
            } else if !st.voice.is_empty() {
                &voice
            } else if st.failed && !fresh && old.busy {
                "ai state error"
            } else {
                "ai state idle"
            });
        }
        self.last = Some(st.clone());
    }

    /// Everything again at the next [`Link::update`].
    pub fn forget(&mut self) {
        self.last = None;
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
        assert_eq!(parse("ask what is on  my calendar"), Some(Cmd::Ask("what is on  my calendar".into())));
        assert_eq!(parse("ask"), None);
        assert_eq!(parse("ai sync"), Some(Cmd::Sync));
        assert_eq!(parse("reload"), Some(Cmd::Reload));
        assert_eq!(parse("ai state idle"), None);
        assert_eq!(parse("bogus"), None);
        assert_eq!(parse("voice text apri il calendario"), None);
        assert!(starts_chat(&Cmd::New) && starts_chat(&Cmd::Ask("x".into())) && !starts_chat(&Cmd::Hide) && !starts_chat(&Cmd::Stop));
    }
}
