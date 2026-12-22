//! The core of lite-traveler: everything LiteAura's Traveler does without its
//! window. LiteAura keeps this logic in its server (`src/services`), in the
//! `shiny-osm` crate and in the plugin's agent tools; here it is one crate
//! with no async host behind it.
//!
//! - [`osm`]: places, directions, points of interest, the guidance along a
//!   route and the filter that steadies GPS reports (the `shiny-osm` crate);
//! - [`guide`]: one navigation in progress (`services/guidance.rs`);
//! - [`gps`]: positions from gpsd (`services/gpsd.rs`);
//! - [`store`]: trips, points, diary entries and saved cards in SQLite, with
//!   LiteAura's tables;
//! - [`diary`]: a day's entry written from its points;
//! - [`plan`]: a trip plan put together from map data;
//! - [`cards`]: the assistant's cards (`shiny_plugin_sdk::artifacts`);
//! - [`mvt`], [`tiles`]: OpenFreeMap's vector tiles, decoded and cached.

pub mod cards;
pub mod diary;
pub mod gps;
pub mod guide;
pub mod mvt;
pub mod osm;
pub mod plan;
pub mod store;
pub mod tiles;

/// The plugin's SQL migrations, in order.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init.sql", include_str!("../migrations/001_init.sql")),
    ("002_drop_duplicate_artifact_index.sql", include_str!("../migrations/002_drop_duplicate_artifact_index.sql")),
];
