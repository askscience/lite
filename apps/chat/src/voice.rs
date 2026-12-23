//! lite-chat's side of the voice daemon (lite-voice, `lite_voice::client`):
//! listening once for a question, reading the answer aloud, and what the
//! dock is told meanwhile. The daemon answers on the chat's own socket with
//! `voice ...` messages; [`Voice::reply`] turns each into what the chat does.

use lite_voice::client::{self, Reply};

const APP: &str = "lite-chat";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Phase {
    #[default]
    Off,
    /// The microphone is open.
    Listening,
    /// A model downloads or loads before listening.
    Warming,
    /// A remote service transcribes what was heard.
    Transcribing,
    Speaking,
}

/// What a daemon message asks of the chat.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    None,
    /// The assistant asked something aloud and has finished speaking: listen
    /// for the answer, with nothing to press.
    Listen,
    /// Show the dots this level (`ai level`).
    Level(f32),
    /// The words heard: the question.
    Ask(String),
    /// A quiet note when the panel is open (an i18n key).
    Notice(&'static str),
    /// Something failed: open the panel and say it (an i18n key).
    Error(&'static str),
    /// A model downloads before listening, this far (percent, in steps of 10).
    Download(u8),
}

#[derive(Default)]
pub struct Voice {
    phase: Phase,
    /// The question of the running turn was spoken.
    spoken: bool,
    /// What is being read aloud asks something.
    awaits: bool,
    last_download: Option<u8>,
}

impl Voice {
    /// The dock's state between turns (`ai::Status::voice`).
    pub fn phase(&self) -> &'static str {
        match self.phase {
            Phase::Off => "",
            Phase::Listening => "listening",
            Phase::Warming => "warming",
            Phase::Transcribing => "processing",
            Phase::Speaking => "speaking",
        }
    }

    fn hearing(&self) -> bool {
        matches!(self.phase, Phase::Listening | Phase::Warming | Phase::Transcribing)
    }

    /// Listen once. False when there is no voice daemon to ask.
    pub fn listen(&mut self) -> bool {
        if !client::installed() {
            return false;
        }
        client::listen(APP);
        self.phase = Phase::Listening;
        self.awaits = false;
        self.last_download = None;
        true
    }

    pub fn stop_listening(&mut self) {
        if self.hearing() {
            client::stop();
            self.phase = Phase::Off;
        }
    }

    pub fn stop_speaking(&mut self) {
        if self.phase == Phase::Speaking {
            client::stop();
            self.phase = Phase::Off;
        }
    }

    /// Whether the turn that starts is a conversation by voice: a spoken
    /// question whose answer will be heard.
    pub fn by_voice(&self) -> bool {
        self.spoken && client::installed() && will_speak(&lite_voice::Config::load(), true)
    }

    /// Whether the question of the turn that ends was spoken (and forget it).
    pub fn take_spoken(&mut self) -> bool {
        std::mem::take(&mut self.spoken)
    }

    /// The answer to a spoken question (or to any, per the settings) is
    /// read aloud. True when it is. `asked`: it asks the user something, so
    /// the microphone opens when it ends.
    pub fn speak_reply(&mut self, spoken: bool, asked: bool, text: &str) -> bool {
        if !will_speak(&lite_voice::Config::load(), spoken) || !client::installed() {
            return false;
        }
        client::speak(APP, text);
        self.awaits = spoken && (asked || is_question(text));
        self.phase = Phase::Speaking;
        true
    }

    /// A `voice ...` message from the daemon.
    pub fn reply(&mut self, r: Reply) -> Outcome {
        match r {
            Reply::State(s) => {
                match s.as_str() {
                    "listening" if self.hearing() => self.phase = Phase::Listening,
                    "loading" | "downloading" if self.hearing() => self.phase = Phase::Warming,
                    "processing" if self.hearing() => self.phase = Phase::Transcribing,
                    _ => {}
                }
                Outcome::None
            }
            Reply::Level(l) if matches!(self.phase, Phase::Listening | Phase::Speaking) => Outcome::Level(l),
            Reply::Level(_) | Reply::Partial(_) | Reply::Status => Outcome::None,
            Reply::Download(p) if self.hearing() => {
                self.phase = Phase::Warming;
                let step = p / 10 * 10;
                if self.last_download == Some(step) {
                    return Outcome::None;
                }
                self.last_download = Some(step);
                Outcome::Download(step)
            }
            Reply::Download(_) => Outcome::None,
            Reply::Text(t) if self.hearing() => {
                self.phase = Phase::Off;
                let t = t.trim().to_string();
                if t.is_empty() {
                    return Outcome::Notice("voice.didntCatchThat");
                }
                self.spoken = true;
                Outcome::Ask(t)
            }
            Reply::Nothing if self.hearing() => {
                self.phase = Phase::Off;
                Outcome::Notice("voice.didntCatchThat")
            }
            Reply::Text(_) | Reply::Nothing => Outcome::None,
            Reply::Spoken => {
                if self.phase == Phase::Speaking {
                    self.phase = Phase::Off;
                    if std::mem::take(&mut self.awaits) {
                        return Outcome::Listen;
                    }
                }
                Outcome::None
            }
            Reply::Error { code, .. } => {
                let was = self.phase;
                if was == Phase::Off {
                    return Outcome::None;
                }
                self.phase = Phase::Off;
                let listening = was != Phase::Speaking;
                Outcome::Error(match code.as_str() {
                    "cancelled" => return Outcome::None,
                    "microphone" => "voice.micNotFound",
                    "model" => "voice.modelLoadFailedHint",
                    "remote" if listening => "voice.recognitionFailed",
                    "no-engine" | "busy" if listening => "voice.unavailable",
                    _ if listening => "voice.recognitionFailed",
                    _ => "voice.playbackUnavailable",
                })
            }
        }
    }
}

/// Whether an answer ends by asking something.
fn is_question(text: &str) -> bool {
    text.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '»' | '”' | ')' | '*')).ends_with('?')
}

/// Whether an answer is read aloud: `speak_replies` is `always`, or
/// `voice` (the default) and the question was spoken; never with speech off.
pub fn will_speak(cfg: &lite_voice::Config, spoken: bool) -> bool {
    cfg.tts != "off" && (cfg.speak_replies == "always" || (cfg.speak_replies == "voice" && spoken))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listening() -> Voice {
        Voice { phase: Phase::Listening, ..Voice::default() }
    }

    #[test]
    fn a_spoken_question_becomes_the_turn() {
        let mut v = listening();
        assert_eq!(v.reply(Reply::State("loading".into())), Outcome::None);
        assert_eq!(v.phase(), "warming");
        assert_eq!(v.reply(Reply::Download(37)), Outcome::Download(30));
        assert_eq!(v.reply(Reply::Download(39)), Outcome::None);
        v.reply(Reply::State("listening".into()));
        assert_eq!(v.reply(Reply::Level(0.5)), Outcome::Level(0.5));
        assert_eq!(v.reply(Reply::Partial("apri".into())), Outcome::None);
        assert_eq!(v.reply(Reply::Text(" apri il calendario ".into())), Outcome::Ask("apri il calendario".into()));
        assert_eq!(v.phase(), "");
        // The idle that follows the text changes nothing.
        assert_eq!(v.reply(Reply::State("idle".into())), Outcome::None);
        assert!(v.take_spoken());
        assert!(!v.take_spoken());
    }

    #[test]
    fn silence_errors_and_late_messages() {
        let mut v = listening();
        assert_eq!(v.reply(Reply::Nothing), Outcome::Notice("voice.didntCatchThat"));
        // Stopped: a late text is not a question.
        assert_eq!(v.reply(Reply::Text("hello".into())), Outcome::None);
        assert_eq!(v.reply(Reply::Level(0.3)), Outcome::None);
        let mut v = listening();
        assert_eq!(v.reply(Reply::Error { code: "microphone".into(), message: "no microphone".into() }), Outcome::Error("voice.micNotFound"));
        let mut v = listening();
        assert_eq!(v.reply(Reply::Error { code: "cancelled".into(), message: String::new() }), Outcome::None);
        let mut v = Voice { phase: Phase::Speaking, ..Voice::default() };
        assert_eq!(v.reply(Reply::Error { code: "audio".into(), message: String::new() }), Outcome::Error("voice.playbackUnavailable"));
        let mut v = Voice { phase: Phase::Speaking, ..Voice::default() };
        assert_eq!(v.reply(Reply::Spoken), Outcome::None);
        assert_eq!(v.phase(), "");
    }

    #[test]
    fn a_question_read_aloud_is_answered_without_pressing_anything() {
        assert!(is_question("Rosso o blu? ") && is_question("**Sicuro?**") && !is_question("Fatto."));
        let mut v = Voice { phase: Phase::Speaking, awaits: true, ..Voice::default() };
        assert_eq!(v.reply(Reply::Spoken), Outcome::Listen);
        // Stopped while speaking: the microphone stays closed.
        let mut v = Voice { phase: Phase::Speaking, awaits: true, ..Voice::default() };
        assert_eq!(v.reply(Reply::Error { code: "cancelled".into(), message: String::new() }), Outcome::None);
        assert_eq!(v.reply(Reply::Spoken), Outcome::None);
    }

    #[test]
    fn replies_are_read_after_spoken_questions() {
        let mut cfg = lite_voice::Config::default();
        assert!(will_speak(&cfg, true) && !will_speak(&cfg, false));
        cfg.speak_replies = "always".into();
        assert!(will_speak(&cfg, false));
        cfg.tts = "off".into();
        assert!(!will_speak(&cfg, true));
        cfg.tts = "auto".into();
        cfg.speak_replies = "never".into();
        assert!(!will_speak(&cfg, true));
    }
}
