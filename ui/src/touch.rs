//! Fingers on the screen, told to the app as the pointer events it already knows.
//!
//! - A tap is a left click; a finger held still and lifted is a right click.
//! - A finger moved up or down scrolls, and the list keeps going when it is let go.
//! - A finger moved sideways, held a moment before moving, or starting in the header
//!   drags: sliders, the seek bar, moving the window. So does one on a control that goes
//!   up and down itself, which says so when it is painted ([`grabs`]).
//!
//! Only the first finger counts.

use crate::app::Pointer;
use crate::canvas::Canvas;
use crate::geom::{inside, R};
use std::cell::RefCell;
use std::time::{Duration, Instant};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
/// How far a finger may wander and still be a tap.
const SLOP: f32 = 10.0;
/// Held this long before moving: it drags.
const HOLD: Duration = Duration::from_millis(250);
/// Held still this long: the right click.
const LONG: Duration = Duration::from_millis(500);
/// A finger starting this high is on a header, which never scrolls.
const HEADER: f32 = 48.0;
/// One step of the coasting after a flick.
const STEP: Duration = Duration::from_millis(16);
/// Speeds in pixels a second: a slower lift does not coast, and coasting ends below `STILL`.
const FLICK: f32 = 250.0;
const STILL: f32 = 40.0;
/// What is left of the speed after one step.
const KEEP: f32 = 0.95;

#[derive(Clone, Copy, Default)]
enum Phase {
    #[default]
    Idle,
    /// Down and still: not yet known what it is.
    Down { x: f32, y: f32, since: Instant },
    Drag { x: f32, y: f32 },
    /// `speed`: of the content, smoothed over the last moves.
    Scroll { y: f32, at: Instant, speed: f32 },
    /// `at`: when it last moved.
    Coast { speed: f32, at: Instant },
    /// Down to stop the coasting: it clicks nothing, but may scroll on.
    Stop { y: f32, since: Instant },
}

thread_local! {
    /// The surface being painted, and where on each are the controls that take a finger.
    static GRABS: RefCell<(usize, Vec<(usize, R)>)> = const { RefCell::new((0, Vec::new())) };
}

/// `r` is a control moved up and down (a knob, a fader, a map): a finger there drags it
/// at once instead of scrolling. Called when painting.
pub(crate) fn grabs(cv: &Canvas, r: R) {
    let (r, clip) = cv.on_surface(r);
    let (x0, y0) = (r.0.max(clip.0), r.1.max(clip.1));
    let seen = (x0, y0, (r.0 + r.2).min(clip.0 + clip.2) - x0, (r.1 + r.3).min(clip.1 + clip.3) - y0);
    if seen.2 < 1.0 || seen.3 < 1.0 {
        return;
    }
    GRABS.with(|g| {
        let g = &mut *g.borrow_mut();
        let id = g.0;
        // The same control again, or a piece of it.
        if !g.1.iter().any(|(i, o)| *i == id && inside(*o, seen.0 + 0.5, seen.1 + 0.5) && inside(*o, seen.0 + seen.2 - 0.5, seen.1 + seen.3 - 0.5)) {
            g.1.push((id, seen));
        }
    });
}

/// Surface `id` is about to be painted; `whole`: all of it, so what was there is gone.
pub(crate) fn painting(id: usize, whole: bool) {
    GRABS.with(|g| {
        let g = &mut *g.borrow_mut();
        g.0 = id;
        if whole {
            g.1.retain(|(i, _)| *i != id);
        }
    });
}

/// Whether surface `id` has such controls.
pub(crate) fn has_grabs(id: usize) -> bool {
    GRABS.with(|g| g.borrow().1.iter().any(|(i, _)| *i == id))
}

fn grabbed(id: usize, x: f32, y: f32) -> bool {
    GRABS.with(|g| g.borrow().1.iter().any(|(i, r)| *i == id && inside(*r, x, y)))
}

/// The first finger's state.
#[derive(Default)]
pub(crate) struct Touch {
    finger: Option<i32>,
    phase: Phase,
    /// The surface it came down on.
    on: usize,
}

pub(crate) type Events = Vec<Pointer>;

impl Touch {
    pub(crate) fn down(&mut self, finger: i32, x: f32, y: f32, now: Instant) -> Events {
        if self.finger.is_some() {
            return Vec::new();
        }
        self.finger = Some(finger);
        if matches!(self.phase, Phase::Coast { .. }) {
            self.phase = Phase::Stop { y, since: now };
            return Vec::new();
        }
        self.phase = Phase::Down { x, y, since: now };
        // Where the finger is, for what reads the pointer's place (the wheel's target).
        vec![Pointer::Enter { x, y }, Pointer::Motion { x, y }]
    }

    /// The surface the finger that just came down is on.
    pub(crate) fn landed(&mut self, id: usize) {
        self.on = id;
    }

    pub(crate) fn motion(&mut self, finger: i32, x: f32, y: f32, now: Instant) -> Events {
        if self.finger != Some(finger) {
            return Vec::new();
        }
        match self.phase {
            Phase::Down { x: x0, y: y0, since } => {
                let (dx, dy) = (x - x0, y - y0);
                if dx.abs().max(dy.abs()) < SLOP {
                    Vec::new()
                } else if now - since >= HOLD || dx.abs() > dy.abs() || y0 < HEADER || grabbed(self.on, x0, y0) {
                    self.phase = Phase::Drag { x, y };
                    vec![Pointer::Press { button: BTN_LEFT, x: x0, y: y0 }, Pointer::Motion { x, y }]
                } else {
                    let speed = -dy / (now - since).as_secs_f32().max(0.008);
                    self.phase = Phase::Scroll { y, at: now, speed };
                    vec![Pointer::Scroll { dy: -dy }]
                }
            }
            Phase::Stop { y: y0, since } if (y - y0).abs() >= SLOP => {
                let dy = y0 - y;
                self.phase = Phase::Scroll { y, at: now, speed: dy / (now - since).as_secs_f32().max(0.008) };
                vec![Pointer::Scroll { dy }]
            }
            Phase::Drag { .. } => {
                self.phase = Phase::Drag { x, y };
                vec![Pointer::Motion { x, y }]
            }
            Phase::Scroll { y: last, at, speed } => {
                let dy = last - y;
                let speed = 0.6 * dy / (now - at).as_secs_f32().max(0.008) + 0.4 * speed;
                self.phase = Phase::Scroll { y, at: now, speed };
                if dy == 0.0 {
                    Vec::new()
                } else {
                    vec![Pointer::Scroll { dy }]
                }
            }
            _ => Vec::new(),
        }
    }

    pub(crate) fn up(&mut self, finger: i32, now: Instant) -> Events {
        if self.finger != Some(finger) {
            return Vec::new();
        }
        self.finger = None;
        match std::mem::take(&mut self.phase) {
            Phase::Down { x, y, since } => {
                let button = if now - since >= LONG { BTN_RIGHT } else { BTN_LEFT };
                vec![Pointer::Press { button, x, y }, Pointer::Release { button, x, y }, Pointer::Leave]
            }
            Phase::Drag { x, y } => vec![Pointer::Release { button: BTN_LEFT, x, y }, Pointer::Leave],
            // A finger that rested before lifting does not coast.
            Phase::Scroll { at, speed, .. } if speed.abs() >= FLICK && now - at < Duration::from_millis(80) => {
                self.phase = Phase::Coast { speed, at: now };
                Vec::new()
            }
            _ => vec![Pointer::Leave],
        }
    }

    /// The compositor took the touch over (it is moving the window): nothing is clicked.
    pub(crate) fn cancel(&mut self) -> Events {
        self.finger = None;
        match std::mem::take(&mut self.phase) {
            Phase::Drag { .. } => vec![Pointer::Release { button: BTN_LEFT, x: -1.0, y: -1.0 }, Pointer::Leave],
            Phase::Idle => Vec::new(),
            _ => vec![Pointer::Leave],
        }
    }

    /// When the coasting wants its next step.
    pub(crate) fn due(&self) -> Option<Instant> {
        match self.phase {
            Phase::Coast { at, .. } => Some(at + STEP),
            _ => None,
        }
    }

    pub(crate) fn tick(&mut self, now: Instant) -> Events {
        let Phase::Coast { speed, at } = self.phase else { return Vec::new() };
        if now < at + STEP {
            return Vec::new();
        }
        // A late step is a longer one: the list goes as far on a slow machine.
        let gone = (now - at).as_secs_f32().min(0.1);
        let slower = speed * KEEP.powf(gone / STEP.as_secs_f32());
        self.phase = if slower.abs() < STILL { Phase::Idle } else { Phase::Coast { speed: slower, at: now } };
        vec![Pointer::Scroll { dy: speed * gone }]
    }

    /// Ends the coasting: another input came.
    pub(crate) fn rest(&mut self) {
        if matches!(self.phase, Phase::Coast { .. }) {
            self.phase = Phase::Idle;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    fn scrolled(events: &Events) -> f32 {
        events.iter().map(|e| if let Pointer::Scroll { dy } = e { *dy } else { 0.0 }).sum()
    }

    fn button(events: &Events) -> Option<u32> {
        events.iter().find_map(|e| if let Pointer::Press { button, .. } = e { Some(*button) } else { None })
    }

    #[test]
    fn a_tap_clicks_and_a_long_hold_clicks_the_other_button() {
        let (mut t, s) = (Touch::default(), Instant::now());
        assert_eq!(button(&t.down(1, 100.0, 300.0, s)), None);
        assert_eq!(button(&t.up(1, at(s, 80))), Some(BTN_LEFT));
        t.down(1, 100.0, 300.0, s);
        assert!(t.motion(1, 103.0, 302.0, at(s, 40)).is_empty());
        assert_eq!(button(&t.up(1, at(s, 700))), Some(BTN_RIGHT));
    }

    #[test]
    fn moving_up_scrolls_and_clicks_nothing() {
        let (mut t, s) = (Touch::default(), Instant::now());
        t.down(1, 100.0, 300.0, s);
        let a = t.motion(1, 101.0, 260.0, at(s, 30));
        let b = t.motion(1, 101.0, 230.0, at(s, 60));
        assert_eq!((button(&a), button(&b)), (None, None));
        assert_eq!(scrolled(&a) + scrolled(&b), 70.0);
        t.up(1, at(s, 70));
        assert!(scrolled(&t.tick(at(s, 90))) > 0.0, "it coasts");
        let mut now = 100;
        while t.due().is_some() {
            t.tick(at(s, now));
            now += 16;
            assert!(now < 10_000, "the coasting ends");
        }
    }

    #[test]
    fn sideways_a_hold_or_the_header_drag() {
        let s = Instant::now();
        for (y, to, when) in [(300.0, (140.0, 300.0), 30), (300.0, (100.0, 260.0), 400), (20.0, (100.0, 60.0), 30)] {
            let mut t = Touch::default();
            t.down(1, 100.0, y, s);
            assert_eq!(button(&t.motion(1, to.0, to.1, at(s, when))), Some(BTN_LEFT));
            assert!(matches!(t.up(1, at(s, when + 20))[0], Pointer::Release { .. }));
        }
    }

    #[test]
    fn a_touch_that_stops_the_coasting_clicks_nothing_and_a_second_finger_is_ignored() {
        let (mut t, s) = (Touch::default(), Instant::now());
        t.down(1, 100.0, 300.0, s);
        t.motion(1, 100.0, 200.0, at(s, 30));
        t.up(1, at(s, 40));
        t.down(1, 100.0, 300.0, at(s, 60));
        assert!(t.due().is_none());
        assert!(t.down(2, 10.0, 10.0, at(s, 61)).is_empty());
        assert_eq!(button(&t.up(1, at(s, 90))), None);
    }

    #[test]
    fn a_flick_during_the_coasting_scrolls_on() {
        let (mut t, s) = (Touch::default(), Instant::now());
        t.down(1, 100.0, 300.0, s);
        t.motion(1, 100.0, 200.0, at(s, 30));
        t.up(1, at(s, 40));
        assert!(t.due().is_some());
        t.down(1, 100.0, 300.0, at(s, 60));
        let a = t.motion(1, 100.0, 260.0, at(s, 80));
        let b = t.motion(1, 100.0, 200.0, at(s, 100));
        assert_eq!((scrolled(&a) + scrolled(&b), button(&a)), (100.0, None));
        assert_eq!(button(&t.up(1, at(s, 110))), None);
        assert!(t.due().is_some(), "it coasts again");
    }

    #[test]
    fn the_coasting_goes_as_far_when_the_steps_are_late() {
        let far = |step: u64| {
            let (mut t, s) = (Touch::default(), Instant::now());
            t.down(1, 100.0, 600.0, s);
            t.motion(1, 100.0, 500.0, at(s, 50));
            t.up(1, at(s, 50));
            (1..400).map(|n| scrolled(&t.tick(at(s, 50 + n * step)))).sum::<f32>()
        };
        let (fast, slow) = (far(16), far(48));
        assert!((fast - slow).abs() < fast * 0.15, "{fast} {slow}");
    }
}
