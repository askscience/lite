//! OpenStreetMap client — Nominatim geocoding, Valhalla/OSRM routing,
//! Overpass POI. Shared by the core services and the traveler plugin so the
//! two cannot drift. Copied from LiteAura's `crates/shiny-osm`; here Nominatim's
//! one request a second is waited for before a request, not after its answer.

use serde::{Deserialize, Serialize};
use lite_compat::errors::AppError;

mod directions;
pub mod guidance;
pub mod smooth;
pub use directions::{
    decode_polyline6, osrm_maneuver, parse_osrm_route, parse_valhalla, parse_valhalla_trip,
    valhalla_body, valhalla_costing, valhalla_language, valhalla_maneuver, Avoid, Directions,
    DirectionsRequest, DirectionsRoute, DirectionsStep, Units,
};

#[derive(Clone)]
pub struct OsmClient {
    client: reqwest::Client,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeoPlace {
    pub display_name: String,
    pub lat: f64,
    pub lon: f64,
    pub category: Option<String>,
    pub place_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// One turn-by-turn step in the legacy route shape. The optional fields
/// mirror [`DirectionsStep`]; `begin`/`end` index the route `geometry`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RouteStep {
    pub distance: f64,
    pub duration: f64,
    pub instruction: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verbal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verbal_alert: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub street: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub begin: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearing_after: Option<f64>,
}

impl From<&DirectionsStep> for RouteStep {
    fn from(s: &DirectionsStep) -> Self {
        RouteStep {
            distance: s.distance_m,
            duration: s.duration_s,
            instruction: s.instruction.clone(),
            kind: Some(s.kind.clone()),
            modifier: s.modifier.clone(),
            verbal: s.verbal.clone(),
            verbal_alert: s.verbal_alert.clone(),
            post: s.post.clone(),
            street: s.street.clone(),
            begin: Some(s.begin),
            end: Some(s.end),
            exit: s.exit,
            bearing_after: s.bearing_after,
        }
    }
}

/// Legacy route shape (`GET /api/map/route`, navigation sessions).
/// `geometry` is `[lat, lon]`; `route_geometry` is the same points as
/// `[lon, lat]` (MapLibre/GeoJSON order).
#[derive(Debug, Clone, Serialize)]
pub struct RouteResult {
    pub total_distance_meters: f64,
    pub total_duration_seconds: f64,
    pub steps: Vec<RouteStep>,
    pub geometry: Vec<[f64; 2]>,
    pub route_geometry: Vec<[f64; 2]>,
    pub provider: String,
    pub instructions_lang: String,
}

impl RouteResult {
    /// The first route of a directions answer in the legacy shape.
    pub fn from_directions(d: &Directions) -> Option<Self> {
        let r = d.routes.first()?;
        Some(RouteResult {
            total_distance_meters: r.distance_m,
            total_duration_seconds: r.duration_s,
            steps: r.steps.iter().map(RouteStep::from).collect(),
            geometry: r.geometry.iter().map(|p| [p[1], p[0]]).collect(),
            route_geometry: r.geometry.clone(),
            provider: d.provider.clone(),
            instructions_lang: d.instructions_lang.clone(),
        })
    }
}

/// Waits for this process's next Nominatim slot: at most one request every
/// 1.1 seconds, as its usage policy asks.
async fn nominatim_turn() {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static NEXT: Mutex<Option<Instant>> = Mutex::new(None);
    let at = {
        let mut next = NEXT.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let at = next.map_or(now, |n| n.max(now));
        *next = Some(at + Duration::from_millis(1100));
        at
    };
    tokio::time::sleep_until(at.into()).await;
}

impl Default for OsmClient {
    fn default() -> Self {
        Self::new()
    }
}

impl OsmClient {
    /// Shared HTTP client (Overpass, Nominatim, OSRM, etc.).
    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    pub fn new() -> Self {
        Self {
            client: reqwest::Client::builder()
                .user_agent("Lite-Traveler/0.2")
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .unwrap_or_default(),
        }
    }

    pub async fn geocode(&self, query: &str, limit: Option<usize>) -> Result<Vec<GeoPlace>, AppError> {
        // Nominatim is a public, rate-limited service: never let a caller ask
        // it for an unbounded number of results.
        let limit = limit.unwrap_or(5).clamp(1, 20);
        let url = format!(
            "https://nominatim.openstreetmap.org/search?q={}&format=jsonv2&limit={}",
            lite_compat::services::percent_encode(query),
            limit
        );

        nominatim_turn().await;
        let resp = self.client.get(&url).send().await?;
        let data: Vec<serde_json::Value> = resp.json().await.map_err(|e| {
            AppError::Internal(format!("Failed to parse geocode response: {}", e))
        })?;

        let places = data.into_iter().filter_map(parse_geo_place).collect();


        Ok(places)
    }

    /// Geocode biased toward the user's current position — picks the nearest relevant match.
    pub async fn geocode_near(
        &self,
        query: &str,
        near_lat: f64,
        near_lon: f64,
        limit: Option<usize>,
    ) -> Result<GeoPlace, AppError> {
        let query = normalize_destination_query(query);
        if query.is_empty() {
            return Err(AppError::BadRequest("destination required".into()));
        }

        // Never forward an unbounded `limit` to Nominatim.
        let limit = limit.unwrap_or(8).clamp(1, 20);
        let url = format!(
            "https://nominatim.openstreetmap.org/search?q={}&format=jsonv2&limit={}&lat={}&lon={}",
            lite_compat::services::percent_encode(&query),
            limit,
            near_lat,
            near_lon,
        );

        nominatim_turn().await;
        let resp = self.client.get(&url).send().await?;
        let data: Vec<serde_json::Value> = resp.json().await.map_err(|e| {
            AppError::Internal(format!("Failed to parse geocode response: {}", e))
        })?;

        let mut places: Vec<GeoPlace> = data.into_iter().filter_map(parse_geo_place).collect();


        if places.is_empty() {
            return Err(AppError::BadRequest(format!(
                "Could not find \"{}\" on the map",
                query
            )));
        }

        let query_lower = query.to_lowercase();
        places.sort_by(|a, b| {
            score_place(a, &query_lower, near_lat, near_lon)
                .partial_cmp(&score_place(b, &query_lower, near_lat, near_lon))
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        Ok(places.remove(0))
    }

    pub async fn reverse_geocode(&self, lat: f64, lon: f64) -> Result<GeoPlace, AppError> {
        let url = format!(
            "https://nominatim.openstreetmap.org/reverse?lat={}&lon={}&format=jsonv2",
            lat, lon
        );

        nominatim_turn().await;
        let resp = self.client.get(&url).send().await?;
        let v: serde_json::Value = resp.json().await.map_err(|e| {
            AppError::Internal(format!("Failed to parse reverse geocode response: {}", e))
        })?;

        let place = GeoPlace {
            display_name: v
                .get("display_name")
                .and_then(|d| d.as_str())
                .unwrap_or("Unknown")
                .to_string(),
            lat,
            lon,
            category: v.get("category").and_then(|c| c.as_str().map(String::from)),
            place_type: v.get("type").and_then(|t| t.as_str().map(String::from)),
            name: v.get("name").and_then(|n| n.as_str().map(String::from)),
        };


        Ok(place)
    }

    /// Route in the legacy shape with English instructions (Valhalla, OSRM
    /// fallback for cars). See [`OsmClient::route_in`] for other languages.
    pub async fn route(
        &self,
        from_lat: f64,
        from_lon: f64,
        to_lat: f64,
        to_lon: f64,
        profile: &str,
    ) -> Result<RouteResult, AppError> {
        self.route_in(from_lat, from_lon, to_lat, to_lon, profile, "en").await
    }

    /// Route in the legacy shape, instructions in the UI language `lang`.
    pub async fn route_in(
        &self,
        from_lat: f64,
        from_lon: f64,
        to_lat: f64,
        to_lon: f64,
        profile: &str,
        lang: &str,
    ) -> Result<RouteResult, AppError> {
        let mut req = DirectionsRequest::new((from_lat, from_lon), (to_lat, to_lon), profile);
        req.lang = lang.to_string();
        let directions = self.directions(&req).await?;
        RouteResult::from_directions(&directions)
            .ok_or_else(|| AppError::BadRequest("No route found".into()))
    }

    /// Named places near a point from Overpass, nearest first (at most 40).
    ///
    /// `amenity` is either an OSM `amenity` value (`cafe`, `fuel`) or a
    /// `key=value` tag among `amenity`, `tourism`, `shop`, `leisure` and
    /// `historic` (`tourism=museum`, `shop=supermarket`). Anything else is
    /// refused, so the value can never change the Overpass query.
    pub async fn nearby_poi(
        &self,
        lat: f64,
        lon: f64,
        radius: f64,
        amenity: Option<&str>,
    ) -> Result<Vec<GeoPlace>, AppError> {
        let filter = match amenity.map(str::trim).filter(|a| !a.is_empty()) {
            Some(a) => poi_filter(a).ok_or_else(|| AppError::BadRequest(format!("unknown place kind: {a}")))?,
            None => String::new(),
        };
        let radius = radius.clamp(50.0, 5000.0) as u64;
        let overpass_query = format!(
            "[out:json][timeout:15];nwr{filter}[name](around:{radius},{lat},{lon});out center 60;"
        );

        // The public servers often say they are busy (with a web page): the next
        // one is asked, then both once more after a pause.
        let mut found = Err(AppError::Internal("no Overpass server".into()));
        let servers = overpass_servers(std::env::var("LITE_OVERPASS").ok().as_deref());
        for (i, url) in servers.iter().chain(&servers).enumerate() {
            if i > 0 && i % servers.len() == 0 {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
            let ask = async {
                let resp = self.client.post(url).timeout(std::time::Duration::from_secs(12)).body(overpass_query.clone()).send().await?;
                resp.error_for_status()?.json::<serde_json::Value>().await
            };
            match ask.await {
                Ok(v) => {
                    found = Ok(v);
                    break;
                }
                Err(e) => found = Err(AppError::Internal(format!("Overpass: {e}"))),
            }
        }
        let data = found?;

        let mut places: Vec<(f64, GeoPlace)> = data["elements"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|el| {
                        let plat = el["lat"].as_f64().or_else(|| el["center"]["lat"].as_f64())?;
                        let plon = el["lon"].as_f64().or_else(|| el["center"]["lon"].as_f64())?;
                        let tags = &el["tags"];
                        let name = tags["name"].as_str()?.to_string();
                        let category = ["amenity", "tourism", "shop", "leisure", "historic"]
                            .iter()
                            .find_map(|k| tags[*k].as_str().map(String::from));
                        let street = [tags["addr:street"].as_str(), tags["addr:housenumber"].as_str()]
                            .into_iter()
                            .flatten()
                            .collect::<Vec<_>>()
                            .join(" ");
                        let display_name = if street.is_empty() { name.clone() } else { format!("{name}, {street}") };
                        let d = haversine_km(lat, lon, plat, plon);
                        Some((d, GeoPlace {
                            display_name,
                            lat: plat,
                            lon: plon,
                            category,
                            place_type: Some("poi".into()),
                            name: Some(name),
                        }))
                    })
                    .collect()
            })
            .unwrap_or_default();
        places.sort_by(|a, b| a.0.total_cmp(&b.0));
        places.truncate(40);
        Ok(places.into_iter().map(|(_, p)| p).collect())
    }
}


fn parse_geo_place(v: serde_json::Value) -> Option<GeoPlace> {
    Some(GeoPlace {
        display_name: v.get("display_name")?.as_str()?.to_string(),
        lat: v.get("lat")?.as_str()?.parse().ok()?,
        lon: v.get("lon")?.as_str()?.parse().ok()?,
        category: v.get("category").and_then(|c| c.as_str().map(String::from)),
        place_type: v.get("type").and_then(|t| t.as_str().map(String::from)),
        name: v.get("name").and_then(|n| n.as_str().map(String::from)),
    })
}

fn normalize_destination_query(raw: &str) -> String {
    let mut q = raw.trim().trim_matches('"').to_string();
    let lower = q.to_lowercase();
    const PREFIXES: &[&str] = &[
        "please drive me to ",
        "please take me to ",
        "please navigate to ",
        "drive me to ",
        "take me to ",
        "navigate me to ",
        "navigate to ",
        "directions to ",
        "go to ",
        "portami a ",
        "guidami a ",
        "guidami verso ",
        "naviga verso ",
        "naviga a ",
        "indicazioni per ",
        "voglio andare a ",
    ];
    for prefix in PREFIXES {
        if lower.starts_with(prefix) {
            q = q[prefix.len()..].trim().to_string();
            break;
        }
    }
    q.trim_end_matches(|c: char| c.is_ascii_punctuation()).trim().to_string()
}

/// Canonical OSRM routing profile for a user/model-supplied one: `car`
/// (also `driving`, `drive`, `auto`, `motorcar`), `bike` (`cycling`,
/// `bicycle`, `cycle`) or `foot` (`walking`, `walk`, `pedestrian`, `hiking`).
/// Missing or unknown values fall back to `car`.
pub fn route_profile(input: Option<&str>) -> &'static str {
    let p = input.unwrap_or("").trim().to_ascii_lowercase();
    match p.as_str() {
        "bike" | "cycling" | "bicycle" | "cycle" | "biking" => "bike",
        "foot" | "walking" | "walk" | "pedestrian" | "hiking" | "on foot" => "foot",
        _ => "car",
    }
}

pub fn place_label(place: &GeoPlace) -> String {
    place
        .name
        .clone()
        .or_else(|| {
            place
                .display_name
                .split(',')
                .next()
                .map(|s| s.trim().to_string())
        })
        .unwrap_or_else(|| place.display_name.clone())
}

pub fn haversine_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let r = 6371.0;
    let d_lat = (lat2 - lat1).to_radians();
    let d_lon = (lon2 - lon1).to_radians();
    let a = (d_lat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (d_lon / 2.0).sin().powi(2);
    2.0 * r * a.sqrt().asin()
}

/// Lower score = better match (distance-weighted, name/type bonuses).
fn score_place(place: &GeoPlace, query: &str, near_lat: f64, near_lon: f64) -> f64 {
    let dist = haversine_km(near_lat, near_lon, place.lat, place.lon);
    let label = place_label(place).to_lowercase();
    let full = place.display_name.to_lowercase();

    let mut score = dist;

    if label == query || full.starts_with(query) {
        score -= 80.0;
    } else if label.contains(query) || full.contains(query) {
        score -= 40.0;
    }

    match place.place_type.as_deref() {
        Some("city" | "town" | "village" | "municipality" | "administrative") => score -= 25.0,
        Some("suburb" | "neighbourhood") => score -= 10.0,
        _ => {}
    }

    if dist > 500.0 {
        score += 200.0;
    }

    score
}

#[cfg(test)]
mod tests {
    use super::{overpass_servers, route_profile, OVERPASS};

    #[test]
    fn asks_ones_own_overpass_server_when_set() {
        assert_eq!(overpass_servers(None), OVERPASS);
        assert_eq!(overpass_servers(Some(" , ")), OVERPASS);
        assert_eq!(overpass_servers(Some("http://a/api, http://b/api")), ["http://a/api", "http://b/api"]);
    }

    #[test]
    fn route_profile_is_canonical_and_never_raw() {
        assert_eq!(route_profile(None), "car");
        assert_eq!(route_profile(Some("driving")), "car");
        assert_eq!(route_profile(Some(" Cycling ")), "bike");
        assert_eq!(route_profile(Some("bicycle")), "bike");
        assert_eq!(route_profile(Some("walking")), "foot");
        assert_eq!(route_profile(Some("foot")), "foot");
        assert_eq!(route_profile(Some("car/../../x?y=1")), "car");
        assert_eq!(route_profile(Some("helicopter")), "car");
    }
}

/// Public Overpass servers, in the order they are asked.
const OVERPASS: [&str; 2] = ["https://overpass-api.de/api/interpreter", "https://overpass.kumi.systems/api/interpreter"];

/// The servers to ask: those of `LITE_OVERPASS` (addresses with commas between,
/// one's own server for example), else the public ones.
fn overpass_servers(own: Option<&str>) -> Vec<String> {
    let own: Vec<String> = own.unwrap_or("").split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
    if own.is_empty() { OVERPASS.map(String::from).to_vec() } else { own }
}

/// The Overpass tag filter for a place kind, or `None` when it is not one
/// of the allowed shapes (see [`OsmService::nearby_poi`]).
fn poi_filter(kind: &str) -> Option<String> {
    let ok = |v: &str| !v.is_empty() && v.len() <= 32 && v.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
    match kind.split_once('=') {
        Some((k, v)) if ["amenity", "tourism", "shop", "leisure", "historic"].contains(&k) && ok(v) => {
            Some(format!("[{k}={v}]"))
        }
        None if ok(kind) => Some(format!("[amenity={kind}]")),
        _ => None,
    }
}


#[cfg(test)]
mod poi_tests {
    use super::poi_filter;

    #[test]
    fn poi_filter_accepts_known_shapes_only() {
        assert_eq!(poi_filter("cafe").as_deref(), Some("[amenity=cafe]"));
        assert_eq!(poi_filter("tourism=museum").as_deref(), Some("[tourism=museum]"));
        assert!(poi_filter("cafe];node(1);out;").is_none());
        assert!(poi_filter("name=x").is_none());
        assert!(poi_filter("Cafe").is_none());
    }
}
