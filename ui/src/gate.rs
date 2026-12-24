//! The look of the screens in front of the session: the lock screen and the login
//! screen. The time and date over the blurred wallpaper, the user, the password.
//!
//! The date's words are the app's: `lite.lock.weekdays`, `lite.lock.months` and
//! `lite.lock.date` in its catalogs.

use crate::theme::{self, line};
use crate::{i18n, text::Metrics, text::Spaced, text::FIGURE_SPACING, Canvas, Text, Weight, R};

pub const FIELD_W: f32 = 300.0;
pub const FIELD_H: f32 = 44.0;
pub const FIELD_TEXT: f32 = 15.0;
/// The strip kept above the foot: the lock screen's music.
pub const EXTRA_W: f32 = 380.0;
pub const EXTRA_H: f32 = 56.0;
pub const EDGE: f32 = 24.0;

/// Where everything is on a surface of one size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Places {
    pub clock_size: f32,
    /// Baselines.
    pub clock_y: f32,
    pub date_y: f32,
    pub clock: R,
    /// The avatar's size (0: no room for it) and centre row.
    pub avatar: (f32, f32),
    pub name_y: f32,
    pub field: R,
    pub message: R,
    pub extra: R,
    pub foot: R,
}

/// The layout for a `w`×`h` surface: down to a netbook's 600 rows and below, where
/// the avatar makes room.
pub fn places(w: f32, h: f32) -> Places {
    let cx = (w / 2.0).round();
    let clock_size = (h * 0.17).clamp(44.0, 132.0).round();
    let clock_y = (h * 0.11 + clock_size * 0.8).round();
    let date_y = clock_y + (clock_size * 0.28).round() + line(14.0);
    let foot = (0.0, h - 48.0, w, 48.0);
    // The form sits between the date and the extra strip.
    let extra = ((cx - EXTRA_W.min(w - 32.0) / 2.0).round(), foot.1 - EXTRA_H - 8.0, EXTRA_W.min(w - 32.0), EXTRA_H);
    let (top, bottom) = (date_y + 14.0, extra.1 - 10.0);
    // Under the avatar the name, the field, the message.
    let (name, gap, note) = (line(24.0), line(14.0), line(34.0));
    let avatar = if bottom - top >= 64.0 + name + gap + FIELD_H + note { 64.0 } else { 0.0 };
    let form = avatar + name + gap + FIELD_H + note;
    let y = (top + ((bottom - top - form) * 0.45).max(0.0)).round();
    let name_y = y + avatar + name;
    let fw = FIELD_W.min(w - 32.0);
    let field = ((cx - fw / 2.0).round(), name_y + gap, fw, FIELD_H);
    Places {
        clock_size,
        clock_y,
        date_y,
        clock: (0.0, clock_y - clock_size, w, date_y - clock_y + clock_size + 10.0),
        avatar: (avatar, y + avatar / 2.0),
        name_y,
        field,
        message: (0.0, field.1 + FIELD_H, w, note),
        extra,
        foot,
    }
}

/// The time, large and light as the figures of the bar's menus, and the date
/// under it. `weekday` counts from Monday and `month` from January, both from 0.
pub fn paint_clock(cv: &mut Canvas, text: &mut Text, p: &Places, (hour, minute): (u32, u32), (weekday, day, month): (u32, u32, u32)) {
    let w = cv.width() as f32;
    let th = theme::current();
    let clock = format!("{hour:02}:{minute:02}");
    let cw = Spaced(text, FIGURE_SPACING).width(&clock, p.clock_size, Weight::Light);
    text.draw_spaced(cv, &clock, ((w - cw) / 2.0).round(), p.clock_y, p.clock_size, Weight::Light, FIGURE_SPACING, th.color("lock.text"));
    let pick = |k: &str, i: u32| i18n::t(k).split(',').nth(i as usize).unwrap_or("").to_string();
    let (weekday, month) = (pick("lite.lock.weekdays", weekday), pick("lite.lock.months", month));
    let date = i18n::tf("lite.lock.date", &[("weekday", &weekday), ("day", &day.to_string()), ("month", &month)]);
    text.draw_center(cv, &date, w / 2.0, p.date_y, 19.0, Weight::Regular, th.color("lock.dim"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_overlaps_from_a_netbook_to_a_large_screen() {
        for k in [0.8, 1.0, 1.6] {
            crate::theme::set_text_scale(k);
            for (w, h) in [(1024.0, 600.0), (800.0, 480.0), (640.0, 480.0), (1536.0, 960.0), (3840.0, 2160.0), (1080.0, 1920.0)] {
                let p = places(w, h);
                let at = format!("{w}x{h} text {k}: {p:?}");
                assert!(p.clock.1 >= 0.0, "{at}");
                assert!(p.date_y < p.avatar.1 - p.avatar.0 / 2.0, "{at}");
                assert!(p.name_y > p.avatar.1 + p.avatar.0 / 2.0 && p.name_y < p.field.1, "{at}");
                assert!(p.message.1 + p.message.3 <= p.extra.1, "{at}");
                assert!(p.extra.1 + p.extra.3 <= p.foot.1, "{at}");
            }
        }
        crate::theme::set_text_scale(1.0);
    }
}
