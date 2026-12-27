//! A piano to play: with the mouse, a finger, or the computer's keys.
//!
//! [`PianoKeys`] lays the keys out in a rectangle and says which one is under a point and
//! how hard it was struck (nearer the front, harder). [`note_of`] gives the key a place of
//! the computer's keyboard plays: two rows of white keys with the black ones above them,
//! by place and not by letter, so that every layout has the same piano. An app hears the
//! places from [`crate::app::App::key_place`] and writes the letters with
//! [`crate::app::Cx::key_at`].

use crate::canvas::{fill_rrect, Canvas};
use crate::color::{fade, mix};
use crate::geom::{inside, R};
use crate::text::{Text, Weight};
use crate::theme;

/// The places (evdev codes) of the computer's keys that play, and how many semitones above
/// the first one: from the left end of the lowest row, then from the left end of the
/// highest one.
pub const PLACES: [(u32, i32); 34] = [
    (44, 0), (31, 1), (45, 2), (32, 3), (46, 4), (47, 5), (34, 6), (48, 7), (35, 8), (49, 9), (36, 10), (50, 11), (51, 12), (38, 13), (52, 14), (39, 15), (53, 16),
    (16, 12), (3, 13), (17, 14), (4, 15), (18, 16), (19, 17), (6, 18), (20, 19), (7, 20), (21, 21), (8, 22), (22, 23), (23, 24), (10, 25), (24, 26), (11, 27), (25, 28),
];
/// How narrow a white key may be.
const LEAST: f32 = 24.0;

/// The semitones above the first key that the place plays.
pub fn note_of(place: u32) -> Option<i32> {
    PLACES.iter().find(|p| p.0 == place).map(|p| p.1)
}

/// The place that plays a semitone; of two, the one of the lower row.
pub fn place_of(note: i32) -> Option<u32> {
    PLACES.iter().find(|p| p.1 == note).map(|p| p.0)
}

pub fn is_black(key: i32) -> bool {
    matches!(key.rem_euclid(12), 1 | 3 | 6 | 8 | 10)
}

/// White keys below `key`, from key 0.
fn whites(key: i32) -> i32 {
    const BEFORE: [i32; 12] = [0, 1, 1, 2, 2, 3, 4, 4, 5, 5, 6, 6];
    key.div_euclid(12) * 7 + BEFORE[key.rem_euclid(12) as usize]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PianoKeys {
    pub area: R,
    /// The first key, a white one, and the last (MIDI numbers).
    pub low: i32,
    pub high: i32,
}

impl PianoKeys {
    /// As many whole octaves from `low` (a C) as the area holds, one at least and `most` at
    /// most, and the C that closes them.
    pub fn fit(area: R, low: i32, most: i32) -> PianoKeys {
        let octaves = (((area.2 / LEAST) as i32 - 1) / 7).clamp(1, most.max(1));
        PianoKeys { area, low, high: (low + octaves * 12).min(127) }
    }

    fn white_w(&self) -> f32 {
        let n = whites(self.high) - whites(self.low) + i32::from(!is_black(self.high));
        self.area.2 / n.max(1) as f32
    }

    pub fn rect(&self, key: i32) -> R {
        let w = self.white_w();
        let x = self.area.0 + (whites(key) - whites(self.low)) as f32 * w;
        if is_black(key) {
            // Over the line between its two white ones.
            let bw = (w * 0.62).round();
            ((x - bw / 2.0).round(), self.area.1, bw, (self.area.3 * 0.6).round())
        } else {
            let end = (x + w).round();
            (x.round(), self.area.1, end - x.round() - 1.0, self.area.3)
        }
    }

    /// The key under a point and how hard it is struck there, 0.3 to 1.
    pub fn at(&self, x: f32, y: f32) -> Option<(i32, f32)> {
        if !inside(self.area, x, y) {
            return None;
        }
        let hit = |black: bool| (self.low..=self.high).filter(|k| is_black(*k) == black).find(|k| {
            let r = self.rect(*k);
            // The line between two white keys belongs to the one before it.
            inside((r.0, r.1, r.2 + if black { 0.0 } else { 1.0 }, r.3), x, y)
        });
        let key = hit(true).or_else(|| hit(false))?;
        let r = self.rect(key);
        Some((key, (0.3 + 0.7 * (y - r.1) / (r.3 * 0.85)).clamp(0.3, 1.0)))
    }

    /// Paints the keys: `down` the ones that sound, `lit` those of a scale, `label` what
    /// is written at the front of a key.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, down: impl Fn(i32) -> bool, lit: impl Fn(i32) -> bool, label: impl Fn(i32) -> String) {
        let th = theme::current();
        let (accent, on_accent, fg, panel) = (th.color("palette.accent"), th.color("palette.on_accent"), th.color("palette.text"), th.color("palette.panel"));
        // Light and dark as on a real one, in a light theme and in a dark one.
        let light = |c: crate::tiny_skia::Color| c.red() * 0.3 + c.green() * 0.6 + c.blue() * 0.1;
        let (pale, deep) = if light(fg) > light(panel) { (mix(panel, fg, 0.92), mix(panel, fg, 0.04)) } else { (mix(panel, fg, 0.02), mix(panel, fg, 0.84)) };
        for black in [false, true] {
            for key in (self.low..=self.high).filter(|k| is_black(*k) == black) {
                let r = self.rect(key);
                if !cv.visible(r.0, r.1, r.2, r.3) {
                    continue;
                }
                let ground = if black { deep } else { pale };
                let ground = if down(key) { accent } else { ground };
                let radius = th.round(if black { 5.0 } else { 7.0 });
                if black {
                    // A line around it, so that it stands on the white ones.
                    fill_rrect(cv, r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0, radius + 1.0, panel);
                }
                fill_rrect(cv, r.0, r.1, r.2, r.3, radius, ground);
                let ink = if down(key) { on_accent } else if black { pale } else { deep };
                if lit(key) && !down(key) {
                    let w = (r.2 * 0.4).round();
                    fill_rrect(cv, r.0 + (r.2 - w) / 2.0, r.1 + r.3 - 8.0, w, 3.0, 1.5, fade(accent, 0.9));
                }
                let s = label(key);
                if !s.is_empty() {
                    let size = if black { 10.0 } else { 11.5 };
                    let tw = text.width(&s, size, Weight::Medium);
                    if tw <= r.2 {
                        text.draw(cv, &s, (r.0 + (r.2 - tw) / 2.0).round(), (r.1 + r.3 - if r.3 < 90.0 { 8.0 } else { 15.0 }).round(), size, Weight::Medium, fade(ink, if down(key) { 1.0 } else { 0.75 }));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_is_where_it_is_painted() {
        let p = PianoKeys::fit((10.0, 5.0, 800.0, 120.0), 48, 4);
        assert_eq!((p.low, p.high), (48, 96));
        for k in p.low..=p.high {
            let r = p.rect(k);
            assert!(r.0 >= 9.0 && r.0 + r.2 <= 811.0, "{k}: {r:?}");
            // At the front of a white key no black one covers it.
            assert_eq!(p.at(r.0 + r.2 / 2.0, r.1 + r.3 - 3.0).map(|h| h.0), Some(k));
        }
        assert_eq!(p.at(5.0, 50.0), None);
        // No point of the area is without a key.
        assert!((10..810).all(|x| p.at(x as f32 + 0.5, 100.0).is_some()));
        // Harder at the front.
        let r = p.rect(60);
        assert!(p.at(r.0 + 3.0, r.1 + r.3 - 4.0).unwrap().1 > p.at(r.0 + 3.0, r.1 + r.3 * 0.65).unwrap().1);
        assert_eq!(PianoKeys::fit((0.0, 0.0, 60.0, 90.0), 60, 4).high, 72);
    }

    #[test]
    fn the_computers_keys_are_a_piano() {
        // Z and Q rows are white, the ones above them black, without holes.
        for (row, white) in [(&[44, 45, 46, 47, 48, 49, 50, 51, 52, 53][..], true), (&[16, 17, 18, 19, 20, 21, 22, 23, 24, 25], true), (&[31, 32, 34, 35, 36, 38, 39], false), (&[3, 4, 6, 7, 8, 10, 11], false)] {
            assert!(row.iter().all(|p| note_of(*p).is_some_and(|n| is_black(n) != white)));
        }
        assert!((0..=28).all(|n| place_of(n).is_some()));
        // S-D with a gap at F: no black key between E and F.
        assert_eq!((note_of(33), note_of(5), note_of(1)), (None, None, None));
    }
}
