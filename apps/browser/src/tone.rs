//! What the browser answers to the programs that stand beside its window (the dock, the
//! launcher, the menus of the bar) and take its tone: the messages of docs/messages.md,
//! "The tone of the window in use". The runtime does it for the apps whose window is
//! lite-ui's; this window is Qt's.

use lite_ui::app::send;
use lite_ui::Tint;

use crate::APP;

/// How many programs are answered at once.
const WATCHERS: usize = 4;

fn answer(tint: Option<Tint>) -> String {
    match tint {
        Some(t) => format!("tone is {APP} {} {}", t.hue, t.chroma),
        None => format!("tone is {APP} none"),
    }
}

/// Only Lite's own programs are answered: their name is the name of their socket.
fn is_lite(name: &str) -> bool {
    name.starts_with("lite-") && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The programs that follow the tone of the window, and what each was told.
#[derive(Default)]
pub struct Watchers(Vec<(String, Option<Tint>)>);

impl Watchers {
    /// Handles `tone ask|watch|unwatch <who>`; false when `msg` is another message.
    pub fn message(&mut self, msg: &str, tint: Option<Tint>) -> bool {
        let Some((what, who)) = msg.strip_prefix("tone ").and_then(|m| m.split_once(' ')) else { return false };
        if !matches!(what, "ask" | "watch" | "unwatch") {
            return false;
        }
        let who = who.trim();
        self.0.retain(|w| w.0 != who || what == "ask");
        if what != "unwatch" && is_lite(who) && send(who, &answer(tint)) && what == "watch" {
            if self.0.len() >= WATCHERS {
                self.0.remove(0);
            }
            self.0.push((who.to_string(), tint));
        }
        true
    }

    /// Tells those who follow when the window has another tone than they know; one that is
    /// gone is forgotten.
    pub fn update(&mut self, tint: Option<Tint>) {
        self.0.retain_mut(|w| w.1 == tint || {
            w.1 = tint;
            send(&w.0, &answer(tint))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_is_the_one_of_the_other_apps() {
        assert_eq!(answer(Some(Tint::new(215.0, 0.05))), "tone is lite-browser 215 0.05");
        assert_eq!(answer(None), "tone is lite-browser none");
        let mut w = Watchers::default();
        assert!(!w.message("tone is lite-music none", None) && !w.message("open x", None));
        // Nobody else's program is written to, and one that is not there is not kept.
        assert!(w.message("tone watch ../other", None) && w.message("tone watch lite-not-there-at-all", None));
        assert!(w.0.is_empty());
    }
}
