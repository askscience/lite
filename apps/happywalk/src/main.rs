//! lite-happywalk: Happy Walk, a detective story in a pastel voxel city.
//!
//! The game itself is LiteAura's Bevy crate (`game/`, copied by
//! scripts/sync-game.py), run natively on Wayland. This program is what its web
//! page and its server were: the panels over the game ([`panels`], [`glue`]),
//! the map ([`map`]), the sounds ([`sound`]), the model that plays the people of a
//! case ([`brain`]), dictation through the voice daemon ([`bus`]), recording
//! ([`clip`]), what is kept between two plays ([`save`]) and what to do without a
//! graphics card ([`help`]). [`probe`] is for measuring and tests.

mod brain;
mod bus;
mod clip;
mod glue;
mod help;
mod map;
mod panels;
mod probe;
mod save;
mod sound;
mod widget;

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use bevy::prelude::*;
use bevy::window::{PresentMode, WindowResolution};
use bevy::winit::{UpdateMode, WinitSettings};
use happywalk_game::bridge::{self, exports as game};
use lite_ui::i18n;

pub const APP: &str = "lite-happywalk";

const USAGE: &str = "usage: lite-happywalk [show | --widgets | --import [LOCALSTORAGE_FILE]]";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("show") => play(),
        Some("--widgets") => widget::run(),
        Some(help::FLAG) => std::process::exit(help::run(args.get(1).map(String::as_str))),
        Some("--import") => std::process::exit(save::command(args.get(1).map(std::path::Path::new))),
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
}

/// On a laptop with two graphics cards the game asks for the stronger one,
/// unless the user chose (`DRI_PRIME`). Mesa reads the variable for GL; Vulkan is
/// asked by Bevy itself.
fn prefer_strong_card() {
    if std::env::var_os("DRI_PRIME").is_none() {
        // SAFETY: at the very start, before any other thread.
        unsafe { std::env::set_var("DRI_PRIME", "1") };
    }
}

fn play() {
    if lite_core::bus::send(APP, "show") {
        return;
    }
    prefer_strong_card();
    help::watch();
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    let mut save = save::Save::user();
    save.first_start();
    let voice = match bus::start() {
        Ok(rx) => rx,
        Err(e) => {
            eprintln!("{APP}: message socket: {e}");
            std::process::exit(1);
        }
    };
    let sound = Arc::new(AtomicBool::new(save.text(save::SOUND) != "off"));
    sound::start(sound.clone());

    // The town is the player's: its name is its seed. Before a name is chosen
    // the game starts in one it suggests.
    let kept = save.text(save::CITY).trim().to_string();
    let town = if kept.is_empty() { panels::suggest_town("") } else { kept };
    let seed = std::env::var("LITE_HAPPYWALK_SEED").ok().and_then(|s| s.parse().ok());
    bridge::connect(Box::new(brain::Host));
    game::hw_status(&serde_json::json!({ "voice": "off", "lang": i18n::language() }).to_string());
    if seed.is_none() {
        // Its name, so the people of the case know where they live.
        game::hw_city(&town);
    }
    let window = Window {
        title: "Happy Walk".into(),
        // The Wayland app id.
        name: Some(APP.into()),
        resolution: WindowResolution::new(1200, 760),
        decorations: false,
        present_mode: PresentMode::AutoVsync,
        ..default()
    };
    let ui = glue::Ui::new(save, &town, sound, voice);
    let exit = happywalk_game::app(seed.unwrap_or_else(|| game::hw_city_seed(&town)) as u64, window)
        // Without the focus the game goes on, at half the pace.
        .insert_resource(WinitSettings { focused_mode: UpdateMode::Continuous, unfocused_mode: UpdateMode::reactive_low_power(Duration::from_millis(33)) })
        .insert_non_send(ui)
        .add_plugins((glue::GluePlugin, probe::ProbePlugin))
        .add_systems(PostStartup, help::first_frame)
        .run();
    bus::stop();
    if exit.is_error() {
        std::process::exit(1);
    }
}
