//! Display › Lock screen: when the session locks, when the screens go off and what
//! the lock screen shows (lite-lock reads the same shell settings).

use lite_core::settings::IDLE_MINUTES;
use lite_core::Settings;
use lite_ui::layout::Pos;
use lite_ui::{i18n, Canvas};

use crate::{Hit, Switch, View};

/// Which of the two times a select chooses.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Idle {
    Lock,
    Off,
}

impl Idle {
    pub fn of(self, s: &mut Settings) -> &mut u32 {
        match self {
            Idle::Lock => &mut s.lock_after,
            Idle::Off => &mut s.screen_off_after,
        }
    }

    /// The menu's values, its rows and the one chosen now.
    pub fn choices(self, s: &Settings) -> (Vec<String>, Vec<String>, Option<usize>) {
        let now = *self.of(&mut s.clone());
        (IDLE_MINUTES.iter().map(u32::to_string).collect(), IDLE_MINUTES.iter().map(|m| minutes(*m)).collect(), IDLE_MINUTES.iter().position(|m| *m == now))
    }
}

/// A time without input: "Never", "5 minutes".
fn minutes(m: u32) -> String {
    if m == 0 {
        return i18n::t("settings.lock.never").to_string();
    }
    i18n::tp("lite.settings.lock.minutes", m as i64, &[("count", &m.to_string())])
}

impl View {
    pub fn paint_lock(&mut self, cv: &mut Canvas, x: f32, w: f32, mut y: f32) -> f32 {
        let (lock, off) = (minutes(self.settings.lock_after), minutes(self.settings.screen_off_after));
        y = self.heading(cv, x, y, w, "settings.lock.title");
        y = self.select_row(cv, x, y, w, "settings.lock.after", i18n::t("lite.settings.lock.after.desc"), &lock, Hit::Idle(Idle::Lock), crate::MenuKind::Idle(Idle::Lock), Pos::First);
        y = self.select_row(cv, x, y, w, "lite.settings.lock.screen_off", "", &off, Hit::Idle(Idle::Off), crate::MenuKind::Idle(Idle::Off), Pos::Middle);
        y = self.switch_row(cv, x, y, w, "lite.settings.lock.on_suspend", "", Switch::LockOnSuspend, Pos::Middle);
        y = self.switch_row(cv, x, y, w, "lite.settings.lock.music", "", Switch::LockMusic, Pos::Middle);
        self.switch_row(cv, x, y, w, "lite.settings.lock.notifications", i18n::t("lite.settings.lock.notifications.desc"), Switch::LockNotifications, Pos::Last)
    }
}
