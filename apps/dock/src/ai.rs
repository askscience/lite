//! The AI button of the dock: what lite-chat tells it, what its gestures and its
//! menu send back (LiteAura: `app.js` tapOrb/typeOrb/long press, and the voice
//! bar's `orbMenu` of `contextMenu.js`). The button itself (plate, dots,
//! gestures) is lite-ui's `orb`; the messages are listed in docs/messages.md.

use lite_core::bus;
use lite_ui::dots::Voice;
use lite_ui::i18n;
use lite_ui::menu::{Entry, Item};
use lite_ui::orb::{Gesture, Orb};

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

/// What the dock knows of the assistant.
pub struct Ai {
    pub orb: Orb,
    /// The last state lite-chat reported (the button may show another one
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
    /// The button's look: repaint it.
    Look,
}

impl Ai {
    pub fn new() -> Ai {
        Ai { orb: Orb::new(), chat_state: Voice::Idle, open: false, think: Think::Unsupported, name: None, wake_word: false }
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
                self.orb.set_state(v, now);
                Change::Look
            }
            "step" => {
                self.orb.step(if arg.is_empty() { None } else { Some(arg) }, now);
                Change::Look
            }
            "asks" => {
                self.orb.set_asks(arg == "1", now);
                Change::Look
            }
            "open" => {
                self.open = arg == "1";
                Change::None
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
            "level" => {
                let mut it = arg.split_whitespace().map(|s| s.parse::<f32>().unwrap_or(f32::NAN));
                let level = it.next().unwrap_or(f32::NAN);
                let pan = it.next().unwrap_or(0.0);
                self.orb.level(level, pan, now);
                // The dots pick it up on their next frame (paced, capped).
                Change::None
            }
            _ => Change::None,
        }
    }

    /// A gesture on the button: what LiteAura's app does with it.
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
            // keeps the mic open: the button only drops the held look.
            Gesture::LongPressStart => {
                self.orb.set_state(Voice::Conversation, now);
                if !self.listening() {
                    if self.turn_running() {
                        bus::send(bus::CHAT, "stop");
                    }
                    bus::send_or_start(bus::CHAT, if self.wake_word { "listen wake" } else { "listen single" });
                }
            }
            Gesture::LongPressEnd => {
                let back = if self.chat_state.audible() || self.chat_state == Voice::Error { self.chat_state } else { Voice::Idle };
                self.orb.set_state(back, now);
            }
        }
    }

    /// The right-click menu (LiteAura `orbMenu`).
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
        assert_eq!(ai.orb.state(), Voice::Processing);
        assert!(ai.turn_running());
        assert_eq!(ai.message("state nonsense", 0.0), Change::None);
        assert_eq!(ai.orb.state(), Voice::Processing);
        ai.message("step web_search", 0.0);
        assert!(ai.orb.sig.tool.is_some());
        ai.message("step", 0.0);
        assert!(ai.orb.sig.tool.is_none() && !ai.orb.sig.stepping);
        ai.message("asks 1", 0.0);
        assert!(ai.orb.asks());
        ai.message("open 1", 0.0);
        assert!(ai.open);
        ai.message("think on", 0.0);
        assert_eq!(ai.think, Think::On);
        ai.message("think unsupported", 0.0);
        assert_eq!(ai.think, Think::Unsupported);
        ai.message("name My helper", 0.0);
        assert_eq!(ai.name.as_deref(), Some("My helper"));
        ai.message("state speaking", 0.0);
        ai.message("level 0.7 -0.5", 10.0);
        assert!(ai.orb.sig.pan < 0.0);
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
        assert_eq!(ai.orb.state(), Voice::Conversation);
        ai.gesture(Gesture::LongPressEnd, 10.0);
        assert_eq!(ai.orb.state(), Voice::Listening);
        ai.chat_state = Voice::Idle;
        ai.gesture(Gesture::LongPressStart, 20.0);
        ai.gesture(Gesture::LongPressEnd, 30.0);
        assert_eq!(ai.orb.state(), Voice::Idle);
    }
}
