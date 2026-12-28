//! Form controls. LiteAura: `field.js`.
//!
//! - [`TextField`]: a one-line text field (`input`), here.
//! - [`checkbox`], [`round_check`], [`text_box`]: check controls (`checkbox`).
//! - [`Spin`], [`spin`]: a number spinner (`input type="number"`, `"time"`).
//! - [`search_bar`]: a search field in a pill with a clear button (`searchBar`).
//! - [`ToggleRow`]: a switch with its label and hint (`toggleRow`).
//! - [`hint`]: the wrapped help line under a control (`field({ hint })`).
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
mod hint;
mod search;
mod spin;
mod toggle;

pub use check::{checkbox, round_check, text_box};
pub use hint::{hint, hint_height, CONTROL_H, HINT_GAP, HINT_LINE, HINT_SIZE};
pub use search::{search_bar, search_ground, search_parts, SearchParts, SEARCH_H};
pub use spin::{spin, spin_parts, Spin, SpinParts, SPIN_H, SPIN_W};
pub use toggle::{ToggleRow, TOGGLE_ROW_H};

use crate::access::{self, Info, Role};
use crate::canvas::{fill_rect, fill_ring, fill_rrect, Canvas};
use crate::emoji;
use crate::geom::R;
use crate::keys::{code, Key};
use crate::text::{Text, Weight};
use crate::theme;

/// Text size and height of a field's label (LiteAura `.ui-label`), and the gap
/// under it (`.ui-field`).
pub const LABEL_SIZE: f32 = 13.0;
pub const LABEL_H: f32 = 16.0;
pub const LABEL_GAP: f32 = 7.0;

/// A field's label over its control (LiteAura `field({ label })`), its top at
/// `y`, cut to `w`. The control goes at `y + LABEL_H + LABEL_GAP`.
pub fn label(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, label: &str) {
    let th = theme::current();
    text.draw_fit(cv, label, x, (y + 12.0).round(), LABEL_SIZE, Weight::Medium, th.color("palette.text"), w);
}

/// How far the text of a field starts from its left edge.
pub const INSET: f32 = 14.0;
/// The line around a focused field.
const RING: f32 = 1.0;

/// The corners of a field `h` tall.
pub fn radius(h: f32) -> f32 {
    (theme::current().num("style.control_radius") + 1.0).min(h / 2.0)
}

/// The box of a field: its soft ground, and the accent around it while `focused`,
/// for a control that lays out its own content (a select, an address).
pub fn frame(cv: &mut Canvas, r: R, radius: f32, focused: bool) {
    let th = theme::current();
    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, th.color("control.field"));
    let border = th.color(if focused { "control.field_focus" } else { "control.field_border" });
    if border.alpha() > 0.0 {
        let inner = (r.0 + RING, r.1 + RING, r.2 - 2.0 * RING, r.3 - 2.0 * RING, (radius - RING).max(0.0));
        fill_ring(cv, (r.0, r.1, r.2, r.3, radius), inner, border);
    }
}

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
    /// A password: every char shows as a dot.
    pub secret: bool,
}

/// The most chars a field without a limit of its own takes from a paste: it is one line, drawn whole.
const LONGEST: usize = 200_000;

impl TextField {
    pub fn new(text: &str) -> TextField {
        TextField { text: text.to_string(), cursor: text.chars().count(), ..TextField::default() }
    }

    /// A password field that never moves its text in memory as it grows (up to
    /// `max` chars), so that [`TextField::wipe`] leaves no copy behind.
    pub fn password(max: usize) -> TextField {
        TextField { text: String::with_capacity(max * 4), max_len: max, secret: true, ..TextField::default() }
    }

    /// Overwrites the text with zeros, then empties the field.
    pub fn wipe(&mut self) {
        // SAFETY: zeros are valid UTF-8, and the length stays within the text.
        for b in unsafe { self.text.as_bytes_mut() } {
            unsafe { std::ptr::write_volatile(b, 0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
        self.text.clear();
        self.cursor = 0;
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

    /// The cursor's position, in chars.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Moves the cursor to char `at` (clamped to the text).
    pub fn set_cursor(&mut self, at: usize) {
        self.cursor = at.min(self.text.chars().count());
    }

    /// The text as drawn: dots for a secret field.
    fn shown(&self) -> std::borrow::Cow<'_, str> {
        if self.secret {
            std::borrow::Cow::Owned("\u{2022}".repeat(self.text.chars().count()))
        } else {
            std::borrow::Cow::Borrowed(&self.text)
        }
    }

    fn byte(&self, ch: usize) -> usize {
        self.text.char_indices().nth(ch).map(|(i, _)| i).unwrap_or(self.text.len())
    }

    /// The char where the piece before (`-1`) or after the cursor ends: a whole
    /// emoji, however many chars it is written with.
    fn step(&self, dir: i32) -> usize {
        let at = self.byte(self.cursor);
        if self.secret {
            return if dir < 0 { self.cursor - 1 } else { self.cursor + 1 };
        }
        if dir < 0 {
            self.cursor - self.text[emoji::prev(&self.text, at)..at].chars().count()
        } else {
            self.cursor + self.text[at..emoji::next(&self.text, at)].chars().count()
        }
    }

    /// Where a key goes from the cursor: the piece beside it, with Ctrl the word. A
    /// password does not say where its words are: all of it.
    fn reach(&self, dir: i32, word: bool) -> usize {
        if !word {
            return self.step(dir);
        }
        let len = self.text.chars().count();
        if self.secret {
            return if dir < 0 { 0 } else { len };
        }
        let is = |c: char| c.is_alphanumeric() || c == '_';
        // Over what is between the words, then over one.
        if dir < 0 {
            let at = self.byte(self.cursor);
            let before = self.text[..at].trim_end_matches(|c| !is(c)).trim_end_matches(is);
            before.chars().count()
        } else {
            let after = &self.text[self.byte(self.cursor)..];
            len - after.trim_start_matches(|c| !is(c)).trim_start_matches(is).chars().count()
        }
    }

    /// Inserts `s` at the cursor (paste, say), keeping only the allowed chars.
    pub fn insert(&mut self, s: &str) -> bool {
        // Where it goes and how much there is are counted once: a whole document may be pasted
        // here. In place, for a password leaves no copy behind.
        let mut b = self.byte(self.cursor);
        let mut n = self.text.chars().count();
        let max = if self.max_len > 0 { self.max_len } else { n.max(LONGEST) };
        let before = n;
        for c in s.chars().filter(|c| !c.is_control()) {
            if n >= max {
                break;
            }
            if self.allow.is_some_and(|f| !f(c)) {
                continue;
            }
            self.text.insert(b, c);
            b += c.len_utf8();
            n += 1;
            self.cursor += 1;
        }
        n > before
    }

    /// Handles a key press.
    pub fn key(&mut self, k: Key) -> FieldEvent {
        let len = self.text.chars().count();
        match k.code {
            code::ENTER => return FieldEvent::Submit,
            code::BACKSPACE if self.cursor > 0 => {
                let to = self.reach(-1, k.ctrl);
                let (a, b) = (self.byte(to), self.byte(self.cursor));
                self.text.replace_range(a..b, "");
                self.cursor = to;
                return FieldEvent::Changed;
            }
            code::DELETE if self.cursor < len => {
                let (a, b) = (self.byte(self.cursor), self.byte(self.reach(1, k.ctrl)));
                self.text.replace_range(a..b, "");
                return FieldEvent::Changed;
            }
            code::LEFT if self.cursor > 0 => {
                self.cursor = self.reach(-1, k.ctrl);
                return FieldEvent::Moved;
            }
            code::RIGHT if self.cursor < len => {
                self.cursor = self.reach(1, k.ctrl);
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
        let mut pos = r.0 + INSET - self.shift(text, r, size);
        let mut best = 0;
        for (_, c) in emoji::pieces(&self.shown()) {
            let w = text.piece(c, size, Weight::Regular);
            if x < pos + w / 2.0 {
                break;
            }
            pos += w;
            best += c.chars().count();
        }
        self.cursor = best;
    }

    /// How far the text moves left so the cursor stays inside the field.
    fn shift(&self, text: &Text, r: R, size: f32) -> f32 {
        let before: String = self.shown().chars().take(self.cursor).collect();
        let cx = text.width(&before, size, Weight::Regular);
        (cx - (r.2 - 2.0 * INSET)).max(0.0)
    }

    /// Draws the field in `r`, the text at `size`, `placeholder` when empty.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, r: R, size: f32, placeholder: &str) {
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        frame(cv, r, radius(r.3), self.focused && !access::elsewhere());
        self.paint_text(cv, text, r, size, placeholder, (r.0 + 4.0, r.1, r.2 - 8.0, r.3));
    }

    /// Draws `caption` with its top at `y`, cut to `room` (a field may be
    /// narrower than its column), and the field under it, `w` by `h`; returns the
    /// field's rectangle, for [`TextField::click`].
    #[allow(clippy::too_many_arguments)]
    pub fn paint_labelled(&self, cv: &mut Canvas, text: &mut Text, (x, y, w, h): R, caption: &str, room: f32, size: f32, placeholder: &str) -> R {
        label(cv, text, x, y, room, caption);
        let r = (x, y + LABEL_H + LABEL_GAP, w, h);
        self.paint(cv, text, r, size, placeholder);
        r
    }

    /// Draws only the text, the cursor and the placeholder of a field laid out
    /// at `r` (the text starts [`INSET`] px in, as in [`TextField::paint`]), for a
    /// control that draws its own frame (a search bar). `click` takes the same `r`.
    pub fn paint_bare(&self, cv: &mut Canvas, text: &mut Text, r: R, size: f32, placeholder: &str) {
        if cv.visible(r.0, r.1, r.2, r.3) {
            self.paint_text(cv, text, r, size, placeholder, (r.0 + 8.0, r.1, r.2 - 16.0, r.3));
        }
    }

    fn paint_text(&self, cv: &mut Canvas, text: &mut Text, r: R, size: f32, placeholder: &str, inner: R) {
        access::add(cv, r, || Info::new(Role::Field, placeholder).on(self.focused));
        let focused = self.focused && !access::elsewhere();
        let th = theme::current();
        let base = (r.1 + r.3 / 2.0 + size * 0.36).round();
        let x = r.0 + INSET;
        // The caret, a little taller than the letters, in the middle of the field.
        let tall = (theme::line(size * 1.3)).min(r.3 - 6.0).round();
        let caret = ((r.1 + (r.3 - tall) / 2.0).round(), tall);
        if self.text.is_empty() {
            if !focused || !placeholder.is_empty() {
                text.draw_fit(cv, placeholder, x, base, size, Weight::Regular, th.color("palette.muted"), inner.0 + inner.2 - x);
            }
            if focused {
                fill_rect(cv, x - 1.0, caret.0, 1.5, caret.1, th.color("control.cursor"));
            }
            return;
        }
        let shift = self.shift(text, r, size);
        let s = self.shown().into_owned();
        let before: String = s.chars().take(self.cursor).collect();
        let cx = x - shift + text.width(&before, size, Weight::Regular);
        let fg = th.color("palette.text");
        let cursor = th.color("control.cursor");
        crate::canvas::clipped(cv, inner, |c| {
            text.draw(c, &s, x - shift, base, size, Weight::Regular, fg);
            if focused {
                fill_rect(c, cx.round() - 0.5, caret.0, 1.5, caret.1, cursor);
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
    fn a_joined_emoji_is_one_character() {
        let family = "\u{1f469}\u{200d}\u{1f469}\u{200d}\u{1f467}";
        let mut f = TextField::new(&format!("a{family}b"));
        f.key(key(code::LEFT, None));
        f.key(key(code::LEFT, None));
        assert_eq!(f.cursor(), 1);
        f.key(key(code::RIGHT, None));
        assert_eq!(f.cursor(), 6);
        f.key(key(code::BACKSPACE, None));
        assert_eq!((f.text(), f.cursor()), ("ab", 1));
        f.insert(family);
        f.set_cursor(1);
        f.key(key(code::DELETE, None));
        assert_eq!((f.text(), f.cursor()), ("ab", 1));
    }

    #[test]
    fn secret_fields_show_dots() {
        let mut f = TextField::new("pw");
        assert_eq!(f.shown(), "pw");
        f.secret = true;
        assert_eq!(f.shown(), "\u{2022}\u{2022}");
        assert_eq!(f.text(), "pw");
    }

    #[test]
    fn a_password_field_is_wiped_in_place() {
        let mut f = TextField::password(64);
        let at = f.text.as_ptr();
        for _ in 0..80 {
            f.key(key(0, Some('è')));
        }
        assert_eq!((f.text().chars().count(), f.text.as_ptr()), (64, at));
        f.wipe();
        assert!(f.is_empty() && f.cursor() == 0);
        // SAFETY: the buffer is still the field's, with 128 bytes written.
        assert!(unsafe { std::slice::from_raw_parts(at, 128) }.iter().all(|b| *b == 0));
    }

    #[test]
    fn allowed_chars_and_length() {
        let mut f = TextField::new("#");
        f.allow = Some(|c| c.is_ascii_hexdigit() || c == '#');
        f.max_len = 4;
        f.insert("12zz3456");
        assert_eq!(f.text(), "#123");
    }

    #[test]
    fn a_huge_paste_is_quick() {
        let mut f = TextField::new("");
        let t = std::time::Instant::now();
        f.insert(&"\u{e8}".repeat(3_000_000));
        assert!(t.elapsed().as_secs() < 2 && f.text().chars().count() == LONGEST);
    }
}
