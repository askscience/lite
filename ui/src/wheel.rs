//! How far one turn of the wheel goes where things move by whole steps: a list's rows, a
//! knob, a zoom. A wheel gives a few large moves, a touchpad and a finger many small ones,
//! which add up to a step here instead of being one each.

use std::cell::Cell;
use std::time::{Duration, Instant};

/// What one click of a wheel moves by.
pub(crate) const CLICK: f32 = 15.0;
/// Small moves further apart than this are not one movement.
const PAUSE: Duration = Duration::from_millis(400);

thread_local! {
    /// What is left of the small moves so far, and when the last one came. One is enough:
    /// there is one pointer, over one thing at a time.
    static LEFT: Cell<(f32, Option<Instant>)> = const { Cell::new((0.0, None)) };
}

/// Clicks of a real wheel in `dy`, if it is one.
fn clicks(dy: f32) -> Option<i32> {
    let n = dy / CLICK;
    (n.abs() > 0.99 && (n - n.round()).abs() < 0.001).then_some(n.round() as i32)
}

/// The steps in `dy`: `click` for each click of a wheel, one for every `unit` pixels of a
/// touchpad or a finger.
pub(crate) fn steps(dy: f32, unit: f32, click: i32) -> i32 {
    if let Some(n) = clicks(dy) {
        LEFT.with(|l| l.set((0.0, None)));
        return n * click;
    }
    LEFT.with(|l| {
        let (left, at) = l.get();
        let now = Instant::now();
        let same = at.is_some_and(|t| now - t < PAUSE) && left * dy >= 0.0;
        let sum = if same { left + dy } else { dy };
        let n = (sum / unit).trunc();
        l.set((sum - n * unit, Some(now)));
        n as i32
    })
}

/// How many clicks of a wheel `dy` is worth, for what moves smoothly.
pub(crate) fn turns(dy: f32) -> f32 {
    (dy / CLICK).clamp(-3.0, 3.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_count_whole_and_small_moves_add_up() {
        assert_eq!(steps(15.0, 36.0, 1), 1);
        assert_eq!(steps(-30.0, 36.0, 5), -10);
        let n: i32 = (0..20).map(|_| steps(4.0, 36.0, 1)).sum();
        assert_eq!(n, 2, "80 pixels are two rows of 36");
        assert_eq!(steps(-4.0, 36.0, 1), 0, "back starts over");
        let n: i32 = (0..8).map(|_| steps(-4.0, 36.0, 1)).sum();
        assert_eq!(n, -1);
        assert_eq!(turns(-7.5), -0.5);
    }
}
