//! The card that shows a file without opening it: a head with the file's icon,
//! its name, a line about it and icon buttons, then its content, then a foot
//! for the content's own controls (a player's bar, the pages of a document).
//! The same card stands at the side of a list ([`Place::Side`]), over the
//! window ([`Place::Over`]) and, on a narrow window, fills it ([`Place::Full`]).
//!
//! ```ignore
//! let p = preview::place(preview::over((w, h), top), Place::Over, 4, has_controls);
//! preview::paint(cv, &mut text, &p, "ui/video", &name, &line);
//! IconButton::new("ui/close").size(preview::GLYPH).paint(cv, p.actions[3], hover);
//! draw_content(cv, p.body);
//! ```

use crate::canvas::fill_rect;
use crate::geom::R;
use crate::icon;
use crate::text::{Text, Weight};
use crate::{theme, widgets, Canvas};

/// The head's height.
pub const HEAD: f32 = 54.0;
/// The foot's: a [`crate::transport`] bar and its air.
pub const FOOT: f32 = 52.0;
/// The size of the glyphs on the head's buttons.
pub const GLYPH: f32 = 17.0;
const BUTTON: f32 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Place {
    /// A column at the side of the window's content, no frame of its own.
    #[default]
    Side,
    /// A raised card over the window (the app paints the veil under it).
    Over,
    /// The whole width of a narrow window.
    Full,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Parts {
    pub card: R,
    pub how: Place,
    /// Where the icon goes (its middle).
    pub icon: (f32, f32),
    /// Where the name and the line under it start, and their room.
    pub name: (f32, f32),
    pub room: f32,
    /// The buttons of the head, left to right.
    pub actions: Vec<R>,
    pub body: R,
    /// Empty without controls.
    pub foot: R,
}

/// The card over a window `win` whose bar ends at `top`: wide windows keep air
/// around it, a narrow one is filled.
pub fn over(win: (f32, f32), top: f32) -> (R, Place) {
    let (w, h) = win;
    if w <= crate::compact::COMPACT_MAX || h < 360.0 {
        return ((0.0, top, w, (h - top).max(0.0)), Place::Full);
    }
    let side = (w * 0.05).clamp(24.0, 80.0).round();
    let cw = (w - 2.0 * side).min(1400.0).round();
    ((((w - cw) / 2.0).round(), top + 6.0, cw, (h - top - 22.0).max(0.0)), Place::Over)
}

/// The parts of a card in `r` with `buttons` in its head and, when it `foot`s,
/// room for controls.
pub fn place(r: R, how: Place, buttons: usize, foot: bool) -> Parts {
    let pad = if how == Place::Over { 16.0 } else { 12.0 };
    let cy = r.1 + HEAD / 2.0;
    let first = r.0 + r.2 - (pad - 6.0) - buttons as f32 * BUTTON;
    let actions = (0..buttons).map(|i| (first + i as f32 * BUTTON, cy - BUTTON / 2.0, BUTTON, BUTTON)).collect();
    let name_x = r.0 + pad + 32.0;
    let fh = if foot { FOOT } else { 0.0 };
    let body = (r.0 + pad, r.1 + HEAD, (r.2 - 2.0 * pad).max(0.0), (r.3 - HEAD - if foot { fh } else { pad }).max(0.0));
    Parts {
        card: r,
        how,
        icon: (r.0 + pad + 11.0, cy),
        name: (name_x, cy),
        room: (first - 8.0 - name_x).max(0.0),
        actions,
        body,
        foot: if foot { (body.0, body.1 + body.3, body.2, FOOT) } else { (0.0, 0.0, 0.0, 0.0) },
    }
}

/// Paints the card, the icon, the name and the line under it.
pub fn paint(cv: &mut Canvas, text: &mut Text, p: &Parts, icon_name: &str, name: &str, line: &str) {
    let th = theme::current();
    let c = p.card;
    if !cv.visible(c.0, c.1, c.2, c.3) {
        return;
    }
    match p.how {
        Place::Over => widgets::card(cv, c, th.num("style.radius"), th.color("palette.panel")),
        Place::Full => fill_rect(cv, c.0, c.1, c.2, c.3, th.color("palette.panel")),
        Place::Side => fill_rect(cv, c.0, c.1, 1.0, c.3, th.color("control.separator")),
    }
    if !cv.visible(c.0, c.1, c.2, HEAD) {
        return;
    }
    icon::draw(cv, icon_name, p.icon.0, p.icon.1, 22.0, th.color("palette.accent"));
    let (x, cy) = p.name;
    let one = line.is_empty();
    text.draw_fit(cv, name, x, if one { cy + 5.0 } else { cy - 3.0 }, 14.0, Weight::Medium, th.color("palette.text"), p.room);
    if !one {
        text.draw_fit(cv, line, x, cy + 14.0, 12.0, Weight::Regular, th.color("palette.muted"), p.room);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::contains;

    #[test]
    fn a_narrow_window_is_filled_and_a_wide_one_keeps_air() {
        assert_eq!(over((420.0, 800.0), 46.0), ((0.0, 46.0, 420.0, 754.0), Place::Full));
        let (r, how) = over((1024.0, 600.0), 46.0);
        assert_eq!(how, Place::Over);
        assert!(r.0 >= 24.0 && r.1 > 46.0 && r.1 + r.3 < 600.0);
    }

    #[test]
    fn the_parts_stay_in_the_card() {
        for (r, how) in [((700.0, 46.0, 300.0, 520.0), Place::Side), over((1024.0, 600.0), 46.0), over((360.0, 640.0), 46.0)] {
            let p = place(r, how, 5, true);
            assert_eq!(p.actions.len(), 5);
            for a in p.actions.iter().chain([&p.body, &p.foot]) {
                assert!(contains(r, *a), "{how:?} {a:?} in {r:?}");
            }
            assert!(p.room > 40.0, "{how:?} {}", p.room);
            assert!(place(r, how, 5, false).body.3 > p.body.3);
        }
    }
}
