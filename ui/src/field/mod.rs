//! Form controls. LiteAura: `field.js`.
//!
//! - [`TextField`]: a one-line text field (`input`), here.
//! - [`checkbox`], [`round_check`], [`text_box`]: check controls (`checkbox`).
//! - [`Spin`], [`spin`]: a number spinner (`input type="number"`, `"time"`).
//!
//! The multi-line editor (`textarea`) is [`crate::textarea`]; the select control
//! is in [`crate::menu`].
//!
//! # TextField
//!
//! A one-line text field: typing, cursor keys, delete, and its drawing.
//!
//! The field keeps the text and the cursor; the app hands it keys and draws it
//! where it wants. Keys it does not use come back as [`FieldEvent::Ignored`], so the
//! app can still react to them (Esc to close a panel, say).
//!
//! ```
//! use lite_ui::field::{FieldEvent, TextField};
//! let mut f = TextField::new("#6fa8ff");
//! f.focused = true;
//! assert_eq!(f.text(), "#6fa8ff");
//! ```

mod check;
mod spin;

pub use check::{checkbox, round_check, text_box};
pub use spin::{spin, spin_parts, Spin, SpinParts, SPIN_H, SPIN_W};

use crate::canvas::{fill_rect, fill_rrect, Canvas};
use crate::geom::R;
use crate::keys::{code, Key};
use crate::text::{Text, Weight};
use crate::theme;

/// What a key did to the field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FieldEvent {
    /// The text changed.
    Changed,
    /// Only the cursor moved.
    Moved,
    /// Enter.
    Submit,
    /// The field does not use this key.
    Ignored,
}

#[derive(Clone, Debug, Default)]
pub struct TextField {
    text: String,
    /// Cursor position, in chars.
    cursor: usize,
    pub focused: bool,
    /// Longest text, in chars; 0 for no limit.
    pub max_len: usize,
    /// Which chars may be typed; `None` takes any.
    pub allow: Option<fn(char) -> bool>,
}

impl TextField {
    pub fn new(text: &str) -> TextField {
        TextField { text: text.to_string(), cursor: text.chars().count(), ..TextField::default() }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Replaces the text and puts the cursor at its end.
    pub fn set(&mut self, text: &str) {
        self.text = text.to_string();
        self.cursor = self.text.chars().count();
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    fn byte(&self, ch: usize) -> usize {
        self.text.char_indices().nth(ch).map(|(i, _)| i).unwrap_or(self.text.len())
    }

    /// Inserts `s` at the cursor (paste, say), keeping only the allowed chars.
    pub fn insert(&mut self, s: &str) -> bool {
        let mut changed = false;
        for c in s.chars().filter(|c| !c.is_control()) {
            if self.allow.is_some_and(|f| !f(c)) || (self.max_len > 0 && self.text.chars().count() >= self.max_len) {
                continue;
            }
            let b = self.byte(self.cursor);
            self.text.insert(b, c);
            self.cursor += 1;
            changed = true;
        }
        changed
    }

    /// Handles a key press.
    pub fn key(&mut self, k: Key) -> FieldEvent {
        let len = self.text.chars().count();
        match k.code {
            code::ENTER => return FieldEvent::Submit,
            code::BACKSPACE if self.cursor > 0 => {
                let (a, b) = (self.byte(self.cursor - 1), self.byte(self.cursor));
                self.text.replace_range(a..b, "");
                self.cursor -= 1;
                return FieldEvent::Changed;
            }
            code::DELETE if self.cursor < len => {
                let (a, b) = (self.byte(self.cursor), self.byte(self.cursor + 1));
                self.text.replace_range(a..b, "");
                return FieldEvent::Changed;
            }
            code::LEFT if self.cursor > 0 => {
                self.cursor -= 1;
                return FieldEvent::Moved;
            }
            code::RIGHT if self.cursor < len => {
                self.cursor += 1;
                return FieldEvent::Moved;
            }
            code::HOME => {
                self.cursor = 0;
                return FieldEvent::Moved;
            }
            code::END => {
                self.cursor = len;
                return FieldEvent::Moved;
            }
            code::BACKSPACE | code::DELETE | code::LEFT | code::RIGHT => return FieldEvent::Moved,
            _ => {}
        }
        if k.ctrl && k.letter == Some('u') {
            // Clear, as in a terminal.
            self.set("");
            return FieldEvent::Changed;
        }
        match k.text() {
            Some(c) if !k.ctrl && !k.alt => {
                if self.insert(&c.to_string()) {
                    FieldEvent::Changed
                } else {
                    FieldEvent::Moved
                }
            }
            _ => FieldEvent::Ignored,
        }
    }

    /// Puts the cursor at the char nearest to `x`, for a field drawn at `r`.
    pub fn click(&mut self, text: &Text, r: R, x: f32, size: f32) {
        let mut pos = r.0 + 10.0 - self.shift(text, r, size);
        let mut best = 0;
        for (i, c) in self.text.chars().enumerate() {
            let w = text.advance(c, size, Weight::Regular);
            if x < pos + w / 2.0 {
                break;
            }
            pos += w;
            best = i + 1;
        }
        self.cursor = best;
    }

    /// How far the text moves left so the cursor stays inside the field.
    fn shift(&self, text: &Text, r: R, size: f32) -> f32 {
        let before: String = self.text.chars().take(self.cursor).collect();
        let cx = text.width(&before, size, Weight::Regular);
        (cx - (r.2 - 20.0)).max(0.0)
    }

    /// Draws the field in `r`, the text at `size`, `placeholder` when empty.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, r: R, size: f32, placeholder: &str) {
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let th = theme::current();
        let radius = th.num("style.control_radius").min(r.3 / 2.0);
        let border = th.color(if self.focused { "control.field_focus" } else { "control.field_border" });
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, border);
        fill_rrect(cv, r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, (radius - 1.0).max(0.0), th.color("control.field"));
        let base = (r.1 + r.3 / 2.0 + size * 0.36).round();
        let x = r.0 + 10.0;
        if self.text.is_empty() {
            if !self.focused || !placeholder.is_empty() {
                text.draw(cv, placeholder, x, base, size, Weight::Regular, th.color("palette.faint"));
            }
            if self.focused {
                fill_rect(cv, x - 1.0, r.1 + 7.0, 1.5, r.3 - 14.0, th.color("control.cursor"));
            }
            return;
        }
        let shift = self.shift(text, r, size);
        let inner = (r.0 + 4.0, r.1, r.2 - 8.0, r.3);
        let s = self.text.clone();
        let before: String = self.text.chars().take(self.cursor).collect();
        let cx = x - shift + text.width(&before, size, Weight::Regular);
        let fg = th.color("palette.text");
        let cursor = th.color("control.cursor");
        let focused = self.focused;
        crate::canvas::clipped(cv, inner, |c| {
            text.draw(c, &s, x - shift, base, size, Weight::Regular, fg);
            if focused {
                fill_rect(c, cx.round() - 0.5, r.1 + 7.0, 1.5, r.3 - 14.0, cursor);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: u32, ch: Option<char>) -> Key {
        Key { code, ch, letter: ch, ctrl: false, shift: false, alt: false }
    }

    #[test]
    fn typing_and_editing() {
        let mut f = TextField::new("ab");
        assert_eq!(f.key(key(0, Some('c'))), FieldEvent::Changed);
        assert_eq!(f.text(), "abc");
        f.key(key(code::LEFT, None));
        f.key(key(code::LEFT, None));
        f.key(key(0, Some('è')));
        assert_eq!(f.text(), "aèbc");
        f.key(key(code::BACKSPACE, None));
        f.key(key(code::DELETE, None));
        assert_eq!(f.text(), "ac");
        assert_eq!(f.key(key(code::ENTER, None)), FieldEvent::Submit);
        assert_eq!(f.key(key(code::ESC, None)), FieldEvent::Ignored);
    }

    #[test]
    fn allowed_chars_and_length() {
        let mut f = TextField::new("#");
        f.allow = Some(|c| c.is_ascii_hexdigit() || c == '#');
        f.max_len = 4;
        f.insert("12zz3456");
        assert_eq!(f.text(), "#123");
    }
}
