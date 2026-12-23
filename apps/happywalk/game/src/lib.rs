//! Happy Walk: a detective story in a pastel voxel city. The character is
//! the assistant of a detective who is never seen (the player): clients
//! come to the office, suspects are found in their shops and homes, and are
//! questioned in a real chat with the user's language model playing them.
//! This crate is the game, copied from LiteAura's `happywalk` plugin
//! (scripts/sync-game.py) and run natively: `lite-happywalk` opens its window,
//! draws the notebook, the map and the wardrobe, and connects it to Lite's
//! language model and speech recognition.
//!
//! One Bevy plugin per module:
//!
//! * [`bridge`] — `LiteAuraBridge`: the page's calls in, requests to the
//!   language model out. Nothing here blocks a frame.
//! * [`telemetry`] — how long the model takes, and what is drawn.
//! * [`control`] — keys, a touch joystick, a tap on the ground.
//! * [`vox`] — voxel models, all of 4 cm cubes: built from recipes in
//!   `models.rs` and meshed at build time, found by name.
//! * [`gen`] — the city generator: a seed in, lots, props and places out.
//! * [`case`] — the mystery generator: a fair case for a city and a level.
//! * [`city`] — the chunks of the city around the player, and its solids.
//! * [`rooms`] — inside places, built when entered: the office, shops, homes.
//! * [`sky`] — the light: a day of a few minutes, a night with the city's lights.
//! * [`figure`] — the character and the passers-by, sculpted from a look.
//! * [`player`] — the character: walking, turning, bumping.
//! * [`ride`] — the character's own bicycle and car.
//! * [`camera`] — third person, following softly; into rooms from the front.
//! * [`studio`] — where the character is dressed: a podium before a painted town.
//! * [`movers`] — where everything that moves is, for whoever must avoid it.
//! * [`npc`] — passers-by on the pavements.
//! * [`traffic`] — cars and bikes that always stop for the character, and
//!   sirens they pull over for ([`beacons`] says where the beacons are).
//! * [`police`] — the police and an officer at the scene of a case.
//! * [`parking`] — where the character's own bike and car were left.
//! * [`crossings`] — zebra crossings, traffic lights and bike lanes.
//! * [`park`] — parks with a pond: the water, fish, ducks, pigeons, a squirrel, gulls.
//! * [`sound`] — what the character hears, for the page to play.
//! * [`nav`] — a tap on the ground: the way there, walked alone.
//! * [`events`] — what goes on in town: concerts, markets, films, marches.
//! * [`minimap`] — the map in a corner of the page, with where to go.
//! * [`mystery`] — the case in play: the office, the people, the chat, the accusation.
//! * [`hud`] — bubbles over whoever answers, notices, timings.

// Bevy's queries are long types and its systems take what they use.
#![allow(
    clippy::type_complexity,
    clippy::too_many_arguments,
    clippy::chunks_exact_to_as_chunks
)]

pub mod beacons;
pub mod bridge;
pub mod camera;
pub mod case;
pub mod city;
pub mod control;
pub mod crossings;
pub mod events;
pub mod figure;
pub mod gen;
pub mod hud;
pub mod minimap;
pub mod movers;
pub mod mystery;
pub mod nav;
pub mod npc;
pub mod park;
pub mod parking;
pub mod player;
pub mod police;
pub mod ride;
pub mod rooms;
pub mod sky;
pub mod sound;
pub mod studio;
pub mod telemetry;
pub mod traffic;
pub mod vox;
pub mod voxmesh;

use bevy::app::{TaskPoolOptions, TaskPoolThreadAssignmentPolicy};
use bevy::prelude::*;

/// The game, in the city grown from `seed`, in `window`.
pub fn app(seed: u64, window: Window) -> App {
    let mut app = App::new();
    app.insert_resource(city::CitySeed(seed));
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(window),
                ..default()
            })
            .set(TaskPoolPlugin {
                task_pool_options: threads(),
            })
            .set(bevy::log::LogPlugin {
                level: bevy::log::Level::WARN,
                ..default()
            }),
    )
    .add_plugins((
        telemetry::TelemetryPlugin,
        bridge::LiteAuraBridgePlugin,
        control::ControlPlugin,
        vox::VoxPlugin,
        sky::SkyPlugin,
        city::CityPlugin,
        player::PlayerPlugin,
        camera::CameraPlugin,
    ))
    // A tuple holds fifteen plugins at most: the rest in a second one.
    .add_plugins((
        studio::StudioPlugin,
        mystery::MysteryPlugin,
        npc::NpcPlugin,
        traffic::TrafficPlugin,
        crossings::CrossingsPlugin,
        park::ParkPlugin,
        sound::SoundPlugin,
        police::PolicePlugin,
        parking::ParkingPlugin,
        nav::NavPlugin,
        rooms::RoomsPlugin,
        hud::HudPlugin,
        ride::RidePlugin,
        events::EventsPlugin,
        minimap::MinimapPlugin,
    ));
    app
}

/// Bevy takes every core there is. A frame's work here is a few milliseconds in
/// short pieces: spread over sixteen threads they wake each other more than they
/// work, and on a busy computer the frame waits for the last one.
fn threads() -> TaskPoolOptions {
    let policy = |max_threads| TaskPoolThreadAssignmentPolicy {
        min_threads: 1,
        max_threads,
        percent: 1.0,
        on_thread_spawn: None,
        on_thread_destroy: None,
    };
    // Other counts, for measuring; 0: Bevy's own.
    let asked = std::env::var("LITE_HAPPYWALK_THREADS").unwrap_or_default();
    let counts: Vec<usize> = asked.split(',').filter_map(|n| n.trim().parse().ok()).collect();
    let (io, sums, frame) = match counts[..] {
        [0] => return default(),
        [io, sums, frame] => (io.max(1), sums.max(1), frame.max(1)),
        _ => (1, 2, 3),
    };
    TaskPoolOptions {
        io: policy(io),
        async_compute: policy(sums),
        compute: policy(frame),
        ..default()
    }
}
