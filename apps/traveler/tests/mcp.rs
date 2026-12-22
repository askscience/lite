//! `lite-traveler --mcp` through its real stdio server, in a private home.
//! Nothing here asks the network: the map tools are only checked for what
//! they refuse.

use lite_mcp::testing::{Sandbox, TIMEOUT};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_lite-traveler");

#[test]
fn lists_liteauras_tools() {
    let sb = Sandbox::new("traveler");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-traveler");
    let tools = c.list_tools(TIMEOUT).unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "create_trip", "end_trip", "generate_diary", "get_active_trip", "get_diary", "get_trip", "list_diary", "list_locations", "list_trips", "map_poi", "map_reverse",
            "map_route", "map_search", "navigate_to", "pinned_tags", "plan_trip", "search_diary", "show_artifact", "start_trip", "submit_location", "trip_route", "trip_stats", "update_artifact"
        ]
    );
    assert!(tools.iter().find(|t| t.name == "generate_diary").unwrap().destructive());
    assert!(tools.iter().find(|t| t.name == "trip_stats").unwrap().read_only());
}

#[test]
fn trips_diary_and_cards() {
    let sb = Sandbox::new("traveler-e2e");
    let win = sb.listen("lite-traveler");
    let mut c = sb.start(BIN);

    let made = sb.ok(&mut c, "create_trip", json!({ "name": "Dolomiti", "description": "Laghi" }));
    assert_eq!(made["auto_started"], true);
    let id = made["trip"]["id"].as_str().unwrap().to_string();
    let second = sb.ok(&mut c, "new_trip", json!({ "name": "Later" }));
    assert_eq!((&second["auto_started"], &second["trip"]["status"]), (&json!(false), &json!("planned")));
    assert_eq!(sb.ok(&mut c, "get_active_trip", json!({}))["trip"]["id"], id.as_str());
    assert_eq!(sb.ok(&mut c, "list_trips", json!({}))["trips"].as_array().unwrap().len(), 2);
    sb.err(&mut c, "start_trip", json!({ "trip_id": id }));

    let l = sb.ok(&mut c, "submit_location", json!({ "latitude": 46.6943, "longitude": 12.0854, "speed": 1.2 }));
    assert_eq!(l["location"]["trip_id"], id.as_str(), "in the active trip");
    sb.ok(&mut c, "submit_location", json!({ "latitude": 46.7043, "longitude": 12.0854 }));
    sb.err(&mut c, "submit_location", json!({ "latitude": 120, "longitude": 12 }));
    let stats = sb.ok(&mut c, "trip_stats", json!({ "trip_id": id }));
    assert_eq!(stats["stats"]["point_count"], 2);
    assert!((stats["stats"]["total_distance_km"].as_f64().unwrap() - 1.11).abs() < 0.01);
    assert_eq!(sb.ok(&mut c, "trip_route", json!({ "trip_id": id }))["route"].as_array().unwrap().len(), 2);
    assert_eq!(sb.ok(&mut c, "list_locations", json!({ "limit": 1 }))["count"], 1);

    let e = sb.ok(&mut c, "generate_diary", json!({ "content": "- **Lago di Braies**: giro del lago" }));
    assert_eq!(e["entry"]["title"], "Dolomiti");
    let date = e["entry"]["date"].as_str().unwrap().to_string();
    assert_eq!(sb.ok(&mut c, "get_diary", json!({ "date": date }))["entry"]["trip_id"], id.as_str());
    assert_eq!(sb.ok(&mut c, "search_diary", json!({ "q": "braies" }))["entries"].as_array().unwrap().len(), 1);
    sb.err(&mut c, "get_diary", json!({ "date": "1999-01-01" }));
    sb.err(&mut c, "generate_diary", json!({ "date": "1999-01-01" }));

    let a = sb.ok(&mut c, "show_artifact", json!({ "title": "Roma", "type": "travel_plan", "days": [{ "day": 1, "title": "Centro", "items": ["Colosseo"] }], "coordinates": { "lat": 41.9, "lon": 12.5 } }));
    let card = a["artifact"]["id"].as_str().unwrap().to_string();
    let b = sb.ok(&mut c, "update_artifact", json!({ "artifact_id": card, "subtitle": "3 giorni" }));
    assert_eq!((&b["artifact"]["subtitle"], &b["artifact"]["days"][0]["items"][0]), (&json!("3 giorni"), &json!("Colosseo")));
    sb.err(&mut c, "update_artifact", json!({ "artifact_id": "nope" }));

    let msgs = win.messages();
    assert!(msgs.iter().any(|m| m == "refresh"), "{msgs:?}");
    assert!(msgs.contains(&format!("card {card}")), "{msgs:?}");
}

#[test]
fn a_map_tool_says_what_is_missing() {
    let sb = Sandbox::new("traveler-map");
    let mut c = sb.start(BIN);
    for (tool, args) in [
        ("map_reverse", json!({})),
        ("map_reverse", json!({ "lat": 45 })),
        ("map_poi", json!({ "lat": 95, "lon": 9 })),
        ("map_route", json!({ "to_lat": 45, "to_lon": 9 })),
        ("map_search", json!({})),
        ("navigate_to", json!({ "destination": "Roma" })),
    ] {
        let e = sb.err(&mut c, tool, args);
        assert!(!e.is_empty());
    }
}
