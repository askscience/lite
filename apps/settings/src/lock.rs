//! Display › Lock screen: when the session locks, when the screens go off and what
//! the lock screen shows (lite-lock reads the same shell settings). And Desktop ›
//! Clipboard history (lite-clipboard).

use lite_core::settings::{CLIPBOARD_MB, IDLE_MINUTES};
use lite_core::Settings;
use lite_ui::layout::Pos;
use lite_ui::{i18n, Canvas};

use crate::{Hit, Switch, View};

/// Which of the shell settings with a number a select chooses.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Number {
    Lock,
    Off,
    /// The memory of the clipboard's history.
    Clipboard,
}

impl Number {
    pub fn of(self, s: &mut Settings) -> &mut u32 {
        match self {
            Number::Lock => &mut s.lock_after,
            Number::Off => &mut s.screen_off_after,
            Number::Clipboard => &mut s.clipboard_mb,
        }
    }

    /// The menu's values, its rows and the one chosen now.
    pub fn choices(self, s: &Settings) -> (Vec<String>, Vec<String>, Option<usize>) {
        let now = *self.of(&mut s.clone());
        let (list, name): (&[u32], fn(u32) -> String) = match self {
            Number::Lock | Number::Off => (&IDLE_MINUTES, minutes),
            Number::Clipboard => (&CLIPBOARD_MB, megabytes),
        };
        (list.iter().map(u32::to_string).collect(), list.iter().map(|m| name(*m)).collect(), list.iter().position(|m| *m == now))
    }
}

/// A time without input: "Never", "5 minutes".
pub fn minutes(m: u32) -> String {
    if m == 0 {
        return i18n::t("settings.lock.never").to_string();
    }
    i18n::tp("lite.settings.lock.minutes", m as i64, &[("count", &m.to_string())])
}

fn megabytes(m: u32) -> String {
    format!("{m} MB")
}

impl View {
    pub fn paint_clipboard(&mut self, cv: &mut Canvas, x: f32, w: f32, mut y: f32) -> f32 {
        let size = megabytes(self.settings.clipboard_mb);
        y = self.heading(cv, x, y, w, "hud.clipboardHistory");
        y = self.switch_row(cv, x, y, w, "hud.clipboardHistory", i18n::t("lite.settings.clipboard.desc"), Switch::Clipboard, Pos::First);
        y = self.switch_row(cv, x, y, w, "lite.settings.clipboard.keep", i18n::t("lite.settings.clipboard.keep.desc"), Switch::ClipboardKeep, Pos::Middle);
        self.select_row(cv, x, y, w, "lite.settings.clipboard.size", "", &size, Hit::Number(Number::Clipboard), crate::MenuKind::Number(Number::Clipboard), Pos::Last)
    }

    pub fn paint_lock(&mut self, cv: &mut Canvas, x: f32, w: f32, mut y: f32) -> f32 {
        let (lock, off) = (minutes(self.settings.lock_after), minutes(self.settings.screen_off_after));
        y = self.heading(cv, x, y, w, "settings.lock.title");
        y = self.select_row(cv, x, y, w, "settings.lock.after", i18n::t("lite.settings.lock.after.desc"), &lock, Hit::Number(Number::Lock), crate::MenuKind::Number(Number::Lock), Pos::First);
        y = self.select_row(cv, x, y, w, "lite.settings.lock.screen_off", "", &off, Hit::Number(Number::Off), crate::MenuKind::Number(Number::Off), Pos::Middle);
        y = self.switch_row(cv, x, y, w, "lite.settings.lock.on_suspend", "", Switch::LockOnSuspend, Pos::Middle);
        y = self.switch_row(cv, x, y, w, "lite.settings.lock.music", "", Switch::LockMusic, Pos::Middle);
        self.switch_row(cv, x, y, w, "lite.settings.lock.notifications", i18n::t("lite.settings.lock.notifications.desc"), Switch::LockNotifications, Pos::Last)
    }
}
