//! Turn-by-turn guidance along a [`DirectionsRoute`]: where the traveller is
//! on the route, which maneuver comes next and how far it is, what is left,
//! whether they left the route, and which spoken line is due.
//!
//! Pure arithmetic, no I/O: the server keeps one [`Guide`] per traveller and
//! feeds it every position the window reports (`POST /api/navigate/progress`).

use serde::Serialize;

use crate::osm::DirectionsRoute;

const EARTH_M: f64 = 6_371_000.0;

pub fn meters_between(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = (lat2 - lat1).to_radians();
    let dl = (lon2 - lon1).to_radians();
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * EARTH_M * a.sqrt().min(1.0).asin()
}

pub fn bearing(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dl = (lon2 - lon1).to_radians();
    let y = dl.sin() * p2.cos();
    let x = p1.cos() * p2.sin() - p1.sin() * p2.cos() * dl.cos();
    (y.atan2(x).to_degrees() + 360.0) % 360.0
}

/// One position report.
#[derive(Debug, Clone, Copy, Default)]
pub struct Fix {
    pub lat: f64,
    pub lon: f64,
    /// Metres per second, when known.
    pub speed: Option<f64>,
    /// Horizontal error in metres, when known.
    pub accuracy: Option<f64>,
}

/// What the window draws after a report.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Progress {
    /// Index of the maneuver to make next.
    pub step_index: usize,
    /// Metres to that maneuver.
    pub to_maneuver_m: f64,
    pub remaining_m: f64,
    pub remaining_s: f64,
    /// The position snapped onto the route, `[lon, lat]`.
    pub snapped: [f64; 2],
    /// Direction of the route at the snapped point, degrees from north.
    pub route_bearing: f64,
    /// Metres between the position and the route.
    pub offset_m: f64,
    pub off_route: bool,
    pub arrived: bool,
    /// The line to say now, if one is due.
    pub speak: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cue {
    Far,
    Near,
    Now,
}

/// A route being followed.
#[derive(Debug, Clone)]
pub struct Guide {
    pub route: DirectionsRoute,
    cum: Vec<f64>,
    step_at: Vec<f64>,
    hint: usize,
    spoken_step: usize,
    spoken: Vec<Cue>,
    off_count: u32,
    started: bool,
}

impl Guide {
    pub fn new(route: DirectionsRoute) -> Self {
        let g = &route.geometry;
        let mut cum = vec![0.0; g.len()];
        for i in 1..g.len() {
            cum[i] = cum[i - 1] + meters_between(g[i - 1][1], g[i - 1][0], g[i][1], g[i][0]);
        }
        let last = cum.len().saturating_sub(1);
        let step_at = route.steps.iter().map(|s| cum.get(s.begin.min(last)).copied().unwrap_or(0.0)).collect();
        Self { route, cum, step_at, hint: 0, spoken_step: usize::MAX, spoken: Vec::new(), off_count: 0, started: false }
    }

    pub fn length(&self) -> f64 {
        self.cum.last().copied().unwrap_or(0.0)
    }

    /// Snap `fix` onto the polyline: `(segment, metres along, metres off, point)`.
    fn snap(&self, fix: &Fix) -> (usize, f64, f64, [f64; 2]) {
        let g = &self.route.geometry;
        if g.len() < 2 {
            let p = g.first().copied().unwrap_or([fix.lon, fix.lat]);
            return (0, 0.0, meters_between(fix.lat, fix.lon, p[1], p[0]), p);
        }
        let kx = fix.lat.to_radians().cos() * 111_320.0;
        let ky = 110_540.0;
        let scan = |from: usize, to: usize| {
            let mut best: Option<(usize, f64, f64, [f64; 2])> = None;
            for i in from..to.min(g.len() - 1) {
                let (ax, ay) = ((g[i][0] - fix.lon) * kx, (g[i][1] - fix.lat) * ky);
                let (bx, by) = ((g[i + 1][0] - fix.lon) * kx, (g[i + 1][1] - fix.lat) * ky);
                let (dx, dy) = (bx - ax, by - ay);
                let len2 = dx * dx + dy * dy;
                let t = if len2 > 0.0 { (-(ax * dx + ay * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let d = (ax + t * dx).hypot(ay + t * dy);
                if best.is_none_or(|b| d < b.2) {
                    let along = self.cum[i] + t * (self.cum[i + 1] - self.cum[i]);
                    let point = [g[i][0] + t * (g[i + 1][0] - g[i][0]), g[i][1] + t * (g[i + 1][1] - g[i][1])];
                    best = Some((i, along, d, point));
                }
            }
            best
        };
        let near = scan(self.hint.saturating_sub(3), self.hint + 40);
        match near {
            Some(b) if b.2 <= 40.0 => b,
            _ => {
                let all = scan(0, g.len() - 1).expect("two points at least");
                match near {
                    Some(b) if b.2 <= all.2 => b,
                    _ => all,
                }
            }
        }
    }

    /// Take one position report.
    pub fn update(&mut self, fix: Fix) -> Progress {
        let (seg, along, offset, snapped) = self.snap(&fix);
        let g = &self.route.geometry;
        let route_bearing = if g.len() >= 2 {
            let (a, b) = (g[seg], g[(seg + 1).min(g.len() - 1)]);
            bearing(a[1], a[0], b[1], b[0])
        } else {
            0.0
        };
        let length = self.length();
        let remaining_m = (length - along).max(0.0);
        let ratio = if length > 0.0 { remaining_m / length } else { 0.0 };
        let steps = &self.route.steps;
        let step_index = self
            .step_at
            .iter()
            .position(|&at| at > along + 3.0)
            .unwrap_or(steps.len().saturating_sub(1));
        let to_maneuver_m = self.step_at.get(step_index).map(|&at| (at - along).max(0.0)).unwrap_or(remaining_m);
        let tolerance = 45.0 + fix.accuracy.unwrap_or(0.0).clamp(0.0, 60.0);
        // Two reports in a row off the line before it counts: one jumpy fix is not a detour.
        if offset > tolerance {
            self.off_count += 1;
        } else {
            self.off_count = 0;
            self.hint = seg;
        }
        let off_route = self.off_count >= 2;
        let arrived = remaining_m < 25.0;
        let speak = if off_route { None } else { self.cue(step_index, to_maneuver_m, fix.speed, arrived) };
        Progress {
            step_index,
            to_maneuver_m,
            remaining_m,
            remaining_s: self.route.duration_s * ratio,
            snapped,
            route_bearing,
            offset_m: offset,
            off_route,
            arrived,
            speak,
        }
    }

    /// The spoken line due now: the first instruction once, then for each
    /// maneuver one early cue, one close cue and one at the turn, each once.
    fn cue(&mut self, step_index: usize, to_maneuver: f64, speed: Option<f64>, arrived: bool) -> Option<String> {
        let steps = &self.route.steps;
        if !self.started {
            self.started = true;
            self.spoken_step = step_index;
            let first = steps.first()?;
            let line = first.verbal.clone().unwrap_or_else(|| first.instruction.clone());
            return (!line.is_empty()).then_some(line);
        }
        if step_index != self.spoken_step {
            self.spoken_step = step_index;
            self.spoken.clear();
        }
        let step = steps.get(step_index)?;
        let v = speed.filter(|s| s.is_finite() && *s > 0.5).unwrap_or(8.0);
        let far = (v * 45.0).max(400.0);
        let near = (v * 15.0).max(120.0);
        let now = (v * 4.0).max(30.0);
        let due = if arrived || to_maneuver <= now {
            Cue::Now
        } else if to_maneuver <= near {
            Cue::Near
        } else if to_maneuver <= far && to_maneuver > near * 1.6 {
            Cue::Far
        } else {
            return None;
        };
        if self.spoken.contains(&due) || (due == Cue::Near && self.spoken.contains(&Cue::Now)) {
            return None;
        }
        self.spoken.push(due);
        let line = match due {
            Cue::Far => step.verbal_alert.clone().or_else(|| step.verbal.clone()),
            Cue::Near | Cue::Now => step.verbal.clone(),
        }
        .unwrap_or_else(|| step.instruction.clone());
        (!line.is_empty()).then_some(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osm::DirectionsStep;

    fn step(kind: &str, begin: usize, verbal: &str) -> DirectionsStep {
        DirectionsStep {
            kind: kind.into(),
            modifier: None,
            instruction: verbal.into(),
            verbal: Some(verbal.into()),
            verbal_alert: Some(format!("alert {verbal}")),
            post: None,
            street: None,
            distance_m: 0.0,
            duration_s: 0.0,
            begin,
            end: begin,
            exit: None,
            bearing_after: None,
        }
    }

    /// A straight line east along the equator, ~1.1 km per 0.01 degrees.
    fn route() -> DirectionsRoute {
        let geometry: Vec<[f64; 2]> = (0..=20).map(|i| [i as f64 * 0.001, 0.0]).collect();
        DirectionsRoute {
            distance_m: 2226.0,
            duration_s: 200.0,
            summary: String::new(),
            bbox: [0.0, 0.0, 0.02, 0.0],
            steps: vec![step("depart", 0, "Head east"), step("turn", 10, "Turn left"), step("arrive", 20, "Arrive")],
            geometry,
        }
    }

    #[test]
    fn follows_and_counts_down() {
        let mut g = Guide::new(route());
        let p = g.update(Fix { lat: 0.0, lon: 0.0005, ..Default::default() });
        assert_eq!(p.step_index, 1);
        assert_eq!(p.speak.as_deref(), Some("Head east"));
        assert!((p.to_maneuver_m - 1057.0).abs() < 5.0, "{}", p.to_maneuver_m);
        assert!(!p.off_route && !p.arrived);
        let p = g.update(Fix { lat: 0.00005, lon: 0.0065, speed: Some(10.0), ..Default::default() });
        assert_eq!(p.speak.as_deref(), Some("alert Turn left"));
        let p = g.update(Fix { lat: 0.0, lon: 0.0095, speed: Some(10.0), ..Default::default() });
        assert_eq!(p.speak.as_deref(), Some("Turn left"));
        assert!(g.update(Fix { lat: 0.0, lon: 0.0096, speed: Some(10.0), ..Default::default() }).speak.is_none());
    }

    #[test]
    fn off_route_needs_two_reports() {
        let mut g = Guide::new(route());
        g.update(Fix { lat: 0.0, lon: 0.001, ..Default::default() });
        assert!(!g.update(Fix { lat: 0.002, lon: 0.002, ..Default::default() }).off_route);
        assert!(g.update(Fix { lat: 0.002, lon: 0.0021, ..Default::default() }).off_route);
        assert!(!g.update(Fix { lat: 0.0, lon: 0.003, ..Default::default() }).off_route);
    }

    #[test]
    fn arrives_at_the_end() {
        let mut g = Guide::new(route());
        let p = g.update(Fix { lat: 0.0, lon: 0.0199, ..Default::default() });
        assert!(p.arrived);
        assert_eq!(p.step_index, 2);
    }
}
