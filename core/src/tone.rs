//! The tone a panel opens in: that of the window in use ([`lite_ui::tone`]).
//!
//! A panel shows for a moment, so it asks once when it opens instead of following the
//! window. It never waits for the answer: it starts in the tone that app had the last
//! time, or in the theme's own, and takes the answer when it comes, before the panel has
//! faded in.

use lite_ui::tint::Tint;
use lite_ui::tone;

/// How many apps' tones are kept.
const KNOWN: usize = 8;

/// The tone of the window a panel opened over.
#[derive(Default)]
pub struct Borrowed {
    app: Option<String>,
    known: Vec<(String, Option<Tint>)>,
    /// The program's first tick has been: answers arrive ([`Borrowed::again`]).
    heard: bool,
}

impl Borrowed {
    /// The panel of `me` opens over a window of `app` (`None`: there is none): asks it, and
    /// gives the tint to start with.
    pub fn over(&mut self, app: Option<&str>, me: &str) -> Option<Tint> {
        // An app that does not run, or is not Lite's, has none; in plain greys nobody is asked.
        self.app = app.filter(|a| !lite_ui::tint::grey() && tone::ask(a, me)).map(str::to_string);
        self.tint()
    }

    /// From every tick: the first one asks again. A program started to open its panel asked
    /// before its socket was there, and that answer went nowhere.
    pub fn again(&mut self, me: &str) {
        if std::mem::replace(&mut self.heard, true) {
            return;
        }
        if let Some(app) = &self.app {
            tone::ask(app, me);
        }
    }

    /// The tint as far as it is known.
    pub fn tint(&self) -> Option<Tint> {
        let app = self.app.as_deref()?;
        self.known.iter().find(|k| k.0 == app).and_then(|k| k.1)
    }

    /// Reads an answer: the tint of the window, when `msg` is its.
    pub fn message(&mut self, msg: &str) -> Option<Option<Tint>> {
        let (app, tint) = tone::parse(msg)?;
        if self.app.as_deref() != Some(app) {
            return None;
        }
        self.known.retain(|k| k.0 != app);
        if self.known.len() >= KNOWN {
            self.known.remove(0);
        }
        self.known.push((app.to_string(), tint));
        Some(tint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_tone_is_there_at_once() {
        let mut b = Borrowed::default();
        // Nobody to ask.
        assert_eq!(b.over(Some("lite-none-such"), "lite-test"), None);
        assert_eq!(b.message("tone is lite-none-such 20 0.05"), None);
        b.app = Some("lite-a".into());
        assert_eq!(b.message("tone is lite-b 20 0.05"), None, "another app's answer");
        assert_eq!(b.message("open"), None);
        let t = Some(Tint::new(20.0, 0.05));
        assert_eq!(b.message("tone is lite-a 20 0.05"), Some(t));
        assert_eq!(b.tint(), t);
        b.app = None;
        assert_eq!(b.tint(), None);
        b.app = Some("lite-a".into());
        assert_eq!(b.tint(), t, "kept for the next time");
        assert_eq!(b.message("tone is lite-a none"), Some(None));
        assert_eq!(b.tint(), None);
    }
}
