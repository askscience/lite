//! Turn-by-turn directions: Valhalla (public FOSSGIS server) first, with the
//! OSRM demo server as a car-only fallback.
//!
//! Valhalla answers with translated instructions (`directions_options.language`)
//! and a polyline6 shape per leg; this module normalises both providers into
//! one [`Directions`] shape the traveler UI and the navigation sessions share.

use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use lite_compat::errors::AppError;
use tokio::sync::Semaphore;

use crate::osm::OsmClient;

const VALHALLA_URL: &str = "https://valhalla1.openstreetmap.de/route";
const OSRM_URL: &str = "https://router.project-osrm.org/route/v1/driving";
const USER_AGENT: &str = concat!("Lite-Traveler/", env!("CARGO_PKG_VERSION"));
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// The public routers are shared, fair-use services: never more than two
/// requests in flight from this process.
fn routing_slots() -> &'static Semaphore {
    static SLOTS: OnceLock<Semaphore> = OnceLock::new();
    SLOTS.get_or_init(|| Semaphore::new(2))
}

/// Roads the caller wants to avoid.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Avoid {
    pub tolls: bool,
    pub highways: bool,
    pub ferries: bool,
}

impl Avoid {
    /// Parse a comma list such as `tolls,ferries`; unknown words are ignored.
    pub fn parse(list: &str) -> Self {
        let mut avoid = Avoid::default();
        for word in list.split(',').map(|w| w.trim().to_ascii_lowercase()) {
            match word.as_str() {
                "tolls" | "toll" => avoid.tolls = true,
                "highways" | "highway" | "motorways" | "motorway" => avoid.highways = true,
                "ferries" | "ferry" => avoid.ferries = true,
                _ => {}
            }
        }
        avoid
    }
}

/// Distance unit for the spoken/written instructions (`distance_m` stays metres).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Units {
    #[default]
    Kilometers,
    Miles,
}

impl Units {
    pub fn parse(s: Option<&str>) -> Self {
        match s.unwrap_or("").trim().to_ascii_lowercase().as_str() {
            "miles" | "mi" | "imperial" => Units::Miles,
            _ => Units::Kilometers,
        }
    }

    fn valhalla(self) -> &'static str {
        match self {
            Units::Kilometers => "kilometers",
            Units::Miles => "miles",
        }
    }

    fn metres_per_unit(self) -> f64 {
        match self {
            Units::Kilometers => 1000.0,
            Units::Miles => 1609.344,
        }
    }
}

/// One directions request. Points are `(lat, lon)`.
#[derive(Debug, Clone)]
pub struct DirectionsRequest {
    pub from: (f64, f64),
    pub to: (f64, f64),
    pub via: Vec<(f64, f64)>,
    /// Canonical profile: `car`, `bike` or `foot` (see [`crate::osm::route_profile`]).
    pub profile: &'static str,
    /// UI language code (`it`, `de`, ...).
    pub lang: String,
    /// Extra alternative routes, 0..=2 (only honoured without `via`).
    pub alternatives: u8,
    pub avoid: Avoid,
    pub units: Units,
}

impl DirectionsRequest {
    pub fn new(from: (f64, f64), to: (f64, f64), profile: &str) -> Self {
        Self {
            from,
            to,
            via: Vec::new(),
            profile: crate::osm::route_profile(Some(profile)),
            lang: "en".into(),
            alternatives: 0,
            avoid: Avoid::default(),
            units: Units::Kilometers,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DirectionsStep {
    pub kind: String,
    pub modifier: Option<String>,
    pub instruction: String,
    pub verbal: Option<String>,
    pub verbal_alert: Option<String>,
    pub post: Option<String>,
    pub street: Option<String>,
    pub distance_m: f64,
    pub duration_s: f64,
    /// Index into the route `geometry` where the maneuver happens.
    pub begin: usize,
    /// Index into the route `geometry` where this step's road ends.
    pub end: usize,
    pub exit: Option<u32>,
    pub bearing_after: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DirectionsRoute {
    pub distance_m: f64,
    pub duration_s: f64,
    pub summary: String,
    /// `[lon, lat]` points of the whole route, every leg concatenated.
    pub geometry: Vec<[f64; 2]>,
    /// `[min_lon, min_lat, max_lon, max_lat]`.
    pub bbox: [f64; 4],
    pub steps: Vec<DirectionsStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Directions {
    /// `valhalla` or `osrm` (OSRM steps carry an empty `instruction`).
    pub provider: String,
    pub profile: String,
    /// UI language the instructions are written in (`en` when Valhalla has
    /// no locale for the requested one).
    pub instructions_lang: String,
    pub routes: Vec<DirectionsRoute>,
}

/// Valhalla locale for a UI language code, plus the UI code the instructions
/// will actually be in. Languages Valhalla does not translate (lv, lt, hr,
/// ga, mt, anything unknown) fall back to American English.
pub fn valhalla_language(ui: &str) -> (&'static str, &'static str) {
    let code = ui.trim().to_ascii_lowercase();
    let code = code.split(['-', '_']).next().unwrap_or("");
    match code {
        "it" => ("it-IT", "it"),
        "de" => ("de-DE", "de"),
        "fr" => ("fr-FR", "fr"),
        "es" => ("es-ES", "es"),
        "pt" => ("pt-PT", "pt"),
        "nl" => ("nl-NL", "nl"),
        "sv" => ("sv-SE", "sv"),
        "da" => ("da-DK", "da"),
        "fi" => ("fi-FI", "fi"),
        "et" => ("et-EE", "et"),
        "pl" => ("pl-PL", "pl"),
        "cs" => ("cs-CZ", "cs"),
        "sk" => ("sk-SK", "sk"),
        "sl" => ("sl-SI", "sl"),
        "hu" => ("hu-HU", "hu"),
        "ro" => ("ro-RO", "ro"),
        "bg" => ("bg-BG", "bg"),
        "el" => ("el-GR", "el"),
        "ru" => ("ru-RU", "ru"),
        "uk" => ("uk-UA", "uk"),
        _ => ("en-US", "en"),
    }
}

/// Valhalla costing model for a canonical profile.
pub fn valhalla_costing(profile: &str) -> &'static str {
    match profile {
        "bike" => "bicycle",
        "foot" => "pedestrian",
        _ => "auto",
    }
}

/// Decode a Google encoded polyline with 6 decimal places (Valhalla's
/// `shape`) into `[lon, lat]` points. A truncated string stops at the last
/// complete point.
pub fn decode_polyline6(encoded: &str) -> Vec<[f64; 2]> {
    let bytes = encoded.as_bytes();
    let mut points = Vec::with_capacity(bytes.len() / 4);
    let (mut i, mut lat, mut lon) = (0usize, 0i64, 0i64);

    fn next(bytes: &[u8], i: &mut usize) -> Option<i64> {
        let (mut result, mut shift) = (0i64, 0u32);
        loop {
            let b = *bytes.get(*i)? as i64 - 63;
            *i += 1;
            if !(0..64).contains(&b) || shift > 60 {
                return None;
            }
            result |= (b & 0x1f) << shift;
            shift += 5;
            if b < 0x20 {
                break;
            }
        }
        Some(if result & 1 != 0 { !(result >> 1) } else { result >> 1 })
    }

    while i < bytes.len() {
        let Some(dlat) = next(bytes, &mut i) else { break };
        let Some(dlon) = next(bytes, &mut i) else { break };
        lat += dlat;
        lon += dlon;
        points.push([lon as f64 / 1e6, lat as f64 / 1e6]);
    }
    points
}

/// Normalised `(kind, modifier)` for a Valhalla maneuver `type`.
pub fn valhalla_maneuver(kind: i64) -> (&'static str, Option<&'static str>) {
    const L: Option<&str> = Some("left");
    const R: Option<&str> = Some("right");
    const S: Option<&str> = Some("straight");
    match kind {
        1 => ("depart", None),
        2 => ("depart", R),
        3 => ("depart", L),
        4 => ("arrive", None),
        5 => ("arrive", R),
        6 => ("arrive", L),
        7 | 8 => ("continue", S),
        9 => ("slight", R),
        10 => ("turn", R),
        11 => ("sharp", R),
        12 => ("uturn", R),
        13 => ("uturn", L),
        14 => ("sharp", L),
        15 => ("turn", L),
        16 => ("slight", L),
        17 => ("ramp", S),
        18 | 20 => ("ramp", R),
        19 | 21 => ("ramp", L),
        22 => ("stay", S),
        23 => ("stay", R),
        24 => ("stay", L),
        25 => ("merge", S),
        37 => ("merge", R),
        38 => ("merge", L),
        26 | 27 => ("roundabout", None),
        28 | 29 => ("ferry", None),
        // 0 none, 30-36 transit, 39-43 elevator/steps/escalator/building.
        _ => ("continue", S),
    }
}

/// Normalised `(kind, modifier)` for an OSRM maneuver `type` + `modifier`.
pub fn osrm_maneuver(kind: &str, modifier: Option<&str>) -> (&'static str, Option<&'static str>) {
    let m = modifier.unwrap_or("");
    let side = if m.contains("left") {
        Some("left")
    } else if m.contains("right") {
        Some("right")
    } else if m == "straight" {
        Some("straight")
    } else {
        None
    };
    match kind {
        "depart" => ("depart", side.filter(|s| *s != "straight")),
        "arrive" => ("arrive", side.filter(|s| *s != "straight")),
        "roundabout" | "rotary" | "roundabout turn" | "exit roundabout" | "exit rotary" => {
            ("roundabout", None)
        }
        "merge" => ("merge", side),
        "on ramp" | "off ramp" => ("ramp", side),
        "fork" => ("fork", side),
        _ if m == "uturn" => ("uturn", Some("left")),
        "turn" | "end of road" | "continue" | "new name" | "notification" | "use lane" => {
            match (m.starts_with("sharp"), m.starts_with("slight"), side) {
                (true, _, s) => ("sharp", s),
                (_, true, s) => ("slight", s),
                (_, _, Some("straight")) | (_, _, None) => ("continue", Some("straight")),
                (_, _, s) if kind == "turn" || kind == "end of road" => ("turn", s),
                // A bare "continue left" bends with the road.
                (_, _, s) => ("slight", s),
            }
        }
        _ => ("continue", side),
    }
}

fn bbox(points: &[[f64; 2]]) -> [f64; 4] {
    let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for p in points {
        b[0] = b[0].min(p[0]);
        b[1] = b[1].min(p[1]);
        b[2] = b[2].max(p[0]);
        b[3] = b[3].max(p[1]);
    }
    if points.is_empty() {
        [0.0; 4]
    } else {
        b
    }
}

/// Append a leg's points to the route geometry and return the index offset
/// for the leg's own shape indices. Legs share their joint point, so the
/// first point of every leg after the first is dropped.
fn append_leg(geometry: &mut Vec<[f64; 2]>, leg: &[[f64; 2]]) -> usize {
    if geometry.is_empty() {
        geometry.extend_from_slice(leg);
        0
    } else {
        let offset = geometry.len() - 1;
        geometry.extend(leg.iter().skip(1));
        offset
    }
}

/// "Via Roma, Corso Italia": the two streets with the most distance, in
/// driving order.
fn summarise(steps: &[DirectionsStep]) -> String {
    let mut streets: Vec<(String, f64, usize)> = Vec::new();
    for (i, s) in steps.iter().enumerate() {
        let Some(name) = s.street.as_deref().filter(|n| !n.is_empty()) else { continue };
        match streets.iter_mut().find(|(n, _, _)| n == name) {
            Some(entry) => entry.1 += s.distance_m,
            None => streets.push((name.to_string(), s.distance_m, i)),
        }
    }
    streets.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    streets.truncate(2);
    streets.sort_by_key(|s| s.2);
    streets.into_iter().map(|s| s.0).collect::<Vec<_>>().join(", ")
}

fn opt_str(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(String::from)
}

/// Normalise one Valhalla `trip` object.
pub fn parse_valhalla_trip(trip: &Value, units: Units) -> Result<DirectionsRoute, AppError> {
    let per_unit = units.metres_per_unit();
    let legs = trip["legs"]
        .as_array()
        .filter(|l| !l.is_empty())
        .ok_or_else(|| AppError::BadRequest("No route found".into()))?;

    let mut geometry: Vec<[f64; 2]> = Vec::new();
    let mut steps = Vec::new();
    for leg in legs {
        let shape = decode_polyline6(leg["shape"].as_str().unwrap_or(""));
        let offset = append_leg(&mut geometry, &shape);
        for m in leg["maneuvers"].as_array().into_iter().flatten() {
            let (kind, modifier) = valhalla_maneuver(m["type"].as_i64().unwrap_or(0));
            let street = m["street_names"]
                .get(0)
                .or_else(|| m["begin_street_names"].get(0))
                .and_then(opt_str);
            steps.push(DirectionsStep {
                kind: kind.into(),
                modifier: modifier.map(String::from),
                instruction: m["instruction"].as_str().unwrap_or("").to_string(),
                verbal: opt_str(&m["verbal_pre_transition_instruction"]),
                verbal_alert: opt_str(&m["verbal_transition_alert_instruction"]),
                post: opt_str(&m["verbal_post_transition_instruction"]),
                street,
                distance_m: m["length"].as_f64().unwrap_or(0.0) * per_unit,
                duration_s: m["time"].as_f64().unwrap_or(0.0),
                begin: offset + m["begin_shape_index"].as_u64().unwrap_or(0) as usize,
                end: offset + m["end_shape_index"].as_u64().unwrap_or(0) as usize,
                exit: m["roundabout_exit_count"].as_u64().map(|n| n as u32),
                bearing_after: m["bearing_after"].as_f64(),
            });
        }
    }
    if geometry.len() < 2 {
        return Err(AppError::BadRequest("Routing returned empty geometry".into()));
    }
    // Clamp indices so a malformed answer can never point past the geometry.
    let last = geometry.len() - 1;
    for s in &mut steps {
        s.begin = s.begin.min(last);
        s.end = s.end.min(last).max(s.begin);
    }

    Ok(DirectionsRoute {
        distance_m: trip["summary"]["length"].as_f64().unwrap_or(0.0) * per_unit,
        duration_s: trip["summary"]["time"].as_f64().unwrap_or(0.0),
        summary: summarise(&steps),
        bbox: bbox(&geometry),
        geometry,
        steps,
    })
}

/// Normalise a whole Valhalla `/route` answer (main trip + `alternates`).
pub fn parse_valhalla(data: &Value, profile: &str, lang: &str, units: Units) -> Result<Directions, AppError> {
    if let Some(err) = data["error"].as_str() {
        return Err(AppError::BadRequest(format!("Routing failed: {err}")));
    }
    let mut routes = vec![parse_valhalla_trip(&data["trip"], units)?];
    for alt in data["alternates"].as_array().into_iter().flatten() {
        if let Ok(route) = parse_valhalla_trip(&alt["trip"], units) {
            routes.push(route);
        }
    }
    Ok(Directions {
        provider: "valhalla".into(),
        profile: profile.into(),
        instructions_lang: valhalla_language(lang).1.into(),
        routes,
    })
}

/// Valhalla `/route` body for a request.
pub fn valhalla_body(req: &DirectionsRequest) -> Value {
    let mut locations = vec![json!({ "lat": req.from.0, "lon": req.from.1 })];
    for &(lat, lon) in &req.via {
        locations.push(json!({ "lat": lat, "lon": lon, "type": "break" }));
    }
    locations.push(json!({ "lat": req.to.0, "lon": req.to.1 }));

    let costing = valhalla_costing(req.profile);
    let mut options = serde_json::Map::new();
    if req.avoid.ferries {
        options.insert("use_ferry".into(), json!(0));
    }
    if costing == "auto" {
        if req.avoid.tolls {
            options.insert("use_tolls".into(), json!(0));
        }
        if req.avoid.highways {
            options.insert("use_highways".into(), json!(0));
        }
    }

    let mut body = json!({
        "locations": locations,
        "costing": costing,
        "units": req.units.valhalla(),
        "directions_options": {
            "language": valhalla_language(&req.lang).0,
            "units": req.units.valhalla(),
        },
    });
    if !options.is_empty() {
        body["costing_options"] = json!({ costing: Value::Object(options) });
    }
    // Valhalla only computes alternates between exactly two locations.
    let alternatives = req.alternatives.min(2);
    if alternatives > 0 && req.via.is_empty() {
        body["alternates"] = json!(alternatives);
    }
    body
}

/// Normalise one OSRM route (`steps=true&geometries=geojson`). The geometry
/// is rebuilt from the step geometries so step indices line up with it.
pub fn parse_osrm_route(route: &Value) -> Option<DirectionsRoute> {
    let mut geometry: Vec<[f64; 2]> = Vec::new();
    let mut steps = Vec::new();
    for leg in route["legs"].as_array()? {
        for s in leg["steps"].as_array().into_iter().flatten() {
            let coords: Vec<[f64; 2]> = s["geometry"]["coordinates"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| Some([c[0].as_f64()?, c[1].as_f64()?]))
                .collect();
            let begin = match (geometry.last(), coords.first()) {
                (Some(last), Some(first)) if last == first => {
                    geometry.extend(coords.iter().skip(1));
                    geometry.len() - coords.len()
                }
                _ => {
                    geometry.extend(coords.iter());
                    geometry.len().saturating_sub(coords.len())
                }
            };
            let end = geometry.len().saturating_sub(1).max(begin);
            let man = &s["maneuver"];
            let (kind, modifier) =
                osrm_maneuver(man["type"].as_str().unwrap_or(""), man["modifier"].as_str());
            steps.push(DirectionsStep {
                kind: kind.into(),
                modifier: modifier.map(String::from),
                instruction: String::new(),
                verbal: None,
                verbal_alert: None,
                post: None,
                street: opt_str(&s["name"]),
                distance_m: s["distance"].as_f64().unwrap_or(0.0),
                duration_s: s["duration"].as_f64().unwrap_or(0.0),
                begin,
                end,
                exit: man["exit"].as_u64().map(|n| n as u32),
                bearing_after: man["bearing_after"].as_f64(),
            });
        }
    }
    if geometry.len() < 2 {
        return None;
    }
    Some(DirectionsRoute {
        distance_m: route["distance"].as_f64().unwrap_or(0.0),
        duration_s: route["duration"].as_f64().unwrap_or(0.0),
        summary: summarise(&steps),
        bbox: bbox(&geometry),
        geometry,
        steps,
    })
}

fn map_send_error(e: reqwest::Error) -> AppError {
    if e.is_connect() {
        AppError::BadRequest("Directions service unreachable. Check your internet connection.".into())
    } else if e.is_timeout() {
        AppError::BadRequest("Route planning timed out. Try again.".into())
    } else {
        AppError::Http(e)
    }
}

impl OsmClient {
    /// Directions from Valhalla; for `car`, OSRM answers when Valhalla fails.
    /// Routes come fastest first, so the first one is the one to suggest.
    pub async fn directions(&self, req: &DirectionsRequest) -> Result<Directions, AppError> {
        let mut d = self.directions_unsorted(req).await?;
        d.routes.sort_by(|a, b| a.duration_s.total_cmp(&b.duration_s));
        Ok(d)
    }

    async fn directions_unsorted(&self, req: &DirectionsRequest) -> Result<Directions, AppError> {
        match self.valhalla(req).await {
            Ok(d) => Ok(d),
            Err(err) if req.profile == "car" => {
                eprintln!("valhalla directions failed ({err}); falling back to OSRM");
                self.osrm_directions(req).await.map_err(|osrm_err| {
                    eprintln!("OSRM fallback failed too: {osrm_err}");
                    err
                })
            }
            Err(err) => Err(err),
        }
    }

    async fn valhalla(&self, req: &DirectionsRequest) -> Result<Directions, AppError> {
        let _slot = routing_slots()
            .acquire()
            .await
            .map_err(|_| AppError::Internal("routing closed".into()))?;
        let resp = self
            .client
            .post(VALHALLA_URL)
            .header(reqwest::header::USER_AGENT, USER_AGENT)
            .timeout(REQUEST_TIMEOUT)
            .json(&valhalla_body(req))
            .send()
            .await
            .map_err(map_send_error)?;
        let status = resp.status();
        let data: Value = resp
            .json()
            .await
            .map_err(|e| AppError::Internal(format!("Failed to parse Valhalla response: {e}")))?;
        if !status.is_success() {
            let msg = data["error"].as_str().unwrap_or("no route found between these points");
            return Err(AppError::BadRequest(format!("Routing failed: {msg}")));
        }
        parse_valhalla(&data, req.profile, &req.lang, req.units)
    }

    async fn osrm_directions(&self, req: &DirectionsRequest) -> Result<Directions, AppError> {
        let mut coords = vec![format!("{},{}", req.from.1, req.from.0)];
        coords.extend(req.via.iter().map(|(lat, lon)| format!("{lon},{lat}")));
        coords.push(format!("{},{}", req.to.1, req.to.0));
        let alternatives = if req.via.is_empty() { req.alternatives.min(2) } else { 0 };
        let url = format!(
            "{OSRM_URL}/{}?steps=true&geometries=geojson&overview=false&alternatives={}",
            coords.join(";"),
            if alternatives > 0 { alternatives.to_string() } else { "false".into() },
        );
        let _slot = routing_slots()
            .acquire()
            .await
            .map_err(|_| AppError::Internal("routing closed".into()))?;
        let resp = self
            .client
            .get(&url)
            .header(reqwest::header::USER_AGENT, USER_AGENT)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(map_send_error)?;
        if !resp.status().is_success() {
            return Err(AppError::BadRequest(format!(
                "Routing service returned HTTP {}",
                resp.status()
            )));
        }
        let data: Value = resp
            .json()
            .await
            .map_err(|e| AppError::Internal(format!("Failed to parse route response: {e}")))?;
        if data["code"].as_str() != Some("Ok") {
            let msg = data["message"].as_str().unwrap_or("no route found between these points");
            return Err(AppError::BadRequest(format!("Routing failed: {msg}")));
        }
        let routes: Vec<DirectionsRoute> = data["routes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(parse_osrm_route)
            .take(1 + alternatives as usize)
            .collect();
        if routes.is_empty() {
            return Err(AppError::BadRequest("No route found".into()));
        }
        Ok(Directions {
            provider: "osrm".into(),
            profile: req.profile.into(),
            instructions_lang: valhalla_language(&req.lang).1.into(),
            routes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("fixtures/valhalla_milan_two_legs.json");

    #[test]
    fn decodes_polyline6() {
        // Valhalla docs example shape (precision 6).
        let pts = decode_polyline6("_izlhA~rlgdF_{geC~ywl@_kwzCn`{nI");
        assert_eq!(pts.len(), 3);
        assert!((pts[0][0] - -120.2).abs() < 1e-9 && (pts[0][1] - 38.5).abs() < 1e-9);
        assert!((pts[1][0] - -120.95).abs() < 1e-9 && (pts[1][1] - 40.7).abs() < 1e-9);
        assert!((pts[2][0] - -126.453).abs() < 1e-9 && (pts[2][1] - 43.252).abs() < 1e-9);
        assert!(decode_polyline6("").is_empty());
        // Truncated input keeps the complete points only.
        assert_eq!(decode_polyline6("_izlhA~rlgdF_{ge").len(), 1);
    }

    #[test]
    fn maps_valhalla_maneuvers() {
        assert_eq!(valhalla_maneuver(1), ("depart", None));
        assert_eq!(valhalla_maneuver(6), ("arrive", Some("left")));
        assert_eq!(valhalla_maneuver(10), ("turn", Some("right")));
        assert_eq!(valhalla_maneuver(15), ("turn", Some("left")));
        assert_eq!(valhalla_maneuver(9), ("slight", Some("right")));
        assert_eq!(valhalla_maneuver(14), ("sharp", Some("left")));
        assert_eq!(valhalla_maneuver(13), ("uturn", Some("left")));
        assert_eq!(valhalla_maneuver(20), ("ramp", Some("right")));
        assert_eq!(valhalla_maneuver(24), ("stay", Some("left")));
        assert_eq!(valhalla_maneuver(26), ("roundabout", None));
        assert_eq!(valhalla_maneuver(28), ("ferry", None));
        assert_eq!(valhalla_maneuver(38), ("merge", Some("left")));
        assert_eq!(valhalla_maneuver(40), ("continue", Some("straight")));
    }

    #[test]
    fn maps_osrm_maneuvers() {
        assert_eq!(osrm_maneuver("turn", Some("right")), ("turn", Some("right")));
        assert_eq!(osrm_maneuver("turn", Some("slight left")), ("slight", Some("left")));
        assert_eq!(osrm_maneuver("turn", Some("sharp right")), ("sharp", Some("right")));
        assert_eq!(osrm_maneuver("turn", Some("uturn")), ("uturn", Some("left")));
        assert_eq!(osrm_maneuver("new name", Some("straight")), ("continue", Some("straight")));
        assert_eq!(osrm_maneuver("depart", None), ("depart", None));
        assert_eq!(osrm_maneuver("arrive", Some("right")), ("arrive", Some("right")));
        assert_eq!(osrm_maneuver("rotary", Some("right")), ("roundabout", None));
        assert_eq!(osrm_maneuver("off ramp", Some("slight right")), ("ramp", Some("right")));
        assert_eq!(osrm_maneuver("fork", Some("left")), ("fork", Some("left")));
        assert_eq!(osrm_maneuver("end of road", Some("left")), ("turn", Some("left")));
    }

    #[test]
    fn maps_languages() {
        assert_eq!(valhalla_language("it"), ("it-IT", "it"));
        assert_eq!(valhalla_language("PT-br"), ("pt-PT", "pt"));
        assert_eq!(valhalla_language("uk"), ("uk-UA", "uk"));
        assert_eq!(valhalla_language("el"), ("el-GR", "el"));
        for missing in ["lv", "lt", "hr", "ga", "mt", "", "xx"] {
            assert_eq!(valhalla_language(missing), ("en-US", "en"));
        }
    }

    #[test]
    fn builds_valhalla_body() {
        let mut req = DirectionsRequest::new((45.0, 9.0), (45.1, 9.1), "bicycle");
        req.lang = "de".into();
        req.alternatives = 5;
        req.avoid = Avoid::parse("tolls, ferries,highways,bogus");
        let body = valhalla_body(&req);
        assert_eq!(body["costing"], "bicycle");
        assert_eq!(body["directions_options"]["language"], "de-DE");
        assert_eq!(body["alternates"], 2);
        assert_eq!(body["costing_options"]["bicycle"], json!({ "use_ferry": 0 }));

        req.profile = "car";
        req.via = vec![(45.05, 9.05)];
        let body = valhalla_body(&req);
        assert_eq!(body["costing"], "auto");
        assert_eq!(body["locations"][1]["type"], "break");
        assert!(body.get("alternates").is_none());
        assert_eq!(
            body["costing_options"]["auto"],
            json!({ "use_ferry": 0, "use_tolls": 0, "use_highways": 0 })
        );
    }

    #[test]
    fn parses_recorded_two_leg_route() {
        let data: Value = serde_json::from_str(FIXTURE).unwrap();
        let d = parse_valhalla(&data, "car", "it", Units::Kilometers).unwrap();
        assert_eq!(d.provider, "valhalla");
        assert_eq!(d.instructions_lang, "it");
        assert_eq!(d.routes.len(), 1);
        let r = &d.routes[0];

        let leg0 = decode_polyline6(data["trip"]["legs"][0]["shape"].as_str().unwrap());
        let leg1 = decode_polyline6(data["trip"]["legs"][1]["shape"].as_str().unwrap());
        // Legs share their joint point: it appears once.
        assert_eq!(r.geometry.len(), leg0.len() + leg1.len() - 1);
        assert_eq!(r.geometry[leg0.len() - 1], leg1[0]);
        // Starts near the requested origin (45.4642, 9.19), [lon, lat] order.
        assert!((r.geometry[0][0] - 9.19).abs() < 0.002);
        assert!((r.geometry[0][1] - 45.4642).abs() < 0.002);

        let n0 = data["trip"]["legs"][0]["maneuvers"].as_array().unwrap().len();
        assert_eq!(r.steps[0].kind, "depart");
        assert_eq!(r.steps[n0 - 1].kind, "arrive");
        assert_eq!(r.steps[n0 - 1].end, leg0.len() - 1);
        // Second leg's steps are offset by the first leg's length minus one.
        assert_eq!(r.steps[n0].kind, "depart");
        assert_eq!(r.steps[n0].begin, leg0.len() - 1);
        let last = r.steps.last().unwrap();
        assert_eq!(last.kind, "arrive");
        assert_eq!(last.begin, r.geometry.len() - 1);
        assert!(r.steps.windows(2).all(|w| w[0].begin <= w[1].begin));

        let turn = &r.steps[1];
        assert_eq!((turn.kind.as_str(), turn.modifier.as_deref()), ("turn", Some("left")));
        assert!(turn.instruction.starts_with("Svolta a sinistra"));
        assert!(turn.verbal_alert.is_some() && turn.post.is_some());
        assert!(r.steps[0].verbal_alert.is_none());
        assert!((r.distance_m - data["trip"]["summary"]["length"].as_f64().unwrap() * 1000.0).abs() < 1e-6);
        assert!(!r.summary.is_empty());
        assert!(r.bbox[0] <= r.bbox[2] && r.bbox[1] <= r.bbox[3]);
    }

    #[test]
    fn reads_roundabout_exit_and_errors() {
        let data = json!({ "trip": { "summary": { "length": 1.0, "time": 60.0 }, "legs": [{
            "shape": "_izlhA~rlgdF_{geC~ywl@",
            "maneuvers": [
                { "type": 26, "instruction": "Enter", "roundabout_exit_count": 2,
                  "street_names": ["Ring"], "length": 0.2, "time": 10.0,
                  "begin_shape_index": 0, "end_shape_index": 9 },
            ]}]}});
        let d = parse_valhalla(&data, "car", "lv", Units::Miles).unwrap();
        assert_eq!(d.instructions_lang, "en");
        let s = &d.routes[0].steps[0];
        assert_eq!(s.exit, Some(2));
        assert_eq!(s.end, 1, "index clamped to the geometry");
        assert!((s.distance_m - 0.2 * 1609.344).abs() < 1e-9);

        let err = json!({ "error_code": 442, "error": "No path could be found for input" });
        assert!(parse_valhalla(&err, "car", "en", Units::Kilometers).is_err());
    }

    #[test]
    fn osrm_steps_line_up_with_geometry() {
        let route = json!({ "distance": 30.0, "duration": 5.0, "legs": [{ "steps": [
            { "name": "A", "distance": 20.0, "duration": 3.0,
              "maneuver": { "type": "depart", "bearing_after": 90 },
              "geometry": { "coordinates": [[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]] } },
            { "name": "B", "distance": 10.0, "duration": 2.0,
              "maneuver": { "type": "turn", "modifier": "left" },
              "geometry": { "coordinates": [[2.0, 0.0], [2.0, 1.0]] } },
            { "name": "B", "distance": 0.0, "duration": 0.0,
              "maneuver": { "type": "arrive" },
              "geometry": { "coordinates": [[2.0, 1.0], [2.0, 1.0]] } },
        ]}]});
        let r = parse_osrm_route(&route).unwrap();
        assert_eq!(r.geometry.len(), 5);
        assert_eq!((r.steps[0].begin, r.steps[0].end), (0, 2));
        assert_eq!((r.steps[1].begin, r.steps[1].end), (2, 3));
        assert_eq!(r.steps[1].kind, "turn");
        assert_eq!(r.steps[2].kind, "arrive");
        assert_eq!(r.steps[2].begin, 3);
        assert_eq!(r.summary, "A, B");
        assert_eq!(r.steps[0].instruction, "");
    }
}
