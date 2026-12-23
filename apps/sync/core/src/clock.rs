//! Which change came last, without trusting the clocks alone: a hybrid logical clock.
//! A stamp is the time of day in ms, unless this computer has already seen a later one;
//! then it is that one and a count. So a change made after seeing another always has the
//! later stamp, whatever the clocks say, and changes made apart compare by the time.

use serde::{Deserialize, Serialize};

use crate::crypto::Refused;
use crate::id::Id;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Stamp {
    /// Milliseconds since 1970.
    pub at: u64,
    pub count: u32,
    /// Who made the change; decides between two of the same moment.
    pub by: Id,
}

/// A clock before this (2026) was never set: a dead battery, no network yet.
const PLAUSIBLE: u64 = 1_767_225_600_000;
/// How far ahead a stamp may be of a clock that is set: enough for a clock that took the
/// time of day for another zone's. What is further ahead is refused, so a wrong clock
/// cannot win for ever; within it, whoever sees the stamp goes on from there.
const AHEAD: u64 = 24 * 3600 * 1000;
/// And of one that is not (the year 2100).
const END: u64 = 4_102_444_800_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clock {
    at: u64,
    count: u32,
}

fn limit(now: u64) -> u64 {
    if now < PLAUSIBLE { END } else { now + AHEAD }
}

impl Clock {
    /// The stamp of a change made now.
    pub fn tick(&mut self, now: u64, by: Id) -> Stamp {
        if now > self.at {
            *self = Clock { at: now, count: 0 };
        } else if self.count == u32::MAX {
            *self = Clock { at: self.at + 1, count: 0 };
        } else {
            self.count += 1;
        }
        Stamp { at: self.at, count: self.count, by }
    }

    /// Whether a stamp from elsewhere is believable here, now.
    pub fn allows(now: u64, s: &Stamp) -> Result<(), Refused> {
        if s.at > limit(now) { Err(Refused::Clock) } else { Ok(()) }
    }

    /// A stamp was seen: the next one here comes after it.
    pub fn saw(&mut self, s: &Stamp) {
        if (s.at, s.count) > (self.at, self.count) {
            *self = Clock { at: s.at, count: s.count };
        }
    }

    /// After this computer's own clock was years ahead and is right again: its stamps
    /// would be refused everywhere. True when it is set back (the stamps made then have
    /// to be made again).
    pub fn mend(&mut self, now: u64) -> bool {
        let wrong = self.at > limit(now);
        if wrong {
            *self = Clock { at: now, count: 0 };
        }
        wrong
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000_000;
    const A: Id = Id([1; 32]);
    const B: Id = Id([2; 32]);

    #[test]
    fn a_change_made_after_seeing_another_is_later_with_any_clock() {
        // b's clock is a year behind, and stands still.
        let (mut a, mut b) = (Clock::default(), Clock::default());
        let first = a.tick(NOW, A);
        b.saw(&first);
        let (x, y) = (b.tick(NOW - 31_536_000_000, B), b.tick(5, B));
        assert!(first < x && x < y);
        a.saw(&y);
        assert!(a.tick(NOW + 1, A) > y);
    }

    #[test]
    fn stamps_from_the_future_are_refused_and_the_clock_mends() {
        let late = Stamp { at: NOW + AHEAD + 1, count: 0, by: B };
        assert_eq!(Clock::allows(NOW, &late), Err(Refused::Clock));
        assert!(Clock::allows(NOW + 1, &late).is_ok());
        // A computer that thinks it is 1970 cannot judge, within reason.
        assert!(Clock::allows(1000, &late).is_ok());
        assert_eq!(Clock::allows(1000, &Stamp { at: u64::MAX, count: 0, by: B }), Err(Refused::Clock));
        let mut c = Clock::default();
        c.tick(NOW * 2, A);
        assert!(c.mend(NOW) && !c.mend(NOW));
        assert!(Clock::allows(NOW, &c.tick(NOW, A)).is_ok());
    }

    #[test]
    fn a_full_count_goes_on() {
        let mut c = Clock { at: NOW, count: u32::MAX };
        assert_eq!(c.tick(NOW, A).at, NOW + 1);
    }
}
