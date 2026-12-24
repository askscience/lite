//! The assistant: its states, its gestures and its one look, a field of dots.
//!
//! The field is 27 columns by 10 rows of small dots with a wave through them,
//! fading out towards the right so it melts into what it lies on. It has no
//! ground, no border and no text of its own. The wave is calm at rest, livelier
//! under the pointer or while the assistant waits for an answer, and full while
//! it listens, thinks or speaks ([`Assistant::level`]). Off or warming up the
//! field is faint and still; an error shows for two seconds in the danger color.
//!
//! It is drawn the same everywhere, so there is nothing to choose: whoever shows
//! the assistant gives [`Assistant::paint`] a place and a color.
//!
//! What it costs is decided here too. At rest the wave takes a few steps a second
//! ([`REST_MS`]); the mockup's 25 only while it is under the pointer, works or goes
//! from one to the other. [`Assistant::tick`] says when to repaint and
//! [`Assistant::deadline`] when to come back; an app that does not show the field
//! asks neither. With reduced motion it is one still picture. In plain greys
//! ([`crate::tint::grey`]) it is still at rest and moves only when there is a reason to;
//! it is narrower then and does not melt away, which costs a little less too.
//!
//! [`Gestures`] turns presses into a tap (fired 500 ms after the release when no
//! second tap came), a double tap (three ways to see one, the late one included), a
//! long press (400 ms) and its release. Only the primary button counts: the app
//! sends the others elsewhere (a right click is the menu).

use std::f32::consts::TAU;

use resvg::tiny_skia::Color;

use crate::canvas::Canvas;
use crate::color::fade;
use crate::geom::R;
use crate::theme::{self, Theme};

/// A press held this long is a long press.
pub const LONG_PRESS_MS: f64 = 400.0;
/// Two taps within this are a double tap; a single tap fires this long after
/// its release.
pub const DOUBLE_TAP_MS: f64 = 500.0;
/// A second tap this soon after the single tap fired still makes a double tap.
pub const LATE_DOUBLE_TAP_MS: f64 = 300.0;
/// An error shows this long, then the assistant is idle again.
pub const ERROR_MS: f64 = 2000.0;

/// Milliseconds on a clock shared by the whole process: the time the gestures and
/// the field are given.
pub fn now_ms() -> f64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64() * 1000.0
}

// ---------- the states ----------

/// What the assistant does.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Voice {
    Disabled,
    Warming,
    #[default]
    Idle,
    Listening,
    Conversation,
    Processing,
    Speaking,
    Error,
}

impl Voice {
    pub const ALL: [Voice; 8] = [
        Voice::Disabled,
        Voice::Warming,
        Voice::Idle,
        Voice::Listening,
        Voice::Conversation,
        Voice::Processing,
        Voice::Speaking,
        Voice::Error,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Voice::Disabled => "disabled",
            Voice::Warming => "warming",
            Voice::Idle => "idle",
            Voice::Listening => "listening",
            Voice::Conversation => "conversation",
            Voice::Processing => "processing",
            Voice::Speaking => "speaking",
            Voice::Error => "error",
        }
    }

    pub fn from_name(s: &str) -> Option<Voice> {
        Voice::ALL.into_iter().find(|v| v.name() == s)
    }

    /// Sound goes in or out: listening, in a conversation, speaking.
    pub fn audible(self) -> bool {
        matches!(self, Voice::Listening | Voice::Conversation | Voice::Speaking)
    }

    /// It cannot be used now: the field is faint and still.
    pub fn muted(self) -> bool {
        matches!(self, Voice::Disabled | Voice::Warming)
    }

    /// It is at work: the whole wave.
    pub fn busy(self) -> bool {
        self.audible() || self == Voice::Processing
    }
}

// ---------- gestures ----------

/// What a press on the button meant.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Gesture {
    Tap,
    DoubleTap,
    LongPressStart,
    LongPressEnd,
}

/// The gestures of one button, on a millisecond clock (the
/// app passes [`now_ms`]). Call [`Gestures::poll`] each loop turn
/// and wake up by [`Gestures::deadline`].
#[derive(Clone, Debug, Default)]
pub struct Gestures {
    pressed: bool,
    press_timer: Option<f64>,
    press_start: f64,
    conversation: bool,
    long_fired: bool,
    last_tap_at: Option<f64>,
    single_timer: Option<(f64, f64)>,
    last_single_fired_at: Option<f64>,
    pending_double: bool,
}

impl Gestures {
    /// Whether the primary button is down on the button.
    pub fn pressed(&self) -> bool {
        self.pressed
    }

    /// A conversation is on : a long press then
    /// starts nothing new.
    pub fn set_conversation(&mut self, on: bool) {
        self.conversation = on;
    }

    /// The primary button went down on the button.
    pub fn press(&mut self, now: f64) {
        self.pressed = true;
        // A second press while a single tap is pending: a double tap in progress.
        if self.single_timer.take().is_some() {
            self.pending_double = true;
            self.last_tap_at = None;
        }
        self.press_start = now;
        self.long_fired = false;
        self.press_timer = Some(now + LONG_PRESS_MS);
    }

    /// The primary button went up (or the press was cancelled).
    pub fn release(&mut self, now: f64) -> Option<Gesture> {
        if !self.pressed {
            return None;
        }
        self.pressed = false;
        // The long press fired during this gesture: releasing always ends it.
        if self.long_fired {
            self.long_fired = false;
            self.conversation = false;
            return Some(Gesture::LongPressEnd);
        }
        self.press_timer.take()?;
        if now - self.press_start >= LONG_PRESS_MS {
            return None;
        }
        if self.pending_double {
            self.pending_double = false;
            self.last_tap_at = None;
            return Some(Gesture::DoubleTap);
        }
        // A slow double click: the single tap just fired, the second is here.
        if self.last_single_fired_at.is_some_and(|t| now - t < LATE_DOUBLE_TAP_MS) {
            self.last_single_fired_at = None;
            self.last_tap_at = None;
            return Some(Gesture::DoubleTap);
        }
        if self.last_tap_at.is_some_and(|t| now - t < DOUBLE_TAP_MS) {
            self.single_timer = None;
            self.last_tap_at = None;
            return Some(Gesture::DoubleTap);
        }
        self.last_tap_at = Some(now);
        self.single_timer = Some((now + DOUBLE_TAP_MS, now));
        None
    }

    /// The timers: the long press starting, a single tap firing.
    pub fn poll(&mut self, now: f64) -> Option<Gesture> {
        if self.press_timer.is_some_and(|t| now >= t) {
            self.press_timer = None;
            if !self.conversation {
                self.conversation = true;
                self.long_fired = true;
                return Some(Gesture::LongPressStart);
            }
        }
        if let Some((at, id)) = self.single_timer {
            if now >= at {
                self.single_timer = None;
                if self.last_tap_at == Some(id) {
                    self.last_single_fired_at = Some(now);
                    self.last_tap_at = None;
                    return Some(Gesture::Tap);
                }
            }
        }
        None
    }

    /// When [`Gestures::poll`] has something to do next.
    pub fn deadline(&self) -> Option<f64> {
        match (self.press_timer, self.single_timer.map(|(t, _)| t)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

// ---------- the field ----------

/// The field's size, logical pixels.
pub const FIELD: (f32, f32) = (180.0, 62.0);
/// Where the last dots are gone: nothing is drawn to the right of it.
pub const REACH: f32 = FIELD.0 * FADE.1;
/// The field's width in plain greys, where it ends without fading.
const PLAIN: f32 = 150.0;
/// From where to where the dots fade out, as parts of the width.
const FADE: (f32, f32) = (0.42, 0.74);
const COLS: usize = 27;
const ROWS: usize = 10;
/// How strong the wave is at rest, under the pointer, at work.
const REST: f32 = 0.16;
const HOVER: f32 = 0.6;
const WORK: f32 = 1.0;
/// Milliseconds between two steps while the wave is livelier than at rest.
pub const LIVELY_MS: f64 = 40.0;
/// Milliseconds between two steps at rest. The wave moves an eighth of a row or
/// less from one to the next, which reads as a slow drift.
pub const REST_MS: f64 = 100.0;
/// The same on a machine with two cores or fewer.
pub const REST_SLOW_MS: f64 = 166.0;
/// How much opacity is left while the assistant cannot be used.
const MUTED: f32 = 0.45;

/// Reduced motion: the theme key `style.reduced_motion`, or animations turned
/// off (`style.animation_speed` 0).
pub fn reduced_motion(t: &Theme) -> bool {
    t.flag("style.reduced_motion") || t.num("style.animation_speed") <= 0.0
}

/// How lit the dot of column `x` and row `y` is (0 to 1), for a wave of strength
/// `lv` at the phases `a` (the fast swell) and `b` (the slow one).
fn lit(x: usize, y: usize, lv: f32, a: f32, b: f32) -> f32 {
    let x = x as f32;
    let w = (x * 0.42 - a).sin() * 1.7 * lv + (x * 0.19 + b).sin() * 1.1;
    let d = (y as f32 - 4.0 - w).abs();
    (1.0 - d / (1.1 + lv * 2.4)).max(0.0)
}

/// The assistant as an app shows it: what it does, the presses on it and the wave.
#[derive(Clone, Debug)]
pub struct Assistant {
    pub gestures: Gestures,
    state: Voice,
    error_until: Option<f64>,
    asks: bool,
    hover: bool,
    still: bool,
    /// Plain greys: still at rest, no fade.
    plain: bool,
    rest: f64,
    lv: f32,
    /// The phases of the two swells. They are added up step by step: the wave speeds
    /// up from where it is.
    a: f32,
    b: f32,
    /// When the wave took its last step.
    at: Option<f64>,
    changed: bool,
}

impl Default for Assistant {
    fn default() -> Self {
        Assistant::new()
    }
}

impl Assistant {
    pub fn new() -> Assistant {
        let rest = if crate::machine::is_slow() { REST_SLOW_MS } else { REST_MS };
        let mut s = Assistant { gestures: Gestures::default(), state: Voice::Idle, error_until: None, asks: false, hover: false, still: false, plain: false, rest, lv: REST, a: 0.0, b: 0.0, at: None, changed: true };
        s.sync_theme();
        s
    }

    /// Reads whether motion is reduced and the colors are plain greys again (call it from `theme_changed`).
    pub fn sync_theme(&mut self) {
        self.still = reduced_motion(&theme::current());
        self.plain = crate::tint::grey();
        self.changed = true;
    }

    pub fn state(&self) -> Voice {
        self.state
    }

    pub fn set_state(&mut self, v: Voice, now: f64) {
        self.gestures.set_conversation(v == Voice::Conversation);
        self.error_until = (v == Voice::Error).then_some(now + ERROR_MS);
        self.changed |= v != self.state;
        self.state = v;
    }

    /// It waits for an answer of the person.
    pub fn set_asks(&mut self, on: bool) {
        self.changed |= on != self.asks;
        self.asks = on;
    }

    pub fn asks(&self) -> bool {
        self.asks
    }

    /// The pointer is on it.
    pub fn set_hover(&mut self, on: bool) {
        self.changed |= on != self.hover;
        self.hover = on;
    }

    /// The strength the wave goes to.
    pub fn level(&self) -> f32 {
        if self.state.busy() {
            WORK
        } else if self.hover || self.asks {
            HOVER
        } else {
            REST
        }
    }

    /// Whether the wave moves at all.
    fn moves(&self) -> bool {
        let rests = self.plain && self.level() == REST && self.lv == REST;
        !self.still && !self.state.muted() && !rests
    }

    /// Milliseconds to the next step.
    fn pace(&self) -> f64 {
        let to = self.level();
        if to == REST && (self.lv - to).abs() < 0.02 {
            self.rest
        } else {
            LIVELY_MS
        }
    }

    /// Whether the field has to be painted again: something changed, or the wave took
    /// a step. For a field that is on the screen; [`Assistant::expire`] for one that is not.
    pub fn tick(&mut self, now: f64) -> bool {
        self.expire(now);
        if self.moves() {
            let since = self.at.map(|t| now - t);
            // Half a millisecond early is in time: a timer is never exact.
            if since.is_none_or(|d| d + 0.5 >= self.pace()) {
                // After a pause (hidden, asleep) it goes on from where it was.
                self.step(since.unwrap_or(0.0).clamp(0.0, 250.0));
                self.at = Some(now);
                self.changed = true;
            }
        } else if self.changed {
            self.lv = self.level();
            self.at = None;
        }
        std::mem::take(&mut self.changed)
    }

    /// Ends an error after its time. True when it did.
    pub fn expire(&mut self, now: f64) -> bool {
        let over = self.error_until.is_some_and(|t| now >= t);
        if over {
            self.set_state(Voice::Idle, now);
        }
        over
    }

    /// Moves the wave on by `ms`.
    fn step(&mut self, ms: f64) {
        let to = self.level();
        // The mockup's `lv += (to - lv) * .08` every 40 ms, at any pace.
        self.lv += (to - self.lv) * (1.0 - 0.92f32.powf((ms / 40.0) as f32));
        if (self.lv - to).abs() < 0.004 {
            self.lv = to;
        }
        let s = (ms / 1000.0) as f32;
        self.a = (self.a + s * (1.2 + self.lv * 4.0)) % TAU;
        self.b = (self.b + s * 0.8) % TAU;
    }

    /// When [`Assistant::tick`] has something to do next, for a field on the screen.
    pub fn deadline(&self) -> Option<f64> {
        let step = self.moves().then(|| self.at.map_or(0.0, |t| t + self.pace()));
        [step, self.hidden_deadline()].into_iter().flatten().reduce(f64::min)
    }

    /// The same while the field is not shown: the gestures and the end of an error.
    pub fn hidden_deadline(&self) -> Option<f64> {
        [self.gestures.deadline(), self.error_until].into_iter().flatten().reduce(f64::min)
    }

    /// The color of the dots with the accent `accent`: `palette.danger` after an error.
    pub fn ink(&self, accent: Color) -> Color {
        let c = if self.state == Voice::Error { theme::current().color("palette.danger") } else { accent };
        fade(c, if self.state.muted() { MUTED } else { 1.0 })
    }

    /// How far to the right the field goes at its size ([`FIELD`]).
    pub fn reach(&self) -> f32 {
        if self.plain { PLAIN } else { REACH }
    }

    /// Draws the field in `ink` ([`Assistant::ink`]) at the left of `r`, as high as
    /// `r`; what would be right of `r` is left out, and so is what the rounded corners
    /// (`radius`) of its left end cut away. Lay the ground first.
    pub fn paint(&self, cv: &mut Canvas, r: R, radius: f32, ink: Color) {
        let k = r.3 / FIELD.1;
        // The narrower field has all its columns, closer to each other.
        let narrow = if self.plain { PLAIN / FIELD.0 } else { 1.0 };
        let shape = Shape { r, k, radius, narrow, melts: !self.plain };
        if !cv.visible(r.0, r.1, (self.reach() * k).min(r.2), r.3) {
            return;
        }
        for x in 0..COLS {
            let cx = (6.0 + x as f32 * 6.9) * k * narrow;
            // Past the end of the fade, or of the place.
            if cx - 2.4 * k > (self.reach() * k).min(r.2) {
                break;
            }
            let near = (1.0 - x as f32 / 26.0) * 1.5;
            for y in 0..ROWS {
                let on = lit(x, y, self.lv, self.a, self.b);
                let alpha = (0.13 + on * 0.87) * near.min(1.0);
                let cy = (4.0 + y as f32 * 6.8) * k;
                dot(cv, &shape, (r.0 + cx, r.1 + cy), (0.85 + on * 1.55) * k, fade(ink, alpha));
            }
        }
    }
}

/// What cuts the dots: the place, its scale and corners, how narrow the field is made and
/// whether it fades out to the right.
struct Shape {
    r: R,
    k: f32,
    radius: f32,
    narrow: f32,
    melts: bool,
}

/// One dot of the field: an anti-aliased disc written straight into the pixels,
/// under the fade and the round corners.
fn dot(cv: &mut Canvas, shape: &Shape, at: (f32, f32), size: f32, c: Color) {
    let Shape { r, k, radius, narrow, melts } = *shape;
    if !cv.visible(at.0 - size - 1.0, at.1 - size - 1.0, 2.0 * size + 2.0, 2.0 * size + 2.0) {
        return;
    }
    let s = cv.scale();
    let (ox, oy) = cv.origin();
    let (w, h) = (cv.raw_width() as i32, cv.raw_height() as i32);
    // Everything in device pixels of the canvas.
    let (cx, cy, rad) = (at.0 * s - ox as f32, at.1 * s - oy as f32, size * s);
    let (left, top) = (r.0 * s - ox as f32, r.1 * s - oy as f32);
    let (wide, high, corner) = ((FIELD.0 * k * s).max(1.0), r.3 * s, radius * s);
    let right = left + r.2 * s;
    let (x0, x1) = (((cx - rad - 1.0).floor() as i32).max(0), ((cx + rad + 1.0).ceil() as i32).min(w).min(right.round() as i32));
    // The last row lies under the place: what is outside is cut.
    let (y0, y1) = (((cy - rad - 1.0).floor() as i32).max(top.round() as i32).max(0), ((cy + rad + 1.0).ceil() as i32).min((top + high).round() as i32).min(h));
    let (cr, cg, cb, ca) = (c.red() * 255.0, c.green() * 255.0, c.blue() * 255.0, c.alpha());
    let data = cv.data_mut();
    // What is the same down a column of pixels is worked out once.
    let mut columns = [(0.0f32, 0.0f32, 0.0f32); 32];
    let first = x0;
    for (x, col) in (x0..x1).zip(&mut columns) {
        let fx = x as f32 + 0.5;
        let dx = (fx - cx) / narrow;
        let u = fx - left;
        let fade = if melts { ((FADE.1 - u / wide) / (FADE.1 - FADE.0)).clamp(0.0, 1.0) } else { 1.0 };
        *col = (dx * dx, fade * ca, corner - u);
    }
    // Inside of the first the disc is whole, outside of the second there is nothing.
    let (whole, none) = ((rad - 0.5).max(0.0).powi(2), (rad + 0.5).powi(2));
    for y in y0..y1 {
        let fy = y as f32 + 0.5;
        let dy = (fy - cy) * (fy - cy);
        // How far into a corner's square this row is.
        let v = fy - top;
        let v = corner - v.min(high - v);
        for x in x0..x1 {
            // Wide enough for a dot at four times the usual pixels.
            let Some(&(dx, fade, u)) = columns.get((x - first) as usize) else { break };
            let d = dx + dy;
            if d >= none {
                continue;
            }
            let mut a = if d <= whole { fade } else { (rad + 0.5 - d.sqrt()).min(1.0) * fade };
            if u > 0.0 && v > 0.0 {
                a *= (corner + 0.5 - (u * u + v * v).sqrt()).clamp(0.0, 1.0);
            }
            if a < 0.002 {
                continue;
            }
            let i = (y as usize * w as usize + x as usize) * 4;
            let keep = 1.0 - a;
            let px = &mut data[i..i + 4];
            for (p, c) in px.iter_mut().zip([cr, cg, cb, 255.0]) {
                *p = (*p as f32 * keep + c * a + 0.5) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use resvg::tiny_skia::Pixmap;

    #[test]
    fn tap_fires_after_the_double_tap_window() {
        let mut g = Gestures::default();
        g.press(0.0);
        assert!(g.pressed());
        assert_eq!(g.release(100.0), None);
        assert_eq!(g.deadline(), Some(600.0));
        assert_eq!(g.poll(599.0), None);
        assert_eq!(g.poll(600.0), Some(Gesture::Tap));
        assert_eq!(g.deadline(), None);
    }

    #[test]
    fn double_tap_three_ways() {
        // 1. A second press while the single tap is pending, resolved on release.
        let mut g = Gestures::default();
        g.press(0.0);
        g.release(80.0);
        g.press(300.0);
        assert_eq!(g.poll(650.0), None, "the pending tap is cancelled");
        assert_eq!(g.release(680.0), Some(Gesture::DoubleTap));
        assert_eq!(g.poll(2000.0), None);
        // 2. The late path: the single tap already fired, a tap 300 ms after.
        let mut g = Gestures::default();
        g.press(0.0);
        g.release(50.0);
        assert_eq!(g.poll(550.0), Some(Gesture::Tap));
        g.press(700.0);
        assert_eq!(g.release(749.0), Some(Gesture::DoubleTap));
        // Too late: a new single tap.
        let mut g = Gestures::default();
        g.press(0.0);
        g.release(50.0);
        assert_eq!(g.poll(550.0), Some(Gesture::Tap));
        g.press(800.0);
        assert_eq!(g.release(860.0), None);
        assert_eq!(g.poll(1360.0), Some(Gesture::Tap));
        // 3. A second release within 500 ms of the first tap (no pending timer).
        let mut g = Gestures::default();
        g.last_tap_at = Some(0.0);
        g.press(100.0);
        assert_eq!(g.release(200.0), Some(Gesture::DoubleTap));
    }

    #[test]
    fn long_press_and_release() {
        let mut g = Gestures::default();
        g.press(0.0);
        assert_eq!(g.deadline(), Some(400.0));
        assert_eq!(g.poll(399.0), None);
        assert_eq!(g.poll(400.0), Some(Gesture::LongPressStart));
        assert_eq!(g.release(1500.0), Some(Gesture::LongPressEnd));
        assert_eq!(g.poll(5000.0), None);
        // In a conversation the long press starts nothing.
        let mut g = Gestures::default();
        g.set_conversation(true);
        g.press(0.0);
        assert_eq!(g.poll(400.0), None);
        assert_eq!(g.release(900.0), None);
        // A release without a press means nothing.
        assert_eq!(Gestures::default().release(10.0), None);
    }

    fn ready() -> Assistant {
        theme::register(theme::BASE);
        Assistant::new()
    }

    #[test]
    fn a_few_steps_a_second_at_rest() {
        let mut a = ready();
        a.rest = REST_MS;
        assert!(a.tick(0.0), "the first picture");
        assert!(!a.tick(40.0) && !a.tick(99.0));
        assert_eq!(a.deadline(), Some(100.0));
        assert!(a.tick(100.0));
        // Under the pointer the pace of the mockup, back at rest a while after.
        a.set_hover(true);
        assert!(a.tick(101.0));
        assert_eq!(a.deadline(), Some(140.0));
        a.set_hover(false);
        let mut t = 140.0;
        while a.deadline().unwrap() - t < REST_MS {
            t = a.deadline().unwrap();
            assert!(a.tick(t));
            assert!(t < 5000.0);
        }
    }

    #[test]
    fn the_wave_goes_where_the_state_says() {
        let mut a = ready();
        let settle = |a: &mut Assistant| {
            for _ in 0..200 {
                a.step(40.0);
            }
            a.lv
        };
        assert_eq!(settle(&mut a), REST);
        a.set_hover(true);
        assert_eq!(settle(&mut a), HOVER);
        a.set_state(Voice::Processing, 0.0);
        assert_eq!(settle(&mut a), WORK);
        a.set_state(Voice::Idle, 0.0);
        a.set_hover(false);
        a.set_asks(true);
        assert_eq!(settle(&mut a), HOVER);
        // Two steps of 40 ms go as far as one of 80.
        let (mut one, mut two) = (ready(), ready());
        one.set_hover(true);
        two.set_hover(true);
        one.step(80.0);
        two.step(40.0);
        two.step(40.0);
        assert!((one.lv - two.lv).abs() < 1e-5);
    }

    #[test]
    fn still_when_motion_is_reduced_or_it_is_off() {
        let mut a = ready();
        a.still = true;
        assert!(a.tick(0.0));
        assert!(!a.tick(1000.0));
        assert_eq!(a.deadline(), None);
        // A change shows, once.
        a.set_state(Voice::Listening, 2000.0);
        assert!(a.tick(2000.0) && !a.tick(3000.0));
        assert_eq!(a.lv, WORK);
        let mut a = ready();
        a.set_state(Voice::Disabled, 0.0);
        assert!(a.tick(0.0) && !a.tick(1000.0));
        assert_eq!(a.deadline(), None);
    }

    /// Plain greys: at rest nothing moves, a reason to move does and then it rests again.
    #[test]
    fn in_plain_greys_it_rests() {
        let mut a = ready();
        a.plain = true;
        assert!(a.tick(0.0) && !a.tick(1000.0));
        assert_eq!(a.deadline(), None);
        a.set_hover(true);
        assert!(a.tick(2000.0));
        assert_eq!(a.deadline(), Some(2000.0 + LIVELY_MS));
        assert!(a.tick(2040.0) && a.lv > REST);
        a.set_hover(false);
        let mut t = 2040.0;
        while let Some(next) = a.deadline() {
            t = next;
            assert!(a.tick(t) && t < 8000.0);
        }
        assert_eq!(a.lv, REST);
        assert!(!a.tick(t + 1000.0));
        for busy in [Voice::Listening, Voice::Processing, Voice::Speaking] {
            a.set_state(busy, 9000.0);
            assert!(a.deadline().is_some());
        }
        // Narrower, with dots to its end.
        a.set_state(Voice::Idle, 9000.0);
        a.lv = REST;
        let mut pm = Pixmap::new(200, 62).unwrap();
        a.paint(&mut Canvas::new(pm.as_mut(), 0, 0, 200, 62), (0.0, 0.0, 150.0, 62.0), 22.0, Color::WHITE);
        let lit = |x0: usize, x1: usize| (0..62).any(|y| (x0..x1).any(|x| pm.data()[(y * 200 + x) * 4 + 3] > 8));
        assert!(lit(134, 148) && !lit(150, 200));
    }

    #[test]
    fn an_error_ends_by_itself() {
        let mut a = ready();
        a.set_state(Voice::Error, 1000.0);
        assert_eq!(a.hidden_deadline(), Some(3000.0));
        a.tick(2999.0);
        assert_eq!(a.state(), Voice::Error);
        assert!(a.tick(3000.0));
        assert_eq!((a.state(), a.hidden_deadline()), (Voice::Idle, None));
    }

    /// The dots fade out to the right, stay inside the place and its round corners.
    #[test]
    fn the_field_melts_away() {
        let a = ready();
        let mut pm = Pixmap::new(200, 62).unwrap();
        a.paint(&mut Canvas::new(pm.as_mut(), 0, 0, 200, 62), (0.0, 0.0, 172.0, 62.0), 22.0, Color::WHITE);
        let sum = |x0: usize, x1: usize| (0..62).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| pm.data()[(y * 200 + x) * 4 + 3] as u32).sum::<u32>();
        assert!(sum(0, 40) > 0 && sum(100, 130) > 0);
        assert!(sum(0, 40) > sum(93, 133));
        assert_eq!(sum(135, 200), 0);
        // The first dot is in the corner that the strip cuts away.
        assert_eq!(pm.data()[(3 * 200 + 5) * 4 + 3], 0);
        // The last row of dots hangs out below: it is cut.
        let mut pm = Pixmap::new(200, 80).unwrap();
        a.paint(&mut Canvas::new(pm.as_mut(), 0, 0, 200, 80), (0.0, 0.0, 172.0, 62.0), 22.0, Color::WHITE);
        assert!(pm.data()[62 * 200 * 4..].iter().all(|v| *v == 0));
        // A narrow place ends the field sooner.
        let mut pm = Pixmap::new(200, 62).unwrap();
        a.paint(&mut Canvas::new(pm.as_mut(), 0, 0, 200, 62), (0.0, 0.0, 60.0, 62.0), 22.0, Color::WHITE);
        assert!((0..62).all(|y| (60..200).all(|x| pm.data()[(y * 200 + x) * 4 + 3] == 0)));
    }

    #[test]
    fn a_part_is_the_same_picture() {
        let a = ready();
        let draw = |ox: u32, w: u32| {
            let mut pm = Pixmap::new(w, 62).unwrap();
            a.paint(&mut Canvas::new(pm.as_mut(), ox, 0, 200, 62), (0.0, 0.0, 172.0, 62.0), 22.0, Color::WHITE);
            pm
        };
        let (all, part) = (draw(0, 200), draw(30, 50));
        for y in 0..62 {
            assert_eq!(part.data()[y * 200..][..200], all.data()[(y * 200 + 30) * 4..][..200]);
        }
    }

    /// `cargo test --release -p lite-ui bench_field -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_field() {
        let mut a = ready();
        let mut pm = Pixmap::new(268, 124).unwrap();
        let n = 5000;
        let t0 = std::time::Instant::now();
        for _ in 0..n {
            a.step(40.0);
            a.paint(&mut Canvas::scaled(pm.as_mut(), 0, 0, 134, 62, 2.0), (0.0, 0.0, 172.0, 62.0), 22.0, Color::WHITE);
        }
        eprintln!("field at scale 2: {:.1} us", t0.elapsed().as_secs_f64() * 1e6 / n as f64);
    }
}
