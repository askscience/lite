//! What Traveler remembers between runs: `~/.local/share/lite/traveler/`
//! `settings.json` (LiteAura keeps these in the browser's `localStorage`) and
//! `traveler.db` (trips, points, diary, cards).

use std::path::PathBuf;

use lite_compat::Db;
use serde_json::{json, Value};

use crate::fmt;

pub const RECENT: usize = 8;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Place {
    pub lat: f64,
    pub lon: f64,
    pub name: String,
    pub address: String,
}

impl Place {
    /// From a name and Nominatim's long one: the name, then the rest as the
    /// address.
    pub fn new(lat: f64, lon: f64, name: Option<&str>, display: &str) -> Place {
        let mut parts = display.splitn(3, ',').map(str::trim);
        let first = parts.next().unwrap_or("");
        // A house has only its number: "Via Roma 12".
        if let (None, true, Some(street)) = (name.filter(|n| !n.trim().is_empty()), first.starts_with(|c: char| c.is_ascii_digit()) && first.len() < 8, parts.next().filter(|s| !s.is_empty())) {
            return Place { lat, lon, name: format!("{street} {first}"), address: parts.next().unwrap_or("").to_string() };
        }
        let name = name.map(str::trim).filter(|n| !n.is_empty()).unwrap_or(first);
        let name = if name.is_empty() { fmt::coords(lat, lon) } else { name.to_string() };
        let address = display.strip_prefix(name.as_str()).map_or(display, |r| r.trim_start_matches([',', ' '])).to_string();
        Place { lat, lon, address: if address == name { String::new() } else { address }, name }
    }

    pub fn at(lat: f64, lon: f64) -> Place {
        Place { lat, lon, name: fmt::coords(lat, lon), address: String::new() }
    }

    /// The same spot, whatever it is called.
    pub fn same(&self, o: &Place) -> bool {
        (self.lat - o.lat).abs() < 1e-5 && (self.lon - o.lon).abs() < 1e-5
    }

    pub fn json(&self) -> Value {
        json!({ "lat": self.lat, "lon": self.lon, "name": self.name, "address": self.address })
    }

    pub fn from_json(v: &Value) -> Option<Place> {
        let (lat, lon) = (v["lat"].as_f64()?, v["lon"].as_f64()?);
        if lat.abs() > 90.0 || lon.abs() > 180.0 {
            return None;
        }
        let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let name = text("name");
        Some(Place { lat, lon, name: if name.is_empty() { fmt::coords(lat, lon) } else { name }, address: text("address") })
    }
}

/// Where positions come from.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Source {
    #[default]
    Auto,
    Host,
    Manual,
}

const SOURCES: [(&str, Source); 3] = [("auto", Source::Auto), ("host", Source::Host), ("manual", Source::Manual)];
pub const SECTIONS: [&str; 4] = ["explore", "directions", "trips", "saved"];
pub const PROFILES: [&str; 3] = ["car", "bike", "foot"];
pub const STYLES: [&str; 4] = ["auto", "light", "dark", "color"];
pub const UNITS: [&str; 3] = ["auto", "km", "mi"];

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub section: usize,
    pub style: usize,
    pub profile: usize,
    pub units: usize,
    pub source: Source,
    pub avoid_tolls: bool,
    pub avoid_highways: bool,
    pub avoid_ferries: bool,
    pub voice: bool,
    pub places: Vec<Place>,
    pub recent: Vec<Place>,
    /// The hand-set position.
    pub manual: Option<Place>,
    /// The last live position: a map opens near it, the tools use it.
    pub last: Option<(f64, f64)>,
    /// Centre and zoom of the last view.
    pub view: Option<(f64, f64, f64)>,
    /// The panel's width.
    pub panel: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            section: 0,
            style: 0,
            profile: 0,
            units: 0,
            source: Source::Auto,
            avoid_tolls: false,
            avoid_highways: false,
            avoid_ferries: false,
            voice: true,
            places: Vec::new(),
            recent: Vec::new(),
            manual: None,
            last: None,
            view: None,
            panel: 340.0,
        }
    }
}

pub fn dir() -> PathBuf {
    lite_core::paths::data_dir("traveler")
}

impl Settings {
    pub fn load() -> Settings {
        std::fs::read_to_string(dir().join("settings.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).map(|v| Settings::parse(&v)).unwrap_or_default()
    }

    pub fn parse(v: &Value) -> Settings {
        let d = Settings::default();
        let pick = |k: &str, list: &[&str]| v[k].as_str().and_then(|s| list.iter().position(|x| *x == s)).unwrap_or(0);
        let on = |k: &str, d: bool| v[k].as_bool().unwrap_or(d);
        let places = |k: &str| v[k].as_array().into_iter().flatten().filter_map(Place::from_json).collect::<Vec<_>>();
        let nums = |k: &str| v[k].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect::<Vec<_>>()).unwrap_or_default();
        Settings {
            section: pick("section", &SECTIONS),
            style: pick("style", &STYLES),
            profile: pick("profile", &PROFILES),
            units: pick("units", &UNITS),
            source: SOURCES.iter().find(|s| v["source"].as_str() == Some(s.0)).map(|s| s.1).unwrap_or_default(),
            avoid_tolls: on("avoid_tolls", false),
            avoid_highways: on("avoid_highways", false),
            avoid_ferries: on("avoid_ferries", false),
            voice: on("voice", true),
            places: places("places"),
            recent: places("recent"),
            manual: Place::from_json(&v["manual"]),
            last: match nums("last")[..] {
                [a, b] => Some((a, b)),
                _ => None,
            },
            view: match nums("view")[..] {
                [a, b, c] => Some((a, b, c)),
                _ => None,
            },
            panel: v["panel"].as_f64().map_or(d.panel, |p| (p as f32).clamp(280.0, 560.0)),
        }
    }

    pub fn json(&self) -> Value {
        let places = |l: &[Place]| l.iter().map(Place::json).collect::<Vec<_>>();
        json!({
            "section": SECTIONS[self.section],
            "style": STYLES[self.style],
            "profile": PROFILES[self.profile],
            "units": UNITS[self.units],
            "source": SOURCES.iter().find(|s| s.1 == self.source).map(|s| s.0),
            "avoid_tolls": self.avoid_tolls,
            "avoid_highways": self.avoid_highways,
            "avoid_ferries": self.avoid_ferries,
            "voice": self.voice,
            "places": places(&self.places),
            "recent": places(&self.recent),
            "manual": self.manual.as_ref().map(Place::json),
            "last": self.last.map(|l| [l.0, l.1]),
            "view": self.view.map(|v| [v.0, v.1, v.2]),
            "panel": self.panel,
        })
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(dir());
        if let Err(e) = lite_core::paths::write_atomic(&dir().join("settings.json"), self.json().to_string().as_bytes()) {
            eprintln!("{}: settings: {e}", crate::APP);
        }
    }

    pub fn is_saved(&self, p: &Place) -> bool {
        self.places.iter().any(|x| x.same(p))
    }

    /// Saves a place or takes it out; true when it is saved now.
    pub fn toggle_place(&mut self, p: &Place) -> bool {
        let n = self.places.len();
        self.places.retain(|x| !x.same(p));
        let added = self.places.len() == n;
        if added {
            self.places.insert(0, p.clone());
        }
        added
    }

    pub fn remember(&mut self, p: &Place) {
        self.recent.retain(|x| !x.same(p));
        self.recent.insert(0, p.clone());
        self.recent.truncate(RECENT);
    }

    pub fn miles(&self) -> bool {
        match self.units {
            1 => false,
            2 => true,
            _ => fmt::region_uses_miles(),
        }
    }
}

pub fn open_db() -> Option<Db> {
    std::fs::create_dir_all(dir()).ok()?;
    let db = Db::open_file(&dir().join("traveler.db")).ok()?;
    db.migrate(lite_traveler_core::MIGRATIONS).ok()?;
    Some(db)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_splits_its_name_from_its_address() {
        let p = Place::new(45.4, 9.1, Some("Duomo di Milano"), "Duomo di Milano, Piazza del Duomo, Milano");
        assert_eq!((p.name.as_str(), p.address.as_str()), ("Duomo di Milano", "Piazza del Duomo, Milano"));
        let p = Place::new(45.4, 9.1, None, "12, Via Roma, Milano, Italia");
        assert_eq!((p.name.as_str(), p.address.as_str()), ("Via Roma 12", "Milano, Italia"));
        assert_eq!(Place::new(45.4, 9.1, Some("Bar"), "Bar").address, "");
        assert_eq!(Place::new(45.4, 9.1, None, "").name, "45.40000, 9.10000");
    }

    #[test]
    fn settings_come_back_as_they_were_and_bad_ones_are_dropped() {
        let mut s = Settings { source: Source::Host, style: 2, avoid_ferries: true, voice: false, last: Some((45.0, 9.0)), view: Some((9.0, 45.0, 12.5)), ..Settings::default() };
        let p = Place::at(45.0, 9.0);
        assert!(s.toggle_place(&p) && s.is_saved(&p));
        for i in 0..12 {
            s.remember(&Place::at(i as f64, 9.0));
        }
        s.remember(&Place::at(11.0, 9.0));
        assert_eq!(s.recent.len(), RECENT);
        assert_eq!(Settings::parse(&s.json()), s);
        assert!(!s.toggle_place(&p) && s.places.is_empty());
        let bad = Settings::parse(&json!({ "style": "neon", "panel": 9, "view": [1], "places": [{ "lat": 100, "lon": 0 }, 3] }));
        assert_eq!((bad.style, bad.panel, bad.view, bad.places.len()), (0, 280.0, None, 0));
    }
}
