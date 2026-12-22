//! Steadying a GPS: a raw position wanders by a few metres from one report
//! to the next even standing still, and now and then one report lands far
//! off. [`Smoother`] turns raw reports into the position the map draws:
//!
//! - a constant-velocity **Kalman filter** in local metres (one per axis),
//!   each report weighted by the error it declares, so a poor report moves
//!   the estimate little;
//! - **outliers** dropped: a report much worse than the recent ones, or one
//!   that would need an impossible speed; three in a row are believed (a
//!   tunnel exit, a real jump) and the filter starts again from there;
//! - **standing still** holds the position and the heading: while slow, a
//!   report inside the error circle of the held point does not move it;
//! - a **heading** from the movement (or the receiver's course at speed),
//!   kept while slow instead of spinning at random.
//!
//! Pure arithmetic, no I/O: the server keeps one per traveller.

use std::collections::VecDeque;

use serde::Serialize;

use crate::osm::guidance::meters_between;

const EARTH_M: f64 = 6_371_000.0;
/// Acceleration noise of the motion model, m/s²: low standing still or
/// walking (a steady puck), higher at speed (a car's turn is not lagged).
fn accel_noise(speed: f64) -> f64 {
    (0.4 + 0.12 * speed).min(3.0)
}
/// Error assumed for a report that declares none, metres.
const DEFAULT_ACCURACY: f64 = 15.0;
const MIN_ACCURACY: f64 = 3.0;
/// A report this bad is never used while the filter has a position.
const WORST_ACCURACY: f64 = 100.0;
/// Faster than this between two reports is a jump, not a movement (m/s).
const MAX_SPEED: f64 = 75.0;
/// Reports dropped in a row before the filter starts again from the new one.
const MAX_REJECTS: u32 = 3;
/// After this long without a report the filter starts again.
const STALE_S: f64 = 60.0;
/// Slower than this is standing still (m/s)...
const STILL_SPEED: f64 = 0.6;
/// ...until faster than this (or out of the held circle).
const MOVING_SPEED: f64 = 1.0;
/// Faster than this the movement gives the heading (m/s).
const HEADING_SPEED: f64 = 1.2;
/// Seconds of estimates that tell standing still and the heading: the
/// filter's own velocity follows the noise, the way over a few seconds does
/// not.
const WINDOW_S: f64 = 8.0;
/// The heading needs at least this much way over the window (metres).
const HEADING_WAY: f64 = 6.0;
/// Farther than this from where it started, the local plane is re-centred.
const RECENTRE_M: f64 = 20_000.0;

/// One raw report.
#[derive(Debug, Clone, Copy, Default)]
pub struct Raw {
    pub lat: f64,
    pub lon: f64,
    /// Horizontal error in metres, when the receiver gives one.
    pub accuracy: Option<f64>,
    /// Metres per second, when the receiver gives one.
    pub speed: Option<f64>,
    /// Course over ground, degrees from north, when the receiver gives one.
    pub heading: Option<f64>,
    /// Seconds, on any steady clock.
    pub t: f64,
}

/// The position to draw.
#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct Steady {
    pub lat: f64,
    pub lon: f64,
    /// The estimate's error, metres.
    pub accuracy: f64,
    /// Metres per second.
    pub speed: f64,
    /// Degrees from north; `None` until there was a movement to tell it.
    pub heading: Option<f64>,
    /// Standing still: the position is held.
    pub still: bool,
    /// This report was dropped as an outlier.
    pub rejected: bool,
}

/// Position and velocity on one axis, with its covariance.
#[derive(Debug, Clone, Copy)]
struct Axis {
    pos: f64,
    vel: f64,
    p: [[f64; 2]; 2],
}

impl Axis {
    fn new(pos: f64, var: f64) -> Self {
        Self { pos, vel: 0.0, p: [[var, 0.0], [0.0, 4.0]] }
    }

    fn predict(&mut self, dt: f64, noise: f64) {
        self.pos += self.vel * dt;
        let [[a, b], [c, d]] = self.p;
        // P = F P Fᵀ + Q, F = [[1, dt], [0, 1]]
        let q = noise * noise;
        let (dt2, dt3, dt4) = (dt * dt, dt * dt * dt, dt * dt * dt * dt);
        self.p = [
            [a + dt * (b + c) + dt2 * d + q * dt4 / 4.0, b + dt * d + q * dt3 / 2.0],
            [c + dt * d + q * dt3 / 2.0, d + q * dt2],
        ];
    }

    /// Measure the position.
    fn update_pos(&mut self, z: f64, r: f64) {
        let [[a, b], [c, d]] = self.p;
        let s = a + r;
        let (k0, k1) = (a / s, c / s);
        let y = z - self.pos;
        self.pos += k0 * y;
        self.vel += k1 * y;
        self.p = [[(1.0 - k0) * a, (1.0 - k0) * b], [c - k1 * a, d - k1 * b]];
    }

    /// Measure the velocity.
    fn update_vel(&mut self, z: f64, r: f64) {
        let [[a, b], [c, d]] = self.p;
        let s = d + r;
        let (k0, k1) = (b / s, d / s);
        let y = z - self.vel;
        self.pos += k0 * y;
        self.vel += k1 * y;
        self.p = [[a - k0 * c, b - k0 * d], [(1.0 - k1) * c, (1.0 - k1) * d]];
    }
}

#[derive(Debug, Clone, Copy)]
struct State {
    origin: (f64, f64),
    x: Axis,
    y: Axis,
    t: f64,
}

/// Raw reports in, a steady position out.
#[derive(Debug, Clone, Default)]
pub struct Smoother {
    state: Option<State>,
    /// Recent declared errors, smoothed (what "much worse" is measured by).
    typical_accuracy: Option<f64>,
    rejects: u32,
    held: Option<(f64, f64)>,
    heading: Option<f64>,
    last: Option<Steady>,
    /// Recent estimates `(t, x, y)` in the local plane.
    trail: VecDeque<(f64, f64, f64)>,
}

impl Smoother {
    pub fn new() -> Self {
        Self::default()
    }

    /// The last position given, if any.
    pub fn last(&self) -> Option<Steady> {
        self.last
    }

    pub fn update(&mut self, raw: Raw) -> Steady {
        let acc = raw.accuracy.filter(|a| a.is_finite() && *a > 0.0).unwrap_or(DEFAULT_ACCURACY).max(MIN_ACCURACY);
        let stale = self.state.is_none_or(|s| raw.t - s.t > STALE_S || raw.t < s.t);
        let far = self.state.is_some_and(|s| meters_between(s.origin.0, s.origin.1, raw.lat, raw.lon) > RECENTRE_M);
        if stale || far {
            return self.restart(raw, acc);
        }
        let mut st = self.state.expect("state checked above");
        let dt = (raw.t - st.t).max(0.0);
        let noise = accel_noise(self.last.map_or(0.0, |l| l.speed).max(raw.speed.unwrap_or(0.0)));
        st.x.predict(dt, noise);
        st.y.predict(dt, noise);
        let (zx, zy) = to_local(st.origin, raw.lat, raw.lon);
        let jump = (zx - st.x.pos).hypot(zy - st.y.pos);
        let spread = (st.x.p[0][0] + st.y.p[0][0]).sqrt() + acc;
        let typical = self.typical_accuracy.unwrap_or(acc);
        let too_poor = acc > WORST_ACCURACY || (acc > 30.0 && acc > 3.0 * typical);
        let too_far = jump > 3.0 * spread && jump / dt.max(0.2) > MAX_SPEED;
        if too_poor || too_far {
            self.rejects += 1;
            if self.rejects >= MAX_REJECTS {
                return self.restart(raw, acc);
            }
            // Keep the prediction; time moves on.
            st.t = raw.t;
            self.state = Some(st);
            let mut out = self.output(st, raw, false);
            out.rejected = true;
            self.last = Some(out);
            return out;
        }
        self.rejects = 0;
        self.typical_accuracy = Some(typical * 0.8 + acc * 0.2);
        let r = acc * acc;
        st.x.update_pos(zx, r);
        st.y.update_pos(zy, r);
        if let (Some(speed), Some(heading)) = (raw.speed.filter(|s| s.is_finite()), raw.heading.filter(|h| h.is_finite())) {
            if speed > HEADING_SPEED {
                let rv = (0.5 + 0.1 * speed).powi(2);
                let h = heading.to_radians();
                st.x.update_vel(speed * h.sin(), rv);
                st.y.update_vel(speed * h.cos(), rv);
            }
        }
        st.t = raw.t;
        self.state = Some(st);
        let out = self.output(st, raw, true);
        self.last = Some(out);
        out
    }

    fn restart(&mut self, raw: Raw, acc: f64) -> Steady {
        let st = State { origin: (raw.lat, raw.lon), x: Axis::new(0.0, acc * acc), y: Axis::new(0.0, acc * acc), t: raw.t };
        self.state = Some(st);
        self.typical_accuracy = Some(acc);
        self.rejects = 0;
        self.held = None;
        self.trail.clear();
        let out = self.output(st, raw, true);
        self.last = Some(out);
        out
    }

    fn output(&mut self, st: State, raw: Raw, measured: bool) -> Steady {
        let accuracy = ((st.x.p[0][0] + st.y.p[0][0]) / 2.0).sqrt();
        let (lat, lon) = to_geo(st.origin, st.x.pos, st.y.pos);

        // The way made over the last seconds.
        self.trail.push_back((st.t, st.x.pos, st.y.pos));
        while self.trail.front().is_some_and(|(t, ..)| st.t - t > WINDOW_S) {
            self.trail.pop_front();
        }
        let (t0, x0, y0) = *self.trail.front().expect("just pushed");
        let span = st.t - t0;
        let (dx, dy) = (st.x.pos - x0, st.y.pos - y0);
        let way = dx.hypot(dy);
        let mean_speed = if span >= 2.0 { way / span } else { st.x.vel.hypot(st.y.vel) };

        let reported = raw.speed.filter(|s| s.is_finite() && *s >= 0.0 && measured);
        let speed = reported.unwrap_or(mean_speed);

        if let Some(h) = raw.heading.filter(|h| h.is_finite() && speed > HEADING_SPEED && measured) {
            self.heading = Some(h.rem_euclid(360.0));
        } else if span >= 2.0 && mean_speed > HEADING_SPEED * 0.5 && way > HEADING_WAY.max(raw.accuracy.unwrap_or(0.0) * 0.5) {
            self.heading = Some(dx.atan2(dy).to_degrees().rem_euclid(360.0));
        }

        let was_still = self.last.is_some_and(|l| l.still);
        let still = speed < if was_still { MOVING_SPEED } else { STILL_SPEED };
        let radius = accuracy.max(raw.accuracy.unwrap_or(0.0)).max(5.0);
        let (lat, lon) = match self.held {
            Some((hl, hn)) if still && meters_between(hl, hn, lat, lon) <= radius => (hl, hn),
            _ => {
                self.held = Some((lat, lon));
                (lat, lon)
            }
        };
        Steady { lat, lon, accuracy, speed, heading: self.heading, still, rejected: false }
    }
}

fn to_local(origin: (f64, f64), lat: f64, lon: f64) -> (f64, f64) {
    let k = EARTH_M * std::f64::consts::PI / 180.0;
    ((lon - origin.1) * k * origin.0.to_radians().cos(), (lat - origin.0) * k)
}

fn to_geo(origin: (f64, f64), x: f64, y: f64) -> (f64, f64) {
    let k = EARTH_M * std::f64::consts::PI / 180.0;
    (origin.0 + y / k, origin.1 + x / (k * origin.0.to_radians().cos()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAT: f64 = 45.4642;
    const LON: f64 = 9.19;

    /// A point `north` and `east` metres from the start.
    fn at(north: f64, east: f64) -> (f64, f64) {
        to_geo((LAT, LON), east, north)
    }

    fn raw(north: f64, east: f64, t: f64, acc: f64) -> Raw {
        let (lat, lon) = at(north, east);
        Raw { lat, lon, accuracy: Some(acc), speed: None, heading: None, t }
    }

    /// Deterministic noise in [-1, 1].
    fn noise(i: u32) -> f64 {
        let x = (i as f64 * 12.9898).sin() * 43758.5453;
        (x - x.floor()) * 2.0 - 1.0
    }

    #[test]
    fn standing_still_holds_the_position() {
        let mut s = Smoother::new();
        let mut moves = 0.0;
        let mut prev: Option<Steady> = None;
        for i in 0..60 {
            let out = s.update(raw(noise(i) * 6.0, noise(i + 100) * 6.0, i as f64, 8.0));
            if let Some(p) = prev {
                moves += meters_between(p.lat, p.lon, out.lat, out.lon);
            }
            prev = Some(out);
        }
        // Raw reports wander about 4 m each time (~240 m in a minute).
        assert!(moves < 25.0, "the puck wandered {moves} m standing still");
        let last = s.last().unwrap();
        assert!(last.still);
        assert!(meters_between(LAT, LON, last.lat, last.lon) < 6.0);
    }

    #[test]
    fn a_steady_walk_is_followed_with_its_heading() {
        let mut s = Smoother::new();
        let mut out = s.update(raw(0.0, 0.0, 0.0, 5.0));
        // East at 1.5 m/s with 3 m noise.
        for i in 1..40 {
            let t = i as f64;
            out = s.update(raw(noise(i) * 3.0, 1.5 * t + noise(i + 7) * 3.0, t, 5.0));
        }
        let (lat, lon) = at(0.0, 1.5 * 39.0);
        assert!(meters_between(lat, lon, out.lat, out.lon) < 5.0, "lags {} m", meters_between(lat, lon, out.lat, out.lon));
        let h = out.heading.expect("a heading while moving");
        assert!((h - 90.0).abs() < 20.0, "heading {h}");
        assert!(!out.still);
    }

    #[test]
    fn a_single_jump_is_dropped() {
        let mut s = Smoother::new();
        for i in 0..10 {
            s.update(raw(0.0, 0.0, i as f64, 5.0));
        }
        let out = s.update(raw(400.0, 0.0, 10.0, 5.0));
        assert!(out.rejected);
        assert!(meters_between(LAT, LON, out.lat, out.lon) < 5.0);
        let back = s.update(raw(0.0, 0.0, 11.0, 5.0));
        assert!(!back.rejected);
    }

    #[test]
    fn a_poor_report_is_dropped_and_a_real_jump_believed() {
        let mut s = Smoother::new();
        for i in 0..10 {
            s.update(raw(0.0, 0.0, i as f64, 5.0));
        }
        assert!(s.update(raw(60.0, 0.0, 10.0, 80.0)).rejected);
        // Three reports in a row far away: a real move (out of a tunnel).
        s.update(raw(2000.0, 0.0, 11.0, 5.0));
        s.update(raw(2000.0, 0.0, 12.0, 5.0));
        let out = s.update(raw(2000.0, 0.0, 13.0, 5.0));
        let (lat, lon) = at(2000.0, 0.0);
        assert!(meters_between(lat, lon, out.lat, out.lon) < 1.0);
    }

    #[test]
    fn a_long_silence_starts_again() {
        let mut s = Smoother::new();
        s.update(raw(0.0, 0.0, 0.0, 5.0));
        let out = s.update(raw(500.0, 0.0, 120.0, 5.0));
        assert!(!out.rejected);
        let (lat, lon) = at(500.0, 0.0);
        assert!(meters_between(lat, lon, out.lat, out.lon) < 1.0);
    }

    #[test]
    fn the_heading_stays_while_stopped() {
        let mut s = Smoother::new();
        for i in 0..20 {
            s.update(raw(2.0 * i as f64, 0.0, i as f64, 4.0));
        }
        let moving = s.last().unwrap().heading.unwrap();
        let mut out = s.last().unwrap();
        for i in 20..40 {
            out = s.update(raw(38.0 + noise(i) * 3.0, noise(i + 3) * 3.0, i as f64, 4.0));
        }
        let h = out.heading.unwrap();
        assert!((h - moving).abs() < 30.0 || (360.0 - (h - moving).abs()) < 30.0, "{moving} -> {h}");
    }

    #[test]
    fn a_car_turning_is_not_left_behind() {
        let mut s = Smoother::new();
        // North at 14 m/s for 20 s, then east; receiver speed and course given.
        let mut out = s.update(raw(0.0, 0.0, 0.0, 5.0));
        for i in 1..=30 {
            let t = i as f64;
            let (n, e, h) = if t <= 20.0 { (14.0 * t, 0.0, 0.0) } else { (280.0, 14.0 * (t - 20.0), 90.0) };
            let (lat, lon) = at(n + noise(i) * 3.0, e + noise(i + 50) * 3.0);
            out = s.update(Raw { lat, lon, accuracy: Some(5.0), speed: Some(14.0), heading: Some(h), t });
            if i >= 23 {
                let (tl, tn) = at(n, e);
                let off = meters_between(tl, tn, out.lat, out.lon);
                assert!(off < 15.0, "{off} m behind {i} s in");
            }
        }
        assert!((out.heading.unwrap() - 90.0).abs() < 5.0);
        assert!(!out.rejected);
    }
}
