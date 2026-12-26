//! Suggestions under a text field as the user types (a combobox): Mail's
//! recipients, any field that completes from a list its owner fetches
//! (LiteAura `autocomplete.js`).
//!
//! The owner does the lookup (debounced, off the UI thread when it is slow)
//! and hands the matches over with [`Autocomplete::set`]; the list opens under
//! the field's rectangle, inside the window, above any dialog. Down and Up move
//! through it (the first match is active), Enter or Tab picks the active one,
//! Escape closes the list without closing the dialog around the field; a press
//! on a row picks it, hovering makes it active.
//!
//! ```ignore
//! ac.set(matches.iter().map(|m| Suggestion::new(&m.name, &m.email)).collect());
//! ac.place(&text, field_rect, (w, h));
//! match ac.key(&key) {
//!     AcKey::Pick(i) => use_it(i),
//!     AcKey::Moved | AcKey::Closed => repaint(ac.area()),
//!     AcKey::Ignored => field.key(key),
//! }
//! ac.paint(cv, &mut text);
//! ```

use crate::access;
use crate::canvas::fill_rect;
use crate::geom::{inside, R};
use crate::keys::{code, Key};
use crate::text::{Metrics, Text, Weight};
use crate::{overlay, theme, widgets, Canvas};

/// Height of a row with a second line.
pub const ROW_H: f32 = 44.0;
/// Height of a row with only a title.
pub const ROW_H_SINGLE: f32 = 34.0;
const PAD: f32 = 6.0;
const MAX_ROWS: usize = 8;
const AVATAR: f32 = 28.0;
const TITLE: f32 = 13.5;
const SUB: f32 = 12.0;

/// One match: a title, an optional second line and the name its initials
/// avatar is drawn from ("" for no avatar).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Suggestion {
    pub title: String,
    pub sub: String,
    pub avatar: String,
}

impl Suggestion {
    /// A match titled `title` with `sub` under it and an avatar of `title`.
    pub fn new(title: &str, sub: &str) -> Suggestion {
        Suggestion { title: title.to_string(), sub: sub.to_string(), avatar: title.to_string() }
    }
}

/// What a key did to the list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AcKey {
    /// The list is closed or does not use the key: the field takes it.
    Ignored,
    /// The active row moved.
    Moved,
    /// Escape closed the list.
    Closed,
    /// Enter or Tab picked match `i` (the list closed).
    Pick(usize),
}

/// The list of matches under a field.
#[derive(Clone, Debug, Default)]
pub struct Autocomplete {
    pub items: Vec<Suggestion>,
    /// The active row.
    pub active: usize,
    /// The card (zero while closed).
    pub rect: R,
    /// A label for the list (read by nothing yet; kept for the owner).
    pub label: String,
    rows: Vec<R>,
    first: usize,
}

impl Autocomplete {
    pub fn new(label: &str) -> Autocomplete {
        Autocomplete { label: label.to_string(), ..Autocomplete::default() }
    }

    /// Replaces the matches (best first); none closes the list.
    pub fn set(&mut self, items: Vec<Suggestion>) {
        if items != self.items {
            self.active = 0;
            self.first = 0;
        }
        self.items = items;
        self.active = self.active.min(self.items.len().saturating_sub(1));
        if self.items.is_empty() {
            self.close();
        }
    }

    pub fn close(&mut self) {
        self.items.clear();
        self.rows.clear();
        self.rect = (0.0, 0.0, 0.0, 0.0);
        self.active = 0;
        self.first = 0;
    }

    pub fn is_open(&self) -> bool {
        !self.items.is_empty() && self.rect.2 > 0.0
    }

    /// The area to repaint when the list changes (a little larger than the
    /// card, for its shadow).
    pub fn area(&self) -> R {
        let r = self.rect;
        (r.0 - 16.0, r.1 - 16.0, r.2 + 32.0, r.3 + 32.0)
    }

    fn row_h(&self) -> f32 {
        if self.items.iter().any(|s| !s.sub.is_empty()) {
            ROW_H
        } else {
            ROW_H_SINGLE
        }
    }

    /// Places the list under `anchor` (over it when there is no room below),
    /// as wide as the field (at least 240 px), inside `bounds`.
    pub fn place(&mut self, _text: &impl Metrics, anchor: R, bounds: (f32, f32)) {
        if self.items.is_empty() {
            return self.close();
        }
        let rh = self.row_h();
        let n = self.items.len().min(MAX_ROWS);
        let w = anchor.2.max(240.0).min(bounds.0 - 16.0);
        let h = n as f32 * rh + 2.0 * PAD;
        self.rect = overlay::popover(anchor, w, h, bounds);
        self.keep_active_shown();
        self.layout_rows();
    }

    fn layout_rows(&mut self) {
        let rh = self.row_h();
        let r = self.rect;
        let n = self.items.len().min(MAX_ROWS);
        self.rows = (0..n).map(|k| (r.0 + PAD, r.1 + PAD + k as f32 * rh, r.2 - 2.0 * PAD, rh)).collect();
    }

    fn keep_active_shown(&mut self) {
        let n = self.items.len().min(MAX_ROWS);
        if self.active < self.first {
            self.first = self.active;
        } else if n > 0 && self.active >= self.first + n {
            self.first = self.active + 1 - n;
        }
    }

    /// Handles a key while the field has the keyboard.
    pub fn key(&mut self, k: &Key) -> AcKey {
        if !self.is_open() {
            return AcKey::Ignored;
        }
        let n = self.items.len();
        match k.code {
            code::DOWN => {
                self.active = (self.active + 1) % n;
                self.keep_active_shown();
                AcKey::Moved
            }
            code::UP => {
                self.active = (self.active + n - 1) % n;
                self.keep_active_shown();
                AcKey::Moved
            }
            code::ENTER | code::TAB => {
                let i = self.active;
                self.close();
                AcKey::Pick(i)
            }
            code::ESC => {
                self.close();
                AcKey::Closed
            }
            _ => AcKey::Ignored,
        }
    }

    /// Whether (`x`, `y`) is on the open list.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.is_open() && inside(self.rect, x, y)
    }

    /// The match under (`x`, `y`).
    pub fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.is_open() {
            return None;
        }
        self.rows.iter().position(|r| inside(*r, x, y)).map(|k| self.first + k).filter(|&i| i < self.items.len())
    }

    /// The pointer moved: the row under it becomes active. True when that
    /// changed (repaint [`Autocomplete::area`]).
    pub fn pointer(&mut self, x: f32, y: f32) -> bool {
        match self.row_at(x, y) {
            Some(i) if i != self.active => {
                self.active = i;
                true
            }
            _ => false,
        }
    }

    /// A press at (`x`, `y`): the match picked (the list closes), or `None`
    /// (outside the list: the owner closes it).
    pub fn press(&mut self, x: f32, y: f32) -> Option<usize> {
        let i = self.row_at(x, y)?;
        self.close();
        Some(i)
    }

    /// Scrolls a long list by rows; true when it moved.
    pub fn scroll(&mut self, dy: f32) -> bool {
        let n = self.items.len();
        if n <= MAX_ROWS {
            return false;
        }
        let max = n - MAX_ROWS;
        let next = (self.first as i64 + crate::wheel::steps(dy, self.row_h(), 1) as i64).clamp(0, max as i64) as usize;
        let moved = next != self.first;
        self.first = next;
        moved
    }

    /// Paints the open list (after everything else: it sits above dialogs).
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text) {
        if !self.is_open() {
            return;
        }
        let th = theme::current();
        let r = self.rect;
        let radius = th.num("style.control_radius") + 2.0;
        crate::glass::card(cv, crate::glass::Kind::Menu, r, radius, th.color("control.menu"));
        // Its keys come from the field it belongs to.
        let _parts = access::quiet(cv);
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let two = self.row_h() == ROW_H;
        for (k, rr) in self.rows.iter().enumerate() {
            let i = self.first + k;
            let Some(s) = self.items.get(i) else { break };
            if !cv.visible(rr.0, rr.1, rr.2, rr.3) {
                continue;
            }
            if i == self.active {
                widgets::highlight(cv, *rr, (th.num("style.control_radius") - 2.0).max(0.0), 0.09, 1.0);
            }
            let mut x = rr.0 + 10.0;
            let mid = rr.1 + rr.3 / 2.0;
            if !s.avatar.is_empty() {
                let letters = crate::data::initials(&s.avatar);
                crate::data::avatar(cv, text, x + AVATAR / 2.0, mid, AVATAR, &s.avatar, &letters, None);
                x += AVATAR + 10.0;
            }
            let room = rr.0 + rr.2 - 10.0 - x;
            if two && !s.sub.is_empty() {
                text.draw_fit(cv, &s.title, x, (mid - 2.0).round(), TITLE, Weight::Medium, fg, room);
                text.draw_fit(cv, &s.sub, x, (mid + 14.0).round(), SUB, Weight::Regular, muted, room);
            } else {
                text.draw_fit(cv, &s.title, x, (mid + TITLE * 0.36).round(), TITLE, Weight::Regular, fg, room);
            }
        }
        // A long list shows where it is.
        let n = self.items.len();
        if n > MAX_ROWS {
            let track = r.3 - 2.0 * PAD;
            let h = (track * MAX_ROWS as f32 / n as f32).max(16.0);
            let y = r.1 + PAD + (track - h) * self.first as f32 / (n - MAX_ROWS) as f32;
            fill_rect(cv, r.0 + r.2 - 5.0, y, 2.0, h, muted);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Key;

    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _: char, _: f32, _: Weight) -> f32 {
            8.0
        }
    }

    fn key(c: u32) -> Key {
        Key { code: c, ch: None, letter: None, ctrl: false, shift: false, alt: false }
    }

    fn list(n: usize) -> Autocomplete {
        let mut a = Autocomplete::new("Suggestions");
        a.set((0..n).map(|i| Suggestion::new(&format!("Name {i}"), &format!("n{i}@x.org"))).collect());
        a.place(&Fixed, (20.0, 40.0, 300.0, 34.0), (800.0, 600.0));
        a
    }

    #[test]
    fn opens_under_the_field_and_moves_with_the_arrows() {
        let mut a = list(3);
        assert!(a.is_open());
        assert!(a.rect.1 >= 74.0, "{:?}", a.rect);
        assert_eq!(a.key(&key(code::DOWN)), AcKey::Moved);
        assert_eq!(a.active, 1);
        assert_eq!(a.key(&key(code::UP)), AcKey::Moved);
        assert_eq!(a.key(&key(code::UP)), AcKey::Moved);
        assert_eq!(a.active, 2, "Up from the first wraps to the last");
        assert_eq!(a.key(&key(code::ENTER)), AcKey::Pick(2));
        assert!(!a.is_open());
        assert_eq!(a.key(&key(code::DOWN)), AcKey::Ignored);
    }

    #[test]
    fn escape_closes_and_a_press_picks() {
        let mut a = list(2);
        assert_eq!(a.key(&key(code::ESC)), AcKey::Closed);
        assert!(!a.is_open());
        let mut a = list(2);
        let r = a.rows[1];
        assert!(a.pointer(r.0 + 5.0, r.1 + 5.0));
        assert_eq!(a.active, 1);
        assert_eq!(a.press(r.0 + 5.0, r.1 + 5.0), Some(1));
        assert!(!a.is_open());
        let mut a = list(2);
        assert_eq!(a.press(1.0, 1.0), None);
    }

    #[test]
    fn long_lists_scroll_by_rows_and_follow_the_active_one() {
        let mut a = list(12);
        assert_eq!(a.rows.len(), MAX_ROWS);
        for _ in 0..9 {
            a.key(&key(code::DOWN));
        }
        assert_eq!(a.active, 9);
        assert_eq!(a.first, 2);
        let r = a.rows[0];
        assert_eq!(a.row_at(r.0 + 1.0, r.1 + 1.0), Some(2));
        assert!(a.scroll(15.0));
        assert!(!a.scroll(15.0) || a.first == 4);
        a.set(Vec::new());
        assert!(!a.is_open());
    }
}
