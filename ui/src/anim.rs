//! Time-based animations.
//!
//! Values follow the clock, not the frame count: a slow frame skips ahead instead of
//! slowing the motion down. While anything runs, a client asks the compositor for
//! frame callbacks and draws once per display refresh; when nothing runs it sleeps.

use std::hash::Hash;
use std::time::{Duration, Instant};

use crate::text::FxMap;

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
        }
    }
}

/// Standard durations.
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
        Anim { from: v, to: v, start: Instant::now(), dur: Duration::ZERO, ease: Ease::Linear }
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
        // style.animation_speed of the theme: 0 makes every motion instant.
        let dur = dur.mul_f32(crate::theme::anim_factor());
        let now = Instant::now();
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
        self.value_at(Instant::now())
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    pub fn running(&self) -> bool {
        self.running_at(Instant::now())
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
    pub fade_in: Duration,
    pub fade_out: Duration,
}

impl<K: Copy + Eq + Hash> Default for Fades<K> {
    fn default() -> Self {
        Fades { map: FxMap::default(), current: None, fade_in: FAST, fade_out: NORMAL }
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
        changed
    }

    /// Drops every highlight at once (a view changed under the pointer).
    pub fn reset(&mut self) {
        self.map.clear();
        self.current = None;
    }

    pub fn current(&self) -> Option<K> {
        self.current
    }

    /// Highlight strength of `k`, 0..=1.
    pub fn get(&self, k: K) -> f32 {
        self.map.get(&k).map(|a| a.value()).unwrap_or(0.0)
    }

    /// Keys still fading; finished fades to zero are forgotten.
    pub fn running(&mut self) -> Vec<K> {
        let now = Instant::now();
        self.map.retain(|_, a| a.running_at(now) || a.to > 0.0);
        self.map.iter().filter(|(_, a)| a.running_at(now)).map(|(k, _)| *k).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_ends() {
        for e in [Ease::Linear, Ease::OutCubic, Ease::OutQuint, Ease::InOutCubic, Ease::InCubic, Ease::OutBack] {
            assert!(e.apply(0.0).abs() < 1e-5, "{e:?}");
            assert!((e.apply(1.0) - 1.0).abs() < 1e-5, "{e:?}");
        }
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
    fn fades_follow_hover() {
        let mut f: Fades<u8> = Fades::default();
        assert_eq!(f.hover(Some(1)), vec![1]);
        let ch = f.hover(Some(2));
        assert!(ch.contains(&1) && ch.contains(&2));
        assert!(f.hover(Some(2)).is_empty());
    }
}
