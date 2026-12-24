//! The color of the window in use, for what lies beside it (the dock, the launcher, the menus of the bar).
//!
//! A Lite window wears the hue of what it shows ([`crate::tint`]). Another program of
//! the shell that wants to stand in the same tone asks the app of the focused window,
//! in the way the bar asks for its menus: one message when the window takes the focus,
//! one answer, and another one only when the tint changes. The runtime answers for
//! every lite-ui app ([`crate::app::Cx::set_tint`] is all an app does), so nothing is
//! read, polled or kept on a disk, and at rest nothing is sent.
//!
//! ```text
//! lite-dock  ── tone watch lite-dock ──► lite-music     (its window takes the focus)
//! lite-music ── tone is lite-music 25 0.05 ──► lite-dock
//! lite-music ── tone is lite-music 160 0.04 ──► lite-dock   (another cover)
//! lite-dock  ── tone unwatch lite-dock ──► lite-music   (another window has the focus)
//! ```
//!
//! `tone ask <reply-to>` gets one answer and no more. An app without a tint answers
//! `tone is <app> none`; one that does not know the question (another toolkit's
//! window, an older app) says nothing. Both mean the theme's own tone.
//!
//! [`Follower`] is the asking side: give it the focused window's app and every message.
//!
//! ```ignore
//! if self.tone.focus(Some("lite-music")) { /* colors changed */ }
//! if self.tone.message(msg) { /* colors changed */ }
//! let _worn = theme::wear(self.tone.tint());     // the theme in that tone
//! ```

use crate::app::send;
use crate::tint::Tint;

/// The word every message of the exchange starts with.
const WORD: &str = "tone ";
/// How many programs an app answers at once.
const WATCHERS: usize = 4;

/// Whether `app_id` is a Lite app: its name is then the name of its socket.
pub fn is_lite(app_id: &str) -> bool {
    app_id.starts_with("lite-") && app_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The answer of `app`.
fn answer(app: &str, tint: Option<Tint>) -> String {
    match tint {
        Some(t) => format!("{WORD}is {app} {} {}", t.hue, t.chroma),
        None => format!("{WORD}is {app} none"),
    }
}

/// The app and the tint of an answer; `None` for any other message.
pub fn parse(msg: &str) -> Option<(&str, Option<Tint>)> {
    let mut it = msg.strip_prefix(WORD)?.strip_prefix("is ")?.split_whitespace();
    let app = it.next().filter(|a| is_lite(a))?;
    let hue = it.next()?;
    if hue == "none" {
        return Some((app, None));
    }
    let number = |s: &str| s.parse::<f32>().ok().filter(|v| v.is_finite());
    let (hue, chroma) = (number(hue)?, number(it.next()?)?);
    Some((app, Some(Tint::new(hue.rem_euclid(360.0), chroma.clamp(0.0, crate::tint::STRONGEST)))))
}

/// The programs that follow the tone of this app's window, kept by the runtime.
#[derive(Default)]
pub(crate) struct Watchers(Vec<(String, Option<Tint>)>);

impl Watchers {
    /// Handles a `tone ...` message for `app`, whose window has `tint` now. False when
    /// the message is not one of these (an answer is the app's own to read).
    pub(crate) fn message(&mut self, app: &str, msg: &str, tint: impl FnOnce() -> Option<Tint>) -> bool {
        let Some((what, to)) = msg.strip_prefix(WORD).and_then(|m| m.split_once(' ')) else { return false };
        if !matches!(what, "ask" | "watch" | "unwatch") {
            return false;
        }
        self.0.retain(|w| w.0 != to || what == "ask");
        if what != "unwatch" && is_lite(to) {
            let tint = tint();
            let there = send(to, &answer(app, tint));
            if what == "watch" && there {
                if self.0.len() >= WATCHERS {
                    self.0.remove(0);
                }
                self.0.push((to.to_string(), tint));
            }
        }
        true
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Tells those who follow `app` when its window has another tint than they know.
    pub(crate) fn update(&mut self, app: &str, tint: Option<Tint>) {
        // One that is gone needs no more.
        self.0.retain_mut(|w| {
            if w.1 == tint {
                return true;
            }
            w.1 = tint;
            send(&w.0, &answer(app, tint))
        });
    }
}

/// Follows the tone of the focused window.
pub struct Follower {
    me: &'static str,
    /// The app asked.
    app: Option<String>,
    tint: Option<Tint>,
}

impl Follower {
    /// `me`: the name of the app that follows, where the answers go.
    pub fn new(me: &'static str) -> Follower {
        Follower { me, app: None, tint: None }
    }

    /// The tint of the focused window: `None` for the theme's own colors.
    pub fn tint(&self) -> Option<Tint> {
        self.tint
    }

    /// The window with the focus is of `app_id` (`None`: there is none). Its answer
    /// comes as a message; until then, and for programs that are not Lite's, the tone
    /// is the theme's own. True when the tint changed.
    pub fn focus(&mut self, app_id: Option<&str>) -> bool {
        let app = app_id.filter(|a| is_lite(a));
        if app == self.app.as_deref() {
            return false;
        }
        if let Some(old) = self.app.take() {
            send(&old, &format!("{WORD}unwatch {}", self.me));
        }
        self.app = app.map(str::to_string);
        if let Some(app) = &self.app {
            send(app, &format!("{WORD}watch {}", self.me));
        }
        self.tint.take().is_some()
    }

    /// Asks the focused window's app again: from the first `App::tick`, for a program that
    /// looked at the focus before it could be answered (its socket is there only then).
    pub fn again(&self) {
        if let Some(app) = &self.app {
            send(app, &format!("{WORD}watch {}", self.me));
        }
    }

    /// Reads an answer. True when the tint changed.
    pub fn message(&mut self, msg: &str) -> bool {
        match parse(msg) {
            Some((app, tint)) if self.app.as_deref() == Some(app) && tint != self.tint => {
                self.tint = tint;
                true
            }
            _ => false,
        }
    }
}

/// Asks `app` once for the tone of its window; the answer goes to `me` ([`parse`]).
pub fn ask(app: &str, me: &str) -> bool {
    is_lite(app) && send(app, &format!("{WORD}ask {me}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_read_as_they_are_written() {
        let t = Some(Tint::new(25.0, 0.05));
        assert_eq!(answer("lite-music", t), "tone is lite-music 25 0.05");
        assert_eq!(parse(&answer("lite-music", t)), Some(("lite-music", t)));
        assert_eq!(parse(&answer("lite-music", None)), Some(("lite-music", None)));
        // Nonsense is no answer, and no color is stronger than a page takes.
        for bad in ["tone", "tone is", "tone is lite-x", "tone is lite-x red", "tone is lite-x 20", "tone is lite-x NaN 0.1", "tone is ../x none", "app-menu is x"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert_eq!(parse("tone is lite-x 385 9").unwrap().1, Some(Tint::new(25.0, crate::tint::STRONGEST)));
    }

    #[test]
    fn follows_only_the_window_in_use() {
        let mut f = Follower::new("lite-test-follower");
        assert!(!f.focus(Some("lite-none-such")));
        assert!(f.message("tone is lite-none-such 160 0.04"));
        assert!(!f.message("tone is lite-none-such 160 0.04"));
        assert_eq!(f.tint(), Some(Tint::new(160.0, 0.04)));
        // The same window again changes nothing; a late answer of another one neither.
        assert!(!f.focus(Some("lite-none-such")));
        assert!(!f.message("tone is lite-other 20 0.05"));
        // A program of another kind, then no window: the theme's own tone.
        assert!(f.focus(Some("org.mozilla.firefox")));
        assert_eq!(f.tint(), None);
        assert!(!f.focus(None));
        assert!(!f.message("tone is lite-none-such 160 0.04"));
    }

    #[test]
    fn who_is_not_there_is_forgotten() {
        let mut w = Watchers::default();
        assert!(w.message("lite-a", "tone watch lite-none-such", || None));
        assert!(w.is_empty());
        assert!(w.message("lite-a", "tone unwatch lite-none-such", || None));
        // An answer is for the app itself, as is everything else.
        assert!(!w.message("lite-a", "tone is lite-b none", || None));
        assert!(!w.message("lite-a", "reload", || None));
        w.0.push(("lite-none-such".into(), None));
        w.update("lite-a", None);
        assert!(!w.is_empty(), "nothing to tell");
        w.update("lite-a", Some(Tint::new(1.0, 0.05)));
        assert!(w.is_empty());
    }
}
