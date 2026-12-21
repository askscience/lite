//! Place names for photo locations, from OpenStreetMap's Nominatim. The
//! request itself is the caller's (`fetch`: a URL in, the JSON answer out);
//! lite-photos runs it through `curl` or `wget` on its indexer thread, so
//! the app carries no HTTP stack.
//!
//! Locations are grouped into grid cells of about 5 km (`place_key`), and
//! only a cell's centre is ever sent, once, at Nominatim's one request per
//! second; the names (city, region, country, in the place's own language,
//! "Roma, Italia") are kept in `photos_places` for every user. The lookup
//! runs in the background after a scan and can be turned off in the
//! window's settings (`online_places`), in which case Places still shows
//! the map, only without names.
//!
//! A place search whose words match no stored name ("Rome" when the names
//! say "Roma") is geocoded as well, and photos inside the place's bounding
//! box match.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::Value as Json;
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_text};

use crate::library::now_secs;

/// South, west, north, east.
pub type BBox = (f64, f64, f64, f64);

static RUNNING: AtomicBool = AtomicBool::new(false);

pub fn is_running() -> bool {
    RUNNING.load(Ordering::Relaxed)
}

/// Nominatim asks every client to name itself.
pub const USER_AGENT: &str = concat!("lite-photos/", env!("CARGO_PKG_VERSION"));

/// The reverse lookup of a cell's centre (city level).
pub fn reverse_url(lat: f64, lon: f64) -> String {
    format!("https://nominatim.openstreetmap.org/reverse?lat={lat:.4}&lon={lon:.4}&format=jsonv2&zoom=10&addressdetails=1")
}

/// The forward lookup of a place name.
pub fn search_url(text: &str) -> String {
    let mut q = String::new();
    for b in text.trim().bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            q.push(b as char);
        } else {
            q.push_str(&format!("%{b:02X}"));
        }
    }
    format!("https://nominatim.openstreetmap.org/search?q={q}&format=jsonv2&limit=1")
}

/// One reverse lookup's useful parts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlaceName {
    pub name: String,
    pub region: String,
    pub country: String,
    pub country_code: String,
}

/// City (or town, village...), region and country from a Nominatim
/// `reverse` answer.
pub fn parse_reverse(v: &Json) -> Option<PlaceName> {
    let a = v.get("address")?;
    let pick = |keys: &[&str]| -> String {
        keys.iter().find_map(|k| a.get(*k).and_then(|x| x.as_str())).unwrap_or("").to_string()
    };
    let p = PlaceName {
        name: pick(&["city", "town", "village", "municipality", "hamlet", "suburb", "county", "state_district"]),
        region: pick(&["state", "region", "province", "county"]),
        country: pick(&["country"]),
        country_code: pick(&["country_code"]).to_uppercase(),
    };
    if p.name.is_empty() && p.country.is_empty() {
        None
    } else {
        Some(p)
    }
}



/// Cells some photo uses that have no name yet (failed lookups are retried
/// after a week).
pub fn pending_cells(db: &Db, limit: i64) -> Result<Vec<(String, f64, f64)>, AppError> {
    let retry = now_secs() - 7 * 86400;
    let rows = db.query(
        "SELECT DISTINCT i.place_key FROM photos_items i LEFT JOIN photos_places p ON p.cell = i.place_key \
         WHERE i.place_key <> '' AND (p.cell IS NULL OR (p.failed = 1 AND p.looked_up_at < ?1)) LIMIT ?2",
        &[Value::Int(retry), Value::Int(limit)],
    )?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let key = as_text(&r[0]);
            let (a, b) = key.split_once(',')?;
            Some((key.clone(), a.parse().ok()?, b.parse().ok()?))
        })
        .collect())
}

fn store(db: &Db, cell: &str, lat: f64, lon: f64, p: Option<&PlaceName>) -> Result<(), AppError> {
    let d = PlaceName::default();
    let n = p.unwrap_or(&d);
    db.execute(
        "INSERT INTO photos_places (cell, lat, lon, name, region, country, country_code, looked_up_at, failed) \
         VALUES (?1, CAST(?2 AS REAL), CAST(?3 AS REAL), ?4, ?5, ?6, ?7, ?8, ?9) \
         ON CONFLICT(cell) DO UPDATE SET name = excluded.name, region = excluded.region, country = excluded.country, \
           country_code = excluded.country_code, looked_up_at = excluded.looked_up_at, failed = excluded.failed",
        &[
            Value::text(cell),
            Value::text(format!("{lat}")),
            Value::text(format!("{lon}")),
            Value::text(&n.name),
            Value::text(&n.region),
            Value::text(&n.country),
            Value::text(&n.country_code),
            Value::Int(now_secs()),
            Value::Int(i64::from(p.is_none())),
        ],
    )?;
    Ok(())
}

/// Name every pending cell, one request a second (`wait` sleeps between
/// them). One pass at a time per process; stops after `max` lookups (the
/// next scan continues) or when `fetch` fails (offline: a later pass tries
/// again).
pub fn fill(db: &Db, max: usize, fetch: &mut dyn FnMut(&str) -> Option<Json>, wait: &mut dyn FnMut(Duration)) -> usize {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return 0;
    }
    let mut done = 0;
    'outer: while done < max {
        let Ok(cells) = pending_cells(db, 50) else { break };
        if cells.is_empty() {
            break;
        }
        for (cell, lat, lon) in cells {
            if done >= max {
                break 'outer;
            }
            let Some(v) = fetch(&reverse_url(lat, lon)) else { break 'outer };
            let _ = store(db, &cell, lat, lon, parse_reverse(&v).as_ref());
            done += 1;
            wait(Duration::from_millis(1100));
        }
    }
    RUNNING.store(false, Ordering::SeqCst);
    done
}

/// How many geotagged cells still lack a name.
pub fn pending_count(db: &Db) -> i64 {
    db.query(
        "SELECT COUNT(DISTINCT i.place_key) FROM photos_items i LEFT JOIN photos_places p ON p.cell = i.place_key \
         WHERE i.place_key <> '' AND p.cell IS NULL",
        &[],
    )
    .ok()
    .and_then(|r| r.first().map(|r| as_int(&r[0])))
    .unwrap_or(0)
}

/// Whether any stored place name matches `text`.
pub fn known_name(db: &Db, text: &str) -> bool {
    let l = crate::store::like(text);
    db.query(
        "SELECT 1 FROM photos_places WHERE name LIKE ?1 ESCAPE '\\' OR region LIKE ?1 ESCAPE '\\' OR country LIKE ?1 ESCAPE '\\' LIMIT 1",
        &[Value::text(l)],
    )
    .map(|r| !r.is_empty())
    .unwrap_or(false)
}

/// The bounding box (south, west, north, east) of a named place, cached.
pub fn bbox(text: &str, fetch: &mut dyn FnMut(&str) -> Option<Json>) -> Option<BBox> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<BBox>>>> = OnceLock::new();
    let key = text.trim().to_lowercase();
    if key.is_empty() {
        return None;
    }
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = cache.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return hit;
    }
    let found = fetch(&search_url(text)).and_then(|v| parse_bbox(v.as_array()?.first()?));
    if let Ok(mut c) = cache.lock() {
        if c.len() > 500 {
            c.clear();
        }
        c.insert(key, found);
    }
    found
}

/// Before a place search runs: when no stored name matches the words (a
/// name in another language, a place whose cells are not named yet), add
/// the geocoded bounding box so photos inside it match.
pub fn prepare(db: &Db, uid: &str, f: &mut crate::store::Filter, fetch: &mut dyn FnMut(&str) -> Option<Json>) {
    let Some(place) = f.place.clone().filter(|p| !p.trim().is_empty()) else { return };
    if known_name(db, &place) && pending_count(db) == 0 {
        return;
    }
    if crate::library::online_places(db, uid) {
        f.bbox = bbox(&place, fetch);
    }
}

/// Nominatim's `boundingbox` is `[south, north, west, east]` as strings.
pub fn parse_bbox(v: &Json) -> Option<(f64, f64, f64, f64)> {
    let b = v.get("boundingbox")?.as_array()?;
    let f = |i: usize| b.get(i)?.as_str()?.parse::<f64>().ok();
    let (s, n, w, e) = (f(0)?, f(1)?, f(2)?, f(3)?);
    // A little margin: photos taken just outside a city still count.
    let m = 0.02;
    Some((s - m, w - m, n + m, e + m))
}



#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reverse_answers_are_read() {
        let v = json!({ "address": { "city": "Roma", "state": "Lazio", "country": "Italia", "country_code": "it" } });
        assert_eq!(
            parse_reverse(&v),
            Some(PlaceName { name: "Roma".into(), region: "Lazio".into(), country: "Italia".into(), country_code: "IT".into() })
        );
        let v = json!({ "address": { "village": "Ville", "country": "France" } });
        assert_eq!(parse_reverse(&v).unwrap().name, "Ville");
        assert_eq!(parse_reverse(&json!({ "error": "Unable to geocode" })), None);
    }

    #[test]
    fn bounding_boxes_are_read() {
        let v = json!({ "boundingbox": ["41.6", "42.1", "12.2", "12.9"] });
        let (s, w, n, e) = parse_bbox(&v).unwrap();
        assert!(s < 41.6 && n > 42.1 && w < 12.2 && e > 12.9);
        assert_eq!(parse_bbox(&json!({})), None);
        assert_eq!(search_url("São Paulo"), "https://nominatim.openstreetmap.org/search?q=S%C3%A3o%20Paulo&format=jsonv2&limit=1");
    }

    #[test]
    fn fill_names_cells_through_the_fetcher() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::library::test_db::open(dir.path());
        db.execute("INSERT INTO photos_items (user_id, path, place_key, lat, lon) VALUES ('u', '/a.jpg', '41.90,12.50', 41.9, 12.5)", &[]).unwrap();
        assert_eq!(pending_count(&db), 1);
        let mut urls = Vec::new();
        let mut fetch = |u: &str| {
            urls.push(u.to_string());
            Some(json!({ "address": { "city": "Roma", "country": "Italia", "country_code": "it" } }))
        };
        assert_eq!(fill(&db, 10, &mut fetch, &mut |_| {}), 1);
        assert!(urls[0].contains("lat=41.9000&lon=12.5000"));
        assert_eq!(pending_count(&db), 0);
        assert!(known_name(&db, "roma"));
        // Offline: nothing named, no error.
        db.execute("INSERT INTO photos_items (user_id, path, place_key, lat, lon) VALUES ('u', '/b.jpg', '48.85,2.35', 48.85, 2.35)", &[]).unwrap();
        assert_eq!(fill(&db, 10, &mut |_| None, &mut |_| {}), 0);
        assert_eq!(pending_count(&db), 1);
    }
}
