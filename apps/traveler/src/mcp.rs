//! `lite-traveler --mcp`: Traveler's tools for AI clients, over MCP on stdin
//! and stdout (docs/mcp.md). Ported from LiteAura's agent tools
//! (`plugins/traveler/src/tools`): the same names, parameters and result JSON,
//! on the window's database.
//!
//! LiteAura asked a local model for the diary's and the plan's prose; here the
//! caller is a model, so it passes the text (`content`, `narrative`,
//! `day_plans`, `guides`) and without it the tools write the plain facts.

use std::time::Duration;

use lite_compat::Db;
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_traveler_core::cards::{self, Artifact, ArtifactAction, ArtifactSection, Coordinates, PlanDay};
use lite_traveler_core::osm::{place_label, route_profile, GeoPlace, OsmClient};
use lite_traveler_core::store::{self, Point};
use lite_traveler_core::{diary, gps, plan};
use lite_ui::pinned;
use serde_json::{json, Value};

use crate::state::{open_db, Settings};
use crate::{APP, USER};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");
const PROFILE: &str = "car, bike or foot (default car).";

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Traveler");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// After a change: the window and its widgets read their data again.
fn refresh() {
    lite_core::bus::send(APP, "refresh");
    crate::notify_widgets();
}

fn db() -> Result<Db, ToolError> {
    open_db().ok_or_else(|| ToolError::new("the trips cannot be opened"))
}

/// Runs a question to the network on a runtime of its own.
fn wait<T>(f: impl std::future::Future<Output = Result<T, lite_compat::AppError>>) -> Result<T, ToolError> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| ToolError::new(e.to_string()))?;
    Ok(rt.block_on(f)?)
}

/// The user's position: gpsd now, else the one set by hand, else the last one
/// known.
fn here() -> Option<(f64, f64)> {
    let s = Settings::load();
    let manual = s.manual.map(|m| (m.lat, m.lon));
    if s.source == crate::state::Source::Manual {
        return manual;
    }
    gps::once(Duration::from_millis(1500)).map(|f| (f.lat, f.lon)).or(manual).or(s.last)
}

/// A pair of coordinates from the arguments, else the user's position.
fn spot(a: &Value, lat: &str, lon: &str) -> Result<(f64, f64), ToolError> {
    match (a.param_f64(lat), a.param_f64(lon)) {
        (Some(x), Some(y)) => valid(x, y),
        (None, None) => here().ok_or_else(|| ToolError::new(format!("{lat} and {lon} required: the user's position is not known (no GPS, none set by hand)"))),
        _ => Err(ToolError::new(format!("give both {lat} and {lon}"))),
    }
}

fn valid(lat: f64, lon: f64) -> Result<(f64, f64), ToolError> {
    if lat.abs() <= 90.0 && lon.abs() <= 180.0 {
        Ok((lat, lon))
    } else {
        Err(ToolError::new("latitude must be -90 to 90, longitude -180 to 180"))
    }
}

/// Stops of a day named from the map, and the entry written.
pub fn write_diary(date: &str, content: Option<&str>) -> Result<Value, ToolError> {
    let db = db()?;
    let osm = OsmClient::new();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| ToolError::new(e.to_string()))?;
    let mut offline = false;
    let (entry, stops, km) = diary::generate(&db, USER, date, content, |lat, lon| {
        if offline {
            return None;
        }
        match rt.block_on(osm.reverse_geocode(lat, lon)) {
            Ok(p) => Some(place_label(&p)).filter(|n| n != "Unknown"),
            Err(_) => {
                offline = true;
                None
            }
        }
    })?;
    Ok(json!({ "entry": entry, "stops": stops, "distance_km": (km * 10.0).round() / 10.0 }))
}

/// Saves cards and shows the first in an open window.
fn keep(list: &[Artifact]) -> Result<(), ToolError> {
    let db = db()?;
    // The first last, so it is the newest.
    for a in list.iter().rev() {
        store::save_card(&db, USER, a)?;
    }
    refresh();
    if let Some(a) = list.first() {
        lite_core::bus::send(APP, &format!("card {}", a.id));
    }
    Ok(())
}

fn trip_id() -> Value {
    json!({ "type": "object", "properties": { "trip_id": { "type": "string" } }, "required": ["trip_id"] })
}

fn near_schema(extra: Value) -> Value {
    let mut p = json!({ "lat": { "type": "number" }, "lon": { "type": "number" } });
    if let (Some(p), Some(e)) = (p.as_object_mut(), extra.as_object()) {
        p.extend(e.clone());
    }
    json!({ "type": "object", "properties": p })
}

fn sections_schema() -> Value {
    json!({ "type": "array", "items": { "type": "object", "properties": { "label": { "type": "string" }, "value": { "type": "string" } }, "required": ["label", "value"] } })
}

fn days_schema() -> Value {
    json!({ "type": "array", "items": { "type": "object", "properties": { "day": { "type": "integer" }, "title": { "type": "string" }, "items": { "type": "array", "items": { "type": "string" } } }, "required": ["day", "items"] } })
}

fn pins(a: &Value) -> Result<Value, ToolError> {
    lite_ui::i18n::load(APP, include_str!("../i18n/en.json"));
    pinned::tool(APP, a, &crate::tag_groups(), true).map_err(ToolError::new)
}

pub fn tools() -> Vec<Tool> {
    let limit = |d: i64| json!({ "type": "integer", "minimum": 1, "maximum": 200, "default": d });
    vec![
        Tool::new("pinned_tags", pins).title("Pinned tags").description(pinned::TOOL_ABOUT).schema(pinned::tool_schema()),
        Tool::new("create_trip", create_trip)
            .title("New trip")
            .description("Create a trip and start recording it, unless another one is active.")
            .aliases(&["new_trip"])
            .schema(json!({ "type": "object", "properties": { "name": { "type": "string" }, "description": { "type": "string" } }, "required": ["name"] })),
        Tool::new("list_trips", |_| Ok(json!({ "trips": store::trips(&db()?, USER)? }))).title("Trips").description("All trips, newest first.").schema(json!({ "type": "object", "properties": {} })).read_only(),
        Tool::new("get_trip", |a| Ok(json!({ "trip": store::trip(&db()?, USER, &a.require_str("trip_id")?)? }))).title("One trip").description("One trip by its id.").schema(trip_id()).read_only(),
        Tool::new("get_active_trip", |_| Ok(json!({ "trip": store::active_trip(&db()?, USER)? })))
            .title("Active trip")
            .description("The trip being recorded, or null.")
            .schema(json!({ "type": "object", "properties": {} }))
            .read_only(),
        Tool::new("start_trip", |a| {
            let trip = store::start_trip(&db()?, USER, &a.require_str("trip_id")?)?;
            refresh();
            Ok(json!({ "trip": trip }))
        })
        .title("Start a trip")
        .description("Start recording a trip. Fails while another one is active.")
        .schema(trip_id()),
        Tool::new("end_trip", end_trip).title("End a trip").description("End the active trip; also writes today's diary from its points.").schema(trip_id()).open_world(),
        Tool::new("trip_stats", |a| {
            let db = db()?;
            let trip = store::trip(&db, USER, &a.require_str("trip_id")?)?;
            let points = store::track(&db, &trip.id)?;
            Ok(json!({ "stats": store::trip_stats(&trip, &points, chrono::Utc::now().naive_utc()) }))
        })
        .title("Trip figures")
        .description("Distance, duration, points, average speed, first and last point; null where the trip has no data.")
        .schema(trip_id())
        .read_only(),
        Tool::new("submit_location", submit_location)
            .title("Store a position")
            .description("Store a GPS point, in the active trip unless trip_id says another. speed is in m/s.")
            .schema(json!({ "type": "object", "properties": {
                "latitude": { "type": "number" }, "longitude": { "type": "number" }, "altitude": { "type": "number" }, "speed": { "type": "number" },
                "heading": { "type": "number" }, "accuracy": { "type": "number" }, "trip_id": { "type": "string" }
            }, "required": ["latitude", "longitude"] })),
        Tool::new("list_locations", |a| {
            let rows = store::locations(&db()?, USER, a.param_str("trip_id").as_deref(), a.param_i64("limit").unwrap_or(50))?;
            Ok(json!({ "count": rows.len(), "locations": rows }))
        })
        .title("Stored positions")
        .description("Stored GPS points, newest first, of one trip or all. Times are UTC.")
        .schema(json!({ "type": "object", "properties": { "trip_id": { "type": "string" }, "limit": limit(50) } }))
        .read_only(),
        Tool::new("trip_route", |a| {
            let db = db()?;
            let trip = store::trip(&db, USER, &a.require_str("trip_id")?)?;
            let route: Vec<Value> = store::track(&db, &trip.id)?.iter().map(|l| json!({ "lat": l.latitude, "lon": l.longitude, "timestamp": l.timestamp, "speed": l.speed })).collect();
            Ok(json!({ "route": route }))
        })
        .title("Trip track")
        .description("A trip's points in order.")
        .schema(trip_id())
        .read_only(),
        Tool::new("map_search", |a| {
            let q = a.require_str("q")?;
            Ok(json!({ "places": wait(OsmClient::new().geocode(&q, a.param_u32("limit").map(|n| n as usize)))? }))
        })
        .title("Find a place")
        .description("Find a place or an address by name; gives its coordinates.")
        .schema(json!({ "type": "object", "properties": { "q": { "type": "string" }, "limit": { "type": "integer", "minimum": 1, "maximum": 20, "default": 5 } }, "required": ["q"] }))
        .read_only()
        .open_world(),
        Tool::new("map_reverse", |a| {
            let (lat, lon) = spot(a, "lat", "lon")?;
            Ok(json!({ "place": wait(OsmClient::new().reverse_geocode(lat, lon))? }))
        })
        .title("What is there")
        .description("The address at coordinates (default: where the user is).")
        .schema(near_schema(json!({})))
        .read_only()
        .open_world(),
        Tool::new("map_route", map_route)
            .title("Route")
            .description("A route with distance, time and steps. The geometry is thinned to 200 points.")
            .schema(json!({ "type": "object", "properties": {
                "to_lat": { "type": "number" }, "to_lon": { "type": "number" }, "from_lat": { "type": "number" }, "from_lon": { "type": "number" },
                "profile": { "type": "string", "description": PROFILE }
            }, "required": ["to_lat", "to_lon"] }))
            .read_only()
            .open_world(),
        Tool::new("map_poi", map_poi)
            .title("Places nearby")
            .description("Named places near a point, nearest first.")
            .schema(near_schema(json!({
                "amenity": { "type": "string", "description": "An OSM amenity (restaurant, cafe, fuel, pharmacy) or key=value among tourism, shop, leisure, historic (tourism=museum)." },
                "radius": { "type": "number", "description": "Metres, 50 to 5000.", "default": 1000 }
            })))
            .read_only()
            .open_world(),
        Tool::new("navigate_to", navigate_to)
            .title("Navigate")
            .description("Start turn-by-turn guidance in the Traveler window, to destination (a name) or to_lat and to_lon.")
            .aliases(&["navigate", "directions", "drive_to", "go_to", "start_navigation", "navigation", "start_navigator", "navigate-to"])
            .schema(json!({ "type": "object", "properties": {
                "destination": { "type": "string" }, "to_lat": { "type": "number" }, "to_lon": { "type": "number" }, "name": { "type": "string" },
                "from_lat": { "type": "number" }, "from_lon": { "type": "number" }, "profile": { "type": "string", "description": PROFILE }
            } }))
            .idempotent()
            .open_world(),
        Tool::new("list_diary", |a| Ok(json!({ "entries": store::diary(&db()?, USER, a.param_i64("limit").unwrap_or(20))? })))
            .title("Diary")
            .description("Diary entries, newest first.")
            .schema(json!({ "type": "object", "properties": { "limit": limit(20) } }))
            .read_only(),
        Tool::new("get_diary", |a| {
            let date = a.require_str("date")?;
            let entry = store::diary_day(&db()?, USER, &date)?.ok_or_else(|| ToolError::new(format!("No diary entry for {date}")))?;
            Ok(json!({ "entry": entry }))
        })
        .title("A day's diary")
        .description("The diary entry of a day.")
        .schema(json!({ "type": "object", "properties": { "date": { "type": "string", "description": "YYYY-MM-DD" } }, "required": ["date"] }))
        .read_only(),
        Tool::new("search_diary", |a| Ok(json!({ "entries": store::search_diary(&db()?, USER, &a.require_str("q")?, a.param_i64("limit").unwrap_or(20))? })))
            .title("Search the diary")
            .description("Diary entries holding a text.")
            .schema(json!({ "type": "object", "properties": { "q": { "type": "string" }, "limit": limit(20) }, "required": ["q"] }))
            .read_only(),
        Tool::new("generate_diary", |a| {
            let date = a.param_str("date").unwrap_or_else(|| chrono::Local::now().format("%Y-%m-%d").to_string());
            let v = write_diary(&date, a.param_str("content").as_deref())?;
            crate::notify_widgets();
            Ok(v)
        })
        .title("Write a day's diary")
        .description("Write the diary entry of a day, replacing the one there: content as given (Markdown), else a list of the day's stops. Returns the stops either way.")
        .schema(json!({ "type": "object", "properties": { "date": { "type": "string", "description": "YYYY-MM-DD, default today" }, "content": { "type": "string" } } }))
        .destructive()
        .open_world(),
        Tool::new("plan_trip", plan_trip)
            .title("Plan a trip")
            .description("Save a travel plan card (and themed guides) with the route there. Pass your own text; without day_plans the days are filled with places nearby.")
            .schema(json!({ "type": "object", "properties": {
                "destination": { "type": "string" },
                "days": { "type": "integer", "minimum": 1, "maximum": plan::MAX_DAYS, "default": 3 },
                "profile": { "type": "string", "description": PROFILE },
                "narrative": { "type": "string", "description": "The introduction: what to expect, how to get around, where to sleep." },
                "day_plans": days_schema(),
                "guides": { "type": "array", "items": { "type": "object", "properties": {
                    "theme": { "type": "string", "enum": ["nightlife", "food", "culture"] }, "title": { "type": "string" }, "text": { "type": "string" }
                }, "required": ["theme", "text"] } }
            }, "required": ["destination"] }))
            .open_world(),
        Tool::new("show_artifact", |a| {
            let card = cards::build_from_params(a);
            keep(std::slice::from_ref(&card))?;
            Ok(json!({ "artifact": card }))
        })
        .title("Save a card")
        .description("Save a card in Traveler (a place, a list, a tour) and show it when the window is open.")
        .schema(json!({ "type": "object", "properties": {
            "type": { "type": "string", "enum": ["travel_plan", "site_info", "poi_list", "route_preview", "monument_info", "tour_plan"], "default": "site_info" },
            "title": { "type": "string" }, "subtitle": { "type": "string" }, "destination": { "type": "string" }, "narrative": { "type": "string" },
            "theme": { "type": "string", "enum": ["overview", "food", "culture", "nightlife"] },
            "sections": sections_schema(), "days": days_schema(),
            "coordinates": { "type": "object", "properties": { "lat": { "type": "number" }, "lon": { "type": "number" } } },
            "geometry": { "type": "array", "description": "[lat, lon] points of a line on the map.", "items": { "type": "array" } }
        }, "required": ["title"] })),
        Tool::new("update_artifact", update_artifact)
            .title("Change a card")
            .description("Change a saved card: only the fields given.")
            .schema(json!({ "type": "object", "properties": {
                "artifact_id": { "type": "string" }, "title": { "type": "string" }, "subtitle": { "type": "string" }, "sections": sections_schema(),
                "coordinates": { "type": "object", "properties": { "lat": { "type": "number" }, "lon": { "type": "number" } } }
            }, "required": ["artifact_id"] }))
            .idempotent(),
    ]
}

fn create_trip(a: &Value) -> Result<Value, ToolError> {
    let db = db()?;
    let trip = store::create_trip(&db, USER, &a.require_str("name")?, a.param_str("description").as_deref())?;
    let start = store::active_trip(&db, USER)?.is_none();
    let trip = if start { store::start_trip(&db, USER, &trip.id)? } else { trip };
    refresh();
    Ok(json!({ "trip": trip, "auto_started": start }))
}

fn end_trip(a: &Value) -> Result<Value, ToolError> {
    let trip = store::end_trip(&db()?, USER, &a.require_str("trip_id")?)?;
    // As LiteAura: best effort, a day without points has no entry.
    let _ = write_diary(&chrono::Local::now().format("%Y-%m-%d").to_string(), None);
    refresh();
    Ok(json!({ "trip": trip }))
}

fn submit_location(a: &Value) -> Result<Value, ToolError> {
    let db = db()?;
    let (lat, lon) = valid(a.require_f64("latitude")?, a.require_f64("longitude")?)?;
    let trip = match a.param_str("trip_id") {
        Some(id) => Some(store::trip(&db, USER, &id)?.id),
        None => store::active_trip(&db, USER)?.map(|t| t.id),
    };
    let p = Point { lat, lon, altitude: a.param_f64("altitude"), speed: a.param_f64("speed"), heading: a.param_f64("heading"), accuracy: a.param_f64("accuracy") };
    let l = store::add_location(&db, USER, trip.as_deref(), &p, "manual")?;
    refresh();
    Ok(json!({ "location": l }))
}

fn map_route(a: &Value) -> Result<Value, ToolError> {
    let (to_lat, to_lon) = valid(a.require_f64("to_lat")?, a.require_f64("to_lon")?)?;
    let (lat, lon) = spot(a, "from_lat", "from_lon")?;
    let r = wait(OsmClient::new().route(lat, lon, to_lat, to_lon, route_profile(a.param_str("profile").as_deref())))?;
    let steps: Vec<Value> = r.steps.iter().map(|s| json!({ "instruction": s.instruction, "distance": s.distance.round(), "duration": s.duration.round(), "street": s.street })).collect();
    Ok(json!({ "route": {
        "total_distance_meters": r.total_distance_meters,
        "total_duration_seconds": r.total_duration_seconds,
        "steps": steps,
        "geometry": plan::thin(&r.geometry, 200),
        "provider": r.provider,
    } }))
}

fn map_poi(a: &Value) -> Result<Value, ToolError> {
    let (lat, lon) = spot(a, "lat", "lon")?;
    let kind = a.param_str("amenity");
    let places = wait(OsmClient::new().nearby_poi(lat, lon, a.param_f64("radius").unwrap_or(1000.0), kind.as_deref()))?;
    Ok(json!({ "places": places }))
}

fn navigate_to(a: &Value) -> Result<Value, ToolError> {
    let osm = OsmClient::new();
    let from = spot(a, "from_lat", "from_lon")?;
    let profile = route_profile(a.param_str("profile").as_deref());
    let to: GeoPlace = match (a.param_str("destination"), a.param_f64("to_lat"), a.param_f64("to_lon")) {
        (_, Some(lat), Some(lon)) => {
            let (lat, lon) = valid(lat, lon)?;
            let name = a.param_str("name").or_else(|| a.param_str("destination")).unwrap_or_else(|| format!("{lat:.4}, {lon:.4}"));
            GeoPlace { display_name: name.clone(), lat, lon, category: None, place_type: None, name: Some(name) }
        }
        (Some(d), ..) => wait(osm.geocode_near(&d, from.0, from.1, Some(8)))?,
        _ => return Err(ToolError::new("destination, or to_lat and to_lon, required")),
    };
    let r = wait(osm.route(from.0, from.1, to.lat, to.lon, profile))?;
    let name: String = place_label(&to).chars().filter(|c| !c.is_control()).take(120).collect();
    lite_core::bus::send_or_start(APP, &format!("navigate {} {} {profile} {name}", to.lat, to.lon));
    Ok(json!({ "navigator": {
        "destination": name, "to_lat": to.lat, "to_lon": to.lon, "profile": profile,
        "distance_km": r.total_distance_meters / 1000.0, "duration_min": r.total_duration_seconds / 60.0,
        "first_step": r.steps.first().map(|s| s.instruction.clone()),
    } }))
}

fn plan_trip(a: &Value) -> Result<Value, ToolError> {
    let text = |v: &Value, k: &str| v[k].as_str().unwrap_or("").trim().to_string();
    let req = plan::Request {
        destination: a.require_str("destination")?,
        days: a.param_u32("days").unwrap_or(3).clamp(1, plan::MAX_DAYS),
        profile: route_profile(a.param_str("profile").as_deref()),
        from: here(),
        narrative: a.param_str("narrative"),
        plan: serde_json::from_value::<Vec<PlanDay>>(a["day_plans"].clone()).unwrap_or_default(),
        guides: a["guides"].as_array().into_iter().flatten().map(|g| (text(g, "theme"), text(g, "title"), text(g, "text"))).filter(|g| !g.2.is_empty()).collect(),
    };
    let p = wait(plan::build(&OsmClient::new(), req))?;
    keep(&p.cards)?;
    Ok(json!({
        "destination": { "name": p.place.display_name, "lat": p.place.lat, "lon": p.place.lon },
        "guides_created": p.cards.len(),
        "artifact_id": p.cards[0].id,
        "days": p.cards[0].days,
        "route": p.route,
        "suggestions": p.suggestions.iter().map(|s| json!({ "name": s.display_name, "kind": s.category })).collect::<Vec<_>>(),
    }))
}

fn update_artifact(a: &Value) -> Result<Value, ToolError> {
    let db = db()?;
    let mut card = store::card(&db, USER, &a.require_str("artifact_id")?)?;
    if let Some(t) = a.param_str("title") {
        card.title = t;
    }
    if let Some(s) = a.param_str("subtitle") {
        card.subtitle = Some(s);
    }
    if let Ok(s) = serde_json::from_value::<Vec<ArtifactSection>>(a["sections"].clone()) {
        card.sections = s;
    }
    if let Ok(s) = serde_json::from_value::<Vec<ArtifactAction>>(a["actions"].clone()) {
        card.actions = s;
    }
    if let Ok(c) = serde_json::from_value::<Coordinates>(a["coordinates"].clone()) {
        card.coordinates = Some(c);
    }
    store::save_card(&db, USER, &card)?;
    refresh();
    Ok(json!({ "artifact": card }))
}
