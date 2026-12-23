//! Measuring and tests, off unless asked for by the environment:
//!
//! - `LITE_HAPPYWALK_LOG=1`: the graphics card, then every three seconds the frame
//!   rate, the slowest frame, how many panels were painted, what is drawn, where
//!   the character is, and the model's times; a line too whenever the case, the
//!   room or who is spoken to changes, and where a painted panel's buttons are;
//! - `LITE_HAPPYWALK_THREADS=1,2,3`: other thread counts (files, sounds and
//!   meshes, a frame's work), `0` for Bevy's own;
//! - `LITE_HAPPYWALK_TEST=daytime:0.8:0,place:20:-14:1.5,siren:car_fire,ride:bike,light2:500`:
//!   the calls LiteAura's page offers its tests (`happywalkHost`), made once, four
//!   seconds after the start;
//! - `LITE_HAPPYWALK_SEED=2026`: the town of that seed.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use happywalk_game::bridge::exports as game;

use crate::panels::{Panels, Part};

/// Panels painted and uploaded since the last line.
static PAINTED: AtomicU32 = AtomicU32::new(0);

fn asked() -> bool {
    static LOG: OnceLock<bool> = OnceLock::new();
    *LOG.get_or_init(|| std::env::var_os("LITE_HAPPYWALK_LOG").is_some())
}

/// A panel was painted.
pub fn painted(panels: &Panels, part: Part) {
    PAINTED.fetch_add(1, Ordering::Relaxed);
    if asked() && matches!(part, Part::Notebook | Part::Note) {
        let buttons: Vec<String> = panels.buttons(part).map(|(act, (x, y))| format!("{act:?} {x:.0} {y:.0}")).collect();
        eprintln!("buttons {part:?}: {}", buttons.join("; "));
    }
}

pub struct ProbePlugin;

impl Plugin for ProbePlugin {
    fn build(&self, app: &mut App) {
        if asked() {
            app.add_systems(PostStartup, card).add_systems(Last, (frames, case));
        }
        if let Ok(calls) = std::env::var("LITE_HAPPYWALK_TEST") {
            app.insert_resource(Calls(calls)).add_systems(Update, call);
        }
    }
}

fn card(info: Option<Res<RenderAdapterInfo>>) {
    if let Some(i) = info {
        eprintln!("card: {} ({:?}, {})", i.name, i.backend, i.driver_info);
    }
}

fn frames(time: Res<Time<Real>>, windows: Query<&Window>, mut count: Local<(u32, f32, f32)>) {
    let dt = time.delta_secs();
    *count = (count.0 + 1, count.1 + dt, count.2.max(dt));
    if count.1 >= 3.0 {
        let size = windows.single().map(|w| (w.physical_width(), w.physical_height())).unwrap_or_default();
        eprintln!(
            "{:.1} frames/s, slowest {:.1} ms, {}x{}, {} panels painted, {}, at {}",
            count.0 as f32 / count.1,
            count.2 * 1000.0,
            size.0,
            size.1,
            PAINTED.swap(0, Ordering::Relaxed),
            game::hw_render(),
            game::hw_state(),
        );
        *count = (0, 0.0, 0.0);
    }
}

fn case(mut last: Local<String>) {
    let now = crate::glue::parse(&game::hw_case());
    let line = format!("case: {}, room {}, with {}, suspects {}", now["phase"], now["room"], now["talking"]["who"], now["suspects"].as_array().map_or(0, Vec::len));
    if *last != line {
        eprintln!("{line}");
        *last = line;
    }
}

#[derive(Resource)]
struct Calls(String);

fn call(time: Res<Time<Real>>, mut calls: ResMut<Calls>, mut commands: Commands) {
    if calls.0.is_empty() || time.elapsed_secs() < 4.0 {
        return;
    }
    for c in std::mem::take(&mut calls.0).split(',') {
        let mut parts = c.split(':');
        let name = parts.next().unwrap_or("");
        let rest: Vec<&str> = parts.collect();
        let n = |i: usize| rest.get(i).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        match name {
            "daytime" => game::hw_daytime(n(0), n(1)),
            "place" => game::hw_place(n(0), n(1), n(2)),
            "siren" => game::hw_siren(rest.first().unwrap_or(&"car_ambulance")),
            "ride" => game::hw_ride(rest.first().unwrap_or(&"walk")),
            // A second sun of so many lux: does it spoil the shadows, as in WebGL2?
            "light2" => { commands.spawn(DirectionalLight { illuminance: n(0), ..default() }); }
            _ => eprintln!("LITE_HAPPYWALK_TEST: no call {name}"),
        }
    }
}
