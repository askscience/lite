//! A piano roll (LiteAura's Studio editor): keys down the side, a row per
//! pitch, notes as bars to move, stretch and remove.
//!
//! Geometry in content pixels, (0, 0) at the first step of the highest row:
//! the app scrolls, and paints [`PianoRoll::keys`] beside it.

use crate::canvas::{fill_rect, fill_rrect, Canvas};
use crate::color::fade;
use crate::geom::{inside, R};
use crate::text::{Text, Weight};
use crate::theme;

/// Width of the keys.
pub const KEYS_W: f32 = 56.0;
/// Pixels at a note's end that stretch it.
const EDGE: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PianoRoll {
    pub steps: usize,
    /// Lowest and highest pitch, one row each.
    pub low: i32,
    pub high: i32,
    /// A step's width, a row's height.
    pub cell: (f32, f32),
}

/// A bar on the roll, in steps: played notes start and end between them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    pub step: f32,
    pub length: f32,
    pub pitch: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Note(usize),
    /// The end of a note, to stretch it.
    End(usize),
    Empty { step: u32, pitch: i32 },
}

impl PianoRoll {
    pub fn rows(&self) -> usize {
        (self.high - self.low + 1).max(0) as usize
    }

    pub fn size(&self) -> (f32, f32) {
        (self.steps as f32 * self.cell.0, self.rows() as f32 * self.cell.1)
    }

    pub fn row_y(&self, pitch: i32) -> f32 {
        (self.high - pitch) as f32 * self.cell.1
    }

    pub fn rect(&self, n: &Note) -> R {
        (n.step * self.cell.0 + 1.0, self.row_y(n.pitch) + 1.0, (n.length * self.cell.0 - 2.0).max(3.0), self.cell.1 - 2.0)
    }

    pub fn pitch_at(&self, y: f32) -> i32 {
        (self.high - (y / self.cell.1).floor() as i32).clamp(self.low, self.high)
    }

    pub fn step_at(&self, x: f32) -> u32 {
        ((x / self.cell.0).max(0.0) as u32).min(self.steps.saturating_sub(1) as u32)
    }

    /// What is under a point; the note painted last wins.
    pub fn at(&self, notes: &[Note], x: f32, y: f32) -> Option<Hit> {
        let (w, h) = self.size();
        if !inside((0.0, 0.0, w, h), x, y) {
            return None;
        }
        for (i, n) in notes.iter().enumerate().rev() {
            let r = self.rect(n);
            if inside(r, x, y) {
                return Some(if x > r.0 + r.2 - EDGE { Hit::End(i) } else { Hit::Note(i) });
            }
        }
        Some(Hit::Empty { step: self.step_at(x), pitch: self.pitch_at(y) })
    }

    fn rows_shown(&self, cv: &Canvas) -> std::ops::RangeInclusive<i32> {
        let clip = cv.clip();
        self.pitch_at(clip.1 + clip.3)..=self.pitch_at(clip.1.max(0.0))
    }

    /// The rows, the beats and the notes: only what is damaged.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, notes: &[Note], playing: Option<usize>, hover: Option<usize>, black: impl Fn(i32) -> bool, label: impl Fn(i32) -> String) {
        let th = theme::current();
        let (line, fg) = (th.color("control.separator"), th.color("palette.text"));
        let (w, h) = self.size();
        for p in self.rows_shown(cv) {
            let y = self.row_y(p);
            if black(p) {
                fill_rect(cv, 0.0, y, w, self.cell.1, fade(fg, 0.05));
            }
            fill_rect(cv, 0.0, y + self.cell.1 - 1.0, w, 1.0, fade(line, 0.5));
        }
        let clip = cv.clip();
        let (c0, c1) = (self.step_at(clip.0) as usize, ((clip.0 + clip.2) / self.cell.0).ceil().max(0.0) as usize);
        for s in c0..=c1.min(self.steps) {
            fill_rect(cv, s as f32 * self.cell.0, 0.0, 1.0, h, if s % 4 == 0 { line } else { fade(line, 0.35) });
        }
        if let Some(s) = playing {
            fill_rect(cv, s as f32 * self.cell.0, 0.0, self.cell.0, h, fade(th.color("palette.accent"), 0.12));
        }
        for (i, n) in notes.iter().enumerate() {
            let r = self.rect(n);
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            let c = th.color("palette.accent");
            fill_rrect(cv, r.0, r.1, r.2, r.3, 3.0, if hover == Some(i) { crate::color::mix(c, fg, 0.2) } else { c });
            if r.2 >= 24.0 {
                text.draw_fit(cv, &label(n.pitch), r.0 + 4.0, (r.1 + r.3 / 2.0 + 3.5).round(), 9.5, Weight::Medium, th.color("palette.on_accent"), r.2 - 8.0);
            }
        }
    }

    /// The keys, in a column [`KEYS_W`] wide; `down`: the one pressed.
    pub fn keys(&self, cv: &mut Canvas, text: &mut Text, down: Option<i32>, black: impl Fn(i32) -> bool, label: impl Fn(i32) -> String) {
        let th = theme::current();
        let (fg, muted, panel) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.panel"));
        for p in self.rows_shown(cv) {
            let (y, dark) = (self.row_y(p), black(p));
            let c = if down == Some(p) {
                th.color("palette.accent")
            } else if dark {
                crate::color::mix(panel, fg, 0.05)
            } else {
                crate::color::mix(panel, fg, 0.16)
            };
            fill_rect(cv, 0.0, y, if dark { KEYS_W * 0.72 } else { KEYS_W - 2.0 }, self.cell.1 - 1.0, c);
            text.draw(cv, &label(p), 6.0, (y + self.cell.1 / 2.0 + 3.5).round(), 9.5, Weight::Regular, if dark { muted } else { fg });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_found_where_they_are_drawn() {
        let p = PianoRoll { steps: 16, low: -36, high: 48, cell: (28.0, 16.0) };
        assert_eq!(p.size(), (448.0, 85.0 * 16.0));
        let notes = [Note { step: 2.0, length: 3.0, pitch: 0 }, Note { step: 4.0, length: 1.0, pitch: 0 }];
        let r = p.rect(&notes[0]);
        assert_eq!(p.at(&notes, r.0 + 2.0, r.1 + 2.0), Some(Hit::Note(0)));
        assert_eq!(p.at(&notes, r.0 + r.2 - 2.0, r.1 + 2.0), Some(Hit::End(1)), "the later note is on top");
        assert_eq!(p.at(&notes, 1.0, 1.0), Some(Hit::Empty { step: 0, pitch: 48 }));
        assert_eq!(p.at(&notes, -1.0, 1.0), None);
        let played = p.rect(&Note { step: 2.25, length: 0.01, pitch: 0 });
        assert_eq!((played.0, played.2), (2.25 * 28.0 + 1.0, 3.0), "between two steps, and never too thin to see");
        assert_eq!((p.pitch_at(p.row_y(-36) + 3.0), p.step_at(9999.0)), (-36, 15));
    }
}
