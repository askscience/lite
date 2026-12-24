//! Time-based animations.
//!
//! Values follow the clock, not the frame count: a slow frame skips ahead instead of
//! slowing the motion down. While anything runs, a client asks the compositor for
//! frame callbacks and draws once per display refresh; when nothing runs it sleeps.

use std::hash::Hash;
use std::time::{Duration, Instant};

use crate::text::FxMap;

// ---------- the frame clock ----------

/// The compositor's time of the last frame callback (milliseconds of
/// CLOCK_MONOTONIC, as wlroots sends it), and whether it came since the last
/// loop turn.
static FRAME_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static FRAME_FRESH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    /// The time motions are sampled at while a frame is made (see [`now`]).
    static FRAME_NOW: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    /// The last frame time handed out: the clock never goes back.
    static FRAME_LAST: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// A frame callback came back at `ms` (compositor time).
pub(crate) fn frame_done(ms: u32) {
    use std::sync::atomic::Ordering;
    FRAME_MS.store(ms, Ordering::Relaxed);
    FRAME_FRESH.store(true, Ordering::Relaxed);
}

/// Starts a loop turn of the runtime: when a frame callback came since the
/// last turn, motions are sampled at the time the compositor gave it (when the
/// previous frame was shown), not at the moment painting happens to start, so
/// every frame of an animation moves by one refresh however late the client
/// wakes. Other turns (input, timers) use the real time.
pub(crate) fn begin_turn() {
    use std::sync::atomic::Ordering;
    let real = Instant::now();
    let mut at = None;
    if FRAME_FRESH.swap(false, Ordering::Relaxed) {
        let ms = FRAME_MS.load(Ordering::Relaxed);
        {
            let ts = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
            let now_ms = (ts.tv_sec as u64 * 1000 + ts.tv_nsec as u64 / 1_000_000) as u32;
            let age = now_ms.wrapping_sub(ms);
            // Only a recent one (a hidden output sends none, a clock of another
            // kind would give nonsense).
            if age < 34 {
                at = real.checked_sub(Duration::from_millis(age as u64));
            }
        }
    }
    let at = at.map(|t| match FRAME_LAST.with(|l| l.get()) {
        Some(last) if last > t => last,
        _ => t,
    });
    if let Some(t) = at {
        FRAME_LAST.with(|l| l.set(Some(t)));
    }
    // One time for the whole turn in any case: the parts of a picture painted one after
    // another show the same moment.
    FRAME_NOW.with(|n| n.set(Some(at.unwrap_or(real))));
}

/// Ends the frame part of a loop turn: what follows (input, messages) is
/// timed with the real clock.
pub(crate) fn end_turn() {
    FRAME_NOW.with(|n| n.set(None));
}

/// The time motions are sampled at: the current frame's time while the
/// runtime makes a frame, else the real time.
#[inline]
pub fn now() -> Instant {
    FRAME_NOW.with(|n| n.get()).unwrap_or_else(Instant::now)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ease {
    Linear,
    /// Fast start, gentle stop: the default for things that appear or move.
    OutCubic,
    OutQuint,
    InOutCubic,
    /// Gentle start, fast end: for things that leave.
    InCubic,
    /// Overshoots a little and settles.
    OutBack,
    /// LiteAura's curve, `cubic-bezier(.2, .8, .2, 1)`: away at once, a long gentle stop.
    Glide,
    /// A soft spring: a little past the end (3%) and back.
    Spring,
}

impl Ease {
    #[inline]
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Ease::Linear => t,
            Ease::OutCubic => 1.0 - (1.0 - t).powi(3),
            Ease::OutQuint => 1.0 - (1.0 - t).powi(5),
            Ease::InCubic => t * t * t,
            Ease::InOutCubic => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                }
            }
            Ease::OutBack => {
                let c1 = 1.701_58;
                let c3 = c1 + 1.0;
                1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
            }
            Ease::Glide => {
                // Where the curve is at time `t`: x(u) = 0.6 u (1-u) + u^3, solved for u.
                let mut u = t;
                for _ in 0..6 {
                    let x = 0.6 * u * (1.0 - u) + u * u * u;
                    let d = 0.6 - 1.2 * u + 3.0 * u * u;
                    u = (u - (x - t) / d).clamp(0.0, 1.0);
                }
                let v = 1.0 - u;
                2.4 * v * v * u + 3.0 * v * u * u + u * u * u
            }
            Ease::Spring => {
                let (d, w) = (6.0, 5.4);
                // What is left at the end of its time goes to nothing too.
                1.0 - (-d * t).exp() * ((w * t).cos() + d / w * (w * t).sin()) * (1.0 - t.powi(6))
            }
        }
    }
}

/// Standard durations: the theme's `style.motion_fast` (hover, what leaves),
/// `style.motion_normal` (what comes or moves) and `style.motion_slow` (a pane).
/// These are their defaults; [`Anim::to`] looks up the theme's.
pub const FAST: Duration = Duration::from_millis(110);
pub const NORMAL: Duration = Duration::from_millis(180);
pub const SLOW: Duration = Duration::from_millis(260);

/// A value moving from `from` to `to`.
#[derive(Clone, Copy, Debug)]
pub struct Anim {
    from: f32,
    to: f32,
    start: Instant,
    dur: Duration,
    ease: Ease,
}

impl Anim {
    /// A value at rest.
    pub fn new(v: f32) -> Anim {
        Anim { from: v, to: v, start: now(), dur: Duration::ZERO, ease: Ease::Linear }
    }

    /// Jumps to `v` without animating.
    pub fn set(&mut self, v: f32) {
        *self = Anim::new(v);
    }

    /// Moves toward `to` from wherever the value is now. Retargeting to the same
    /// target keeps the running motion.
    pub fn to(&mut self, to: f32, dur: Duration, ease: Ease) {
        if to == self.to {
            return;
        }
        // The theme's durations; reduced motion makes every motion instant.
        let dur = crate::theme::anim_dur(dur);
        let now = now();
        let cur = self.value_at(now);
        // A partly done motion that turns back takes only the part it needs.
        let span = (to - cur).abs() / (to - self.from).abs().max(1e-6);
        let dur = if self.running_at(now) { dur.mul_f32(span.clamp(0.3, 1.0)) } else { dur };
        *self = Anim { from: cur, to, start: now, dur, ease };
    }

    #[inline]
    fn value_at(&self, now: Instant) -> f32 {
        if self.dur.is_zero() {
            return self.to;
        }
        let t = now.saturating_duration_since(self.start).as_secs_f32() / self.dur.as_secs_f32();
        if t >= 1.0 {
            self.to
        } else {
            self.from + (self.to - self.from) * self.ease.apply(t)
        }
    }

    #[inline]
    fn running_at(&self, now: Instant) -> bool {
        !self.dur.is_zero() && now.saturating_duration_since(self.start) < self.dur
    }

    pub fn value(&self) -> f32 {
        self.value_at(now())
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    pub fn running(&self) -> bool {
        self.running_at(now())
    }
}

impl Default for Anim {
    fn default() -> Self {
        Anim::new(0.0)
    }
}

/// Hover highlights that fade in and out instead of switching: one fade per key.
pub struct Fades<K: Copy + Eq + Hash> {
    map: FxMap<K, Anim>,
    current: Option<K>,
    /// Keys whose last picture is still to be painted.
    late: Vec<K>,
    pub fade_in: Duration,
    pub fade_out: Duration,
}

impl<K: Copy + Eq + Hash> Default for Fades<K> {
    fn default() -> Self {
        Fades { map: FxMap::default(), current: None, late: Vec::new(), fade_in: FAST, fade_out: NORMAL }
    }
}

impl<K: Copy + Eq + Hash> Fades<K> {
    /// Points the highlight at `k`. Returns the keys whose look changes.
    pub fn hover(&mut self, k: Option<K>) -> Vec<K> {
        if k == self.current {
            return Vec::new();
        }
        let mut changed = Vec::new();
        if let Some(old) = self.current {
            self.map.entry(old).or_insert_with(|| Anim::new(1.0)).to(0.0, self.fade_out, Ease::OutCubic);
            changed.push(old);
        }
        if let Some(new) = k {
            self.map.entry(new).or_insert_with(|| Anim::new(0.0)).to(1.0, self.fade_in, Ease::OutCubic);
            changed.push(new);
        }
        self.current = k;
        self.late.extend(&changed);
        changed
    }

    /// Drops every highlight at once (a view changed under the pointer).
    pub fn reset(&mut self) {
        self.map.clear();
        self.late.clear();
        self.current = None;
    }

    /// Lights `k` at once and nothing else: a choice that comes with new content.
    pub fn light(&mut self, k: Option<K>) {
        self.reset();
        self.map.extend(k.map(|k| (k, Anim::new(1.0))));
        self.current = k;
    }

    pub fn current(&self) -> Option<K> {
        self.current
    }

    /// Highlight strength of `k`, 0..=1.
    pub fn get(&self, k: K) -> f32 {
        self.map.get(&k).map(|a| a.value()).unwrap_or(0.0)
    }

    /// Whether something still fades.
    pub fn moving(&self) -> bool {
        let now = now();
        self.map.values().any(|a| a.running_at(now))
    }

    /// Keys to paint again: those still fading, and once those that ended since the last
    /// call, whose last step nobody has seen. Finished fades to zero are forgotten.
    pub fn running(&mut self) -> Vec<K> {
        let now = now();
        self.map.retain(|_, a| a.running_at(now) || a.to > 0.0);
        let mut keys: Vec<K> = self.map.iter().filter(|(_, a)| a.running_at(now)).map(|(k, _)| *k).collect();
        let ended = std::mem::replace(&mut self.late, keys.clone());
        for k in ended {
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
        keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_ends() {
        for e in [Ease::Linear, Ease::OutCubic, Ease::OutQuint, Ease::InOutCubic, Ease::InCubic, Ease::OutBack, Ease::Glide, Ease::Spring] {
            assert!(e.apply(0.0).abs() < 1e-5, "{e:?}");
            assert!((e.apply(1.0) - 1.0).abs() < 1e-5, "{e:?}");
        }
    }

    #[test]
    fn glide_is_the_css_curve() {
        // cubic-bezier(.2, .8, .2, 1) as a browser gives it.
        for (t, v) in [(0.1, 0.396), (0.25, 0.767), (0.5, 0.946), (0.75, 0.991)] {
            let g = Ease::Glide.apply(t);
            assert!((g - v).abs() < 0.01, "{t}: {g}");
        }
        let mut last = 0.0;
        for i in 0..=100 {
            let g = Ease::Glide.apply(i as f32 / 100.0);
            assert!(g >= last - 1e-4 && g <= 1.0 + 1e-4);
            last = g;
        }
    }

    #[test]
    fn the_spring_goes_a_little_too_far_and_comes_back() {
        let most = (0..=100).map(|i| Ease::Spring.apply(i as f32 / 100.0)).fold(0.0, f32::max);
        assert!(most > 1.005 && most < 1.06, "{most}");
        assert!((Ease::Spring.apply(0.97) - 1.0).abs() < 0.01);
    }

    #[test]
    fn a_motion_turns_back_from_where_it_is() {
        let mut a = Anim::new(0.0);
        a.to(1.0, Duration::from_millis(400), Ease::Linear);
        std::thread::sleep(Duration::from_millis(60));
        let v = a.value();
        a.to(0.0, Duration::from_millis(400), Ease::Linear);
        assert!((a.value() - v).abs() < 0.2 && a.value() < 0.9, "{v} then {}", a.value());
    }

    #[test]
    fn anim_settles() {
        let mut a = Anim::new(0.0);
        a.to(1.0, Duration::from_millis(1), Ease::OutCubic);
        std::thread::sleep(Duration::from_millis(3));
        assert_eq!(a.value(), 1.0);
        assert!(!a.running());
    }

    #[test]
    fn the_last_step_of_a_fade_is_painted_once() {
        let mut f: Fades<u8> = Fades { fade_in: Duration::ZERO, ..Fades::default() };
        f.hover(Some(1));
        assert_eq!((f.running(), f.running()), (vec![1], vec![]));
    }

    #[test]
    fn fades_follow_hover() {
        let mut f: Fades<u8> = Fades::default();
        assert_eq!(f.hover(Some(1)), vec![1]);
        let ch = f.hover(Some(2));
        assert!(ch.contains(&1) && ch.contains(&2));
        assert!(f.hover(Some(2)).is_empty());
        f.light(Some(3));
        assert_eq!((f.current(), f.get(3), f.get(1), f.get(2), f.running()), (Some(3), 1.0, 0.0, 0.0, vec![]));
    }
}
