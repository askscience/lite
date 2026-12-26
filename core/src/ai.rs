//! The assistant's place in the dock and in the Touch Bar: what lite-chat tells it, what its
//! gestures and its menu send back. The field of dots and the gestures are lite-ui's `assistant`; the
//! messages are listed in docs/messages.md.

use crate::bus;
use lite_ui::assistant::{Assistant, Gesture, Voice};
use lite_ui::i18n;
use lite_ui::menu::{Entry, Item};

/// Whether thinking can be turned on, and is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Think {
    On,
    Off,
    Unsupported,
}

/// The menu's actions.
pub mod id {
    pub const NEW: u32 = 1;
    pub const HISTORY: u32 = 2;
    pub const TYPE: u32 = 3;
    pub const THINK: u32 = 4;
    pub const CLOSE: u32 = 5;
    pub const VOICE: u32 = 6;
    pub const LISTEN: u32 = 7;
    pub const STOP_LISTENING: u32 = 8;
    pub const WAKE_WORD: u32 = 9;
    pub const SETTINGS: u32 = 10;
}

/// What is known of the assistant.
pub struct Ai {
    pub face: Assistant,
    /// The last state lite-chat reported (the field may show another one
    /// while a long press holds it).
    chat_state: Voice,
    /// The chat panel is open.
    pub open: bool,
    pub think: Think,
    pub name: Option<String>,
    /// Listen for the wake word after a long press (the menu's checkbox).
    pub wake_word: bool,
}

/// What a message changed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    None,
    /// The field's look: repaint it.
    Look,
    /// How much room the rest of the strip has.
    Room,
}

impl Ai {
    pub fn new() -> Ai {
        Ai { face: Assistant::new(), chat_state: Voice::Idle, open: false, think: Think::Unsupported, name: None, wake_word: false }
    }

    fn listening(&self) -> bool {
        matches!(self.chat_state, Voice::Listening | Voice::Conversation)
    }

    fn turn_running(&self) -> bool {
        self.chat_state == Voice::Processing || self.chat_state == Voice::Speaking
    }

    /// An `ai ...` message from lite-chat (without the `ai `).
    pub fn message(&mut self, rest: &str, now: f64) -> Change {
        let (word, arg) = rest.split_once(' ').map(|(w, a)| (w, a.trim())).unwrap_or((rest.trim(), ""));
        match word {
            "state" => {
                let Some(v) = Voice::from_name(arg) else { return Change::None };
                self.chat_state = v;
                self.face.set_state(v, now);
                Change::Look
            }
            "asks" => {
                self.face.set_asks(arg == "1");
                Change::Look
            }
            "open" => {
                self.open = arg == "1";
                Change::Room
            }
            "think" => {
                self.think = match arg {
                    "on" => Think::On,
                    "off" => Think::Off,
                    _ => Think::Unsupported,
                };
                Change::None
            }
            "name" => {
                self.name = if arg.is_empty() { None } else { Some(arg.to_string()) };
                Change::None
            }
            _ => Change::None,
        }
    }

    /// A gesture on the field.
    pub fn gesture(&mut self, g: Gesture, now: f64) {
        match g {
            // Type: reopen the chat (a turn running behind it shows again); plain
            // listening stops first. Without a service the chat shows its setup.
            Gesture::Tap => {
                if self.chat_state == Voice::Listening {
                    bus::send(bus::CHAT, "stop-listening");
                }
                bus::send_or_start(bus::CHAT, "show");
            }
            // Listen once: a tap while listening cancels; a running turn stops
            // first ("let me rephrase").
            Gesture::DoubleTap => match self.chat_state {
                Voice::Listening => {
                    bus::send(bus::CHAT, "stop-listening");
                }
                Voice::Conversation => {
                    bus::send(bus::CHAT, "stop-listening");
                    bus::send_or_start(bus::CHAT, "listen single");
                }
                _ => {
                    if self.turn_running() {
                        bus::send(bus::CHAT, "stop");
                    }
                    bus::send_or_start(bus::CHAT, "listen single");
                }
            },
            // Hold: start listening (for the wake word when it is on). Release
            // keeps the mic open: the field only drops the held look.
            Gesture::LongPressStart => {
                self.face.set_state(Voice::Conversation, now);
                if !self.listening() {
                    if self.turn_running() {
                        bus::send(bus::CHAT, "stop");
                    }
                    bus::send_or_start(bus::CHAT, if self.wake_word { "listen wake" } else { "listen single" });
                }
            }
            Gesture::LongPressEnd => {
                let back = if self.chat_state.audible() || self.chat_state == Voice::Error { self.chat_state } else { Voice::Idle };
                self.face.set_state(back, now);
            }
        }
    }

    /// The right-click menu.
    pub fn menu(&self) -> Vec<Entry> {
        let t = |k: &str| i18n::tn("lite.dock.ai", k).to_string();
        let can_think = self.think != Think::Unsupported;
        let on = self.think == Think::On;
        let listening = self.listening();
        vec![
            Entry::Heading(self.name.clone().unwrap_or_else(|| t("name"))),
            Entry::Item(Item::new(id::NEW, t("new_chat"), "ui/plus")),
            Entry::Item(Item::new(id::HISTORY, t("history"), "ui/list")),
            Entry::Item(Item::new(id::TYPE, t("type"), "ui/message-circle")),
            Entry::Item(
                Item::new(id::THINK, if can_think { t("thinking") } else { t("thinking_unavailable") }, if on && can_think { "ui/brain" } else { "ui/brain-off" })
                    .checked(on)
                    .disabled(!can_think),
            ),
            Entry::Item(Item::new(id::CLOSE, t("close"), "ui/close").disabled(!self.open)),
            Entry::Separator,
            Entry::Submenu(
                Item::new(id::VOICE, t("voice"), "ui/mic"),
                vec![
                    Entry::Item(Item::new(id::LISTEN, t("listen"), "ui/mic").disabled(listening)),
                    Entry::Item(Item::new(id::STOP_LISTENING, t("stop_listening"), "ui/stop").disabled(!listening)),
                    Entry::Separator,
                    Entry::Item(Item::new(id::WAKE_WORD, t("wake_word"), "ui/mic").checked(self.wake_word)),
                ],
            ),
            Entry::Separator,
            Entry::Item(Item::new(id::SETTINGS, t("settings"), "ui/settings")),
        ]
    }

    /// A menu item was chosen.
    pub fn menu_action(&mut self, id: u32) {
        match id {
            id::NEW => bus::send_or_start(bus::CHAT, "new"),
            id::HISTORY => bus::send_or_start(bus::CHAT, "history"),
            id::TYPE => bus::send_or_start(bus::CHAT, "show"),
            id::THINK => {
                bus::send(bus::CHAT, if self.think == Think::On { "think off" } else { "think on" });
            }
            id::CLOSE => {
                bus::send(bus::CHAT, "close");
            }
            id::LISTEN => {
                if self.turn_running() {
                    bus::send(bus::CHAT, "stop");
                }
                bus::send_or_start(bus::CHAT, "listen single");
            }
            id::STOP_LISTENING => {
                bus::send(bus::CHAT, "stop-listening");
            }
            id::WAKE_WORD => {
                self.wake_word = !self.wake_word;
                bus::send(bus::CHAT, if self.wake_word { "wake-word on" } else { "wake-word off" });
            }
            id::SETTINGS => bus::send_or_start(bus::SETTINGS, "open"),
            _ => {}
        }
    }
}

/// Whether lite-chat is installed (the button has nothing to talk to otherwise).
pub fn chat_installed() -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bus::CHAT).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_from_the_chat() {
        lite_ui::theme::register(lite_ui::theme::BASE);
        let mut ai = Ai::new();
        assert_eq!(ai.message("state processing", 0.0), Change::Look);
        assert_eq!(ai.face.state(), Voice::Processing);
        assert!(ai.turn_running());
        assert_eq!(ai.message("state nonsense", 0.0), Change::None);
        assert_eq!(ai.face.state(), Voice::Processing);
        // What an older chat still says changes nothing.
        assert_eq!(ai.message("step web_search", 0.0), Change::None);
        assert_eq!(ai.message("level 0.7 -0.5", 0.0), Change::None);
        ai.message("asks 1", 0.0);
        assert!(ai.face.asks());
        ai.message("open 1", 0.0);
        assert!(ai.open);
        ai.message("think on", 0.0);
        assert_eq!(ai.think, Think::On);
        ai.message("think unsupported", 0.0);
        assert_eq!(ai.think, Think::Unsupported);
        ai.message("name My helper", 0.0);
        assert_eq!(ai.name.as_deref(), Some("My helper"));
    }

    #[test]
    fn menu_follows_the_state() {
        lite_ui::theme::register(lite_ui::theme::BASE);
        let mut ai = Ai::new();
        let m = ai.menu();
        assert_eq!(m.len(), 10);
        let item = |m: &[Entry], i: usize| match &m[i] {
            Entry::Item(it) | Entry::Submenu(it, _) => it.clone(),
            _ => panic!("not an item"),
        };
        // Thinking unsupported: disabled; close disabled while the chat is shut.
        assert!(item(&m, 4).disabled);
        assert!(item(&m, 5).disabled);
        ai.message("think on", 0.0);
        ai.message("open 1", 0.0);
        let m = ai.menu();
        assert!(item(&m, 4).checked && !item(&m, 4).disabled);
        assert!(!item(&m, 5).disabled);
        // Listening: "Listen now" off, "Stop listening" on.
        ai.message("state listening", 0.0);
        let m = ai.menu();
        let Entry::Submenu(_, voice) = &m[7] else { panic!() };
        assert!(item(voice, 0).disabled && !item(voice, 1).disabled);
    }

    #[test]
    fn long_press_holds_the_look() {
        lite_ui::theme::register(lite_ui::theme::BASE);
        let mut ai = Ai::new();
        // No chat to talk to in a test: the messages go nowhere.
        std::env::set_var("XDG_RUNTIME_DIR", std::env::temp_dir().join("lite-dock-test-none"));
        std::env::set_var("PATH", "/nonexistent");
        ai.chat_state = Voice::Listening;
        ai.gesture(Gesture::LongPressStart, 0.0);
        assert_eq!(ai.face.state(), Voice::Conversation);
        ai.gesture(Gesture::LongPressEnd, 10.0);
        assert_eq!(ai.face.state(), Voice::Listening);
        ai.chat_state = Voice::Idle;
        ai.gesture(Gesture::LongPressStart, 20.0);
        ai.gesture(Gesture::LongPressEnd, 30.0);
        assert_eq!(ai.face.state(), Voice::Idle);
    }
}
