//! The weather at the user's place, as LiteAura's top bar shows it: Open-Meteo's
//! current conditions, the next hours and five days, with the place's time zone.
//!
//! The place is `~/.config/lite/weather.conf` (`place = Rome`, or `latitude` and
//! `longitude`), else the system time zone's city (`Europe/Rome` is Rome), found
//! once with Open-Meteo's geocoding and kept. Readings are cached in
//! `~/.cache/lite/weather.json`; the bar refreshes them every 30 minutes while
//! the session runs and only when the machine is online. The download runs in a
//! short-lived program (`lite-bar-weather`, feature `fetch`), so the TLS
//! code never stays in the bar's memory.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

/// How many hours of a reading are kept: enough for the next few also when it is old.
pub const HOURS: usize = 36;

/// How old a reading may be before the bar fetches a new one.
pub const MAX_AGE: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Debug, PartialEq)]
pub struct Day {
    /// "YYYY-MM-DD" at the place.
    pub date: String,
    pub code: i64,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hour {
    /// "YYYY-MM-DDTHH:MM" at the place.
    pub time: String,
    pub code: i64,
    pub temp: Option<f64>,
    /// The sun is up.
    pub day: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Weather {
    pub place: String,
    pub lat: f64,
    pub lon: f64,
    /// The place's IANA zone.
    pub timezone: Option<String>,
    pub code: i64,
    pub temp: Option<f64>,
    /// What it feels like.
    pub feels: Option<f64>,
    /// The hours from the reading on, [`HOURS`] at most.
    pub hourly: Vec<Hour>,
    /// Seconds the place's clock is ahead of UTC.
    pub offset: i64,
    pub daily: Vec<Day>,
    /// Unix seconds of the reading.
    pub at: u64,
}

/// The English label of a WMO weather code, as LiteAura's `WMO_LABEL`; the
/// catalog key is `weather.code.<code>`.
pub fn label(code: i64) -> &'static str {
    match code {
        0 => "Clear",
        1 => "Mainly clear",
        2 => "Partly cloudy",
        3 => "Cloudy",
        45 | 48 => "Fog",
        51 | 53 | 55 => "Drizzle",
        61 | 63 => "Rain",
        65 => "Heavy rain",
        71 | 73 | 75 => "Snow",
        80 | 81 => "Showers",
        82 => "Heavy showers",
        95 | 96 | 99 => "Thunderstorm",
        _ => "Cloudy",
    }
}

/// The `insights/weather-*` icon for a WMO code, as LiteAura's `weatherIconStem`.
pub fn icon(code: i64) -> &'static str {
    match code {
        0 => "insights/weather-sun",
        1..=3 => "insights/weather-partly",
        45 | 48 => "insights/weather-fog",
        51 | 53 | 55 => "insights/weather-drizzle",
        61 | 63 | 65 | 80 | 81 | 82 => "insights/weather-rain",
        71 | 73 | 75 | 77 => "insights/weather-snow",
        95 | 96 | 99 => "insights/weather-storm",
        _ => "insights/weather-cloud",
    }
}

/// [`icon`] for an hour: a clear night has the moon.
pub fn hour_icon(h: &Hour) -> &'static str {
    match h.code {
        0..=2 if !h.day => "ui/moon",
        c => icon(c),
    }
}

impl Weather {
    /// The next `n` hours, `now` being the Unix seconds.
    pub fn next_hours(&self, now: i64, n: usize) -> &[Hour] {
        let at = local_hour(now + self.offset);
        let from = self.hourly.iter().position(|h| h.time.as_str() > at.as_str()).unwrap_or(self.hourly.len());
        &self.hourly[from..(from + n).min(self.hourly.len())]
    }
}

/// "YYYY-MM-DDTHH:59" of `secs` counted at a place's own clock: every hour after it is
/// one to come.
fn local_hour(secs: i64) -> String {
    let (days, hour) = (secs.div_euclid(86_400), secs.rem_euclid(86_400) / 3600);
    // The civil date of a day number (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    format!("{:04}-{m:02}-{d:02}T{hour:02}:59", yoe + era * 400 + (m <= 2) as i64)
}

/// "21°", or "—" when unknown.
pub fn temp_text(t: Option<f64>) -> String {
    match t.filter(|v| v.is_finite()) {
        Some(v) => format!("{}°", v.round() as i64),
        None => "—".into(),
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn home_dir(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(fallback)))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn cache_path() -> PathBuf {
    home_dir("XDG_CACHE_HOME", ".cache").join("lite/weather.json")
}

pub fn conf_path() -> PathBuf {
    home_dir("XDG_CONFIG_HOME", ".config").join("lite/weather.conf")
}

/// The place the user set: a name and maybe coordinates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub name: String,
    pub coords: Option<(f64, f64)>,
}

pub fn parse_conf(text: &str) -> Place {
    let mut p = Place::default();
    let (mut lat, mut lon) = (None, None);
    for l in text.lines() {
        let Some((k, v)) = l.split_once('=') else { continue };
        let v = v.trim();
        match k.trim() {
            "place" => p.name = v.to_string(),
            "latitude" => lat = v.parse().ok(),
            "longitude" => lon = v.parse().ok(),
            _ => {}
        }
    }
    if let (Some(a), Some(b)) = (lat, lon) {
        p.coords = Some((a, b));
    }
    p
}

/// The system time zone's name (`Europe/Rome`): `TZ`, `/etc/timezone`, or the
/// `/etc/localtime` link.
pub fn system_zone() -> Option<String> {
    if let Ok(tz) = std::env::var("TZ") {
        let tz = tz.trim_start_matches(':');
        if tz.contains('/') && !tz.starts_with('/') {
            return Some(tz.to_string());
        }
    }
    if let Ok(t) = std::fs::read_to_string("/etc/timezone") {
        let t = t.trim();
        if t.contains('/') {
            return Some(t.to_string());
        }
    }
    let link = std::fs::read_link("/etc/localtime").ok()?;
    let s = link.to_string_lossy();
    s.split_once("zoneinfo/").map(|(_, z)| z.trim_start_matches("posix/").to_string())
}

/// The city a zone is named after ("America/Argentina/Buenos_Aires" is "Buenos Aires").
pub fn zone_city(zone: &str) -> Option<String> {
    let last = zone.rsplit('/').next()?;
    let first = zone.split('/').next()?;
    if !zone.contains('/') || matches!(first, "Etc" | "SystemV" | "US" | "Canada" | "Brazil" | "Mexico" | "Chile") {
        return None;
    }
    Some(last.replace('_', " "))
}

/// The cached reading, whatever its age.
pub fn load() -> Option<Weather> {
    from_json(&serde_json::from_str(&std::fs::read_to_string(cache_path()).ok()?).ok()?)
}

/// Whether the cache is missing or older than [`MAX_AGE`].
pub fn stale(w: Option<&Weather>) -> bool {
    w.is_none_or(|w| now().saturating_sub(w.at) >= MAX_AGE.as_secs())
}

pub fn to_json(w: &Weather) -> Value {
    json!({
        "place": w.place, "lat": w.lat, "lon": w.lon, "timezone": w.timezone,
        "current": { "code": w.code, "temp": w.temp, "feels": w.feels },
        "offset": w.offset,
        "hourly": w.hourly.iter().map(|h| json!({ "time": h.time, "code": h.code, "temp": h.temp, "day": h.day })).collect::<Vec<_>>(),
        "daily": w.daily.iter().map(|d| json!({ "date": d.date, "code": d.code, "min": d.min, "max": d.max })).collect::<Vec<_>>(),
        "at": w.at,
    })
}

pub fn from_json(v: &Value) -> Option<Weather> {
    Some(Weather {
        place: v["place"].as_str().unwrap_or("").to_string(),
        lat: v["lat"].as_f64()?,
        lon: v["lon"].as_f64()?,
        timezone: v["timezone"].as_str().map(str::to_string),
        code: v["current"]["code"].as_i64().unwrap_or(3),
        temp: v["current"]["temp"].as_f64(),
        feels: v["current"]["feels"].as_f64(),
        offset: v["offset"].as_i64().unwrap_or(0),
        // A cache written before there were any has none.
        hourly: v["hourly"]
            .as_array()
            .map(|a| a.iter().map(|h| Hour { time: h["time"].as_str().unwrap_or("").to_string(), code: h["code"].as_i64().unwrap_or(3), temp: h["temp"].as_f64(), day: h["day"].as_bool().unwrap_or(true) }).collect())
            .unwrap_or_default(),
        daily: v["daily"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|d| Day { date: d["date"].as_str().unwrap_or("").to_string(), code: d["code"].as_i64().unwrap_or(3), min: d["min"].as_f64(), max: d["max"].as_f64() })
                    .collect()
            })
            .unwrap_or_default(),
        at: v["at"].as_u64().unwrap_or(0),
    })
}

/// Open-Meteo's forecast answer as a reading (its parallel `daily` arrays as rows).
pub fn parse_forecast(v: &Value, place: &str, lat: f64, lon: f64, at: u64) -> Option<Weather> {
    let cur = v.get("current")?;
    let daily = &v["daily"];
    let days = daily["time"]
        .as_array()
        .map(|t| {
            t.iter()
                .enumerate()
                .map(|(i, d)| Day {
                    date: d.as_str().unwrap_or("").to_string(),
                    code: daily["weather_code"][i].as_i64().unwrap_or(0),
                    min: daily["temperature_2m_min"][i].as_f64(),
                    max: daily["temperature_2m_max"][i].as_f64(),
                })
                .collect()
        })
        .unwrap_or_default();
    let hourly = &v["hourly"];
    let since = cur["time"].as_str().unwrap_or("");
    let hours = hourly["time"]
        .as_array()
        .map(|t| {
            t.iter()
                .enumerate()
                .filter(|(_, h)| h.as_str().is_some_and(|h| h > since))
                .take(HOURS)
                .map(|(i, h)| Hour {
                    time: h.as_str().unwrap_or("").to_string(),
                    code: hourly["weather_code"][i].as_i64().unwrap_or(0),
                    temp: hourly["temperature_2m"][i].as_f64(),
                    day: hourly["is_day"][i].as_i64() != Some(0),
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Weather {
        place: place.to_string(),
        lat,
        lon,
        timezone: v["timezone"].as_str().map(str::to_string),
        code: cur["weather_code"].as_i64().unwrap_or(0),
        temp: cur["temperature_2m"].as_f64(),
        feels: cur["apparent_temperature"].as_f64(),
        hourly: hours,
        offset: v["utc_offset_seconds"].as_i64().unwrap_or(0),
        daily: days,
        at,
    })
}

pub fn forecast_url(lat: f64, lon: f64) -> String {
    format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat:.4}&longitude={lon:.4}&current=temperature_2m,apparent_temperature,weather_code&hourly=temperature_2m,weather_code,is_day&daily=weather_code,temperature_2m_max,temperature_2m_min&forecast_days=5&timezone=auto"
    )
}

pub fn geocode_url(name: &str) -> String {
    let q: String = name
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' => (b as char).to_string(),
            b' ' => "+".into(),
            b => format!("%{b:02X}"),
        })
        .collect();
    format!("https://geocoding-api.open-meteo.com/v1/search?name={q}&count=5&language=en&format=json")
}

/// The best geocoding result: the one in `zone` when given, else the first.
pub fn pick_geocode(v: &Value, zone: Option<&str>) -> Option<(String, f64, f64)> {
    let list = v["results"].as_array()?;
    let best = zone.and_then(|z| list.iter().find(|r| r["timezone"].as_str() == Some(z))).or(list.first())?;
    Some((best["name"].as_str().unwrap_or("").to_string(), best["latitude"].as_f64()?, best["longitude"].as_f64()?))
}

#[cfg(feature = "fetch")]
fn client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder().timeout(Duration::from_secs(20)).user_agent("lite-bar").build().map_err(|e| e.to_string())
}

#[cfg(feature = "fetch")]
fn get(client: &reqwest::blocking::Client, url: &str) -> Result<Value, String> {
    let r = client.get(url).send().map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status()));
    }
    let t = r.text().map_err(|e| e.to_string())?;
    serde_json::from_str::<Value>(&t).map_err(|e| e.to_string())
}

#[cfg(feature = "fetch")]
fn locate(client: &reqwest::blocking::Client, name: &str, zone: Option<&str>) -> Result<(String, f64, f64), String> {
    pick_geocode(&get(client, &geocode_url(name))?, zone).ok_or_else(|| format!("place not found: {name}"))
}

#[cfg(feature = "fetch")]
fn forecast(client: &reqwest::blocking::Client, name: &str, lat: f64, lon: f64) -> Result<Weather, String> {
    parse_forecast(&get(client, &forecast_url(lat, lon))?, name, lat, lon, now()).ok_or_else(|| "no current weather in the answer".into())
}

/// The forecast of a town by its name; nothing of it is kept.
#[cfg(feature = "fetch")]
pub fn fetch_for(place: &str) -> Result<Weather, String> {
    let client = client()?;
    let (name, lat, lon) = locate(&client, place, None)?;
    forecast(&client, &name, lat, lon)
}

/// Downloads a fresh reading and writes the cache. The location comes from the
/// settings, the previous reading, or the time zone's city.
#[cfg(feature = "fetch")]
pub fn fetch() -> Result<Weather, String> {
    let client = client()?;
    let conf = parse_conf(&std::fs::read_to_string(conf_path()).unwrap_or_default());
    let old = load();
    let (name, lat, lon) = if let Some((lat, lon)) = conf.coords {
        (conf.name.clone(), lat, lon)
    } else if let Some(o) = old.as_ref().filter(|o| conf.name.is_empty() || o.place == conf.name) {
        (o.place.clone(), o.lat, o.lon)
    } else {
        let zone = system_zone();
        let query = if conf.name.is_empty() { zone.as_deref().and_then(zone_city).ok_or("no place set and no time zone city")? } else { conf.name.clone() };
        locate(&client, &query, if conf.name.is_empty() { zone.as_deref() } else { None })?
    };
    let w = forecast(&client, &name, lat, lon)?;
    let p = cache_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, to_json(&w).to_string()).map_err(|e| e.to_string())?;
    std::fs::rename(tmp, p).map_err(|e| e.to_string())?;
    Ok(w)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_and_text() {
        assert_eq!(icon(0), "insights/weather-sun");
        assert_eq!(icon(2), "insights/weather-partly");
        assert_eq!(icon(81), "insights/weather-rain");
        assert_eq!(icon(42), "insights/weather-cloud");
        assert_eq!(label(65), "Heavy rain");
        assert_eq!(temp_text(Some(20.6)), "21°");
        assert_eq!(temp_text(Some(-0.4)), "0°");
        assert_eq!(temp_text(None), "—");
    }

    #[test]
    fn places() {
        assert_eq!(zone_city("Europe/Rome").as_deref(), Some("Rome"));
        assert_eq!(zone_city("America/Argentina/Buenos_Aires").as_deref(), Some("Buenos Aires"));
        assert_eq!(zone_city("Etc/UTC"), None);
        assert_eq!(zone_city("UTC"), None);
        let p = parse_conf("place = Torino\nlatitude=45.07\nlongitude = 7.68\n");
        assert_eq!(p, Place { name: "Torino".into(), coords: Some((45.07, 7.68)) });
        assert_eq!(parse_conf("place=Bari").coords, None);
        assert!(geocode_url("São Paulo").ends_with("name=S%C3%A3o+Paulo&count=5&language=en&format=json"));
        let g = serde_json::json!({ "results": [
            { "name": "Rome", "latitude": 34.25, "longitude": -85.16, "timezone": "America/New_York" },
            { "name": "Rome", "latitude": 41.89, "longitude": 12.48, "timezone": "Europe/Rome" } ] });
        assert_eq!(pick_geocode(&g, Some("Europe/Rome")), Some(("Rome".into(), 41.89, 12.48)));
        assert_eq!(pick_geocode(&g, None).map(|p| p.1), Some(34.25));
    }

    #[test]
    fn forecast_and_cache_round_trip() {
        let v = serde_json::json!({
            "timezone": "Europe/Rome",
            "utc_offset_seconds": 3600,
            "current": { "time": "2026-12-21T16:15", "temperature_2m": 12.4, "apparent_temperature": 10.6, "weather_code": 61 },
            "hourly": { "time": ["2026-12-21T16:00", "2026-12-21T17:00", "2026-12-21T18:00"], "temperature_2m": [12.5, 11.9, 11.0], "weather_code": [61, 0, 0], "is_day": [1, 0, 1] },
            "daily": { "time": ["2026-12-21", "2026-12-22"], "weather_code": [61, 3],
                       "temperature_2m_max": [13.0, 11.2], "temperature_2m_min": [7.1, 5.0] }
        });
        let w = parse_forecast(&v, "Rome", 41.89, 12.48, 100).unwrap();
        assert_eq!((w.code, w.temp, w.daily.len(), w.timezone.as_deref()), (61, Some(12.4), 2, Some("Europe/Rome")));
        assert_eq!(w.daily[1], Day { date: "2026-12-22".into(), code: 3, min: Some(5.0), max: Some(11.2) });
        assert_eq!((w.feels, w.hourly.len(), w.offset), (Some(10.6), 2, 3600), "an hour that is over is left out");
        assert_eq!((hour_icon(&w.hourly[0]), hour_icon(&w.hourly[1])), ("ui/moon", "insights/weather-sun"));
        // 2026-12-21 17:30 at the place, an hour ahead of UTC.
        assert_eq!(local_hour(1_797_870_600 + 3600), "2026-12-21T17:59");
        assert_eq!(w.next_hours(1_797_870_600, 6).iter().map(|h| h.time.as_str()).collect::<Vec<_>>(), ["2026-12-21T18:00"]);
        assert!(w.next_hours(1_797_870_600 + 7200, 6).is_empty());
        assert_eq!((local_hour(0), local_hour(951_782_400)), ("1970-01-01T00:59".into(), "2000-02-29T00:59".to_string()));
        assert_eq!(from_json(&to_json(&w)), Some(w.clone()));
        let old = serde_json::json!({ "lat": 1.0, "lon": 2.0, "current": { "code": 3, "temp": 5.0 } });
        assert!(from_json(&old).is_some_and(|w| w.hourly.is_empty() && w.feels.is_none()));
        assert!(stale(Some(&w)));
        assert!(stale(None));
        let fresh = Weather { at: now(), ..w };
        assert!(!stale(Some(&fresh)));
        assert!(forecast_url(41.89, 12.48).contains("latitude=41.8900&longitude=12.4800"));
    }
}
