//! The clock of a rehearsal: how long the talk took so far, and each slide of it, beside
//! how long it is likely to take by what the notes say.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use lite_impress_core::model::DeckSlide;

/// Words a minute, spoken before others.
const PACE: f32 = 130.0;
/// A slide without notes.
const SILENT: f32 = 45.0;

#[derive(Default)]
pub struct Clock {
    since: Option<Instant>,
    /// The slide the time goes to.
    at: usize,
    spent: BTreeMap<usize, Duration>,
}

impl Clock {
    pub fn running(&self) -> bool {
        self.since.is_some()
    }

    pub fn begun(&self) -> bool {
        self.running() || !self.spent.is_empty()
    }

    /// Goes on from slide `at`, or stops.
    pub fn turn(&mut self, at: usize) {
        self.show(at);
        self.since = if self.since.is_some() { None } else { Some(Instant::now()) };
    }

    /// Slide `at` is the one shown now.
    pub fn show(&mut self, at: usize) {
        if let Some(s) = self.since {
            *self.spent.entry(self.at).or_default() += s.elapsed();
            self.since = Some(Instant::now());
        }
        self.at = at;
    }

    pub fn clear(&mut self) {
        *self = Clock { at: self.at, ..Clock::default() };
    }

    /// The time slide `i` had.
    pub fn of(&self, i: usize) -> Duration {
        let now = self.since.filter(|_| i == self.at).map_or(Duration::ZERO, |s| s.elapsed());
        self.spent.get(&i).copied().unwrap_or_default() + now
    }

    pub fn total(&self) -> Duration {
        self.spent.values().sum::<Duration>() + self.since.map_or(Duration::ZERO, |s| s.elapsed())
    }

    /// How long until it shows another second.
    pub fn next(&self) -> Option<Duration> {
        self.since.map(|_| Duration::from_millis(1001 - u64::from(self.total().subsec_millis())))
    }
}

pub fn written(d: Duration) -> String {
    let s = d.as_secs();
    if s < 3600 { format!("{:02}:{:02}", s / 60, s % 60) } else { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) }
}

/// How long a slide takes to present; none when it is hidden.
pub fn likely(s: &DeckSlide) -> Duration {
    if s.more.as_ref().is_some_and(|m| m.hidden) {
        return Duration::ZERO;
    }
    let words = s.base.notes.split_whitespace().count() as f32;
    Duration::from_secs_f32(if words == 0.0 { SILENT } else { (words / PACE * 60.0).max(10.0) })
}

/// The whole talk, in minutes.
pub fn minutes(slides: &[DeckSlide]) -> u64 {
    let all: Duration = slides.iter().map(likely).sum();
    ((all.as_secs_f32() / 60.0).round() as u64).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_goes_to_the_slide_that_shows() {
        let mut c = Clock::default();
        assert!(!c.begun() && c.next().is_none());
        c.turn(0);
        std::thread::sleep(Duration::from_millis(30));
        c.show(2);
        std::thread::sleep(Duration::from_millis(15));
        c.turn(2);
        assert!(!c.running() && c.begun());
        assert!(c.of(0) >= Duration::from_millis(30) && c.of(2) >= Duration::from_millis(15) && c.of(1).is_zero());
        assert_eq!(c.total(), c.of(0) + c.of(2));
        // It goes on where it was.
        let was = c.total();
        c.turn(1);
        assert!(c.next().is_some_and(|n| n <= Duration::from_millis(1001)) && c.total() >= was);
        c.clear();
        assert!(!c.begun() && c.total().is_zero());
    }

    #[test]
    fn notes_say_how_long_it_takes() {
        let mut s = DeckSlide::blank();
        assert_eq!(likely(&s), Duration::from_secs(45));
        s.base.notes = "word ".repeat(260);
        assert_eq!(likely(&s).as_secs(), 120);
        assert_eq!(minutes(&[s.clone(), s]), 4);
        assert_eq!(minutes(&[]), 1);
        assert_eq!((written(Duration::from_secs(65)), written(Duration::from_secs(3661))), ("01:05".into(), "1:01:01".into()));
    }
}
