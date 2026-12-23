//! `EventsPlugin`: what goes on in town. Now and then a square has a
//! concert in the evening or a market in the morning, a street musician
//! plays by a fountain, a park shows a film on an open-air screen at night,
//! and a march with placards and a banner walks down a street.
//!
//! What happens where and when comes from the city's seed and the day
//! ([`Daylight::day`]): the same town has the same happenings on the same
//! day, and different ones the next. The schedule is plain functions with no
//! engine in them ([`happenings`], [`Happening::at`]); the plugin puts on
//! the ones near the character and takes them down when it walks away or
//! their time is over.
//!
//! The stage, the stalls and the screen stand on ground that squares and
//! parks keep clear ([`gen::EVENT_GROUND`]). Everyone and everything put up
//! is in [`Movers::crowd`]: the character bumps into it and cars stop for
//! it, so a march holds up the traffic behind it.

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, PI};

use bevy::prelude::*;

use crate::bridge::HostStatus;
use crate::city::{CitySeed, PITCH};
use crate::figure::Look;
use crate::gen::{self, LotKind, SolidKind, EVENT_GROUND};
use crate::hud::OtherSaid;
use crate::movers::{Mover, Movers};
use crate::npc::{dress, NpcLeg};
use crate::player::{Player, PlayerSet};
use crate::sky::Daylight;
use crate::vox::VoxLibrary;

/// What kind of happening.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Concert,
    Cinema,
    Market,
    Busker,
    March,
}

impl Kind {
    pub const ALL: [Kind; 5] = [
        Kind::Concert,
        Kind::Cinema,
        Kind::Market,
        Kind::Busker,
        Kind::March,
    ];

    /// Its name for the page (`hw_map`).
    pub fn name(self) -> &'static str {
        match self {
            Kind::Concert => "concert",
            Kind::Cinema => "cinema",
            Kind::Market => "market",
            Kind::Busker => "busker",
            Kind::March => "march",
        }
    }

    /// When in the day it is on: from, to (times of day, see [`Daylight`]).
    pub fn hours(self) -> (f32, f32) {
        match self {
            // From the pink evening into the night.
            Kind::Concert => (0.58, 0.9),
            // Only in the dark.
            Kind::Cinema => (0.68, 0.94),
            Kind::Market => (0.04, 0.42),
            Kind::Busker => (0.18, 0.56),
            Kind::March => (0.12, 0.4),
        }
    }
}

/// One happening: what, where, on which day.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Happening {
    pub kind: Kind,
    /// The lot it is held on; a march starts by it.
    pub chunk: IVec2,
    pub day: u32,
    /// A march walks towards `+x` (1) or `-x` (-1).
    pub way: i32,
}

/// How many chunks a march walks along its street.
pub const MARCH_CHUNKS: f32 = 4.0;

impl Happening {
    /// Whether it is on at `time` of day.
    pub fn on_at(&self, time: f32) -> bool {
        let (from, to) = self.kind.hours();
        (from..to).contains(&time)
    }

    /// How far through it is at `time`, 0 to 1.
    pub fn progress(&self, time: f32) -> f32 {
        let (from, to) = self.kind.hours();
        ((time - from) / (to - from)).clamp(0.0, 1.0)
    }

    /// Where it is at `time`: the middle of its ground, or where the march
    /// has got to, down the middle of its street.
    pub fn at(&self, time: f32) -> Vec2 {
        let lot = gen::centre(self.chunk);
        match self.kind {
            Kind::Concert | Kind::Market | Kind::Cinema => lot + EVENT_GROUND.0,
            Kind::Busker => lot + BUSKER,
            Kind::March => {
                let half = MARCH_CHUNKS * PITCH / 2.0;
                let along = (self.progress(time) * 2.0 - 1.0) * half * self.way as f32;
                Vec2::new(lot.x + along, lot.y - PITCH / 2.0)
            }
        }
    }

    /// Which way it faces, as the character's facing (0 looks down `-z`).
    pub fn facing(&self) -> f32 {
        match self.kind {
            Kind::March => -FRAC_PI_2 * self.way as f32,
            _ => 0.0,
        }
    }
}

/// Where the street musician plays: beside the fountain, looking out.
const BUSKER: Vec2 = Vec2::new(0.0, 3.1);

/// A roll of the dice for a chunk on a day.
fn roll(seed: u64, chunk: IVec2, day: u32, salt: u32) -> u32 {
    gen::chance(seed, chunk, 900 + salt + (day % 4096) * 8) % 100
}

/// The happenings held on one lot on one day (none, mostly).
pub fn happenings(seed: u64, day: u32, chunk: IVec2) -> Vec<Happening> {
    let mut out = Vec::new();
    let mut add = |kind, way| {
        out.push(Happening {
            kind,
            chunk,
            day,
            way,
        })
    };
    match gen::lot_kind(seed, chunk) {
        LotKind::Square => {
            if roll(seed, chunk, day, 0) < 28 {
                add(Kind::Concert, 1);
            }
            if roll(seed, chunk, day, 1) < 35 {
                add(Kind::Market, 1);
            }
            if roll(seed, chunk, day, 2) < 30 {
                add(Kind::Busker, 1);
            }
        }
        LotKind::Park if roll(seed, chunk, day, 3) < 25 => add(Kind::Cinema, 1),
        _ => {}
    }
    // Marches start on a coarse grid of lots, so two never walk the same
    // street at once.
    if chunk.x.rem_euclid(6) == 0
        && chunk.y.rem_euclid(3) == 0
        && gen::district(seed, chunk) != gen::District::Green
        && roll(seed, chunk, day, 4) < 35
    {
        let way = if roll(seed, chunk, day, 5) < 50 {
            1
        } else {
            -1
        };
        add(Kind::March, way);
    }
    out
}

/// The happenings on at `time` within `reach` metres of `at`, nearest first.
pub fn on_near(seed: u64, day: u32, time: f32, at: Vec2, reach: f32) -> Vec<Happening> {
    let home = gen::chunk_of(at);
    // A march may have started a few lots away.
    let chunks = (reach / PITCH).ceil() as i32 + MARCH_CHUNKS as i32;
    let mut found: Vec<Happening> = Vec::new();
    for dx in -chunks..=chunks {
        for dz in -chunks..=chunks {
            for happening in happenings(seed, day, home + IVec2::new(dx, dz)) {
                if happening.on_at(time) && happening.at(time).distance(at) <= reach {
                    found.push(happening);
                }
            }
        }
    }
    found.sort_by(|a, b| a.at(time).distance(at).total_cmp(&b.at(time).distance(at)));
    found
}

/// The happenings on now around the character, for the map.
#[derive(Resource, Default, Debug)]
pub struct Happenings {
    pub on: Vec<(Kind, Vec2)>,
}

/// The root of a happening put up in the world. Its pieces are children.
#[derive(Component)]
pub struct Crowd {
    happening: Happening,
    /// What can be walked into, in the root's own space: middle, half size.
    boxes: Vec<(Vec2, Vec2, SolidKind, &'static str)>,
    /// Seconds to the next song or chant.
    voice: f32,
}

/// How someone in a crowd moves.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Manner {
    /// Bouncing to the music.
    Dance,
    /// In a deck chair.
    Sit,
    /// Walking with the march.
    March,
    /// Up and down in front of the stalls.
    Browse,
    /// Standing, now and then shifting.
    Stand,
}

#[derive(Component)]
struct Extra {
    manner: Manner,
    /// Where it stands in its happening, and which way it looks.
    home: Vec3,
    facing: f32,
    phase: f32,
}

/// The film on the open-air screen: a picture that changes colour.
#[derive(Component)]
struct Film(Handle<StandardMaterial>);

/// A coloured light over a stage or in front of a screen, on at night.
#[derive(Component)]
struct ShowLight(f32);

/// What is put up now, by happening.
#[derive(Resource, Default)]
struct Staged(HashMap<Happening, Entity>);

/// Happenings are put up within this many metres of the character.
const STAGED_WITHIN: f32 = 50.0;
/// The map shows happenings this far away.
const MAPPED_WITHIN: f32 = 160.0;

pub struct EventsPlugin;

impl Plugin for EventsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Happenings>()
            .init_resource::<Staged>()
            .add_systems(Update, (stage, crowd_boxes).chain().before(PlayerSet))
            .add_systems(Update, (perform, voices).after(PlayerSet));
    }
}

/// Put up the happenings near the character, take down the rest.
#[allow(clippy::too_many_arguments)]
fn stage(
    mut commands: Commands,
    time: Res<Time>,
    seed: Res<CitySeed>,
    daylight: Res<Daylight>,
    library: Res<VoxLibrary>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    players: Query<&Transform, With<Player>>,
    wardrobe: Res<crate::bridge::Wardrobe>,
    inside: Res<crate::rooms::Inside>,
    mut staged: ResMut<Staged>,
    mut happenings: ResMut<Happenings>,
    mut wait: Local<f32>,
) {
    let away = wardrobe.0 || inside.0.is_some();
    *wait -= time.delta_secs();
    if *wait > 0.0 && !seed.is_changed() && !away {
        return;
    }
    *wait = 0.5;
    let Ok(player) = players.single() else { return };
    let at = Vec2::new(player.translation.x, player.translation.z);
    let on = if away || seed.is_changed() && !seed.is_added() {
        Vec::new()
    } else {
        on_near(seed.0, daylight.day, daylight.time, at, MAPPED_WITHIN)
    };
    happenings.on = on.iter().map(|h| (h.kind, h.at(daylight.time))).collect();
    let wanted: Vec<Happening> = on
        .into_iter()
        .filter(|h| h.at(daylight.time).distance(at) <= STAGED_WITHIN)
        .collect();
    staged.0.retain(|happening, entity| {
        let keep = wanted.contains(happening);
        if !keep {
            commands.entity(*entity).despawn();
        }
        keep
    });
    for happening in wanted {
        if staged.0.contains_key(&happening) {
            continue;
        }
        let entity = put_up(
            &mut commands,
            happening,
            daylight.time,
            &library,
            &mut meshes,
            &mut materials,
            seed.0,
        );
        staged.0.insert(happening, entity);
    }
}

/// Someone in a crowd, as the seed makes them.
fn extra_look(seed: u64, happening: &Happening, i: u32) -> Look {
    let a = gen::chance(seed, happening.chunk, 1200 + i * 2 + happening.day * 64) as u64;
    let b = gen::chance(seed, happening.chunk, 1201 + i * 2 + happening.day * 64) as u64;
    Look::random((a << 32) | b)
}

/// Spawn a happening, with everyone and everything in it.
fn put_up(
    commands: &mut Commands,
    happening: Happening,
    time: f32,
    library: &VoxLibrary,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    seed: u64,
) -> Entity {
    let at = happening.at(time);
    let mut boxes = Vec::new();
    let mut people: Vec<(Vec3, f32, Manner, Option<(&'static str, i32)>)> = Vec::new();
    let mut things: Vec<(&'static str, Vec3, i32)> = Vec::new();
    let mut lights: Vec<(Vec3, Color, f32)> = Vec::new();
    let mut film = false;
    match happening.kind {
        Kind::Concert => {
            // The stage at the back, looking at the fountain.
            things.push(("stage", Vec3::ZERO, 2));
            boxes.push((
                Vec2::ZERO,
                Vec2::new(3.2, 1.8),
                SolidKind::Building,
                "stage",
            ));
            for (x, z) in [(-1.7, -0.2), (0.0, -0.6), (1.7, -0.2)] {
                people.push((Vec3::new(x, 0.9, z), PI, Manner::Dance, None));
            }
            // The crowd in front, facing it.
            for row in 0..2 {
                for k in 0..6 {
                    let x = -3.0 + k as f32 * 1.15 + row as f32 * 0.5;
                    let z = 2.7 + row as f32 * 1.0;
                    people.push((Vec3::new(x, 0.0, z), 0.0, Manner::Dance, None));
                    boxes.push((
                        Vec2::new(x, z),
                        Vec2::splat(0.28),
                        SolidKind::Person,
                        "person",
                    ));
                }
            }
            lights.push((
                Vec3::new(0.0, 3.6, 1.6),
                Color::srgb(1.0, 0.45, 0.85),
                500_000.0,
            ));
        }
        Kind::Cinema => {
            things.push(("screen", Vec3::new(0.0, 0.0, -1.0), 2));
            boxes.push((
                Vec2::new(0.0, -1.0),
                Vec2::new(3.6, 0.32),
                SolidKind::Building,
                "screen",
            ));
            film = true;
            for row in 0..2 {
                for k in 0..4 {
                    let x = -2.4 + k as f32 * 1.6;
                    let z = 1.3 + row as f32 * 1.1;
                    let chair = if (row + k) % 2 == 0 {
                        "deck_chair_a"
                    } else {
                        "deck_chair_b"
                    };
                    things.push((chair, Vec3::new(x, 0.0, z), 0));
                    boxes.push((
                        Vec2::new(x, z),
                        Vec2::new(0.34, 0.45),
                        SolidKind::Bench,
                        chair,
                    ));
                    if (row * 4 + k) % 4 != 3 {
                        people.push((Vec3::new(x, 0.0, z + 0.05), 0.0, Manner::Sit, None));
                    }
                }
            }
            lights.push((
                Vec3::new(0.0, 2.6, 0.6),
                Color::srgb(0.6, 0.7, 1.0),
                160_000.0,
            ));
        }
        Kind::Market => {
            for (k, x) in [-2.6, 0.0, 2.6].into_iter().enumerate() {
                let stall = if k == 1 {
                    "stall_flowers"
                } else {
                    "stall_fruit"
                };
                things.push((stall, Vec3::new(x, 0.0, 0.0), 2));
                boxes.push((
                    Vec2::new(x, 0.0),
                    Vec2::new(1.2, 0.7),
                    SolidKind::Kiosk,
                    stall,
                ));
                // The seller behind, looking out.
                people.push((Vec3::new(x, 0.0, -1.0), PI, Manner::Stand, None));
            }
            for k in 0..4 {
                let x = -2.4 + k as f32 * 1.6;
                people.push((
                    Vec3::new(x, 0.0, 1.6 + (k % 2) as f32 * 0.7),
                    0.0,
                    Manner::Browse,
                    None,
                ));
            }
        }
        Kind::Busker => {
            things.push(("busker_spot", Vec3::ZERO, 2));
            boxes.push((
                Vec2::ZERO,
                Vec2::splat(0.6),
                SolidKind::Bench,
                "busker_spot",
            ));
            // On the box (left of the case, seen from the front).
            people.push((Vec3::new(0.24, 0.32, -0.08), PI, Manner::Dance, None));
            for (x, z) in [(-0.9, 1.9), (0.8, 2.1)] {
                people.push((Vec3::new(x, 0.0, z), 0.0, Manner::Stand, None));
                boxes.push((
                    Vec2::new(x, z),
                    Vec2::splat(0.28),
                    SolidKind::Person,
                    "person",
                ));
            }
        }
        Kind::March => {
            // In the root's space the march walks towards -z: the banner
            // first, held at its poles, then the marchers with placards.
            things.push(("banner", Vec3::new(0.0, 0.0, -1.2), 0));
            for x in [-2.3, 2.3] {
                people.push((Vec3::new(x, 0.0, -0.9), 0.0, Manner::March, None));
            }
            let placards = ["placard_a", "placard_b", "placard_c"];
            for row in 0..4 {
                for (col, x) in [-1.2f32, 0.0, 1.2].into_iter().enumerate() {
                    let i = row * 3 + col;
                    // Placards look out to the pavements on either side.
                    let held = (i % 2 == 0).then(|| {
                        (
                            placards[i % 3],
                            if x < 0.0 {
                                1
                            } else if x > 0.0 {
                                3
                            } else {
                                0
                            },
                        )
                    });
                    people.push((
                        Vec3::new(x, 0.0, 0.5 + row as f32 * 1.1),
                        0.0,
                        Manner::March,
                        held,
                    ));
                }
            }
            boxes.push((
                Vec2::new(0.0, 1.2),
                Vec2::new(2.6, 3.0),
                SolidKind::Person,
                "march",
            ));
        }
    }
    let ground = if happening.kind == Kind::March {
        0.0
    } else {
        gen::PAVEMENT
    };
    let root = commands
        .spawn((
            Crowd {
                happening,
                boxes,
                voice: 1.0,
            },
            Transform::from_xyz(at.x, ground, at.y)
                .with_rotation(Quat::from_rotation_y(happening.facing())),
            Visibility::default(),
        ))
        .id();
    commands.entity(root).with_children(|parent| {
        for (name, local, turns) in &things {
            parent.spawn(library.place(name, *local, *turns));
        }
        for (i, (local, facing, manner, held)) in people.iter().enumerate() {
            let look = extra_look(seed, &happening, i as u32);
            parent
                .spawn((
                    Extra {
                        manner: *manner,
                        home: *local,
                        facing: *facing,
                        phase: i as f32 * 1.7,
                    },
                    Transform::from_translation(*local)
                        .with_rotation(Quat::from_rotation_y(*facing)),
                    Visibility::default(),
                ))
                .with_children(|figure| {
                    dress(figure, &look, meshes, library);
                    if let Some((placard, turns)) = held {
                        figure.spawn(library.place(placard, Vec3::new(0.0, 0.62, -0.18), *turns));
                    }
                });
        }
        for (local, colour, intensity) in &lights {
            parent.spawn((
                ShowLight(*intensity),
                PointLight {
                    color: *colour,
                    intensity: 0.0,
                    range: 11.0,
                    radius: 0.2,
                    shadow_maps_enabled: false,
                    ..default()
                },
                Transform::from_translation(*local),
                Visibility::Hidden,
            ));
        }
        if film {
            // The picture on the screen's face (the screen looks at +z).
            let material = materials.add(StandardMaterial {
                base_color: Color::srgb(0.7, 0.8, 1.0),
                unlit: true,
                ..default()
            });
            parent.spawn((
                Film(material.clone()),
                Mesh3d(meshes.add(Rectangle::new(6.8, 3.1))),
                MeshMaterial3d(material),
                Transform::from_xyz(0.0, 3.12, -0.77),
                bevy::light::NotShadowCaster,
            ));
        }
    });
    root
}

/// Everything put up, as boxes on the ground for bumping into.
fn crowd_boxes(crowds: Query<(&Crowd, &Transform)>, mut movers: ResMut<Movers>) {
    movers.crowd.clear();
    for (crowd, transform) in &crowds {
        let at = Vec2::new(transform.translation.x, transform.translation.z);
        let turn = transform.rotation;
        for (middle, half, kind, model) in &crowd.boxes {
            let middle = turn * Vec3::new(middle.x, 0.0, middle.y);
            let side = turn * Vec3::new(half.x, 0.0, half.y);
            movers.crowd.push(Mover {
                at: at + Vec2::new(middle.x, middle.z),
                half: Vec2::new(side.x.abs(), side.z.abs()),
                kind: *kind,
                model,
            });
        }
    }
}

/// The march walks on; everyone dances, sits or strolls; the film plays;
/// the lights follow the night.
#[allow(clippy::too_many_arguments)]
fn perform(
    time: Res<Time>,
    daylight: Res<Daylight>,
    mut crowds: Query<(&Crowd, &mut Transform), Without<Extra>>,
    mut extras: Query<(&Extra, &Children, &mut Transform), Without<Crowd>>,
    mut legs: Query<(&NpcLeg, &mut Transform), (Without<Extra>, Without<Crowd>)>,
    films: Query<&Film>,
    mut lights: Query<(&ShowLight, &mut PointLight, &mut Visibility)>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut last_time: Local<f32>,
) {
    let t = time.elapsed_secs();
    let marching = (daylight.time - *last_time).abs() > 1e-6;
    *last_time = daylight.time;
    for (crowd, mut transform) in &mut crowds {
        if crowd.happening.kind == Kind::March {
            let at = crowd.happening.at(daylight.time);
            transform.translation.x = at.x;
            transform.translation.z = at.y;
        }
    }
    for (extra, children, mut transform) in &mut extras {
        let wave = t * 2.0 + extra.phase;
        let mut swing = 0.0;
        let mut seated = false;
        transform.translation = extra.home;
        match extra.manner {
            Manner::Dance => {
                transform.translation.y += (t * 7.0 + extra.phase).sin().abs() * 0.12;
                transform.rotation =
                    Quat::from_rotation_y(extra.facing + (wave * 0.8).sin() * 0.25);
                swing = (t * 7.0 + extra.phase).sin() * 0.15;
            }
            Manner::Sit => seated = true,
            Manner::March => {
                if marching {
                    swing = (t * 5.0 + extra.phase * 0.2).sin() * 0.55;
                    transform.translation.y += (t * 10.0).sin().abs() * 0.03;
                }
            }
            Manner::Browse => {
                let x = (t * 0.35 + extra.phase).sin() * 1.3;
                let speed = (t * 0.35 + extra.phase).cos();
                transform.translation.x += x;
                if speed.abs() > 0.25 {
                    swing = (t * 6.0 + extra.phase).sin() * 0.5;
                    let facing = if speed > 0.0 { -FRAC_PI_2 } else { FRAC_PI_2 };
                    transform.rotation = Quat::from_rotation_y(facing);
                } else {
                    // Stops at a stall, looking at it.
                    transform.rotation = Quat::from_rotation_y(extra.facing + PI);
                }
            }
            Manner::Stand => {
                transform.translation.y += (wave * 0.5).sin().max(0.0) * 0.02;
            }
        }
        for child in children.iter() {
            if let Ok((leg, mut leg_transform)) = legs.get_mut(child) {
                (leg_transform.translation, leg_transform.rotation) = if seated {
                    leg.seated()
                } else {
                    leg.posed(swing)
                };
                if seated {
                    // Down into the chair: the hips on the seat.
                    transform.translation.y = extra.home.y + SEAT - leg.hip_height();
                }
            }
        }
    }
    for film in &films {
        if let Some(mut material) = materials.get_mut(&film.0) {
            // A scene every few seconds, each its own colour, flickering.
            let scene = (t / 3.2).floor();
            let hue = (scene * 67.0) % 360.0;
            let flicker = 0.9 + (t * 23.0).sin() * 0.04 + (t * 3.7).sin() * 0.06;
            material.base_color = Color::hsl(hue, 0.45, 0.62 * flicker);
        }
    }
    for (show, mut light, mut visibility) in &mut lights {
        light.intensity = show.0 * daylight.night;
        // Hidden when off: every light the camera sees costs on every pixel.
        visibility.set_if_neq(if daylight.night > 0.05 {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}

/// How high a deck chair's seat is.
const SEAT: f32 = 0.3;

/// Songs from the stage, chants from the march, now and then, when the
/// character is near enough to hear.
fn voices(
    time: Res<Time>,
    status: Res<HostStatus>,
    players: Query<&Transform, With<Player>>,
    mut crowds: Query<(&mut Crowd, &Transform)>,
    mut said: MessageWriter<OtherSaid>,
) {
    let Ok(player) = players.single() else { return };
    let dt = time.delta_secs();
    let italian = status.lang.starts_with("it");
    for (mut crowd, transform) in &mut crowds {
        crowd.voice -= dt;
        if crowd.voice > 0.0 || transform.translation.distance(player.translation) > 16.0 {
            continue;
        }
        let beat = (time.elapsed_secs() / 5.0) as usize;
        let (line, wait, high) = match crowd.happening.kind {
            Kind::Concert => (SONGS[beat % SONGS.len()], 4.5, 4.4),
            Kind::Busker => (SONGS[beat % SONGS.len()], 6.0, 2.2),
            Kind::March => {
                let chant = CHANTS[beat % CHANTS.len()];
                (if italian { chant.0 } else { chant.1 }, 5.0, 2.4)
            }
            _ => continue,
        };
        crowd.voice = wait;
        said.write(OtherSaid {
            text: line.to_string(),
            at: transform.translation + Vec3::Y * high,
        });
    }
}

const SONGS: [&str; 4] = ["♪ ♫ ♪", "♫ la la la ♫", "♪ ♪ ♪", "♫ oh oh oh ♫"];

const CHANTS: [(&str, &str); 6] = [
    ("Più alberi in città!", "More trees in town!"),
    ("Gelato per tutti!", "Ice cream for everyone!"),
    ("Piste ciclabili, subito!", "Bike lanes, now!"),
    ("Più panchine!", "More benches!"),
    ("Musica nelle piazze!", "Music in the squares!"),
    ("Un cane in ogni casa!", "A dog in every home!"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn area(reach: i32) -> impl Iterator<Item = IVec2> {
        (-reach..=reach).flat_map(move |x| (-reach..=reach).map(move |z| IVec2::new(x, z)))
    }

    #[test]
    fn the_same_day_has_the_same_happenings() {
        for chunk in area(4) {
            assert_eq!(happenings(7, 3, chunk), happenings(7, 3, chunk));
        }
        let days = |day| area(6).flat_map(|c| happenings(7, day, c)).count();
        let one: Vec<_> = area(6).flat_map(|c| happenings(7, 1, c)).collect();
        let two: Vec<_> = area(6).flat_map(|c| happenings(7, 2, c)).collect();
        assert_ne!(
            one.iter().map(|h| (h.kind, h.chunk)).collect::<Vec<_>>(),
            two.iter().map(|h| (h.kind, h.chunk)).collect::<Vec<_>>()
        );
        assert!(days(1) > 0 && days(2) > 0);
    }

    #[test]
    fn every_kind_of_happening_comes_round() {
        for seed in [1u64, 2026] {
            let mut kinds = HashSet::new();
            for day in 0..4 {
                for chunk in area(6) {
                    for happening in happenings(seed, day, chunk) {
                        kinds.insert(happening.kind);
                    }
                }
            }
            assert_eq!(kinds.len(), Kind::ALL.len(), "seed {seed}: {kinds:?}");
        }
    }

    #[test]
    fn happenings_are_held_where_they_fit() {
        for seed in [1u64, 2, 2026] {
            for chunk in area(6) {
                let lot = gen::lot_kind(seed, chunk);
                for happening in happenings(seed, 0, chunk) {
                    match happening.kind {
                        Kind::Concert | Kind::Market | Kind::Busker => {
                            assert_eq!(lot, LotKind::Square)
                        }
                        Kind::Cinema => assert_eq!(lot, LotKind::Park),
                        Kind::March => {}
                    }
                }
            }
        }
    }

    #[test]
    fn a_march_walks_down_the_middle_of_a_street() {
        let march = Happening {
            kind: Kind::March,
            chunk: IVec2::new(4, 2),
            day: 0,
            way: -1,
        };
        let (from, to) = Kind::March.hours();
        let start = march.at(from);
        let end = march.at(to - 1e-4);
        assert!((start.y - crate::nav::street(start.y)).abs() < 1e-3);
        assert_eq!(start.y, end.y);
        assert!(start.x > end.x, "it walks towards -x");
        assert!((start.x - end.x - MARCH_CHUNKS * PITCH).abs() < 0.1);
        // At a walking pace in a day of eight minutes.
        let seconds = (to - from) * Daylight::default().cycle;
        let pace = MARCH_CHUNKS * PITCH / seconds;
        assert!((0.4..1.4).contains(&pace), "{pace} m/s");
        // Off the street before and after.
        assert!(!march.on_at(from - 0.01) && !march.on_at(to + 0.01));
    }

    #[test]
    fn the_stage_and_the_stalls_never_share_the_ground() {
        let (_, concert_to) = Kind::Concert.hours();
        let (market_from, market_to) = Kind::Market.hours();
        let (concert_from, _) = Kind::Concert.hours();
        assert!(market_to <= concert_from || market_from >= concert_to);
        let (cinema_from, _) = Kind::Cinema.hours();
        assert!(cinema_from > 0.64, "a film needs the dark");
    }

    #[test]
    fn the_happenings_nearby_are_found_nearest_first() {
        let seed = 2026;
        let at = Vec2::new(11.0, 11.0);
        let mut seen = 0;
        for day in 0..6 {
            for time in [0.2, 0.3, 0.7, 0.8] {
                let found = on_near(seed, day, time, at, MAPPED_WITHIN);
                for pair in found.windows(2) {
                    assert!(pair[0].at(time).distance(at) <= pair[1].at(time).distance(at));
                }
                for happening in &found {
                    assert!(happening.on_at(time));
                }
                seen += found.len();
            }
        }
        assert!(seen > 10, "a town with little going on: {seen}");
    }
}
