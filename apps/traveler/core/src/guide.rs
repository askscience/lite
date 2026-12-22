//! One navigation in progress (LiteAura's `services/guidance.rs`): the guide
//! along the route, fed with steadied positions, and the detour: off the route
//! for two reports it asks for a new one from where the traveller is, at most
//! every 8 seconds. No I/O: [`Session::update`] says when a route is wanted
//! and [`Session::rerouted`] takes it.

use std::time::{Duration, Instant};

use crate::osm::guidance::{Fix, Guide, Progress};
use crate::osm::smooth::Steady;
use crate::osm::{Avoid, DirectionsRequest, DirectionsRoute, Units};

const REROUTE_EVERY: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, PartialEq)]
pub struct Destination {
    pub lat: f64,
    pub lon: f64,
    pub name: String,
}

pub struct Session {
    guide: Guide,
    pub destination: Destination,
    pub profile: String,
    pub lang: String,
    pub avoid: Avoid,
    pub units: Units,
    pub progress: Option<Progress>,
    pub rerouting: bool,
    last_reroute: Option<Instant>,
    last_fix: Fix,
}

/// Where to draw the traveller: on the route while on it (turned with the
/// road), else the steady position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Puck {
    pub lat: f64,
    pub lon: f64,
    pub heading: Option<f64>,
    pub speed: f64,
    pub still: bool,
}

/// Snapped onto the route until the guide says the traveller left it (two
/// reports far off), so one stray report never pulls the puck off the road.
pub fn puck(p: &Progress, steady: &Steady) -> Puck {
    if p.off_route {
        return free_puck(steady);
    }
    let heading = if steady.still { steady.heading.or(Some(p.route_bearing)) } else { Some(p.route_bearing) };
    Puck { lat: p.snapped[1], lon: p.snapped[0], heading, speed: steady.speed, still: steady.still }
}

/// The steady position as a puck, outside navigation.
pub fn free_puck(s: &Steady) -> Puck {
    Puck { lat: s.lat, lon: s.lon, heading: s.heading, speed: s.speed, still: s.still }
}

impl Session {
    pub fn new(route: DirectionsRoute, destination: Destination, profile: &str, lang: &str, avoid: Avoid, units: Units) -> Session {
        Session {
            guide: Guide::new(route),
            destination,
            profile: profile.into(),
            lang: lang.into(),
            avoid,
            units,
            progress: None,
            rerouting: false,
            last_reroute: None,
            last_fix: Fix::default(),
        }
    }

    pub fn route(&self) -> &DirectionsRoute {
        &self.guide.route
    }

    /// Takes a steadied position (`accuracy` is the raw report's, which says
    /// how far off the route is too far). Returns where to draw the traveller
    /// and, after a detour, the route to ask for.
    pub fn update(&mut self, steady: &Steady, accuracy: Option<f64>, now: Instant) -> (Puck, Option<DirectionsRequest>) {
        self.last_fix = Fix { lat: steady.lat, lon: steady.lon, speed: Some(steady.speed), accuracy };
        let p = self.guide.update(self.last_fix);
        let at = puck(&p, steady);
        let due = p.off_route && !p.arrived && self.last_reroute.is_none_or(|t| now.duration_since(t) >= REROUTE_EVERY);
        self.rerouting = p.off_route;
        self.progress = Some(p);
        if !due {
            return (at, None);
        }
        self.last_reroute = Some(now);
        let mut req = DirectionsRequest::new((steady.lat, steady.lon), (self.destination.lat, self.destination.lon), &self.profile);
        req.lang = self.lang.clone();
        req.avoid = self.avoid;
        req.units = self.units;
        (at, Some(req))
    }

    /// The new route after a detour.
    pub fn rerouted(&mut self, route: DirectionsRoute) {
        self.guide = Guide::new(route);
        self.rerouting = false;
        self.progress = Some(self.guide.update(self.last_fix));
    }

    /// The line to say now, once.
    pub fn take_speech(&mut self) -> Option<String> {
        self.progress.as_mut().and_then(|p| p.speak.take())
    }

    pub fn arrived(&self) -> bool {
        self.progress.as_ref().is_some_and(|p| p.arrived)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osm::DirectionsStep;

    fn route() -> DirectionsRoute {
        let step = |kind: &str, begin: usize, end: usize| DirectionsStep {
            kind: kind.into(),
            modifier: None,
            instruction: format!("{kind}!"),
            verbal: None,
            verbal_alert: None,
            post: None,
            street: None,
            distance_m: 1000.0,
            duration_s: 60.0,
            begin,
            end,
            exit: None,
            bearing_after: None,
        };
        DirectionsRoute {
            distance_m: 2220.0,
            duration_s: 120.0,
            summary: String::new(),
            geometry: vec![[9.0, 45.0], [9.0, 45.01], [9.0, 45.02]],
            bbox: [9.0, 45.0, 9.0, 45.02],
            steps: vec![step("depart", 0, 2), step("arrive", 2, 2)],
        }
    }

    fn steady(lat: f64, lon: f64) -> Steady {
        Steady { lat, lon, accuracy: 5.0, speed: 10.0, heading: None, still: false, rejected: false }
    }

    #[test]
    fn follows_the_route_and_asks_for_a_new_one_after_a_detour() {
        let dest = Destination { lat: 45.02, lon: 9.0, name: "Lago".into() };
        let mut s = Session::new(route(), dest, "car", "it", Avoid { tolls: true, ..Default::default() }, Units::Kilometers);
        let t = Instant::now();
        let (p, r) = s.update(&steady(45.005, 9.0001), None, t);
        assert!(r.is_none() && (p.lon - 9.0).abs() < 1e-6, "on the road");
        assert_eq!(s.take_speech().as_deref(), Some("depart!"));
        assert_eq!(s.take_speech(), None);
        // One stray report is not a detour, two are.
        assert!(s.update(&steady(45.006, 9.01), None, t).1.is_none());
        let (p, r) = s.update(&steady(45.007, 9.01), None, t);
        let r = r.expect("a new route is wanted");
        assert!(p.lon == 9.01 && s.rerouting && r.avoid.tolls && r.lang == "it" && r.to == (45.02, 9.0));
        assert!(s.update(&steady(45.007, 9.01), None, t + Duration::from_secs(2)).1.is_none(), "not every second");
        assert!(s.update(&steady(45.007, 9.01), None, t + Duration::from_secs(9)).1.is_some());
        let mut new = route();
        new.geometry.insert(0, [9.01, 45.007]);
        s.rerouted(new);
        assert!(!s.rerouting && !s.progress.as_ref().unwrap().off_route);
        s.update(&steady(45.02, 9.0), None, t);
        assert!(s.arrived());
    }
}
