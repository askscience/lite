//! What the game asks for: LiteAura's `/api/oorbit/*` routes, without the
//! server. A reply has LiteAura's envelope, `{"success": true, "data": ...}` or
//! `{"success": false, "error": ...}`, so the game's code reads both alike.

use oorbit_sim::view::planet_view;
use oorbit_sim::{advance, apply, Action, Planet};
use serde_json::{json, Value};

use crate::laura::Laura;
use crate::store::{catalog, new_seed, now_ms, Store};

pub struct Game {
    pub store: Store,
    pub laura: Laura,
}

impl Game {
    pub fn new(store: Store) -> Game {
        Game { store, laura: Laura::default() }
    }

    pub fn answer(&self, path: &str, body: &Value) -> Value {
        match self.route(path, body, now_ms()) {
            Ok(data) => json!({ "success": true, "data": data }),
            Err(error) => json!({ "success": false, "error": error }),
        }
    }

    fn route(&self, path: &str, body: &Value, wall: i64) -> Result<Value, String> {
        match path {
            "catalog" => serde_json::to_value(catalog()).map_err(|e| e.to_string()),
            "layout" => {
                let text = oorbit_sim::cells::layout_json(catalog().tuning.tiles).ok_or("no layout")?;
                serde_json::from_str(text).map_err(|e| e.to_string())
            }
            "state" => match self.store.load()? {
                None => Ok(no_planet(wall)),
                Some(mut planet) => {
                    let now = planet.time_at(wall);
                    advance(&mut planet, catalog(), now);
                    self.store.save(&planet)?;
                    Ok(planet_view(&planet, catalog(), now))
                }
            },
            "found" => {
                if self.store.load()?.is_some() {
                    return Err("this planet is already founded".into());
                }
                let climate = body["climate"].as_str().ok_or("found needs a climate")?;
                let mut planet = Planet::new(new_seed("local", wall), climate, wall, catalog())?;
                planet.clock = oorbit_sim::clock::Clock::starting(wall);
                planet.present(wall);
                self.store.save(&planet)?;
                Ok(planet_view(&planet, catalog(), wall))
            }
            "action" => {
                let action: Action = serde_json::from_value(body.clone()).map_err(|e| format!("invalid action: {e}"))?;
                let mut planet = self.founded()?;
                // Acting is playing: the planet runs at play speed a while.
                planet.time_at(wall);
                planet.present(wall);
                let now = planet.time_at(wall);
                let result = apply(&mut planet, catalog(), now, &action);
                // Saved even when the action is refused: the planet advanced.
                self.store.save(&planet)?;
                result.map_err(|e| e.to_string())?;
                Ok(planet_view(&planet, catalog(), now))
            }
            "presence" => {
                let mut planet = self.founded()?;
                planet.time_at(wall);
                planet.present(wall);
                let now = planet.time_at(wall);
                advance(&mut planet, catalog(), now);
                self.store.save(&planet)?;
                Ok(planet_view(&planet, catalog(), now))
            }
            "reset" => {
                self.store.retire()?;
                Ok(no_planet(wall))
            }
            "chronicle" => {
                let planet = self.store.load()?;
                Ok(self.laura.tell(planet.as_ref(), body["persona"].as_str().unwrap_or(""), body["lang"].as_str().unwrap_or("")))
            }
            "pref" => {
                let (Some(key), Some(value)) = (body["key"].as_str(), body["value"].as_str()) else {
                    return Err("pref needs a key and a value".into());
                };
                self.store.set_pref(key, value)?;
                Ok(Value::Null)
            }
            // The card's name: `link` reads it on the way.
            "card" => Ok(Value::Null),
            // LiteAura's temporary test tool; the game shows it only for tests.
            "dev/skip" => {
                let hours = body["hours"].as_f64().filter(|h| (0.0..=720.0).contains(h)).ok_or("hours must be 0 to 720")?;
                let mut planet = self.founded()?;
                planet.time_at(wall);
                planet.clock.skip((hours * 3_600_000.0) as i64);
                let now = planet.time_at(wall);
                advance(&mut planet, catalog(), now);
                self.store.save(&planet)?;
                Ok(planet_view(&planet, catalog(), now))
            }
            _ => Err(format!("no route {path}")),
        }
    }

    fn founded(&self) -> Result<Planet, String> {
        self.store.load()?.ok_or_else(|| "found a planet first".into())
    }
}

fn no_planet(wall: i64) -> Value {
    json!({ "now_ms": wall, "planet": null })
}

/// The planet as it is now, for the widget: nothing is saved.
pub fn peek(store: &Store) -> Result<Option<Value>, String> {
    Ok(store.load()?.map(|mut planet| {
        let now = planet.time_at(now_ms());
        advance(&mut planet, catalog(), now);
        planet_view(&planet, catalog(), now)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(dir: &std::path::Path) -> Game {
        Game::new(Store::at(dir.to_path_buf()))
    }

    #[test]
    fn found_play_and_start_over() {
        let dir = tempfile::tempdir().unwrap();
        let g = game(dir.path());
        assert_eq!(g.answer("state", &Value::Null)["data"]["planet"], Value::Null);
        assert_eq!(g.answer("action", &json!({"type": "research", "tech": "fire"}))["success"], false);
        let v = g.answer("found", &json!({"climate": "temperate"}));
        assert_eq!(v["success"], true, "{v}");
        assert!(v["data"]["planet"]["seed"].is_number());
        assert_eq!(g.answer("found", &json!({"climate": "arid"}))["success"], false);
        let v = g.answer("action", &json!({"type": "research", "tech": "fire"}));
        assert_eq!(v["success"], true, "{v}");
        assert_eq!(g.answer("action", &json!({"type": "research", "tech": "nothing"}))["success"], false);
        assert_eq!(g.answer("presence", &json!({}))["success"], true);
        assert_eq!(g.answer("dev/skip", &json!({"hours": 6}))["success"], true);
        assert_eq!(g.answer("dev/skip", &json!({"hours": 9999}))["success"], false);
        g.answer("reset", &json!({}));
        assert_eq!(g.answer("state", &Value::Null)["data"]["planet"], Value::Null);
    }

    #[test]
    fn the_widget_reads_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let g = game(dir.path());
        assert!(peek(&g.store).unwrap().is_none());
        g.answer("found", &json!({"climate": "oceanic"}));
        let before = std::fs::read(g.store.planet_file()).unwrap();
        assert_eq!(peek(&g.store).unwrap().unwrap()["planet"]["climate"], "oceanic");
        assert_eq!(before, std::fs::read(g.store.planet_file()).unwrap());
    }
}
