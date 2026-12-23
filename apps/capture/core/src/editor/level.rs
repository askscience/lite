//! The preview's size and frame rate, chosen from the load measured on this
//! machine and never from its name: every rendered piece says how long it
//! took for the seconds it holds. Slower than real time, the preview takes
//! the next smaller step; much faster, the next bigger one.

use std::path::Path;

/// Widths a preview renders at.
pub const WIDTHS: [u32; 6] = [320, 480, 640, 960, 1280, 1920];
/// The frame rates the small steps fall back to.
const RATES: [u32; 2] = [15, 10];

/// Work per second of timeline above which a step is too heavy, and below
/// which the next bigger one is worth trying (a step doubles the pixels, so
/// it stays under the first).
const HEAVY: f64 = 0.8;
const LIGHT: f64 = 0.25;
/// Pieces measured before a step changes.
const ENOUGH: usize = 3;

/// Steps: 0 is 320 px at 10 frames a second, 1 at 15, then every width at
/// the project's own rate.
pub const STEPS: usize = RATES.len() + WIDTHS.len();

#[derive(Clone, Debug, PartialEq)]
pub struct Level {
    /// The highest step this machine keeps up with.
    pub step: usize,
    seen: Vec<f64>,
}

impl Default for Level {
    fn default() -> Level {
        // 640 px, until measured.
        Level { step: RATES.len() + 2, seen: Vec::new() }
    }
}

impl Level {
    /// The step kept from the last time.
    pub fn load(file: &Path) -> Level {
        let step = std::fs::read_to_string(file).ok().and_then(|t| t.trim().parse::<usize>().ok()).filter(|s| *s < STEPS);
        Level { step: step.unwrap_or(Level::default().step), seen: Vec::new() }
    }

    pub fn save(&self, file: &Path) {
        if let Some(d) = file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(file, self.step.to_string());
    }

    /// The width and rate for a stage `want` pixels wide of a project `max`
    /// pixels wide at `fps`: what the stage needs, or what the step allows.
    pub fn size(&self, want: u32, max: u32, fps: u32) -> (u32, u32) {
        let need = WIDTHS.iter().copied().find(|w| *w >= want).unwrap_or(1920);
        let w = need.min(WIDTHS[self.step.saturating_sub(RATES.len())]).min(max.max(2));
        let rate = if self.step < RATES.len() { fps.min(RATES[RATES.len() - 1 - self.step]) } else { fps };
        (w, rate.max(1))
    }

    /// The step a piece of `w` pixels at `fps` was rendered at.
    fn step_of(w: u32, fps: u32, own: u32) -> usize {
        if w <= WIDTHS[0] && fps < own {
            return RATES.iter().rev().position(|r| fps <= *r).unwrap_or(RATES.len());
        }
        RATES.len() + WIDTHS.iter().position(|x| w <= *x).unwrap_or(WIDTHS.len() - 1)
    }

    /// A piece of `secs` seconds, `w` wide at `fps` (the project's is `own`),
    /// took `took` seconds. True when the step changed: the preview starts
    /// over at the new size.
    pub fn measured(&mut self, took: f64, secs: f64, w: u32, fps: u32, own: u32) -> bool {
        let at = Level::step_of(w, fps, own);
        // A small stage or a small project says nothing about a bigger step;
        // a piece of an older step neither.
        if secs <= 0.2 || at > self.step {
            return false;
        }
        self.seen.push(took / secs);
        if self.seen.len() < ENOUGH {
            return false;
        }
        self.seen.sort_by(f64::total_cmp);
        let mid = self.seen[self.seen.len() / 2];
        self.seen.clear();
        if mid > HEAVY && at > 0 {
            self.step = at - 1;
            return true;
        }
        if mid < LIGHT && at == self.step && self.step + 1 < STEPS {
            self.step += 1;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_machine_steps_down_and_a_fast_one_up() {
        let mut l = Level::default();
        assert_eq!(l.size(800, 1920, 30), (640, 30), "never above the step");
        assert_eq!(l.size(300, 1920, 30), (320, 30), "never more than the stage needs");
        for _ in 0..2 {
            assert!(!l.measured(4.0, 2.0, 640, 30, 30));
        }
        assert!(l.measured(4.0, 2.0, 640, 30, 30));
        assert_eq!(l.size(800, 1920, 30), (480, 30));
        for w in [480, 320] {
            for _ in 0..3 {
                l.measured(4.0, 2.0, w, 30, 30);
            }
        }
        assert_eq!(l.size(800, 1920, 30), (320, 15));
        for _ in 0..3 {
            l.measured(4.0, 2.0, 320, 15, 30);
        }
        assert_eq!(l.size(800, 1920, 30), (320, 10));
        for _ in 0..9 {
            l.measured(4.0, 2.0, 320, 10, 30);
        }
        assert_eq!(l.size(800, 1920, 30), (320, 10), "the floor");
        for _ in 0..3 {
            l.measured(0.2, 2.0, 320, 10, 30);
        }
        assert_eq!(l.size(800, 1920, 30), (320, 15));
    }

    #[test]
    fn pieces_that_say_nothing_change_nothing() {
        let mut l = Level::default();
        for _ in 0..6 {
            assert!(!l.measured(0.1, 2.0, 320, 30, 30), "a small stage is no proof for a bigger one");
            assert!(!l.measured(9.0, 0.03, 640, 30, 30), "a single frame is mostly ffmpeg starting");
            assert!(!l.measured(9.0, 2.0, 1280, 30, 30), "a piece of an older step");
        }
        assert_eq!(l, Level { step: l.step, seen: l.seen.clone() });
        assert_eq!(l.size(9999, 1920, 30).0, 640);
    }
}
