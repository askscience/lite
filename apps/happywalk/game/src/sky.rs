//! `SkyPlugin`: the light. A whole day goes by in a few minutes: a fresh
//! morning, a pastel noon, a pink evening, a blue night with the city's
//! lights on, and a peach dawn. Everything comes from one number, the time
//! of day ([`Daylight`]).
//!
//! * **One directional light** is the sun by day and the moon by night
//!   (WebGL2 takes one well; a second one, even dark, breaks the shadows).
//! * **The city's lights**: lit windows, lanterns, headlights and the
//!   cinema's screen glow with the [`NightGlow`] material, whose emission is
//!   turned up as the night comes; and a few real lights, the lamp posts
//!   nearest the character, throw pools of light on the street.

use bevy::light::CascadeShadowConfigBuilder;
use bevy::prelude::*;

use crate::city::CitySeed;
use crate::gen;
use crate::player::Player;
use crate::vox::NightGlow;

/// Where the day is.
#[derive(Resource, Clone, Copy, Debug)]
pub struct Daylight {
    /// The time of day, 0 to 1: 0 is early morning, 0.4 noon, 0.6 evening,
    /// 0.8 night, 0.97 dawn.
    pub time: f32,
    /// Seconds for a whole day; 0 stops the clock.
    pub cycle: f32,
    /// How much of the night there is: 0 by day, 1 in the dark.
    pub night: f32,
    /// Where the day starts, as a time of day (`?time=` for tests).
    pub start: f32,
    /// Which day it is, counted from the start: what goes on in town
    /// changes from day to day (`events.rs`).
    pub day: u32,
}

impl Default for Daylight {
    fn default() -> Self {
        Self {
            time: 0.15,
            cycle: 480.0,
            night: 0.0,
            start: 0.15,
            day: 0,
        }
    }
}

/// The time of day `seconds` after a start at `start`.
pub fn time_at(seconds: f32, cycle: f32, start: f32) -> f32 {
    if cycle <= 0.0 {
        return start.rem_euclid(1.0);
    }
    (start + seconds / cycle).rem_euclid(1.0)
}

/// Which day it is `seconds` after a start at `start` (0 the first).
pub fn day_at(seconds: f32, cycle: f32, start: f32) -> u32 {
    if cycle <= 0.0 {
        return 0;
    }
    (start + seconds / cycle).max(0.0).floor() as u32
}

/// How far shadows are drawn from the camera, in metres.
pub const SHADOWS_TO: f32 = 38.0;

#[derive(Component)]
struct Sun;

/// A real light at a lamp post near the character, on at night.
#[derive(Component)]
struct StreetLight;

/// How many lamp posts near the character light the street for real.
const STREET_LIGHTS: usize = 6;

pub struct SkyPlugin;

impl Plugin for SkyPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Daylight>()
            .insert_resource(ClearColor(MORNING.sky))
            // Shadows reach 38 m: a map half the default size is sharp
            // enough for blocky shapes, and a quarter of the work.
            .insert_resource(bevy::light::DirectionalLightShadowMap { size: 1024 })
            .add_systems(Startup, setup)
            .add_systems(Update, (turn, street_lights));
    }
}

/// The light at one moment of the day.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub sky: Color,
    pub sun: Color,
    pub illuminance: f32,
    pub ambient: Color,
    pub brightness: f32,
    /// The light's height above the horizon, in radians.
    pub height: f32,
    /// Round the horizon, in radians.
    pub around: f32,
    /// How much the city glows (0 by day, 1 at night).
    pub glow: f32,
}

// A warm sun and a cool, weaker sky light: faces in the sun are warm, faces
// in shade lean blue-violet, so every block reads as a volume.
const MORNING: Look = Look {
    sky: Color::srgb(0.72, 0.86, 0.98),
    sun: Color::srgb(1.0, 0.94, 0.84),
    illuminance: 10500.0,
    ambient: Color::srgb(0.72, 0.78, 1.0),
    brightness: 600.0,
    height: 0.55,
    around: -0.4,
    glow: 0.0,
};

const DAY: Look = Look {
    sky: Color::srgb(0.66, 0.84, 0.99),
    sun: Color::srgb(1.0, 0.92, 0.78),
    illuminance: 12500.0,
    ambient: Color::srgb(0.70, 0.76, 1.0),
    brightness: 640.0,
    height: 0.95,
    around: 0.6,
    glow: 0.0,
};

const EVENING: Look = Look {
    sky: Color::srgb(0.98, 0.78, 0.74),
    sun: Color::srgb(1.0, 0.72, 0.52),
    illuminance: 7600.0,
    ambient: Color::srgb(0.76, 0.66, 1.0),
    brightness: 560.0,
    height: 0.32,
    around: 1.5,
    glow: 0.15,
};

const DUSK: Look = Look {
    sky: Color::srgb(0.56, 0.44, 0.70),
    sun: Color::srgb(1.0, 0.60, 0.50),
    illuminance: 2600.0,
    ambient: Color::srgb(0.62, 0.56, 0.95),
    brightness: 380.0,
    height: 0.14,
    around: 1.85,
    glow: 0.7,
};

// The moon: a weak, cool light from high up, the other side of the sky.
const NIGHT: Look = Look {
    sky: Color::srgb(0.10, 0.13, 0.27),
    sun: Color::srgb(0.62, 0.72, 1.0),
    illuminance: 1300.0,
    ambient: Color::srgb(0.42, 0.50, 0.95),
    brightness: 210.0,
    height: 0.9,
    around: 3.6,
    glow: 1.0,
};

const DAWN: Look = Look {
    sky: Color::srgb(0.98, 0.80, 0.70),
    sun: Color::srgb(1.0, 0.78, 0.62),
    illuminance: 5200.0,
    ambient: Color::srgb(0.78, 0.70, 0.98),
    brightness: 460.0,
    height: 0.2,
    around: -0.9,
    glow: 0.35,
};

/// The day's moments, in order, by time of day.
const DAY_KEYS: [(f32, Look); 8] = [
    (0.0, MORNING),
    (0.3, DAY),
    (0.55, EVENING),
    (0.64, DUSK),
    (0.72, NIGHT),
    (0.92, NIGHT),
    (0.97, DAWN),
    (1.0, MORNING),
];

fn mix(a: &Look, b: &Look, t: f32) -> Look {
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    Look {
        sky: a.sky.mix(&b.sky, t),
        sun: a.sun.mix(&b.sun, t),
        illuminance: lerp(a.illuminance, b.illuminance),
        ambient: a.ambient.mix(&b.ambient, t),
        brightness: lerp(a.brightness, b.brightness),
        height: lerp(a.height, b.height),
        around: lerp(a.around, b.around),
        glow: lerp(a.glow, b.glow),
    }
}

/// The light at a time of day, eased between the day's moments.
pub fn look_at(time: f32) -> Look {
    let time = time.rem_euclid(1.0);
    for pair in DAY_KEYS.windows(2) {
        let ((t0, a), (t1, b)) = (pair[0], pair[1]);
        if time <= t1 {
            let t = ((time - t0) / (t1 - t0)).clamp(0.0, 1.0);
            return mix(&a, &b, t * t * (3.0 - 2.0 * t));
        }
    }
    MORNING
}

fn setup(mut commands: Commands) {
    commands.spawn((
        Sun,
        DirectionalLight {
            shadow_maps_enabled: true,
            ..default()
        },
        // Shadows are the dearest thing drawn (the city is rendered twice):
        // one cascade, and only as far as a shadow can be told from haze.
        CascadeShadowConfigBuilder {
            num_cascades: 1,
            maximum_distance: SHADOWS_TO,
            ..default()
        }
        .build(),
        Transform::default(),
    ));
    commands.insert_resource(GlobalAmbientLight {
        color: MORNING.ambient,
        brightness: MORNING.brightness,
        ..default()
    });
    for _ in 0..STREET_LIGHTS {
        commands.spawn((
            StreetLight,
            PointLight {
                color: Color::srgb(1.0, 0.82, 0.55),
                intensity: 0.0,
                range: 9.0,
                radius: 0.15,
                shadow_maps_enabled: false,
                ..default()
            },
            Transform::from_xyz(0.0, -100.0, 0.0),
            Visibility::Hidden,
        ));
    }
}

/// How bright the glowing things are at full night (the camera's exposure
/// divides it down to about a lamp's brightness on screen).
const GLOW_NITS: f32 = 420.0;

fn turn(
    time: Res<Time>,
    mut daylight: ResMut<Daylight>,
    mut sky: ResMut<ClearColor>,
    mut ambient: ResMut<GlobalAmbientLight>,
    mut suns: Query<(&mut DirectionalLight, &mut Transform), With<Sun>>,
    mut fogs: Query<&mut DistanceFog>,
    wardrobe: Res<crate::bridge::Wardrobe>,
    cameras: Query<&Transform, (With<crate::camera::FollowCamera>, Without<Sun>)>,
    glow: Option<Res<NightGlow>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    daylight.time = time_at(time.elapsed_secs(), daylight.cycle, daylight.start);
    daylight.day = day_at(time.elapsed_secs(), daylight.cycle, daylight.start);
    // The wardrobe is a studio: always in the light of a fine morning.
    let look = if wardrobe.0 {
        look_at(0.2)
    } else {
        look_at(daylight.time)
    };
    daylight.night = if wardrobe.0 { 0.0 } else { look.glow };
    sky.0 = look.sky;
    for mut fog in &mut fogs {
        fog.color = sky.0;
    }
    ambient.color = look.ambient;
    ambient.brightness = look.brightness;
    if let Some(glow) = glow {
        // Touched only when it changes: a material written to is prepared
        // again for the GPU.
        let emissive = LinearRgba::rgb(1.0, 0.62, 0.26) * (daylight.night * GLOW_NITS);
        if materials
            .get(&glow.0)
            .is_some_and(|m| m.emissive != emissive)
        {
            if let Some(mut material) = materials.get_mut(&glow.0) {
                material.emissive = emissive;
            }
        }
    }
    if let Ok((mut sun, mut transform)) = suns.single_mut() {
        sun.color = look.sun;
        sun.illuminance = look.illuminance;
        let from = Vec3::new(
            look.around.cos() * look.height.cos(),
            look.height.sin(),
            look.around.sin() * look.height.cos(),
        );
        *transform = Transform::from_translation(from * 50.0).looking_at(Vec3::ZERO, Vec3::Y);
        // In the wardrobe it lights the figure from where the camera looks,
        // a little from above: a studio light.
        if wardrobe.0 {
            if let Ok(camera) = cameras.single() {
                transform.rotation = camera.rotation * Quat::from_rotation_x(-0.35);
            }
        }
    }
}

/// The lamp posts within `reach` metres of `at`, nearest first.
pub fn lamps_near(seed: u64, at: Vec2, reach: f32) -> Vec<Vec2> {
    let home = gen::chunk_of(at);
    let mut lamps: Vec<Vec2> = Vec::new();
    for dx in -1..=1 {
        for dz in -1..=1 {
            let chunk = gen::chunk(seed, home + IVec2::new(dx, dz));
            lamps.extend(
                chunk
                    .props
                    .iter()
                    .filter(|p| p.model == "lamp" && p.at.distance(at) <= reach)
                    .map(|p| p.at),
            );
        }
    }
    lamps.sort_by(|a, b| a.distance_squared(at).total_cmp(&b.distance_squared(at)));
    lamps
}

/// At night, the lamp posts nearest the character light the street.
fn street_lights(
    daylight: Res<Daylight>,
    seed: Res<CitySeed>,
    players: Query<&Transform, With<Player>>,
    mut lights: Query<
        (&mut PointLight, &mut Transform, &mut Visibility),
        (With<StreetLight>, Without<Player>),
    >,
    inside: Res<crate::rooms::Inside>,
    mut last: Local<Option<(IVec2, u64)>>,
    mut spots: Local<Vec<Vec2>>,
) {
    let on = daylight.night > 0.25 && inside.0.is_none();
    let Ok(player) = players.single() else { return };
    let at = Vec2::new(player.translation.x, player.translation.z);
    // Where the lights go changes only when the character moves on a few
    // metres: the lamps are worked out from the seed then.
    let cell = (at / 6.0).floor().as_ivec2();
    if *last != Some((cell, seed.0)) {
        *last = Some((cell, seed.0));
        *spots = lamps_near(seed.0, at, 30.0);
    }
    let strength = ((daylight.night - 0.25) / 0.5).clamp(0.0, 1.0);
    for (i, (mut light, mut transform, mut visibility)) in lights.iter_mut().enumerate() {
        // A light that is off is hidden, not only dark: the camera keeps one
        // light cluster, so every light it sees costs on every pixel.
        match spots.get(i) {
            Some(spot) if on => {
                light.intensity = 600_000.0 * strength;
                transform.translation = Vec3::new(spot.x, 3.25, spot.y);
                visibility.set_if_neq(Visibility::Inherited);
            }
            _ => {
                light.intensity = 0.0;
                visibility.set_if_neq(Visibility::Hidden);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_goes_round() {
        assert_eq!(time_at(0.0, 100.0, 0.25), 0.25);
        assert!((time_at(50.0, 100.0, 0.75) - 0.25).abs() < 1e-6);
        assert_eq!(time_at(42.0, 0.0, 0.3), 0.3);
        // Day is light and does not glow; night is dark and glows.
        let (noon, night) = (look_at(0.3), look_at(0.8));
        assert_eq!(noon.glow, 0.0);
        assert_eq!(night.glow, 1.0);
        assert!(noon.illuminance > night.illuminance * 5.0);
        assert!(noon.brightness > night.brightness);
        // No jump from one day to the next.
        let (end, start) = (look_at(0.9999), look_at(0.0));
        assert!((end.illuminance - start.illuminance).abs() < 50.0);
        // The evening glows a little, the dusk more.
        assert!(look_at(0.6).glow > 0.0 && look_at(0.6).glow < look_at(0.68).glow);
    }

    #[test]
    fn lamps_are_found_near_the_character() {
        let lamps = lamps_near(7, Vec2::new(11.0, 11.0), 30.0);
        assert!(!lamps.is_empty());
        let d: Vec<f32> = lamps
            .iter()
            .map(|l| l.distance(Vec2::new(11.0, 11.0)))
            .collect();
        assert!(d.windows(2).all(|w| w[0] <= w[1]));
    }
}
