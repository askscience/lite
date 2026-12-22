//! `plan_trip`: a travel plan put together from map data.
//!
//! LiteAura searches the web and has its local model write the prose. In Lite
//! the assistant is the model: it may pass its own text (the introduction, the
//! days, the themed guides) and this adds the place, the route and the cards.
//! Without text the days are filled with real places near the destination.

use serde_json::{json, Value};
use uuid::Uuid;

use lite_compat::errors::AppError;

use crate::cards::{Artifact, ArtifactAction, Coordinates, PlanDay, RouteMeta};
use crate::osm::{place_label, GeoPlace, OsmClient};

pub const MAX_DAYS: u32 = 30;
/// The themed guides and the kind of card each is.
pub const THEMES: &[(&str, &str)] = &[("nightlife", "site_info"), ("food", "poi_list"), ("culture", "monument_info")];

#[derive(Debug, Clone, Default)]
pub struct Request {
    pub destination: String,
    pub days: u32,
    pub profile: &'static str,
    pub from: Option<(f64, f64)>,
    pub narrative: Option<String>,
    pub plan: Vec<PlanDay>,
    /// Theme, title and text of each guide.
    pub guides: Vec<(String, String, String)>,
}

pub struct Plan {
    pub place: GeoPlace,
    /// The plan first, then the guides.
    pub cards: Vec<Artifact>,
    pub route: Option<Value>,
    /// Places the days were filled with, or could be.
    pub suggestions: Vec<GeoPlace>,
}

fn card(kind: &str, title: &str, destination: &str, at: Coordinates) -> Artifact {
    Artifact {
        id: Uuid::new_v4().to_string(),
        artifact_type: kind.into(),
        title: title.into(),
        subtitle: None,
        coordinates: Some(at),
        sections: vec![],
        actions: vec![],
        days: vec![],
        route: None,
        geometry: vec![],
        narrative: None,
        theme: None,
        destination: Some(destination.into()),
    }
}

/// Deals places over the days: two sights, a museum and a table each, never
/// the same place twice.
pub fn fill_days(days: u32, sights: &[GeoPlace], museums: &[GeoPlace], tables: &[GeoPlace]) -> Vec<PlanDay> {
    let mut seen = std::collections::HashSet::new();
    let mut unique = |v: &[GeoPlace]| -> std::collections::VecDeque<String> { v.iter().map(|p| p.display_name.clone()).filter(|n| seen.insert(n.clone())).collect() };
    let (mut s, mut m, mut t) = (unique(sights), unique(museums), unique(tables));
    (1..=days)
        .map(|day| {
            let items: Vec<String> = [s.pop_front(), m.pop_front(), t.pop_front(), s.pop_front()].into_iter().flatten().collect();
            PlanDay { day, title: String::new(), items }
        })
        .filter(|d| !d.items.is_empty())
        .collect()
}

pub async fn build(osm: &OsmClient, req: Request) -> Result<Plan, AppError> {
    let place = osm
        .geocode(&req.destination, Some(1))
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| AppError::BadRequest(format!("Could not find destination: {}", req.destination)))?;
    let route = match req.from {
        Some((lat, lon)) => osm.route(lat, lon, place.lat, place.lon, req.profile).await.ok(),
        None => None,
    };
    let mut suggestions = Vec::new();
    let mut days = req.plan;
    if days.is_empty() {
        // Soft: with Overpass busy the plan has no suggestions, not no plan.
        let mut near = Vec::new();
        for kind in ["tourism=attraction", "tourism=museum", "restaurant"] {
            near.push(osm.nearby_poi(place.lat, place.lon, 4000.0, Some(kind)).await.unwrap_or_default());
        }
        days = fill_days(req.days, &near[0], &near[1], &near[2]);
        suggestions = near.into_iter().flat_map(|v| v.into_iter().take(12)).collect();
    }
    let at = Coordinates { lat: place.lat, lon: place.lon };
    let name = place_label(&place);
    let mut main = card("travel_plan", &name, &req.destination, at.clone());
    main.theme = Some("overview".into());
    main.narrative = req.narrative.filter(|n| !n.trim().is_empty());
    main.days = days;
    main.route = route.as_ref().map(|r| RouteMeta { distance_km: r.total_distance_meters / 1000.0, duration_min: r.total_duration_seconds / 60.0 });
    main.geometry = route.as_ref().map(|r| thin(&r.geometry, 400)).unwrap_or_default();
    main.actions = vec![ArtifactAction { label: "Show route on map".into(), tool: "map_route".into(), params: json!({ "to_lat": place.lat, "to_lon": place.lon }) }];
    let mut cards = vec![main];
    for (theme, title, text) in req.guides {
        let kind = THEMES.iter().find(|(t, _)| *t == theme).map_or("site_info", |(_, k)| k);
        let mut g = card(kind, if title.trim().is_empty() { &theme } else { &title }, &req.destination, at.clone());
        g.subtitle = Some(name.clone());
        g.narrative = Some(text);
        g.theme = Some(theme);
        cards.push(g);
    }
    let route = route.map(|r| json!({ "distance_km": r.total_distance_meters / 1000.0, "duration_min": r.total_duration_seconds / 60.0, "geometry_points": r.geometry.len() }));
    Ok(Plan { place, cards, route, suggestions })
}

/// At most `max` points of a line, its ends kept: a saved card needs its shape,
/// not every bend.
pub fn thin(line: &[[f64; 2]], max: usize) -> Vec<[f64; 2]> {
    if line.len() <= max || max < 2 {
        return line.to_vec();
    }
    (0..max).map(|i| line[i * (line.len() - 1) / (max - 1)]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(n: &str) -> GeoPlace {
        GeoPlace { display_name: n.into(), lat: 0.0, lon: 0.0, category: None, place_type: None, name: None }
    }

    #[test]
    fn days_never_repeat_a_place_and_empty_ones_are_dropped() {
        let d = fill_days(3, &[p("Duomo"), p("Arco"), p("Torre")], &[p("Brera"), p("Duomo")], &[p("Da Gino")]);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].items, ["Duomo", "Brera", "Da Gino", "Arco"]);
        assert_eq!(d[1].items, ["Torre"]);
        assert!(fill_days(2, &[], &[], &[]).is_empty());
    }

    #[test]
    fn a_thinned_line_keeps_its_ends() {
        let l: Vec<[f64; 2]> = (0..1000).map(|i| [i as f64, 0.0]).collect();
        let t = thin(&l, 10);
        assert_eq!((t.len(), t[0][0], t[9][0]), (10, 0.0, 999.0));
        assert_eq!(thin(&l[..3], 10).len(), 3);
    }
}
