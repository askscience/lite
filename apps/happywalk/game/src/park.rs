//! `ParkPlugin`: the life of a park with a pond (`gen::LotKind::Pond`).
//! The water is a sheet you see the fish through; a mallard paddles about
//! its half of the pond with her ducklings in a line behind; pigeons peck
//! on the grass and fly off when the character comes close, landing again
//! a little later; a squirrel runs from tree to tree; two gulls circle
//! overhead, flapping now and then.
//!
//! None of it is in the city's seed beyond where the pond is: the animals
//! are made when the character comes near a pond and dropped when it
//! leaves, each from the lot's own numbers.

use std::f32::consts::{PI, TAU};

use bevy::light::NotShadowCaster;
use bevy::prelude::*;

use crate::city::{CitySeed, POND_WATER};
use crate::gen::{self, LotKind, BRIDGE_X, PAVEMENT, POND_HALF};
use crate::movers::Dice;
use crate::player::Player;
use crate::vox::VoxLibrary;

/// Ponds are alive within this distance of the character.
const ALIVE_WITHIN: f32 = 32.0;
/// Pigeons fly off when the character comes this close.
pub const PIGEON_SHY: f32 = 2.6;
/// How far from the bridge's sides the ducks keep, and from the rim.
const DUCK_CLEAR: f32 = 0.5;
/// Ducklings swim this far behind each other.
const DUCKLING_GAP: f32 = 0.38;
const FISH: usize = 6;
const DUCKLINGS: usize = 3;
const PIGEONS: usize = 6;
const GULLS: usize = 2;

pub struct ParkPlugin;

impl Plugin for ParkPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, looks).add_systems(
            Update,
            (come_alive, (swim, paddle, follow, peck, scamper, circle)).chain(),
        );
    }
}

#[derive(Resource)]
struct WaterLook {
    material: Handle<StandardMaterial>,
    mesh: Handle<Mesh>,
}

fn looks(
    mut commands: Commands,
    materials: Option<ResMut<Assets<StandardMaterial>>>,
    meshes: Option<ResMut<Assets<Mesh>>>,
) {
    let (Some(mut materials), Some(mut meshes)) = (materials, meshes) else {
        return;
    };
    commands.insert_resource(WaterLook {
        material: materials.add(StandardMaterial {
            base_color: Color::srgba(0.45, 0.72, 0.88, 0.42),
            alpha_mode: AlphaMode::Blend,
            perceptual_roughness: 0.15,
            reflectance: 0.6,
            ..default()
        }),
        mesh: meshes.add(
            Plane3d::default()
                .mesh()
                .size(POND_HALF.x * 2.0, POND_HALF.y * 2.0),
        ),
    });
}

/// Everything belonging to the pond of a lot.
#[derive(Component)]
struct OfPond(IVec2);

/// A fish going round its own loop under the water.
#[derive(Component, Clone, Copy, Debug)]
pub struct Fish {
    pub pond: Vec2,
    pub middle: Vec2,
    pub radii: Vec2,
    pub phase: f32,
    /// Radians a second round its loop (below zero: the other way).
    pub turn: f32,
}

impl Fish {
    /// Where it is at `time`, and which way it faces.
    pub fn at(&self, time: f32) -> (Vec3, f32) {
        let a = self.phase + self.turn * time;
        let at = self.pond + self.middle + Vec2::new(a.cos(), a.sin()) * self.radii;
        let d = Vec2::new(-a.sin(), a.cos()) * self.radii * self.turn.signum();
        let y = POND_WATER - 0.1 + (time * 1.3 + self.phase).sin() * 0.025;
        (Vec3::new(at.x, y, at.y), facing_of(d))
    }
}

/// A mother duck: she paddles from place to place on her side of the
/// bridge, leaving a trail her ducklings follow.
#[derive(Component, Clone, Debug)]
pub struct Duck {
    pub at: Vec2,
    pub heading: Vec2,
    pub target: Vec2,
    /// Her half of the pond: from-to `x`, from the lot's middle.
    pub span: [f32; 2],
    pub pond: Vec2,
    pub rest: f32,
    /// Where she has been, newest first, a point every few centimetres.
    pub trail: Vec<Vec2>,
    pub dice: Dice,
}

const DUCK_SPEED: f32 = 0.35;
const TRAIL_STEP: f32 = 0.04;

impl Duck {
    fn new(pond: Vec2, span: [f32; 2], dice: Dice) -> Self {
        let mut duck = Self {
            at: pond,
            heading: Vec2::X,
            target: pond,
            span,
            pond,
            rest: 0.0,
            trail: Vec::new(),
            dice,
        };
        duck.at = duck.somewhere();
        duck.target = duck.somewhere();
        duck.trail = vec![duck.at; 1];
        duck
    }

    /// Somewhere on her side of the pond, clear of the rim and the bridge.
    fn somewhere(&mut self) -> Vec2 {
        let (x0, x1) = (self.span[0] + DUCK_CLEAR, self.span[1] - DUCK_CLEAR);
        let z = POND_HALF.y - DUCK_CLEAR;
        self.pond
            + Vec2::new(
                x0 + self.dice.unit() * (x1 - x0),
                -z + self.dice.unit() * z * 2.0,
            )
    }

    /// A step of `dt` seconds: turn towards where she is going, paddle,
    /// and now and then rest before choosing somewhere else.
    pub fn step(&mut self, dt: f32) {
        if self.rest > 0.0 {
            self.rest -= dt;
            return;
        }
        let to = self.target - self.at;
        if to.length() < 0.15 {
            self.rest = 1.0 + self.dice.unit() * 3.0;
            self.target = self.somewhere();
            return;
        }
        // A gentle turn, never on the spot.
        let want = to.normalize();
        let turn = self.heading.angle_to(want).clamp(-1.6 * dt, 1.6 * dt);
        self.heading = Vec2::from_angle(turn).rotate(self.heading).normalize();
        let speed = DUCK_SPEED * self.heading.dot(want).max(0.2);
        let next = self.at + self.heading * speed * dt;
        self.at = self.keep_in(next);
        let moved = self
            .trail
            .first()
            .map_or(TRAIL_STEP, |last| last.distance(self.at));
        if moved >= TRAIL_STEP {
            self.trail.insert(0, self.at);
            self.trail
                .truncate(((DUCKLINGS + 1) as f32 * DUCKLING_GAP / TRAIL_STEP) as usize + 2);
        }
    }

    fn keep_in(&self, at: Vec2) -> Vec2 {
        let local = at - self.pond;
        let x = local.x.clamp(
            self.span[0] + DUCK_CLEAR * 0.6,
            self.span[1] - DUCK_CLEAR * 0.6,
        );
        let z = local.y.clamp(
            -POND_HALF.y + DUCK_CLEAR * 0.6,
            POND_HALF.y - DUCK_CLEAR * 0.6,
        );
        self.pond + Vec2::new(x, z)
    }

    /// Where the `n`th duckling (from 1) is: on her trail.
    pub fn behind(&self, n: usize) -> Vec2 {
        let index = (n as f32 * DUCKLING_GAP / TRAIL_STEP) as usize;
        let last = *self.trail.last().unwrap_or(&self.at);
        self.trail.get(index).copied().unwrap_or(last)
    }
}

#[derive(Component)]
struct Duckling {
    mother: Entity,
    place: usize,
}

/// A pigeon on the grass, or in the air until it lands again.
#[derive(Component, Clone, Copy, Debug)]
pub struct Pigeon {
    pub at: Vec2,
    pub facing: f32,
    /// Its flock's patch of grass: middle and half size.
    pub patch: (Vec2, Vec2),
    pub flight: Option<Flight>,
    /// Seconds to the next few steps or peck.
    pub idle: f32,
    pub peck: f32,
    pub dice: Dice,
}

/// A flight from one spot to another, high in the middle.
#[derive(Clone, Copy, Debug)]
pub struct Flight {
    pub from: Vec2,
    pub to: Vec2,
    pub time: f32,
    pub length: f32,
    pub height: f32,
}

impl Flight {
    pub fn at(&self) -> (Vec2, f32) {
        let t = (self.time / self.length).clamp(0.0, 1.0);
        (self.from.lerp(self.to, t), (t * PI).sin() * self.height)
    }
}

impl Pigeon {
    fn spot(&mut self) -> Vec2 {
        let (middle, half) = self.patch;
        middle + Vec2::new(self.dice.unit() * 2.0 - 1.0, self.dice.unit() * 2.0 - 1.0) * half
    }

    /// A step: off into the air when `player` comes close, back down on
    /// the patch later; on the ground a few steps and pecks.
    pub fn step(&mut self, dt: f32, player: Vec2) {
        if let Some(mut f) = self.flight {
            f.time += dt;
            if f.time >= f.length {
                self.at = f.to;
                self.flight = None;
                self.idle = 1.0;
            } else {
                self.flight = Some(f);
            }
            return;
        }
        if player.distance(self.at) < PIGEON_SHY {
            // Away from the character, up over the trees, and back to the
            // other side of the patch some seconds later.
            let away = (self.at - player).normalize_or(Vec2::X);
            let (middle, half) = self.patch;
            let land = middle - away * half * 0.8;
            let land = if land.distance(player) < PIGEON_SHY * 1.5 {
                self.spot()
            } else {
                land
            };
            self.facing = facing_of(away);
            self.flight = Some(Flight {
                from: self.at,
                to: land,
                time: 0.0,
                length: 5.0 + self.dice.unit() * 4.0,
                height: 5.0 + self.dice.unit() * 3.0,
            });
            return;
        }
        self.peck = (self.peck - dt).max(0.0);
        self.idle -= dt;
        if self.idle <= 0.0 {
            self.idle = 0.6 + self.dice.unit() * 1.8;
            if self.dice.below(2) == 0 {
                self.peck = 0.5;
            } else {
                let to = self.spot();
                let step = (to - self.at).clamp_length_max(0.35);
                self.facing = facing_of(step);
                self.at += step;
            }
        }
    }
}

/// A squirrel running between the park's trees.
#[derive(Component, Clone, Copy, Debug)]
struct Squirrel {
    trees: [Vec2; 6],
    from: Vec2,
    to: Vec2,
    t: f32,
    wait: f32,
    dice: Dice,
}

/// A gull circling over the pond.
#[derive(Component, Clone, Copy, Debug)]
struct Gull {
    middle: Vec2,
    radius: f32,
    height: f32,
    phase: f32,
    turn: f32,
}

#[derive(Component)]
struct Wing(f32);

/// Which way something looking along `d` faces (0 looks down `-z`).
fn facing_of(d: Vec2) -> f32 {
    (-d.x).atan2(-d.y)
}

/// The trees of a pond lot, from its middle (`gen.rs` plants them there),
/// a little out from the trunk.
fn tree_feet(lot: Vec2) -> [Vec2; 6] {
    [
        (-6.6, -6.2),
        (6.6, -6.2),
        (-6.6, 6.2),
        (6.6, 6.2),
        (-6.9, 0.0),
        (6.9, 0.0),
    ]
    .map(|(x, z)| lot + Vec2::new(x, z) * 0.93)
}

/// Make the ponds near the character come alive, and drop those left behind.
fn come_alive(
    mut commands: Commands,
    seed: Res<CitySeed>,
    look: Option<Res<WaterLook>>,
    library: Res<VoxLibrary>,
    inside: Res<crate::rooms::Inside>,
    players: Query<&Transform, With<Player>>,
    alive: Query<(Entity, &OfPond)>,
    mut last: Local<Option<(IVec2, u64, bool)>>,
) {
    let Some(look) = look else { return };
    let Ok(player) = players.single() else { return };
    let at = Vec2::new(player.translation.x, player.translation.z);
    let cell = (at / 8.0).floor().as_ivec2();
    let indoors = inside.0.is_some();
    if *last == Some((cell, seed.0, indoors)) {
        return;
    }
    *last = Some((cell, seed.0, indoors));
    let home = gen::chunk_of(at);
    let mut wanted = Vec::new();
    if !indoors {
        for dx in -2..=2 {
            for dz in -2..=2 {
                let coord = home + IVec2::new(dx, dz);
                if gen::lot_kind(seed.0, coord) == LotKind::Pond
                    && gen::centre(coord).distance(at) < ALIVE_WITHIN
                {
                    wanted.push(coord);
                }
            }
        }
    }
    let mut have = Vec::new();
    for (entity, of) in &alive {
        if wanted.contains(&of.0) {
            have.push(of.0);
        } else {
            commands.entity(entity).despawn();
        }
    }
    for coord in wanted {
        if !have.contains(&coord) {
            spawn_pond(&mut commands, &look, &library, seed.0, coord);
        }
    }
}

fn spawn_pond(
    commands: &mut Commands,
    look: &WaterLook,
    library: &VoxLibrary,
    seed: u64,
    coord: IVec2,
) {
    let lot = gen::centre(coord);
    let mut dice = Dice((gen::chance(seed, coord, 500) as u64) << 20 | 0x5bd1_e995);
    commands.spawn((
        OfPond(coord),
        Mesh3d(look.mesh.clone()),
        MeshMaterial3d(look.material.clone()),
        Transform::from_xyz(lot.x, POND_WATER, lot.y),
        NotShadowCaster,
    ));
    let animal = |commands: &mut Commands,
                  model: &str,
                  extra: &mut dyn FnMut(&mut EntityCommands)| {
        let mut e = commands.spawn((OfPond(coord), Transform::default(), Visibility::default()));
        e.with_children(|c| {
            // Too small for a shadow worth drawing.
            c.spawn((library.place(model, Vec3::ZERO, 0), NotShadowCaster));
        });
        extra(&mut e);
        e.id()
    };
    for _ in 0..FISH {
        let radii = Vec2::new(0.8 + dice.unit() * 1.6, 0.5 + dice.unit() * 0.9);
        let room = POND_HALF - radii - Vec2::splat(0.35);
        let fish = Fish {
            pond: lot,
            middle: Vec2::new(dice.unit() * 2.0 - 1.0, dice.unit() * 2.0 - 1.0)
                * room.max(Vec2::ZERO),
            radii,
            phase: dice.unit() * TAU,
            turn: (0.25 + dice.unit() * 0.35) * if dice.below(2) == 0 { 1.0 } else { -1.0 },
        };
        animal(commands, "fish", &mut |e| {
            e.insert(fish);
        });
    }
    // The mallard on the bigger side of the bridge, her ducklings behind.
    let span = [-POND_HALF.x, BRIDGE_X[0]];
    let mother = Duck::new(lot, span, Dice(dice.roll() as u64 | 1));
    let mother = animal(commands, "duck", &mut |e| {
        e.insert(mother.clone());
    });
    for place in 1..=DUCKLINGS {
        animal(commands, "duckling", &mut |e| {
            e.insert(Duckling { mother, place });
        });
    }
    // A flock in front of the pond.
    let patch = (lot + Vec2::new(-0.5, -6.0), Vec2::new(3.6, 1.0));
    for _ in 0..PIGEONS {
        let mut pigeon = Pigeon {
            at: patch.0,
            facing: dice.unit() * TAU,
            patch,
            flight: None,
            idle: dice.unit() * 2.0,
            peck: 0.0,
            dice: Dice(dice.roll() as u64 | 1),
        };
        pigeon.at = pigeon.spot();
        animal(commands, "pigeon", &mut |e| {
            e.insert(pigeon);
        });
    }
    let trees = tree_feet(lot);
    let squirrel = Squirrel {
        trees,
        from: trees[0],
        to: trees[0],
        t: 1.0,
        wait: 1.0,
        dice: Dice(dice.roll() as u64 | 1),
    };
    animal(commands, "squirrel", &mut |e| {
        e.insert(squirrel);
    });
    for i in 0..GULLS {
        let gull = Gull {
            middle: lot + Vec2::new(dice.unit() * 4.0 - 2.0, dice.unit() * 4.0 - 2.0),
            radius: 6.0 + dice.unit() * 4.0,
            height: 7.0 + i as f32 * 1.5 + dice.unit(),
            phase: dice.unit() * TAU,
            turn: 0.3 + dice.unit() * 0.15,
        };
        let mut e = commands.spawn((
            OfPond(coord),
            gull,
            Transform::default(),
            Visibility::default(),
        ));
        e.with_children(|c| {
            c.spawn((library.place("gull_body", Vec3::ZERO, 0), NotShadowCaster));
            for side in [1.0f32, -1.0] {
                c.spawn((
                    Wing(side),
                    library.place("gull_wing", Vec3::new(0.0, 0.1, 0.02), 0),
                    NotShadowCaster,
                ));
            }
        });
    }
}

fn swim(time: Res<Time>, mut fish: Query<(&Fish, &mut Transform)>) {
    let t = time.elapsed_secs();
    for (f, mut transform) in &mut fish {
        let (at, facing) = f.at(t);
        transform.translation = at;
        transform.rotation = Quat::from_rotation_y(facing);
    }
}

fn paddle(time: Res<Time>, mut ducks: Query<(&mut Duck, &mut Transform)>) {
    let dt = time.delta_secs().min(0.05);
    let t = time.elapsed_secs();
    for (mut duck, mut transform) in &mut ducks {
        duck.step(dt);
        let bob = (t * 2.2).sin() * 0.01;
        transform.translation = Vec3::new(duck.at.x, POND_WATER - 0.07 + bob, duck.at.y);
        transform.rotation = Quat::from_rotation_y(facing_of(duck.heading));
    }
}

fn follow(
    time: Res<Time>,
    mothers: Query<&Duck>,
    mut ducklings: Query<(&Duckling, &mut Transform), Without<Duck>>,
) {
    let t = time.elapsed_secs();
    for (duckling, mut transform) in &mut ducklings {
        let Ok(mother) = mothers.get(duckling.mother) else {
            continue;
        };
        let at = mother.behind(duckling.place);
        let ahead = mother.behind(duckling.place - 1);
        let bob = (t * 3.0 + duckling.place as f32).sin() * 0.008;
        transform.translation = Vec3::new(at.x, POND_WATER - 0.03 + bob, at.y);
        if ahead.distance(at) > 0.01 {
            let want = Quat::from_rotation_y(facing_of(ahead - at));
            transform.rotation = transform.rotation.slerp(want, 0.2);
        }
    }
}

fn peck(
    time: Res<Time>,
    players: Query<&Transform, (With<Player>, Without<Pigeon>)>,
    mut pigeons: Query<(&mut Pigeon, &mut Transform)>,
    mut heard: MessageWriter<crate::sound::Heard>,
) {
    let dt = time.delta_secs().min(0.05);
    let player = players
        .single()
        .map(|t| Vec2::new(t.translation.x, t.translation.z))
        .unwrap_or(Vec2::splat(f32::MAX));
    for (mut pigeon, mut transform) in &mut pigeons {
        let was_down = pigeon.flight.is_none();
        pigeon.step(dt, player);
        if was_down && pigeon.flight.is_some() {
            heard.write(crate::sound::Heard {
                kind: "flap",
                what: "pigeon",
                at: pigeon.at,
            });
        }
        let (at, up) = match pigeon.flight {
            Some(f) => f.at(),
            None => (pigeon.at, 0.0),
        };
        transform.translation = Vec3::new(at.x, PAVEMENT + up, at.y);
        // A peck: the head down, as a tilt of the whole bird.
        let tilt = if pigeon.peck > 0.0 {
            -0.5 * (pigeon.peck * 2.0 * PI).sin().abs()
        } else {
            0.0
        };
        transform.rotation = Quat::from_rotation_y(pigeon.facing) * Quat::from_rotation_x(tilt);
    }
}

fn scamper(time: Res<Time>, mut squirrels: Query<(&mut Squirrel, &mut Transform)>) {
    let dt = time.delta_secs().min(0.05);
    for (mut s, mut transform) in &mut squirrels {
        if s.t >= 1.0 {
            s.wait -= dt;
            if s.wait <= 0.0 {
                let pick = s.dice.below(6) as usize;
                let next = s.trees[pick];
                if next.distance(s.to) > 1.0 {
                    s.from = s.to;
                    s.to = next;
                    s.t = 0.0;
                }
                s.wait = 2.0 + s.dice.unit() * 4.0;
            }
        } else {
            let length = s.from.distance(s.to).max(0.1);
            s.t = (s.t + dt * 2.6 / length).min(1.0);
        }
        let at = s.from.lerp(s.to, s.t);
        let run = s.t < 1.0;
        let hop = if run {
            (s.t * s.from.distance(s.to) * 4.0 * PI).sin().abs() * 0.08
        } else {
            0.0
        };
        transform.translation = Vec3::new(at.x, PAVEMENT + hop, at.y);
        if run {
            transform.rotation = Quat::from_rotation_y(facing_of(s.to - s.from));
        }
    }
}

fn circle(
    time: Res<Time>,
    mut gulls: Query<(&Gull, &mut Transform, &Children)>,
    mut wings: Query<(&Wing, &mut Transform), Without<Gull>>,
) {
    let t = time.elapsed_secs();
    for (gull, mut transform, children) in &mut gulls {
        let a = gull.phase + gull.turn * t;
        let at = gull.middle + Vec2::new(a.cos(), a.sin()) * gull.radius;
        let ahead = Vec2::new(-a.sin(), a.cos());
        transform.translation =
            Vec3::new(at.x, gull.height + (t * 0.7 + gull.phase).sin() * 0.4, at.y);
        // Banked into the turn.
        transform.rotation = Quat::from_rotation_y(facing_of(ahead)) * Quat::from_rotation_z(-0.25);
        // Flapping for a few seconds, gliding for a few.
        let flapping = (t * 0.4 + gull.phase).sin() > 0.2;
        let beat = if flapping {
            (t * 7.0 + gull.phase).sin() * 0.5
        } else {
            0.08
        };
        for child in children.iter() {
            if let Ok((wing, mut w)) = wings.get_mut(child) {
                w.rotation = Quat::from_rotation_y(if wing.0 < 0.0 { PI } else { 0.0 })
                    * Quat::from_rotation_z(beat);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fish_stay_in_the_water() {
        let mut dice = Dice(77);
        for _ in 0..40 {
            let radii = Vec2::new(0.8 + dice.unit() * 1.6, 0.5 + dice.unit() * 0.9);
            let room = POND_HALF - radii - Vec2::splat(0.35);
            let fish = Fish {
                pond: Vec2::ZERO,
                middle: Vec2::new(dice.unit() * 2.0 - 1.0, dice.unit() * 2.0 - 1.0)
                    * room.max(Vec2::ZERO),
                radii,
                phase: dice.unit() * TAU,
                turn: 0.4,
            };
            let mut t = 0.0;
            while t < 40.0 {
                let (at, _) = fish.at(t);
                assert!(
                    at.x.abs() < POND_HALF.x - 0.2 && at.z.abs() < POND_HALF.y - 0.2,
                    "{at:?}"
                );
                assert!(at.y < POND_WATER - 0.05 && at.y > crate::city::POND_BOTTOM);
                t += 0.25;
            }
        }
    }

    #[test]
    fn the_ducks_keep_to_their_side_of_the_bridge_and_the_ducklings_follow() {
        let lot = Vec2::new(44.0, -22.0);
        let mut duck = Duck::new(lot, [-POND_HALF.x, BRIDGE_X[0]], Dice(5));
        let mut went = 0.0;
        let mut last = duck.at;
        for _ in 0..(60 * 120) {
            duck.step(1.0 / 60.0);
            let local = duck.at - lot;
            // Clear of the rim, and of the bridge (its half-width and hers).
            assert!(local.x < BRIDGE_X[0] - 0.2, "{local:?}");
            assert!(
                local.x > -POND_HALF.x + 0.2 && local.y.abs() < POND_HALF.y - 0.2,
                "{local:?}"
            );
            went += duck.at.distance(last);
            last = duck.at;
            for n in 1..=DUCKLINGS {
                let behind = duck.behind(n) - lot;
                assert!(behind.x < BRIDGE_X[0] - 0.2 && behind.y.abs() < POND_HALF.y - 0.2);
            }
        }
        assert!(went > 10.0, "she paddled {went} m");
        // Once she has swum a while, they are in a line behind her.
        let gaps: Vec<f32> = (0..DUCKLINGS)
            .map(|n| duck.behind(n).distance(duck.behind(n + 1)))
            .collect();
        assert!(
            gaps.iter().all(|g| *g > 0.2 && *g < 0.5) || duck.rest > 0.0,
            "{gaps:?}"
        );
    }

    #[test]
    fn pigeons_fly_off_when_the_character_comes_and_land_again() {
        let patch = (Vec2::new(0.0, -6.0), Vec2::new(3.6, 1.0));
        let mut p = Pigeon {
            at: Vec2::new(0.0, -6.0),
            facing: 0.0,
            patch,
            flight: None,
            idle: 0.0,
            peck: 0.0,
            dice: Dice(9),
        };
        let far = Vec2::splat(100.0);
        for _ in 0..600 {
            p.step(1.0 / 60.0, far);
            assert!(p.flight.is_none());
            let off = (p.at - patch.0).abs();
            assert!(off.x <= patch.1.x + 0.36 && off.y <= patch.1.y + 0.36);
        }
        let player = p.at + Vec2::new(1.0, 0.5);
        p.step(1.0 / 60.0, player);
        let flight = p.flight.expect("it flew off");
        assert!(flight.to.distance(player) > PIGEON_SHY);
        let mut highest: f32 = 0.0;
        for _ in 0..(60 * 10) {
            p.step(1.0 / 60.0, player);
            if let Some(f) = p.flight {
                highest = highest.max(f.at().1);
            }
        }
        assert!(highest > 4.0);
        assert!(p.flight.is_none(), "landed");
    }

    #[test]
    fn a_pond_lot_has_a_way_over_and_water_either_side() {
        let sizes = crate::vox::sizes();
        let mut ponds = 0;
        for seed in [1u64, 2, 2026] {
            for x in -8..8 {
                for z in -8..8 {
                    let coord = IVec2::new(x, z);
                    let chunk = gen::chunk(seed, coord);
                    if chunk.kind != LotKind::Pond {
                        continue;
                    }
                    ponds += 1;
                    let lot = gen::centre(coord);
                    let solids = gen::chunk_solids(&chunk, &sizes);
                    // Over the bridge from one side to the other: clear.
                    let mid = lot.x + (BRIDGE_X[0] + BRIDGE_X[1]) / 2.0;
                    let mut z = -5.0;
                    while z < 5.0 {
                        let at = Vec2::new(mid, lot.y + z);
                        assert!(!solids.iter().any(|s| s.touches(at, 0.3)), "{coord} {z}");
                        z += 0.2;
                    }
                    // Into the water beside it: not.
                    for x in [-3.0, 3.5] {
                        let at = lot + Vec2::new(x, 0.0);
                        assert!(solids
                            .iter()
                            .any(|s| s.kind == gen::SolidKind::Water && s.touches(at, 0.3)));
                    }
                    // Round the pond, on the paths: clear but for the trees
                    // and benches.
                    assert!(chunk.props.iter().any(|p| p.model == "footbridge"));
                }
            }
        }
        assert!(ponds >= 3, "{ponds} ponds");
    }
}
